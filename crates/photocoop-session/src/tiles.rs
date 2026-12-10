//! Map tiles: downloaded from the map provider the first time they are shown, then kept on
//! disk. They are the only network traffic of the app, and only once the user turned the map
//! on. The photos and their places never leave the computer: the provider only learns which
//! areas of the map were looked at.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use crate::thumbs::{Image, Respond};

/// The default provider: the standard tiles of OpenStreetMap.
pub const OSM_TILES: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
/// How PhotoCoop introduces itself to the provider, as OpenStreetMap asks.
pub const USER_AGENT: &str =
    concat!("PhotoCoop/", env!("CARGO_PKG_VERSION"), " (+https://github.com/goodmagma/photocoop)");
/// A tile kept on disk is downloaded again after this, when the network is there.
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
/// Downloads at the same time: providers ask for few.
const WORKERS: usize = 2;
/// Requests waiting beyond this are dropped, oldest first: the map has moved on.
const MAX_WAITING: usize = 64;
const MAX_ZOOM: u32 = 19;
const MAX_TILE_BYTES: u64 = 1 << 20;

/// Gets the bytes at an address: from the network, or from a stand-in in the tests.
pub(crate) trait Download: Send + Sync {
    fn get(&self, url: &str) -> Result<Vec<u8>, String>;
}

/// Downloads over HTTPS.
pub(crate) struct Http(ureq::Agent);

impl Http {
    pub fn new() -> Http {
        let config = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .timeout_global(Some(Duration::from_secs(20)))
            .build();
        Http(config.into())
    }
}

impl Download for Http {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut response = self.0.get(url).call().map_err(|e| e.to_string())?;
        response.body_mut().with_config().limit(MAX_TILE_BYTES).read_to_vec().map_err(|e| e.to_string())
    }
}

/// One square of the map: zoom level and position, as in the tile addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub z: u32,
    pub x: u32,
    pub y: u32,
}

impl Tile {
    fn exists(self) -> bool {
        self.z <= MAX_ZOOM && self.x < (1 << self.z) && self.y < (1 << self.z)
    }

    fn url(self, template: &str) -> String {
        template
            .replace("{z}", &self.z.to_string())
            .replace("{x}", &self.x.to_string())
            .replace("{y}", &self.y.to_string())
    }
}

/// Whether `template` is a tile address PhotoCoop can use: `http(s)://…` with `{z}`, `{x}`
/// and `{y}`.
pub fn valid_template(template: &str) -> bool {
    (template.starts_with("https://") || template.starts_with("http://"))
        && ["{z}", "{x}", "{y}"].iter().all(|p| template.contains(p))
}

struct Job {
    template: String,
    tile: Tile,
    respond: Respond,
}

struct Shared {
    queue: Mutex<VecDeque<Job>>,
    wake: Condvar,
    dir: PathBuf,
    download: Arc<dyn Download>,
}

