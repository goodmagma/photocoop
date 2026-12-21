//! Reading the photos of the archive for the search by description, in the background: a model
//! on this computer looks at each photo once, the newest first, and what it saw is kept in a
//! folder of its own, with the model. The photos are only read.
//!
//! It stops at the next photo when the user pauses it, during a copy or a deletion, and while
//! the computer runs on its battery; it goes on from there, also after the app was closed. The
//! model takes a lot of memory: it is loaded only while there are photos to look at.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use photocoop_core::vectors::Vectors;
use serde::Serialize;

use crate::cache;
use crate::error::UiError;
use crate::session::{PROGRESS_EVERY, Session, lock};
use crate::shell::Pixels;
use crate::{Emit, Event};

/// What was seen, in the folder of the search.
const SEEN: &str = "seen.sqlite";
/// What nobody tells, such as the battery and the disk of the archive, is checked this often.
const LOOK_AGAIN: Duration = Duration::from_secs(15);
/// The time left is worked out from the last photos.
const TIMED: usize = 20;

/// How far the reading of the photos is, for the user interface.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchStatus {
    /// `unsupported` (not on this system), `off`, `noModel` (its files are not there),
    /// `waiting` (no archive to read, or it is being checked), `reading`, `paused`, `busy` (a
    /// copy or a deletion is running), `battery`, `failed` or `done`.
    pub state: &'static str,
    /// Photos and videos looked at, of `total` in the archive. Copies count once.
    pub seen: usize,
    pub total: usize,
    /// Those there is no picture of, such as a damaged file.
    pub without: usize,
    /// Seconds left, once a few photos were looked at.
    pub left: Option<u64>,
    /// Bytes on the disk: the model and what was seen.
    pub bytes: u64,
    /// The graphics card cannot be used: it takes longer.
    pub slow: bool,
    /// Why it `failed`.
    pub error: Option<UiError>,
}

/// What the reading needs from the system: a fake one in the tests.
pub(crate) trait Eyes: Send + Sync {
    /// Whether photos can be looked at on this system.
    fn supported(&self) -> bool;
    /// The model and how it looks at a photo: see [`Vectors::open`].
    fn made_by(&self) -> &'static str;
    /// Whether the files of the model are in `folder`.
    fn installed(&self, folder: &Path) -> bool;
    fn picture(&self, path: &Path) -> Option<Pixels>;
    fn open(&self, folder: &Path) -> Result<Box<dyn Eye>, UiError>;
    fn on_battery(&self) -> bool;
}

