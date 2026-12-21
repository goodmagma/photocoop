//! Reading the photos of the archive for the search by description, in the background: a model
//! on this computer looks at each photo once, the newest first, and what it saw is kept in a
//! folder of its own, with the model. The photos are only read. The model itself is downloaded
//! first, once: see [`crate::fetch`].
//!
//! It stops at the next photo when the user pauses it, during a copy or a deletion, and while
//! the computer runs on its battery; it goes on from there, also after the app was closed. The
//! model takes a lot of memory: it is loaded only while there are photos to look at.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use photocoop_core::vectors::Vectors;
use serde::Serialize;

use crate::cache;
use crate::error::UiError;
use crate::fetch::{self, ModelFile, Network, Watch};
use crate::session::{PROGRESS_EVERY, Session, lock};
use crate::shell::Pixels;
use crate::{Emit, Event};

/// What was seen, in the folder of the search.
pub(crate) const SEEN: &str = "seen.sqlite";
/// The folder of the model, in the one of the search.
pub(crate) const MODEL: &str = "model";
/// What nobody tells, such as the battery and the disk of the archive, is checked this often.
const LOOK_AGAIN: Duration = Duration::from_secs(15);
/// The time left is worked out from the last photos.
const TIMED: usize = 20;
/// The time left of a download can be told after this long.
const DOWNLOAD_TIMED: Duration = Duration::from_secs(3);

/// How far the reading of the photos is, for the user interface.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchStatus {
    /// `unsupported` (not on this system), `off`, `downloading` (the model), `noModel` (its
    /// download stopped: `error` tells why), `waiting` (no archive to read, or it is being
    /// checked), `reading`, `paused`, `busy` (a copy or a deletion is running), `battery`,
    /// `failed` or `done`.
    pub state: &'static str,
    /// Photos and videos looked at, of `total` in the archive. Copies count once.
    pub seen: usize,
    pub total: usize,
    /// Those there is no picture of, such as a damaged file.
    pub without: usize,
    /// Seconds left of the download, or of the photos, once it can be told.
    pub left: Option<u64>,
    /// Bytes on the disk: the model and what was seen.
    pub bytes: u64,
    /// Bytes of the model still to download, of `model` in all.
    pub missing: u64,
    pub model: u64,
    /// The graphics card cannot be used: it takes longer.
    pub slow: bool,
    /// Why it `failed`, or why there is `noModel`.
    pub error: Option<UiError>,
}

/// What the reading needs from the system: a fake one in the tests.
pub(crate) trait Eyes: Send + Sync {
    /// Whether photos can be looked at on this system.
    fn supported(&self) -> bool;
    /// The model and how it looks at a photo: see [`Vectors::open`].
    fn made_by(&self) -> &'static str;
    /// The files of the model.
    fn files(&self) -> &'static [ModelFile];
    fn picture(&self, path: &Path) -> Option<Pixels>;
    /// Loads the model from the folder of its files, to look at photos.
    fn open(&self, folder: &Path) -> Result<Box<dyn Eye>, UiError>;
    /// Loads only what it takes to read words.
    fn mind(&self, folder: &Path) -> Result<Box<dyn Mind>, UiError>;
    fn on_battery(&self) -> bool;
    /// Stops the model for good, in the middle of a photo too: the app is closing.
    fn stop(&self) {}
}

/// The model, loaded.
pub(crate) trait Eye {
    /// The numbers for a picture; `None` when it is too narrow to be looked at.
    fn look(&mut self, picture: Pixels) -> Result<Option<Vec<f32>>, UiError>;
    fn slow(&self) -> bool;
}

/// The model, loaded to read words.
pub(crate) trait Mind: Send {
    /// The numbers for a description, to compare with those of the pictures.
    fn read(&mut self, words: &str) -> Result<Vec<f32>, UiError>;
}

/// What the rest of the app told the reading.
#[derive(Default)]
struct Control {
    on: bool,
    paused: bool,
    busy: bool,
    archive: Option<Arc<Session>>,
    /// Delete the model and what was seen, then answer.
    remove: Option<Sender<()>>,
    quit: bool,
    /// Something above changed.
    woken: bool,
}

struct Shared {
    dir: PathBuf,
    eyes: Arc<dyn Eyes>,
    network: Arc<dyn Network>,
    emit: Emit,
    control: Mutex<Control>,
    wake: Condvar,
    status: Mutex<(SearchStatus, Option<Instant>)>,
}

