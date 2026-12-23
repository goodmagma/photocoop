//! What the PhotoCoop app does, without its user interface: the settings, the phone connected
//! over USB, the files of the chosen source with their thumbnails, the copy, freeing space on
//! the phone, and the archive shown as a gallery, with its folders. The Tauri
//! layer turns the methods of [`Engine`] into commands and its [`Event`]s into window events.

mod cache;
mod copy;
mod error;
mod fetch;
mod find;
mod folders;
mod free;
mod items;
#[cfg(windows)]
mod looker;
mod phone;
mod places;
mod recycle;
mod search;
mod session;
mod settings;
mod shell;
mod thumbs;
mod tiles;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use photocoop_core::archive::Archive;
use photocoop_core::import::{self, Cancel, ImportOptions};
use photocoop_core::index::Index;
use photocoop_core::local::LocalSource;
use photocoop_core::mock::MockSource;
use photocoop_core::platform;
use photocoop_core::source::SourceEntry;
use serde::Serialize;

pub use copy::{CopySummary, DestRequest, FailedFile, PlanInfo};
pub use error::UiError;
pub use find::Found;
pub use folders::{FolderInfo, Moved};
pub use free::{Count, DeleteInfo, FreeInfo, FreeMonth, FreeReport, FreeRequest, KeptFile};
pub use items::Item;
pub use phone::PhoneState;
pub use photocoop_core::listing::PhoneOptions;
pub use places::{Place, Places, Town};
pub use search::SearchStatus;
pub use session::{Details, SessionInfo};
pub use settings::Settings;
pub use thumbs::{Image, Respond};
pub use tiles::{OSM_TILES, USER_AGENT};

use copy::{BYTES_EVERY, Dest, Throttle};
use fetch::Network;
use find::Finder;
use phone::PhoneSlot;
use places::{Location, PlaceCache};
use search::{Eyes, ModelEyes, Reader};
use session::{ArchiveRef, Handle, Session};
use thumbs::{DiskCache, Thumbs};
use tiles::{Download, Http, Tile, Tiles};

/// The folder of the phone being listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListingStep {
    /// Where its files come from, as an index in `by_origin`: the places are read in order.
    pub place: usize,
    /// How many folders with files were met in this place, this one included.
    pub folder: usize,
    /// Files whose details were read, of those in the folder: 0 of 0 while they are counted.
    pub done: usize,
    pub total: usize,
}

/// Something the user interface wants to know as it happens.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Event {
    /// Listing: `found` photos and videos so far, `by_origin` of them from the camera,
    /// screenshots, WhatsApp and elsewhere; `step`: what is being read on a phone; `listed`:
    /// nothing is left to read.
    ListingProgress {
        session: u64,
        found: usize,
        by_origin: [usize; 4],
        step: Option<ListingStep>,
        listed: bool,
    },
    /// The archive is being checked, during the listing, for files added or removed by hand:
    /// `checked` files of `total`, which is not known until they are counted.
    ListingArchive {
        session: u64,
        checked: usize,
        total: Option<usize>,
    },
    /// The files can be shown. `warning`: the archive could not be checked.
    ListingDone {
        session: u64,
        count: usize,
        warning: Option<UiError>,
    },
    ListingFailed {
        session: u64,
        error: UiError,
    },
    /// Reading where the files were taken: `done` of `total` known so far.
    PlacesProgress {
        session: u64,
        done: usize,
        total: usize,
    },
    /// The places that could be read are known. `error`: the reading stopped before its end.
    PlacesDone {
        session: u64,
        error: Option<UiError>,
    },
    /// How far the reading of the photos for the search by description is, or why it stopped.
    SearchProgress {
        status: SearchStatus,
    },
    /// The files changed: the marks "already in the archive" (another archive folder was
    /// chosen), or the files of the gallery after a copy.
    ItemsChanged {
        session: u64,
    },
    /// The gallery is checking the archive folder for changes made by hand: `checked` files
    /// of `total`, every subfolder included. Sent once the folder was walked through.
    ArchiveChecking {
        session: u64,
        checked: usize,
        total: usize,
    },
    /// The check is over; when `changed`, the files must be asked for again. `warning`: the
    /// check failed, the gallery shows what the index knew.
    ArchiveChecked {
        session: u64,
        changed: bool,
        warning: Option<UiError>,
    },
    /// Copying file `index` (from 0) of `total`: item `id` of the source.
    CopyFile {
        index: usize,
        total: usize,
        id: Option<u32>,
        name: String,
    },
    CopyBytes {
        done: u64,
        total: u64,
    },
    /// The phone went away: waiting for it.
    CopyWaiting {
        error: UiError,
    },
    /// The phone is back; its folders are being listed again.
    CopyRelisting,
    CopyResumed,
    CopyDone {
        summary: CopySummary,
    },
    /// The copy could not start or stopped on an error before copying anything.
    CopyFailed {
        error: UiError,
    },
    /// Freeing space, or deleting the files chosen: checking and deleting file `index` (from 0) of `total`, item `id` of
    /// the phone.
    FreeFile {
        index: usize,
        total: usize,
        id: Option<u32>,
        name: String,
    },
    /// `done` files of `total` handled, `freed` bytes deleted so far.
    FreeProgress {
        done: usize,
        total: usize,
        freed: u64,
    },
    /// The phone went away while deleting: waiting for it. Nothing is half deleted.
    FreeWaiting {
        error: UiError,
    },
    FreeResumed,
    FreeDone {
        summary: FreeReport,
    },
    /// The deletion could not start: nothing was deleted.
    FreeFailed {
        error: UiError,
    },
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;