/// The model, loaded.
pub(crate) trait Eye {
    /// The numbers for a picture; `None` when it is too narrow to be looked at.
    fn look(&mut self, picture: Pixels) -> Result<Option<Vec<f32>>, UiError>;
    fn slow(&self) -> bool;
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
    pub fn start(dir: PathBuf, eyes: Arc<dyn Eyes>, emit: Emit, on: bool, paused: bool) -> Reader {
        let supported = eyes.supported();
        let status =
            SearchStatus { state: if supported { "off" } else { "unsupported" }, ..Default::default() };
        let shared = Arc::new(Shared {
            dir,
            eyes,
            emit,
            control: Mutex::new(Control { on, paused, ..Control::default() }),
            wake: Condvar::new(),
            status: Mutex::new((status, None)),
        });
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
        let mut control = lock(&self.shared.control);
        change(&mut control);
        control.woken = true;
        self.shared.wake.notify_all();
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

    /// Stops the reading for good and waits for the photo being looked at: the model must not
    /// be at work while the program ends.
    pub fn quit(&self) {
        self.change(|c| c.quit = true);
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

/// What the thread keeps between a photo and the next.
#[derive(Default)]
struct Run {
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

    /// Looks at one photo, or says why not.
    fn step(&self, run: &mut Run) -> Result<Then, UiError> {
        let (on, paused, busy, archive) = {
            let control = lock(&self.control);
            (control.on, control.paused, control.busy, control.archive.clone())
        };
        let mut status = SearchStatus { bytes: cache::size(&[&self.dir]), ..SearchStatus::default() };
        let archive = archive.filter(|a| !a.is_closed() && !a.is_checking());
        if !on {
            self.tell(SearchStatus { state: "off", ..status });
            return Ok(Then::Rest);
        }
        if !self.eyes.installed(&self.dir) {
            self.tell(SearchStatus { state: "noModel", ..status });
            return Ok(Then::LookLater);
        }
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
            none => none.insert(self.eyes.open(&self.dir)?),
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

fn work(shared: &Shared) {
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
            shared.tell(SearchStatus {
                state: "off",
                bytes: cache::size(&[&shared.dir]),
                ..Default::default()
            });
            let _ = done.send(());
            continue;
        }
        let look_later = match shared.step(&mut run) {
            Ok(Then::Again) => continue,
            Ok(then) => matches!(then, Then::LookLater),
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
pub(crate) use model::ModelEyes;

#[cfg(windows)]
mod model {
    use std::path::{Path, PathBuf};
    use std::thread;

    use photocoop_core::platform;
    use photocoop_search::{Detail, Device, Error, Model, Picture};

    use super::{Eye, Eyes};
    use crate::error::UiError;
    use crate::shell::{self, Pixels};

    /// The folder of the model, in the one of the search.
    const FOLDER: &str = "model";
    const FILES: [&str; 5] = [
        "model_quantized.onnx",
        "model_quantized.onnx_data",
        "vision_encoder_quantized.onnx",
        "vision_encoder_quantized.onnx_data",
        "tokenizer.json",
    ];
    const DETAIL: Detail = Detail::Medium;
    /// Pixels on the longer side of the pictures: more than the model looks at.
    const SIDE: u32 = 768;

    /// EmbeddingGemma 2, on the graphics card or on the processor.
    pub(crate) struct ModelEyes;

    impl Eyes for ModelEyes {
        fn supported(&self) -> bool {
            true
        }

        fn made_by(&self) -> &'static str {
            // To be changed with anything that changes the numbers.
            "EmbeddingGemma 2, 8 bit, medium detail, 1"
        }

        fn installed(&self, folder: &Path) -> bool {
            FILES.iter().all(|file| folder.join(FOLDER).join(file).is_file())
        }

        fn picture(&self, path: &Path) -> Option<Pixels> {
            shell::pixels(path, SIDE)
        }

        fn open(&self, folder: &Path) -> Result<Box<dyn Eye>, UiError> {
            let folder = folder.join(FOLDER);
            let (model, slow) = match Model::load(&folder, Device::GraphicsCard, true) {
                Ok(model) => (model, false),
                Err(_) => (Model::load(&folder, processor(), true)?, true),
            };
            Ok(Box::new(ModelEye { folder, model, slow }))
        }

        fn on_battery(&self) -> bool {
            platform::on_battery()
        }
    }

    /// Half of the processor, so that the computer stays usable.
    fn processor() -> Device {
        Device::Processor { threads: thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)) }
    }

    struct ModelEye {
        folder: PathBuf,
        model: Model,
        slow: bool,
    }

    impl Eye for ModelEye {
        fn look(&mut self, picture: Pixels) -> Result<Option<Vec<f32>>, UiError> {
            let Some(picture) = Picture::new(picture.width, picture.height, picture.rgb) else {
                return Ok(None);
            };
            match self.model.picture(&picture, DETAIL) {
                Ok(numbers) => Ok(Some(numbers)),
                Err(Error::Picture) => Ok(None),
                // The graphics card gave up, for example after an update of its driver.
                Err(_) if !self.slow => {
                    self.model = Model::load(&self.folder, processor(), true)?;
                    self.slow = true;
                    Ok(Some(self.model.picture(&picture, DETAIL)?))
                }
                Err(err) => Err(err.into()),
            }
        }

        fn slow(&self) -> bool {
            self.slow
        }
    }

    impl From<Error> for UiError {
        fn from(err: Error) -> UiError {
            UiError::new("other", err.to_string())
        }
    }
}

/// Where photos cannot be looked at yet.
#[cfg(not(windows))]
pub(crate) struct ModelEyes;

#[cfg(not(windows))]
impl Eyes for ModelEyes {
    fn supported(&self) -> bool {
        false
    }

    fn made_by(&self) -> &'static str {
        ""
    }

    fn installed(&self, _folder: &Path) -> bool {
        false
    }

    fn picture(&self, path: &Path) -> Option<Pixels> {
        crate::shell::pixels(path, 0)
    }

    fn open(&self, _folder: &Path) -> Result<Box<dyn Eye>, UiError> {
        Err(UiError::new("unsupported", "not on this system"))
    }

    fn on_battery(&self) -> bool {
        photocoop_core::platform::on_battery()
    }
}