pub(crate) struct Reader {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Reader {
    /// `dir`: the folder of the search.
    pub fn start(
        dir: PathBuf,
        eyes: Arc<dyn Eyes>,
        network: Arc<dyn Network>,
        emit: Emit,
        on: bool,
        paused: bool,
    ) -> Reader {
        let supported = eyes.supported();
        let shared = Arc::new(Shared {
            dir,
            eyes,
            network,
            emit,
            control: Mutex::new(Control { on, paused, ..Control::default() }),
            wake: Condvar::new(),
            status: Mutex::default(),
        });
        let state = if supported { "off" } else { "unsupported" };
        lock(&shared.status).0 = SearchStatus { state, ..shared.disk() };
        let worker = shared.clone();
        let thread = supported.then(|| {
            thread::Builder::new()
                .name("photocoop-search".into())
                .spawn(move || work(&worker))
                .expect("cannot start the search thread")
        });
        Reader { shared, thread: Mutex::new(thread) }
    }

    pub fn status(&self) -> SearchStatus {
        lock(&self.shared.status).0.clone()
    }

    fn change(&self, change: impl FnOnce(&mut Control)) {
        self.shared.change(change);
    }

    pub fn set(&self, on: bool, paused: bool) {
        self.change(|c| (c.on, c.paused) = (on, paused));
    }

    /// The archive to read, or none.
    pub fn archive(&self, archive: Option<Arc<Session>>) {
        self.change(|c| c.archive = archive);
    }

    /// Whether a copy or a deletion is running.
    pub fn busy(&self, busy: bool) {
        self.change(|c| c.busy = busy);
    }

    /// Looks again at what there is to read.
    pub fn wake(&self) {
        self.change(|_| {});
    }

    /// Deletes the model and what was seen. Returns once it is done.
    pub fn remove(&self) {
        let (done, wait) = mpsc::channel();
        self.change(|c| (c.on, c.paused, c.remove) = (false, false, Some(done)));
        // Nobody answers where the reading is not supported.
        if lock(&self.thread).is_some() {
            let _ = wait.recv();
        }
    }

    /// Stops the reading for good, with the program of the model.
    pub fn quit(&self) {
        self.change(|c| c.quit = true);
        self.shared.eyes.stop();
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.quit();
    }
}

/// What to do after a step.
enum Then {
    Again,
    /// Wait for a change, or look again in a while.
    LookLater,
    /// Wait for a change.
    Rest,
}

/// The download of the model, on a thread of its own: the network can keep it waiting for long.
struct Fetching {
    watch: Arc<Watch>,
    done: Receiver<Result<bool, UiError>>,
    since: Instant,
    /// The bytes that were missing when it started.
    missing: u64,
}

impl Fetching {
    fn start(shared: &Arc<Shared>, missing: u64) -> Fetching {
        let reader = Arc::downgrade(shared);
        let tell = move || {
            if let Some(shared) = reader.upgrade() {
                shared.change(|_| {});
            }
        };
        let watch = Arc::new(Watch::new(tell.clone()));
        let (send, done) = mpsc::channel();
        let (network, files, dir) = (shared.network.clone(), shared.eyes.files(), shared.dir.join(MODEL));
        let watched = watch.clone();
        thread::Builder::new()
            .name("photocoop-download".into())
            .spawn(move || {
                let _ = send.send(fetch::download(files, &dir, network.as_ref(), &watched));
                tell();
            })
            .expect("cannot start the download thread");
        Fetching { watch, done, since: Instant::now(), missing }
    }