pub(crate) struct Tiles {
    shared: Arc<Shared>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Tiles {
    /// Tiles kept in `dir`, downloaded with `download`.
    pub fn start(dir: PathBuf, download: Arc<dyn Download>) -> Tiles {
        let shared = Arc::new(Shared { queue: Mutex::default(), wake: Condvar::new(), dir, download });
        for _ in 0..WORKERS {
            let worker = shared.clone();
            thread::Builder::new()
                .name("photocoop-tiles".into())
                .spawn(move || work(&worker))
                .expect("cannot start a map tile thread");
        }
        Tiles { shared }
    }

    /// Answers with the tile from the provider at `template`, or `None`.
    pub fn request(&self, template: &str, tile: Tile, respond: Respond) {
        if !tile.exists() || !valid_template(template) {
            return respond(None);
        }
        if let Some(image) = fresh(&tile_path(&self.shared.dir, template, tile)) {
            return respond(Some(image));
        }
        let dropped: Vec<Job> = {
            let mut queue = lock(&self.shared.queue);
            queue.push_back(Job { template: template.to_string(), tile, respond });
            let excess = queue.len().saturating_sub(MAX_WAITING);
            queue.drain(..excess).collect()
        };
        self.shared.wake.notify_one();
        for job in dropped {
            (job.respond)(None);
        }
    }
}

fn work(shared: &Shared) {
    loop {
        let job = {
            let mut queue = lock(&shared.queue);
            loop {
                // The newest first: it is where the map is now.
                if let Some(job) = queue.pop_back() {
                    break job;
                }
                queue = shared.wake.wait(queue).unwrap_or_else(|p| p.into_inner());
            }
        };
        let image = fetch(shared, &job.template, job.tile);
        (job.respond)(image);
    }
}

fn fetch(shared: &Shared, template: &str, tile: Tile) -> Option<Image> {
    let path = tile_path(&shared.dir, template, tile);
    // The other thread may have just downloaded it.
    if let Some(image) = fresh(&path) {
        return Some(image);
    }
    match shared.download.get(&tile.url(template)) {
        Ok(bytes) if mime(&bytes).is_some() => {
            save(&path, &bytes);
            read(bytes)
        }
        // Offline or refused: an old copy is better than nothing.
        _ => fs::read(&path).ok().and_then(read),
    }
}

/// `<dir>/<provider>/<z>/<x>/<y>.tile`; the provider is `osm`, or a hash of its address.
fn tile_path(dir: &Path, template: &str, tile: Tile) -> PathBuf {
    let provider = if template == OSM_TILES {
        "osm".to_string()
    } else {
        blake3::hash(template.as_bytes()).to_hex()[..16].to_string()
    };
    dir.join(provider).join(tile.z.to_string()).join(tile.x.to_string()).join(format!("{}.tile", tile.y))
}

/// The tile kept at `path`, if it is recent enough.
fn fresh(path: &Path) -> Option<Image> {
    let age = fs::metadata(path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
    if age >= KEEP {
        return None;
    }
    read(fs::read(path).ok()?)
}

fn read(bytes: Vec<u8>) -> Option<Image> {
    Some(Image { mime: mime(&bytes)?, bytes: Arc::new(bytes) })
}

/// Best effort: a tile that cannot be kept is downloaded again next time.
fn save(path: &Path, bytes: &[u8]) {
    let Some(dir) = path.parent() else { return };
    let tmp = path.with_extension("tmp");
    let saved =
        fs::create_dir_all(dir).and_then(|()| fs::write(&tmp, bytes)).and_then(|()| fs::rename(&tmp, path));
    if saved.is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

/// The image type, from the first bytes; `None` for anything else (an error page).
fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        Some("image/jpeg")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs::File;
    use std::sync::mpsc;
    use std::time::SystemTime;

    pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n a tile";

    /// Answers every address with a PNG, or fails when offline; remembers the addresses.
    #[derive(Default)]
    pub struct FakeNet {
        pub asked: Mutex<Vec<String>>,
        pub offline: Mutex<bool>,
    }

    impl Download for FakeNet {
        fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            lock(&self.asked).push(url.to_string());
            if *lock(&self.offline) { Err("offline".into()) } else { Ok(PNG.to_vec()) }
        }
    }

    fn get(tiles: &Tiles, template: &str, tile: Tile) -> Option<Image> {
        let (tx, rx) = mpsc::channel();
        tiles.request(template, tile, Box::new(move |image| tx.send(image).unwrap()));
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    #[test]
    fn downloaded_once_then_read_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let net = Arc::new(FakeNet::default());
        let tiles = Tiles::start(dir.path().to_path_buf(), net.clone());
        let tile = Tile { z: 5, x: 17, y: 11 };
        let image = get(&tiles, OSM_TILES, tile).unwrap();
        assert_eq!((image.mime, image.bytes.as_slice()), ("image/png", PNG));
        assert_eq!(*lock(&net.asked), ["https://tile.openstreetmap.org/5/17/11.png"]);
        assert!(dir.path().join("osm/5/17/11.tile").is_file());

        assert_eq!(get(&tiles, OSM_TILES, tile).unwrap().bytes.as_slice(), PNG);
        assert_eq!(lock(&net.asked).len(), 1);
    }

    #[test]
    fn an_old_tile_is_downloaded_again_or_used_offline() {
        let dir = tempfile::tempdir().unwrap();
        let net = Arc::new(FakeNet::default());
        let tiles = Tiles::start(dir.path().to_path_buf(), net.clone());
        let tile = Tile { z: 1, x: 1, y: 0 };
        let path = tile_path(dir.path(), OSM_TILES, tile);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"\xFF\xD8 old tile").unwrap();
        let old = SystemTime::now() - KEEP - Duration::from_secs(60);
        File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();

        *lock(&net.offline) = true;
        let image = get(&tiles, OSM_TILES, tile).unwrap();
        assert_eq!((image.mime, image.bytes.as_slice()), ("image/jpeg", b"\xFF\xD8 old tile".as_slice()));
        *lock(&net.offline) = false;
        assert_eq!(get(&tiles, OSM_TILES, tile).unwrap().bytes.as_slice(), PNG);
        assert_eq!(lock(&net.asked).len(), 2);
    }

    #[test]
    fn nonsense_is_not_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        let net = Arc::new(FakeNet::default());
        let tiles = Tiles::start(dir.path().to_path_buf(), net.clone());
        assert!(get(&tiles, OSM_TILES, Tile { z: 2, x: 4, y: 0 }).is_none());
        assert!(get(&tiles, OSM_TILES, Tile { z: 20, x: 0, y: 0 }).is_none());
        assert!(get(&tiles, "file:///C:/{z}/{x}/{y}", Tile { z: 0, x: 0, y: 0 }).is_none());
        assert!(get(&tiles, "https://tiles.example/{z}/{x}.png", Tile { z: 0, x: 0, y: 0 }).is_none());
        assert!(lock(&net.asked).is_empty());

        // Another provider: its own folder.
        let other = "https://tiles.example/{z}/{x}/{y}.png";
        assert!(get(&tiles, other, Tile { z: 0, x: 0, y: 0 }).is_some());
        assert_eq!(*lock(&net.asked), ["https://tiles.example/0/0/0.png"]);
        assert!(!dir.path().join("osm").exists());
    }
}
