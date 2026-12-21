//! The download of the model of the search by description: once, and only after the user agreed.
//! The files of its makers are asked for by name; nothing about the photos or the user is sent.
//!
//! A file has another name until it is whole and right, so a download that was stopped, or a
//! network that went away, goes on from there: the bytes on the disk are all there is to know.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use photocoop_core::platform;

use crate::error::UiError;
use crate::session::{PROGRESS_EVERY, lock};
use crate::tiles::USER_AGENT;

/// A request ends after this long, and the next one goes on from there: a network that says
/// nothing is found out, and a slow one is not cut off.
const REQUEST: Duration = Duration::from_secs(60);
/// Requests in a row that bring nothing before giving up: fewer when nothing came at all.
const TRIES: u32 = 5;
const FIRST_TRIES: u32 = 2;
/// Bytes to leave free on the disk, also for what the search will keep of the photos.
const SPARE: u64 = 200_000_000;

/// A file of the model.
#[derive(Debug)]
pub(crate) struct ModelFile {
    pub name: &'static str,
    pub url: &'static str,
    pub size: u64,
    /// Of its content: BLAKE3, in hex.
    pub hash: &'static str,
}

impl ModelFile {
    fn part(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.part", self.name))
    }

    fn missing(&self, dir: &Path) -> u64 {
        let size = |path: PathBuf| fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len());
        if size(dir.join(self.name)) == Some(self.size) {
            return 0;
        }
        // At least one, until the file was checked.
        let have = size(self.part(dir)).filter(|have| *have <= self.size).unwrap_or(0);
        (self.size - have).max(1)
    }
}

/// The bytes still to download for these files to be in `dir`.
pub(crate) fn missing(files: &[ModelFile], dir: &Path) -> u64 {
    files.iter().map(|file| file.missing(dir)).sum()
}

/// The network, or a stand-in in the tests.
pub(crate) trait Network: Send + Sync {
    /// The bytes at an address from `from` on, and where they really start.
    fn open(&self, url: &str, from: u64) -> Result<(u64, Box<dyn Read>), String>;
    /// Waits before trying again for the `tries`-th time.
    fn rest(&self, tries: u32);
}

/// Downloads over HTTPS.
pub(crate) struct Http(ureq::Agent);

impl Http {
    pub fn new() -> Http {
        let config = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(REQUEST))
            .build();
        Http(config.into())
    }
}

impl Network for Http {
    fn open(&self, url: &str, from: u64) -> Result<(u64, Box<dyn Read>), String> {
        let request = self.0.get(url).header("Range", format!("bytes={from}-"));
        let response = request.call().map_err(|e| e.to_string())?;
        // A server that does not know about pieces sends the whole file.
        let start = if response.status().as_u16() == 206 { from } else { 0 };
        Ok((start, Box::new(response.into_body().into_reader())))
    }

    fn rest(&self, tries: u32) {
        thread::sleep(Duration::from_secs(3) * tries);
    }
}

/// Tells a download when to stop, and is told how it goes.
pub(crate) struct Watch {
    stopped: Mutex<bool>,
    /// Some more bytes arrived.
    tell: Box<dyn Fn() + Send + Sync>,
}

impl Watch {
    pub fn new(tell: impl Fn() + Send + Sync + 'static) -> Watch {
        Watch { stopped: Mutex::new(false), tell: Box::new(tell) }
    }

    /// Once this returns the files are no longer touched, even if the network keeps the download
    /// waiting for a while: they can be deleted, or downloaded by another one.
    pub fn stop(&self) {
        *lock(&self.stopped) = true;
    }

    /// Does this to the files, unless the download was stopped: then it returns `false`.
    fn allow(&self, work: impl FnOnce() -> io::Result<()>) -> io::Result<bool> {
        let stopped = lock(&self.stopped);
        if *stopped {
            return Ok(false);
        }
        work().map(|()| true)
    }
}

/// Downloads into `dir` those of the files that are not there. Returns `false` when it was
/// stopped.
pub(crate) fn download(
    files: &[ModelFile],
    dir: &Path,
    network: &dyn Network,
    watch: &Watch,
) -> Result<bool, UiError> {
    if !watch.allow(|| fs::create_dir_all(dir))? {
        return Ok(false);
    }
    let needed = missing(files, dir) + SPARE;
    if let Some(free) = platform::available_space(dir)?.filter(|free| *free < needed) {
        return Err(UiError::new("notEnoughSpace", format!("{needed} bytes needed, {free} free")));
    }
    for file in files.iter().filter(|file| file.missing(dir) > 0) {
        let part = file.part(dir);
        if !fetch(file, &part, network, watch)? {
            return Ok(false);
        }
        let right = hash(&part)? == file.hash;
        let kept = watch.allow(|| match right {
            true => fs::rename(&part, dir.join(file.name)),
            // Nothing of it can be trusted: it starts again.
            false => fs::remove_file(&part),
        })?;
        if !kept {
            return Ok(false);
        }
        if !right {
            return Err(UiError::new("damagedDownload", file.name));
        }
    }
    Ok(true)
}