    /// Seconds left, from how it went so far.
    fn left(&self, missing: u64) -> Option<u64> {
        let (took, came) = (self.since.elapsed(), self.missing.checked_sub(missing)?);
        let left = took.as_secs_f64() * missing as f64 / came as f64;
        (took >= DOWNLOAD_TIMED && came > 0).then_some(left as u64)
    }
}

impl Drop for Fetching {
    fn drop(&mut self) {
        self.watch.stop();
    }
}

/// What the thread keeps between a photo and the next.
#[derive(Default)]
struct Run {
    fetching: Option<Fetching>,
    eye: Option<Box<dyn Eye>>,
    store: Option<Vectors>,
    /// The photos looked at, by hash in hex.
    seen: HashSet<String>,
    /// Files with no picture, by hash and path. Tried again the next time the app starts.
    without: HashSet<(String, String)>,
    times: VecDeque<Duration>,
}

/// What there is to read in the archive.
#[derive(Default)]
struct Count {
    seen: usize,
    total: usize,
    without: usize,
    /// The first file not looked at yet: its hash and its path in the archive.
    next: Option<(String, String)>,
}

impl Run {
    fn count(&self, archive: &Session) -> Count {
        let mut count = Count::default();
        // Whether each photo, copies together, was seen or can still be.
        let mut known: HashMap<&str, bool> = HashMap::new();
        let files = archive.contents();
        for (hash, path) in &files {
            let first = !known.contains_key(hash.as_str());
            count.total += usize::from(first);
            if self.seen.contains(hash) {
                count.seen += usize::from(first);
                known.insert(hash, true);
            } else if self.without.contains(&(hash.clone(), path.clone())) {
                known.entry(hash).or_insert(false);
            } else {
                known.insert(hash, true);
                count.next.get_or_insert_with(|| (hash.clone(), path.clone()));
            }
        }
        count.without = known.values().filter(|&&fine| !fine).count();
        count
    }

    fn left(&self, count: &Count) -> Option<u64> {
        let photos = (count.total - count.seen - count.without) as u32;
        let average = self.times.iter().sum::<Duration>().checked_div(self.times.len() as u32)?;
        (self.times.len() >= 3).then(|| (average * photos).as_secs())
    }
}

impl Shared {
    fn change(&self, change: impl FnOnce(&mut Control)) {
        let mut control = lock(&self.control);
        change(&mut control);
        control.woken = true;
        self.wake.notify_all();
    }

    /// What the search has on the disk.
    fn disk(&self) -> SearchStatus {
        let files = self.eyes.files();
        SearchStatus {
            bytes: cache::size(&[&self.dir]),
            missing: fetch::missing(files, &self.dir.join(MODEL)),
            model: files.iter().map(|file| file.size).sum(),
            ..SearchStatus::default()
        }
    }

    /// Tells the user interface, not too often.
    fn tell(&self, status: SearchStatus) {
        let mut last = lock(&self.status);
        if last.0 == status {
            return;
        }
        let soon = last.1.is_some_and(|t| t.elapsed() < PROGRESS_EVERY);
        let wait = soon && last.0.state == status.state;
        last.0 = status.clone();
        if !wait {
            last.1 = Some(Instant::now());
            drop(last);
            (self.emit)(Event::SearchProgress { status });
        }
    }

    /// Has the model downloaded, and tells how it goes.
    fn fetch(self: &Arc<Self>, run: &mut Run, status: SearchStatus) -> Then {
        let fetching = run.fetching.get_or_insert_with(|| Fetching::start(self, status.missing));
        match fetching.done.try_recv() {
            Ok(Ok(_)) => {
                run.fetching = None;
                Then::Again
            }
            // It goes on from there at the next change, such as the user asking for it.
            Ok(Err(error)) => {
                run.fetching = None;
                self.tell(SearchStatus { state: "noModel", error: Some(error), ..status });
                Then::Rest
            }
            Err(_) => {
                let left = fetching.left(status.missing);
                self.tell(SearchStatus { state: "downloading", left, ..status });
                Then::Rest
            }
        }
    }