/// The state of the archive folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveStatus {
    pub path: Option<String>,
    /// `unset` (never chosen), `ready`, or `missing` (its disk is not connected).
    pub state: &'static str,
    /// Free space on its disk, when known.
    pub free: Option<u64>,
    /// Files the index knows in it.
    pub files: Option<usize>,
}

pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    data_dir: PathBuf,
    /// Thumbnails, places and map tiles: what can be made again.
    cache_dir: PathBuf,
    emit: Emit,
    settings: Mutex<Settings>,
    phone: Mutex<PhoneSlot>,
    session: Mutex<Option<Arc<Session>>>,
    /// The archive as the gallery shows it, kept while a source is open.
    gallery: Mutex<Option<Arc<Session>>>,
    generation: AtomicU64,
    thumbs: Thumbs,
    places: Arc<PlaceCache>,
    tiles: Tiles,
    search: Reader,
    finder: Finder,
    /// The copy, or the deletion that frees space on the phone, running now: one at a time.
    copy: Mutex<Option<Cancel>>,
    write_lock: Arc<Mutex<()>>,
    /// Where the files deleted from the archive go.
    bin: Arc<recycle::Bin>,
    /// The files put there since the app started, to notice those taken back.
    deleted: Mutex<Vec<PathBuf>>,
    /// The log of the last deletion.
    free_log: Mutex<Option<PathBuf>>,
    /// A phone in memory used instead of the USB ones, to try the app.
    demo_phone: Mutex<Option<Arc<MockSource>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Engine {
    /// `data_dir` holds the settings and the index; `cache_dir` what can be made again, such
    /// as thumbnails.
    pub fn new(data_dir: PathBuf, cache_dir: PathBuf, emit: Emit) -> Engine {
        let (tiles, hub) = (Arc::new(Http::new()), Arc::new(fetch::Http::new()));
        Engine::with(
            data_dir,
            cache_dir,
            emit,
            tiles,
            hub,
            Arc::new(ModelEyes::new()),
            Arc::new(recycle::recycle),
        )
    }

    fn with(
        data_dir: PathBuf,
        cache_dir: PathBuf,
        emit: Emit,
        tiles: Arc<dyn Download>,
        hub: Arc<dyn Network>,
        eyes: Arc<dyn Eyes>,
        bin: Arc<recycle::Bin>,
    ) -> Engine {
        let settings = Settings::load(&data_dir);
        // Not one of the folders of `cache_dirs`: hours of reading are not to be emptied with them.
        let dir = cache_dir.join("search");
        let finder = Finder::new(dir.clone(), eyes.clone(), settings.search);
        let search = Reader::start(dir, eyes, hub, emit.clone(), settings.search, settings.search_paused);
        Engine {
            inner: Arc::new(Inner {
                data_dir,
                cache_dir: cache_dir.clone(),
                emit,
                settings: Mutex::new(settings),
                phone: Mutex::default(),
                session: Mutex::default(),
                gallery: Mutex::default(),
                generation: AtomicU64::new(0),
                thumbs: Thumbs::start(DiskCache::new(cache_dir.join("thumbs"))),
                places: Arc::new(PlaceCache::new(cache_dir.join("places"))),
                tiles: Tiles::start(cache_dir.join("tiles"), tiles),
                search,
                finder,
                copy: Mutex::default(),
                write_lock: Arc::default(),
                bin,
                deleted: Mutex::default(),
                free_log: Mutex::default(),
                demo_phone: Mutex::default(),
            }),
        }
    }

    pub fn settings(&self) -> Settings {
        lock(&self.inner.settings).clone()
    }

    fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<(), UiError> {
        let mut settings = lock(&self.inner.settings);
        change(&mut settings);
        settings.save(&self.inner.data_dir)?;
        Ok(())
    }

    fn index_path(&self) -> PathBuf {
        self.inner.data_dir.join("index.sqlite")
    }

    pub fn archive_status(&self) -> ArchiveStatus {
        let path = self.settings().archive;
        let archive = self.archive();
        let state = match &archive {
            Err(err) if err.code == "noArchive" => "unset",
            Err(err) if err.code == "archiveMissing" => "missing",
            // One that cannot be opened is there: opening it tells why.
            _ => "ready",
        };
        let free = path
            .as_deref()
            .filter(|_| state == "ready")
            .and_then(|p| platform::available_space(p).ok().flatten());
        let files = archive.ok().and_then(|archive| {
            let index = Index::open(&self.index_path()).ok()?;
            index.count(index.archive_id(&archive).ok()?).ok()
        });
        ArchiveStatus { path: path.map(|p| p.display().to_string()), state, free, files }
    }

    /// Looks for the archive folder when its disk was away. Once the disk is back, even under
    /// another drive letter, the archive is the chosen one again, as in [`Engine::set_archive`].
    pub fn find_archive(&self) -> Result<ArchiveStatus, UiError> {
        let Some(root) = self.settings().archive else { return Ok(self.archive_status()) };
        let ids = Index::open(&self.index_path())?.archives_at(&root)?;
        let Some(found) = Archive::find_again(&root, &ids) else { return Ok(self.archive_status()) };
        // The user may have chosen another folder in the meantime: a network disk takes a while.
        if self.settings().archive.as_ref() != Some(&root) {
            return Ok(self.archive_status());
        }
        self.set_archive(&found)
    }

    /// Makes `path` the archive folder: creates it and its marker file if needed. The files of
    /// the current source are then marked again, in the background, against this archive.
    pub fn set_archive(&self, path: &Path) -> Result<ArchiveStatus, UiError> {
        if path.parent().is_none() {
            return Err(UiError::new("driveRoot", path.display().to_string()));
        }
        let archive = Archive::open_or_create(path)?;
        // From now on only this archive is the one of the settings, see [`Engine::archive`].
        Index::open(&self.index_path())?.archive_id(&archive)?;
        self.update_settings(|s| s.archive = Some(path.to_path_buf()))?;
        if let Some(old) = lock(&self.inner.gallery).take_if(|g| g.archive() != Some(&archive)) {
            old.close();
            self.inner.search.archive(None);
        }
        if let Ok(session) = self.session()
            && session.is_listed()
        {
            let (inner, index_path) = (self.inner.clone(), self.index_path());
            thread::spawn(move || {
                let marked = {
                    let _writing = lock(&inner.write_lock);
                    Index::open(&index_path).map_err(UiError::from).and_then(|index| {
                        index.rescan(&archive, &mut |_, _| {})?;
                        session.mark_archived(&archive, &index)
                    })
                };
                if marked.is_ok() && !session.is_closed() {
                    (inner.emit)(Event::ItemsChanged { session: session.generation() });
                }
            });
        }
        Ok(self.archive_status())
    }

    /// Turns the map on or off. Off, no tile is downloaded.
    pub fn set_map(&self, on: bool) -> Result<Settings, UiError> {
        self.update_settings(|s| s.map = Some(on))?;
        Ok(self.settings())
    }

    /// Turns the automatic check for a new version on or off.
    pub fn set_updates(&self, on: bool) -> Result<Settings, UiError> {
        self.update_settings(|s| s.updates = on)?;
        Ok(self.settings())
    }

    /// Turns the search by description on or off. On, its model is downloaded if it is not there,
    /// so the user must have agreed to that, and the photos are read. Off, all of it is kept.
    pub fn set_search(&self, on: bool) -> Result<Settings, UiError> {
        self.change_search(|s| (s.search, s.search_paused) = (on, false))
    }

    /// Stops that reading for now, or goes on with it.
    pub fn pause_search(&self, paused: bool) -> Result<Settings, UiError> {
        self.change_search(|s| s.search_paused = paused)
    }

    fn change_search(&self, change: impl FnOnce(&mut Settings)) -> Result<Settings, UiError> {
        self.update_settings(change)?;
        let settings = self.settings();
        self.inner.finder.set(settings.search);
        self.inner.search.set(settings.search, settings.search_paused);
        Ok(settings)
    }

    pub fn search_status(&self) -> SearchStatus {
        self.inner.search.status()
    }

    /// Looks for the files of the gallery `generation` that show what `text` describes. The first
    /// time it takes a second or two.
    pub fn find(&self, generation: u64, text: &str) -> Result<Found, UiError> {
        self.inner.finder.find(self.session_of(generation)?.as_ref(), text)
    }

    /// Turns the search off, and deletes its model and what was seen. The photos stay.
    pub fn remove_search(&self) -> Result<Settings, UiError> {
        let settings = self.set_search(false)?;
        self.inner.search.remove();
        Ok(settings)
    }

    /// To be called before the program ends: what works in the background and cannot be cut
    /// short is stopped.
    pub fn shut_down(&self) {
        self.inner.search.quit();
    }

    /// Sets the language of the interface: `auto` for the system's, or a language code. The
    /// window checks the code: this crate does not know which languages it has.
    pub fn set_language(&self, language: &str) -> Result<Settings, UiError> {
        self.update_settings(|s| s.language = language.to_string())?;
        Ok(self.settings())
    }

    /// Sets the look of the window: one of [`settings::THEMES`].
    pub fn set_theme(&self, theme: &str) -> Result<Settings, UiError> {
        if !settings::THEMES.contains(&theme) {
            return Err(UiError::new("other", format!("unknown theme: {theme}")));
        }
        self.update_settings(|s| s.theme = theme.to_string())?;
        Ok(self.settings())
    }

    /// The bytes of the cache: thumbnails, places and map tiles, made again when they are needed.
    pub fn cache_size(&self) -> u64 {
        cache::size(&self.cache_dirs())
    }

    /// Empties the cache: the thumbnails, on disk and in memory, the places read from phones and
    /// folders, and the map tiles. A file in
    /// use is left for next time. Returns the bytes freed.
    pub fn clear_cache(&self) -> u64 {
        let dirs = self.cache_dirs();
        let before = cache::size(&dirs);
        self.inner.thumbs.forget();
        for dir in &dirs {
            cache::empty(dir);
        }
        before.saturating_sub(cache::size(&dirs))
    }

    fn cache_dirs(&self) -> [PathBuf; 3] {
        ["thumbs", "places", "tiles"].map(|name| self.inner.cache_dir.join(name))
    }

    /// Whether a copy, or a deletion that frees space on the phone, is running.
    pub fn is_busy(&self) -> bool {
        lock(&self.inner.copy).is_some()
    }

    /// Answers with a tile of the map, or `None`; always `None` while the map is off.
    pub fn tile(&self, z: u32, x: u32, y: u32, respond: Respond) {
        let settings = self.settings();
        if settings.map != Some(true) {
            return respond(None);
        }
        let template = settings.map_tiles.as_deref().unwrap_or(OSM_TILES);
        self.inner.tiles.request(template, Tile { z, x, y }, respond);
    }

    pub fn phone_status(&self) -> PhoneState {
        if let Some(demo) = lock(&self.inner.demo_phone).as_ref() {
            return PhoneState::Ready { label: photocoop_core::Source::label(demo.as_ref()).to_string() };
        }
        lock(&self.inner.phone).check()
    }

    /// Opens the phone found by [`Engine::phone_status`] and starts listing its files.
    pub fn open_phone(&self, options: PhoneOptions) -> Result<SessionInfo, UiError> {
        let demo = lock(&self.inner.demo_phone).clone();
        let handle = match demo {
            Some(demo) => Handle::Other(demo),
            None => Handle::Phone(
                lock(&self.inner.phone).source().ok_or_else(|| UiError::new("noPhone", "no phone"))?,
            ),
        };
        self.update_settings(|s| s.whatsapp = options.whatsapp)?;
        Ok(self.open(handle, options))
    }

    /// Uses `phone` instead of the phones connected over USB: to try the app, or show it,
    /// without touching a real phone.
    pub fn use_demo_phone(&self, phone: Arc<MockSource>) {
        *lock(&self.inner.demo_phone) = Some(phone);
    }

    /// Opens a folder of the computer and starts listing its files.
    pub fn open_folder(&self, path: &Path) -> Result<SessionInfo, UiError> {
        let folder = LocalSource::open(path)?;
        Ok(self.open(Handle::Folder(Arc::new(folder)), PhoneOptions::default()))
    }

    /// Opens the archive for the gallery: its files come from the index at once, and the
    /// folder is checked in the background for changes made by hand. The gallery already open
    /// is kept.
    pub fn open_archive(&self) -> Result<SessionInfo, UiError> {
        let archive = self.archive()?;
        let mut gallery = lock(&self.inner.gallery);
        if let Some(open) = gallery.as_ref().filter(|g| g.archive() == Some(&archive)) {
            return Ok(open.info());
        }
        let folder = LocalSource::open(archive.root())?;
        let session =
            Arc::new(Session::new(self.next_generation(), Handle::Archive(Arc::new(folder), archive)));
        session.load_gallery(&Index::open(&self.index_path())?)?;
        let inner = Arc::downgrade(&self.inner);
        let emit: Emit = {
            let emit = self.inner.emit.clone();
            Arc::new(move |event| {
                let checked = matches!(event, Event::ArchiveChecked { .. });
                emit(event);
                // The photos are read for the search once the list is right.
                if checked && let Some(inner) = inner.upgrade() {
                    inner.search.wake();
                }
            })
        };
        session.start_check(self.index_path(), self.inner.write_lock.clone(), emit);
        if let Some(old) = gallery.replace(session.clone()) {
            old.close();
        }
        self.inner.search.archive(Some(session.clone()));
        Ok(session.info())
    }

    fn next_generation(&self) -> u64 {
        self.inner.generation.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn open(&self, handle: Handle, options: PhoneOptions) -> SessionInfo {
        self.close_session();
        let generation = self.next_generation();
        let session = Arc::new(Session::new(generation, handle));
        let archive = self.archive().ok().map(|archive| ArchiveRef {
            archive,
            index_path: self.index_path(),
            write_lock: self.inner.write_lock.clone(),
        });
        let inner = self.inner.clone();
        let phone = session.is_phone();
        let emit: Emit = Arc::new(move |event| {
            // A phone that went away must be opened again next time.
            if let Event::ListingFailed { error, .. } = &event
                && phone
                && matches!(error.code, "phoneGone" | "timeout")
            {
                lock(&inner.phone).forget();
            }
            (inner.emit)(event);
        });
        session.start_listing(options, archive, emit);
        let info = session.info();
        *lock(&self.inner.session) = Some(session);
        info
    }

    /// Leaves the current source. A listing still going on stops at the next files it reads.
    pub fn close_session(&self) {
        if let Some(old) = lock(&self.inner.session).take() {
            old.close();
        }
    }

    fn session(&self) -> Result<Arc<Session>, UiError> {
        lock(&self.inner.session).clone().ok_or_else(|| UiError::new("noSession", "no source open"))
    }

    /// The source or the gallery `generation`, if it is still open.
    fn session_of(&self, generation: u64) -> Result<Arc<Session>, UiError> {
        [&self.inner.session, &self.inner.gallery]
            .into_iter()
            .find_map(|slot| lock(slot).clone().filter(|s| s.generation() == generation))
            .ok_or_else(|| UiError::new("noSession", format!("source {generation} is closed")))
    }

    /// The files of the current source, once listed.
    pub fn items(&self) -> Result<Vec<Item>, UiError> {
        self.items_of(self.session()?.generation())
    }

    /// The files of the source or the gallery `generation`, once listed.
    pub fn items_of(&self, generation: u64) -> Result<Vec<Item>, UiError> {
        let session = self.session_of(generation)?;
        if !session.is_listed() {
            return Err(UiError::new("busy", "the files are still being listed"));
        }
        Ok(session.items())
    }

    /// Where the files of the source or the gallery `generation` were taken, as far as it is
    /// known: see [`Engine::read_places`].
    pub fn places(&self, generation: u64) -> Result<Places, UiError> {
        Ok(self.session_of(generation)?.places())
    }

    /// Starts reading, in the background, where the files of the source `generation` were taken;
    /// [`Event`]s tell how it goes. The archive knows it already: nothing to read.
    pub fn read_places(&self, generation: u64) -> Result<(), UiError> {
        let session = self.session_of(generation)?;
        if session.archive().is_some() {
            return Ok(());
        }
        if !session.is_listed() {
            return Err(UiError::new("busy", "the files are still being listed"));
        }
        let (archive, index_path) = (self.archive().ok(), self.index_path());
        let archived =
            move || archive.and_then(|a| archived_places(&a, &index_path).ok()).unwrap_or_default();
        session.start_places(self.inner.places.clone(), archived, self.inner.emit.clone());
        Ok(())
    }

    /// Where file `id` is on this computer, for a folder or the gallery.
    pub fn file_path(&self, generation: u64, id: u32) -> Result<PathBuf, UiError> {
        self.session_of(generation)?
            .local_path(id)
            .ok_or_else(|| UiError::new("unsupported", "the file is not on this computer"))
    }

    /// Answers with the thumbnail of file `id` of source `generation`, or `None`.
    pub fn thumbnail(&self, generation: u64, id: u32, respond: Respond) {
        match self.session_of(generation) {
            Ok(session) => self.inner.thumbs.request(session, id, respond),
            Err(_) => respond(None),
        }
    }

    pub fn preview(&self, generation: u64, id: u32) -> Result<Image, UiError> {
        self.session_of(generation)?.preview(id)
    }

    pub fn details(&self, generation: u64, id: u32) -> Result<Details, UiError> {
        self.session_of(generation)?.details(id)
    }

    /// What a copy of `ids` to `dest` would do.
    pub fn plan_copy(&self, ids: &[u32], dest: &DestRequest) -> Result<PlanInfo, UiError> {
        let session = self.session()?;
        let dest = self.open_dest(&session, dest)?;
        let entries = session.entries(ids).into_iter().map(|(_, e)| e).collect();
        let plan = import::plan(session.source(), entries, &dest.destination())?;
        Ok(copy::plan_info(&plan, ImportOptions::default().reserve, &dest))
    }

    fn open_dest(&self, session: &Session, request: &DestRequest) -> Result<Dest, UiError> {
        match request {
            DestRequest::Archive { split_by_date, folder } => Ok(Dest::Archive {
                archive: self.archive()?,
                index: Index::open(&self.index_path())?,
                split_by_date: *split_by_date,
                folder: folder.as_deref().map(|f| self.check_folder(f)).transpose()?,
            }),
            DestRequest::Folder { path } => Dest::folder(path, session.folder_root().as_deref()),
        }
    }

    /// Starts copying `ids` to `dest` in the background; [`Event`]s tell how it goes.
    pub fn start_copy(&self, ids: Vec<u32>, request: DestRequest) -> Result<(), UiError> {
        let session = self.session()?;
        let mut running = lock(&self.inner.copy);
        if running.is_some() {
            return Err(UiError::new("copyRunning", "a copy is running"));
        }
        let dest = self.open_dest(&session, &request)?;
        match &dest {
            Dest::Archive { folder: Some(folder), .. } => self.remember_folder(folder)?,
            Dest::Archive { split_by_date, folder: None, .. } => {
                let split_by_date = *split_by_date;
                self.update_settings(|s| s.split_by_date = split_by_date)?;
            }
            Dest::Folder(_) => {}
        }
        let cancel = Cancel::new();
        *running = Some(cancel.clone());
        drop(running);
        self.inner.search.busy(true);
        // The grid is gone: its thumbnails would only slow the copy down.
        self.inner.thumbs.clear();
        let inner = self.inner.clone();
        thread::Builder::new()
            .name("photocoop-copy".into())
            .spawn(move || {
                let event = match copy_files(&inner, &session, ids, &dest, &cancel) {
                    Ok(summary) => Event::CopyDone { summary },
                    Err(error) => Event::CopyFailed { error },
                };

                *lock(&inner.copy) = None;
                inner.search.busy(false);
                (inner.emit)(event);
            })
            .map_err(|e| UiError::new("other", e.to_string()))?;
        Ok(())
    }

    /// Stops the copy after the current read.
    pub fn cancel_copy(&self) {
        if let Some(cancel) = lock(&self.inner.copy).as_ref() {
            cancel.cancel();
        }
    }
}

/// Where the files of the archive were taken, by their path in it.
fn archived_places(archive: &Archive, index: &Path) -> Result<HashMap<String, Location>, UiError> {
    let index = Index::open(index)?;
    let photos = index.gallery(index.archive_id(archive)?)?;
    Ok(photos.into_iter().map(|p| (p.photo.rel_path, p.meta.location)).collect())
}

fn copy_files(
    inner: &Inner,
    session: &Session,
    ids: Vec<u32>,
    dest: &Dest,
    cancel: &Cancel,
) -> Result<CopySummary, UiError> {
    let _writing = matches!(dest, Dest::Archive { .. }).then(|| lock(&inner.write_lock));
    let _quiet = session.quiet();
    let destination = dest.destination();
    let (ids_by_path, entries): (HashMap<String, u32>, Vec<SourceEntry>) =
        session.entries(&ids).into_iter().map(|(id, e)| ((e.path.clone(), id), e)).unzip();
    let plan = import::plan(session.source(), entries, &destination)?;
    let mut bytes = Throttle::new(BYTES_EVERY);
    let emit = &inner.emit;
    let summary = import::run(
        session.source(),
        plan,
        &destination,
        &ImportOptions::default(),
        cancel,
        &mut |e| match e {
            import::Event::File { index, total, entry } => emit(Event::CopyFile {
                index,
                total,
                id: ids_by_path.get(&entry.path).copied(),
                name: entry.name().to_string(),
            }),
            import::Event::Bytes { done, total } => {
                if bytes.ready(done == total) {
                    emit(Event::CopyBytes { done, total });
                }
            }
            import::Event::Done { .. } => {}
            import::Event::Waiting { error } => emit(Event::CopyWaiting { error: error.into() }),
            import::Event::Relisting => emit(Event::CopyRelisting),
            import::Event::Resumed => emit(Event::CopyResumed),
        },
    )?;
    if summary.reconnections > 0 {
        // The phone came back with new ids: the grid needs them for its thumbnails.
        let _ = session.refresh_entries();
    }
    if let Dest::Archive { archive, index, .. } = dest {
        // Not fatal: the files were copied; the marks show up at the next listing.
        let _ = session.mark_archived(archive, index);
        let gallery = lock(&inner.gallery).clone().filter(|g| g.archive() == Some(archive));
        if let Some(gallery) = gallery
            && summary.copied + summary.moved > 0
            && gallery.load_gallery(index).is_ok()
        {
            emit(Event::ItemsChanged { session: gallery.generation() });
        }
    }
    Ok(copy::summary(summary, dest))
}

#[cfg(test)]
mod tests;