/// Downloads what `part` lacks of a file. Returns `false` when it was stopped.
fn fetch(file: &ModelFile, part: &Path, network: &dyn Network, watch: &Watch) -> Result<bool, UiError> {
    let mut out = File::options().create(true).write(true).truncate(false).open(part)?;
    let mut have = out.metadata()?.len();
    if have > file.size {
        if !watch.allow(|| out.set_len(0))? {
            return Ok(false);
        }
        have = 0;
    }
    let (mut most, mut tries, mut allowed) = (have, 0, FIRST_TRIES);
    let mut buffer = vec![0; 1 << 17];
    let mut told = Instant::now();
    while have < file.size {
        let why = match network.open(file.url, have) {
            Err(why) => why,
            Ok((start, mut body)) => {
                if start != have {
                    if !watch.allow(|| out.set_len(0))? {
                        return Ok(false);
                    }
                    have = 0;
                }
                out.seek(SeekFrom::Start(have))?;
                loop {
                    // Never more than the file has: the rest of an answer is not read.
                    let room = buffer.len().min((file.size - have) as usize);
                    let read = match body.read(&mut buffer[..room]) {
                        Ok(0) => break "the server stopped too early".to_string(),
                        Ok(read) => read,
                        Err(err) => break err.to_string(),
                    };
                    if !watch.allow(|| out.write_all(&buffer[..read]))? {
                        return Ok(false);
                    }
                    have += read as u64;
                    if have == file.size {
                        break String::new();
                    }
                    if told.elapsed() >= PROGRESS_EVERY {
                        told = Instant::now();
                        (watch.tell)();
                    }
                }
            }
        };
        if have > most {
            (most, tries, allowed) = (have, 0, TRIES);
        } else {
            tries += 1;
            if tries >= allowed {
                return Err(UiError::new("network", why));
            }
            network.rest(tries);
        }
    }
    Ok(true)
}