    /// Looks at one photo, or says why not.
    fn step(self: &Arc<Self>, run: &mut Run) -> Result<Then, UiError> {
        let (on, paused, busy, archive) = {
            let control = lock(&self.control);
            (control.on, control.paused, control.busy, control.archive.clone())
        };
        let mut status = self.disk();
        let archive = archive.filter(|a| !a.is_closed() && !a.is_checking());
        if !on {
            run.fetching = None;
            self.tell(SearchStatus { state: "off", ..status });
            return Ok(Then::Rest);
        }
        if status.missing > 0 {
            return Ok(self.fetch(run, status));
        }
        run.fetching = None;
        let Some(archive) = archive.filter(|a| a.is_there()) else {
            self.tell(SearchStatus { state: "waiting", ..status });
            return Ok(Then::LookLater);
        };
        if run.store.is_none() {
            let store = Vectors::open(&self.dir.join(SEEN), self.eyes.made_by())?;
            run.seen = store.hashes()?.iter().map(|h| h.to_hex().to_string()).collect();
            run.store = Some(store);
        }
        let count = run.count(&archive);
        (status.seen, status.total, status.without) = (count.seen, count.total, count.without);
        let state = match &count.next {
            None => "done",
            Some(_) if paused => "paused",
            Some(_) if busy => "busy",
            Some(_) if self.eyes.on_battery() => "battery",
            Some(_) => "reading",
        };
        status.state = state;
        if state == "reading" {
            status.left = run.left(&count);
            status.slow = run.eye.as_ref().is_some_and(|eye| eye.slow());
        }
        self.tell(status);
        let (hash, path) = match count.next {
            Some(next) if state == "reading" => next,
            _ if state == "battery" => return Ok(Then::LookLater),
            _ => return Ok(Then::Rest),
        };

        let start = Instant::now();
        let picture = archive.full_path(&path).and_then(|full| self.eyes.picture(&full));
        let Some(picture) = picture else {
            // Not when the whole archive went away, or when the file was moved meanwhile.
            if archive.is_there() {
                run.without.insert((hash, path));
            }
            return Ok(Then::Again);
        };
        let loaded = run.eye.is_some();
        let eye = match &mut run.eye {
            Some(eye) => eye,
            none => none.insert(self.eyes.open(&self.dir.join(MODEL))?),
        };
        match (eye.look(picture)?, blake3::Hash::from_hex(&hash), &run.store) {
            (Some(numbers), Ok(key), Some(store)) => {
                store.put(&key, &numbers)?;
                run.seen.insert(hash);
                // Loading the model is not part of the time for a photo.
                if loaded {
                    run.times.push_back(start.elapsed());
                    if run.times.len() > TIMED {
                        run.times.pop_front();
                    }
                }
            }
            _ => {
                run.without.insert((hash, path));
            }
        }
        Ok(Then::Again)
    }
}

fn work(shared: &Arc<Shared>) {
    let mut run = Run::default();
    loop {
        let remove = {
            let mut control = lock(&shared.control);
            control.woken = false;
            if control.quit {
                return;
            }
            control.remove.take()
        };
        if let Some(done) = remove {
            // The files are closed before they are deleted.
            run = Run::default();
            cache::empty(&shared.dir);
            shared.tell(SearchStatus { state: "off", ..shared.disk() });
            let _ = done.send(());
            continue;
        }
        let look_later = match shared.step(&mut run) {
            Ok(Then::Again) => continue,
            Ok(then) => matches!(then, Then::LookLater),
            // The model was stopped on purpose.
            Err(_) if lock(&shared.control).quit => return,
            Err(error) => {
                let last = lock(&shared.status).0.clone();
                shared.tell(SearchStatus { state: "failed", left: None, error: Some(error), ..last });
                false
            }
        };
        // Nothing to look at for now: the memory of the model is given back.
        run.eye = None;
        run.times.clear();
        let control = lock(&shared.control);
        let wait = if look_later { LOOK_AGAIN } else { Duration::MAX };
        let _ = shared.wake.wait_timeout_while(control, wait, |c| !c.woken);
    }
}

#[cfg(windows)]
pub(crate) use crate::looker::ModelEyes;

/// Where photos cannot be looked at yet.
#[cfg(not(windows))]
pub(crate) struct ModelEyes;

#[cfg(not(windows))]
impl ModelEyes {
    pub fn new() -> ModelEyes {
        ModelEyes
    }
}

#[cfg(not(windows))]
impl Eyes for ModelEyes {
    fn supported(&self) -> bool {
        false
    }

    fn made_by(&self) -> &'static str {
        ""
    }

    fn files(&self) -> &'static [ModelFile] {
        &[]
    }

    fn picture(&self, path: &Path) -> Option<Pixels> {
        crate::shell::pixels(path, 0)
    }

    fn open(&self, _folder: &Path) -> Result<Box<dyn Eye>, UiError> {
        Err(UiError::new("unsupported", "not on this system"))
    }

    fn mind(&self, _folder: &Path) -> Result<Box<dyn Mind>, UiError> {
        Err(UiError::new("unsupported", "not on this system"))
    }

    fn on_battery(&self) -> bool {
        photocoop_core::platform::on_battery()
    }
}