fn hash(path: &Path) -> io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    io::copy(&mut BufReader::with_capacity(1 << 20, File::open(path)?), &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, OnceLock};

    use super::*;

    /// What a server does with a request.
    #[derive(Clone, Copy)]
    pub enum Does {
        /// Sends up to this many bytes, then the network goes away.
        Send(usize),
        /// Sends the file from its beginning, whatever it was asked for.
        SendAll,
        /// Sends other bytes, without an end.
        Lie,
        Refuse,
    }

    pub const WEIGHTS: &[u8] = b"weights";

    /// A server with the file "weights". It does what it is told, then sends all.
    #[derive(Default)]
    pub struct FakeHub {
        pub next: Mutex<VecDeque<Does>>,
        /// Where each request started.
        pub asked: Mutex<Vec<u64>>,
        /// Called at each request.
        pub at: Mutex<Option<Box<dyn Fn() + Send>>>,
    }

    impl FakeHub {
        fn new(next: impl IntoIterator<Item = Does>) -> FakeHub {
            FakeHub { next: Mutex::new(next.into_iter().collect()), ..FakeHub::default() }
        }

        pub fn asked(&self) -> Vec<u64> {
            lock(&self.asked).clone()
        }
    }

    impl Network for FakeHub {
        fn open(&self, url: &str, from: u64) -> Result<(u64, Box<dyn Read>), String> {
            assert_eq!(url, "https://hub.example/weights");
            lock(&self.asked).push(from);
            if let Some(at) = &*lock(&self.at) {
                at();
            }
            let rest = &WEIGHTS[from as usize..];
            match lock(&self.next).pop_front().unwrap_or(Does::Send(usize::MAX)) {
                Does::Send(some) => Ok((from, Box::new(&rest[..some.min(rest.len())]))),
                Does::SendAll => Ok((0, Box::new(WEIGHTS))),
                Does::Lie => Ok((from, Box::new(io::repeat(b'?')))),
                Does::Refuse => Err("refused".into()),
            }
        }

        fn rest(&self, _tries: u32) {}
    }

    pub fn weights() -> &'static [ModelFile] {
        static FILES: OnceLock<[ModelFile; 1]> = OnceLock::new();
        FILES.get_or_init(|| {
            [ModelFile {
                name: "weights",
                url: "https://hub.example/weights",
                size: WEIGHTS.len() as u64,
                hash: Box::leak(blake3::hash(WEIGHTS).to_hex().to_string().into_boxed_str()),
            }]
        })
    }

    fn run(dir: &Path, hub: &FakeHub) -> Result<bool, &'static str> {
        download(weights(), dir, hub, &Watch::new(|| {})).map_err(|e| e.code)
    }

    /// The names in a folder.
    fn names(dir: &Path) -> Vec<String> {
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
    }

    #[test]
    fn a_download_goes_on_from_where_the_network_left_it() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("model");
        assert_eq!(missing(weights(), &dir), 7);
        let hub = FakeHub::new([Does::Send(2), Does::Refuse, Does::Send(0), Does::Send(3)]);
        assert_eq!(run(&dir, &hub), Ok(true));
        assert_eq!(hub.asked(), [0, 2, 2, 2, 5]);
        assert_eq!(fs::read(dir.join("weights")).unwrap(), WEIGHTS);
        assert_eq!((names(&dir).len(), missing(weights(), &dir)), (1, 0));

        // Already there: nothing is asked for.
        let hub = FakeHub::default();
        assert_eq!(run(&dir, &hub), Ok(true));
        assert!(hub.asked().is_empty());
    }

    #[test]
    fn without_a_network_it_gives_up_and_keeps_what_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let hub = FakeHub::new([Does::Refuse; 9]);
        assert_eq!(run(dir.path(), &hub), Err("network"));
        assert_eq!(hub.asked(), [0; 2]);

        let hub = FakeHub::new([Does::Send(4)].into_iter().chain([Does::Refuse; 9]));
        assert_eq!(run(dir.path(), &hub), Err("network"));
        assert_eq!(hub.asked(), [0, 4, 4, 4, 4, 4]);
        assert_eq!(missing(weights(), dir.path()), 3);

        // Later, also after the app was closed.
        let hub = FakeHub::default();
        assert_eq!(run(dir.path(), &hub), Ok(true));
        assert_eq!(hub.asked(), [4]);
    }

    #[test]
    fn a_file_that_is_not_the_right_one_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(run(dir.path(), &FakeHub::new([Does::Send(3), Does::Lie])), Err("damagedDownload"));
        assert!(names(dir.path()).is_empty());

        // Too long, and one with the right name but another size: neither counts.
        fs::write(dir.path().join("weights.part"), b"weights and more").unwrap();
        fs::write(dir.path().join("weights"), b"old").unwrap();
        assert_eq!(missing(weights(), dir.path()), 7);
        let hub = FakeHub::default();
        assert_eq!(run(dir.path(), &hub), Ok(true));
        assert_eq!(hub.asked(), [0]);
        assert_eq!(fs::read(dir.path().join("weights")).unwrap(), WEIGHTS);
    }

    #[test]
    fn a_server_that_starts_again_from_the_beginning_is_understood() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(run(dir.path(), &FakeHub::new([Does::Send(5), Does::SendAll])), Ok(true));
        assert_eq!(fs::read(dir.path().join("weights")).unwrap(), WEIGHTS);
    }

    #[test]
    fn a_whole_file_not_checked_yet_is_checked_without_downloading_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("weights.part"), WEIGHTS).unwrap();
        assert_eq!(missing(weights(), dir.path()), 1);
        let hub = FakeHub::default();
        assert_eq!(run(dir.path(), &hub), Ok(true));
        assert!(hub.asked().is_empty());
        assert_eq!(missing(weights(), dir.path()), 0);
    }

    #[test]
    fn once_stopped_the_files_are_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let watch = Arc::new(Watch::new(|| {}));
        let hub = FakeHub::new([Does::Send(4)]);
        let (stop, requests) = (watch.clone(), Mutex::new(0));
        *lock(&hub.at) = Some(Box::new(move || {
            let mut requests = lock(&requests);
            *requests += 1;
            if *requests == 2 {
                stop.stop();
            }
        }));
        assert_eq!(download(weights(), dir.path(), &hub, &watch), Ok(false));
        assert_eq!(names(dir.path()), ["weights.part"]);
        assert_eq!(fs::read(dir.path().join("weights.part")).unwrap(), &WEIGHTS[..4]);
    }
}
