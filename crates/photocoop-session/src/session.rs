//! One source opened by the user: its files, listed in the background, and what the grid and
//! the preview read from it.

use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use photocoop_core::archive::Archive;
use photocoop_core::dating;
use photocoop_core::index::Index;
use photocoop_core::listing::{self, Listed, PhoneOptions};
use photocoop_core::local::LocalSource;
use photocoop_core::metadata::{self, Metadata};
use photocoop_core::scan::{MediaKind, Origin};
use photocoop_core::thumbnail::{self, HEAD_LEN};
use photocoop_core::{ErrorKind, Source, SourceEntry, SourceError};
use photocoop_mtp::MtpSource;
use serde::Serialize;

use crate::error::UiError;
use crate::items::{self, Item};
use crate::thumbs::Image;
use crate::{Emit, Event};

/// Events about the listing are sent at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(150);
/// Larger photos get no preview: reading them from a phone would take too long.
const MAX_PREVIEW: u64 = 200 << 20;
/// Files without an EXIF thumbnail are shown whole in the grid up to this size.
const MAX_WHOLE_THUMBNAIL: u64 = 25 << 20;
/// The same from a phone, where reading is slower and competes with the other thumbnails.
const MAX_PHONE_WHOLE_THUMBNAIL: u64 = 2 << 20;
/// Previews kept in memory: the one shown and the ones next to it.
const PREVIEWS_KEPT: usize = 3;
/// The files of a phone are looked up again at most this often after failures.
const RELOCATE_EVERY: Duration = Duration::from_secs(10);

/// Where the files come from.
pub(crate) enum Handle {
    Phone(Arc<MtpSource>),
    Folder(Arc<LocalSource>),
    /// Any other source: the mock phone of the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    Other(Arc<dyn Source + Send + Sync>),
}

impl Handle {
    pub fn source(&self) -> &(dyn Source + Send + Sync) {
        match self {
            Handle::Phone(s) => s.as_ref(),
            Handle::Folder(s) => s.as_ref(),
            Handle::Other(s) => s.as_ref(),
        }
    }
}

/// What the source is, for the user interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Changes with every source opened; part of the thumbnail addresses.
    pub session: u64,
    /// `phone` or `folder`.
    pub kind: &'static str,
    /// The phone's name or the folder's path.
    pub label: String,
}

/// More about one file, read from the file itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub taken: Option<i64>,
    /// Offset of `taken` from UTC in seconds, when known.
    pub offset: Option<i32>,
    pub has_time: bool,
    pub date_source: Option<&'static str>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub duration_ms: Option<u64>,
}

#[derive(Default)]
struct Files {
    items: Vec<Item>,
    entries: Vec<SourceEntry>,
    listed: bool,
}

pub(crate) struct Session {
    generation: u64,
    handle: Handle,
    info: SessionInfo,
    files: Mutex<Files>,
    closed: Arc<AtomicBool>,
    previews: Mutex<VecDeque<(u32, Image)>>,
    /// Whole files are read one at a time: a phone refuses to open a file that is already
    /// open ("busy"), and the preview and the details of a photo ask for it together.
    reading: Mutex<()>,
    relocated: Mutex<Option<Instant>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a listing needs to mark the files already in the archive.
pub(crate) struct ArchiveRef {
    pub archive: Archive,
    pub index_path: PathBuf,
    /// Held while the index is written, so two writers do not wait on each other.
    pub write_lock: Arc<Mutex<()>>,
}

impl Session {
    pub fn new(generation: u64, handle: Handle) -> Session {
        let (kind, label) = match &handle {
            Handle::Phone(s) => ("phone", s.label().to_string()),
            Handle::Folder(s) => ("folder", s.root().display().to_string()),
            Handle::Other(s) => ("phone", s.label().to_string()),
        };
        Session {
            generation,
            info: SessionInfo { session: generation, kind, label },
            handle,
            files: Mutex::default(),
            closed: Arc::default(),
            previews: Mutex::default(),
            reading: Mutex::default(),
            relocated: Mutex::default(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn info(&self) -> SessionInfo {
        self.info.clone()
    }

    pub fn source(&self) -> &(dyn Source + Send + Sync) {
        self.handle.source()
    }

    pub fn is_phone(&self) -> bool {
        self.info.kind == "phone"
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Stops what this session does in the background; its events are no longer sent.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
    }

    /// The folder the files come from, for a folder on the computer.
    pub fn folder_root(&self) -> Option<PathBuf> {
        match &self.handle {
            Handle::Folder(s) => Some(s.root().to_path_buf()),
            _ => None,
        }
    }

    pub fn items(&self) -> Vec<Item> {
        lock(&self.files).items.clone()
    }

    pub fn is_listed(&self) -> bool {
        lock(&self.files).listed
    }

    /// The source entries of `ids`, in that order; unknown ids are left out.
    /// The source files of `ids`, with their ids; unknown ids are left out.
    pub fn entries(&self, ids: &[u32]) -> Vec<(u32, SourceEntry)> {
        let files = lock(&self.files);
        ids.iter().filter_map(|&id| Some((id, files.entries.get(id as usize)?.clone()))).collect()
    }

    fn entry(&self, id: u32) -> Option<(SourceEntry, &'static str)> {
        let files = lock(&self.files);
        Some((files.entries.get(id as usize)?.clone(), files.items.get(id as usize)?.kind))
    }

    /// Looks the files up again on the source: their ids change when a phone reconnects.
    pub fn refresh_entries(&self) -> Result<(), SourceError> {
        let mut entries = lock(&self.files).entries.clone();
        self.source().refresh(&mut entries)?;
        lock(&self.files).entries = entries;
        Ok(())
    }

    /// After a failure that may come from a phone that went away and came back: reconnects
    /// if needed and looks the files up again, at most once every few seconds. Whether it is
    /// worth trying again.
    fn relocate(&self, err: &SourceError) -> bool {
        let reconnect = match err.kind {
            ErrorKind::Disconnected | ErrorKind::Timeout => true,
            ErrorKind::NotFound => false,
            _ => return false,
        };
        {
            let mut last = lock(&self.relocated);
            if last.is_some_and(|t| t.elapsed() < RELOCATE_EVERY) {
                return false;
            }
            *last = Some(Instant::now());
        }
        if reconnect && self.source().reconnect(Duration::ZERO).is_err() {
            return false;
        }
        self.refresh_entries().is_ok()
    }

    /// Marks again the files already in the archive, after a copy.
    pub fn mark_archived(&self, archive: &Archive, index: &Index) -> Result<(), UiError> {
        let entries = lock(&self.files).entries.clone();
        let archive_id = index.archive_id(archive)?;
        let found = index.archived(archive_id, self.source().id(), &entries)?;
        let mut files = lock(&self.files);
        for (item, path) in files.items.iter_mut().zip(found) {
            item.archived = path.filter(|p| archive.path_of(p).is_file());
        }
        Ok(())
    }

    /// Lists the files in the background, then marks the ones already in the archive.
    pub fn start_listing(
        self: &Arc<Session>,
        options: PhoneOptions,
        archive: Option<ArchiveRef>,
        emit: Emit,
    ) {
        let session = self.clone();
        thread::Builder::new()
            .name("photocoop-listing".into())
            .spawn(move || session.list(options, archive, &emit))
            .expect("cannot start the listing thread");
    }

    fn list(&self, options: PhoneOptions, archive: Option<ArchiveRef>, emit: &Emit) {
        let send = |event: Event| {
            if !self.is_closed() {
                emit(event);
            }
        };
        let session = self.generation;

        // The archive is read again on its own thread meanwhile: files added or removed by
        // hand since the last time are taken into account.
        let checked = Arc::new(AtomicUsize::new(0));
        let rescan = archive.map(|a| {
            let checked = checked.clone();
            thread::spawn(move || {
                let _writing = lock(&a.write_lock);
                let index = Index::open(&a.index_path)?;
                index.rescan(&a.archive, &mut |n| checked.store(n, Ordering::Relaxed))?;
                Ok::<_, UiError>((a.archive, index))
            })
        });

        let counts = Arc::new(Counts::default());
        let last = Mutex::new(Instant::now() - PROGRESS_EVERY);
        let mut listed: Vec<Listed> = Vec::new();
        let mut visit = |l: Listed| {
            counts.add(l.origin);
            listed.push(l);
            let mut last = lock(&last);
            if last.elapsed() >= PROGRESS_EVERY {
                *last = Instant::now();
                send(counts.event(session, 0, 0));
            }
        };
        let result = match &self.handle {
            Handle::Phone(phone) => {
                // The phone tells how far it got inside a big folder.
                let (counts, tell) = (counts.clone(), emit.clone());
                let finished = Arc::new(AtomicBool::new(false));
                let (stop, closed) = (finished.clone(), self.closed.clone());
                phone.set_list_progress(Some(Arc::new(move |done, total| {
                    if !stop.load(Ordering::Relaxed) && !closed.load(Ordering::Relaxed) {
                        tell(counts.event(session, done, total));
                    }
                })));
                let result = listing::list_phone(phone.as_ref(), &options, &mut visit);
                finished.store(true, Ordering::Relaxed);
                phone.set_list_progress(None);
                result
            }
            Handle::Folder(folder) => listing::list_folder(folder.as_ref(), &mut visit),
            Handle::Other(source) => listing::list_phone(source.as_ref(), &options, &mut visit),
        };
        if let Err(err) = result {
            send(Event::ListingFailed { session, error: err.into() });
            return;
        }
        send(counts.event(session, 0, 0));

        items::sort(&mut listed);
        let entries: Vec<SourceEntry> = listed.iter().map(|l| l.entry.clone()).collect();
        let mut warning = None;
        let mut archived = vec![None; entries.len()];
        if let Some(rescan) = rescan {
            while !rescan.is_finished() {
                send(Event::ListingArchive { session, checked: checked.load(Ordering::Relaxed) });
                thread::sleep(PROGRESS_EVERY * 2);
            }
            let marked =
                rescan.join().unwrap_or_else(|_| Err(UiError::new("other", "the archive check crashed")));
            match marked.and_then(|(archive, index)| {
                let archive_id = index.archive_id(&archive)?;
                let found = index.archived(archive_id, self.source().id(), &entries)?;
                Ok(found.into_iter().map(|p| p.filter(|p| archive.path_of(p).is_file())).collect())
            }) {
                Ok(found) => archived = found,
                Err(err) => warning = Some(err),
            }
        }
        let items: Vec<Item> = listed
            .iter()
            .zip(archived)
            .enumerate()
            .map(|(i, (l, archived))| items::item(i as u32, l, archived))
            .collect();
        let count = items.len();
        *lock(&self.files) = Files { items, entries, listed: true };
        send(Event::ListingDone { session, count, warning });
    }

    /// The thumbnail of a photo: the phone's, or the one inside the JPEG, or the whole file
    /// when it is small and the browser can show it.
    pub fn thumbnail(&self, id: u32) -> Option<Image> {
        let (entry, kind) = self.entry(id)?;
        if kind != MediaKind::Photo.as_str() {
            return None;
        }
        if let Handle::Phone(phone) = &self.handle {
            let thumb = match phone.thumbnail(&entry) {
                Ok(bytes) => Some(bytes),
                Err(err) if self.relocate(&err) => phone.thumbnail(&self.entry(id)?.0).ok(),
                Err(_) => None,
            };
            if let Some(bytes) = thumb.filter(|b| !b.is_empty()) {
                return Some(Image { bytes: Arc::new(bytes), mime: "image/jpeg" });
            }
            // The phone has no thumbnail for some files, often pictures received in chats:
            // small ones are read whole, the window scales them down.
            let mime = browser_mime(entry.name())?;
            if entry.size > MAX_PHONE_WHOLE_THUMBNAIL {
                return None;
            }
            let bytes = self.read_alone(&self.entry(id)?.0).ok()?;
            return Some(Image { bytes: Arc::new(bytes), mime });
        }
        let mut reader = self.source().open(&entry).ok()?;
        let mut head = Vec::with_capacity(HEAD_LEN);
        (&mut reader).take(HEAD_LEN as u64).read_to_end(&mut head).ok()?;
        if let Some(thumb) = thumbnail::exif_thumbnail(&head) {
            return Some(Image { bytes: Arc::new(thumb), mime: "image/jpeg" });
        }
        let mime = browser_mime(entry.name())?;
        if entry.size > MAX_WHOLE_THUMBNAIL {
            return None;
        }
        reader.read_to_end(&mut head).ok()?;
        Some(Image { bytes: Arc::new(head), mime })
    }

    /// The whole photo, for the large preview.
    pub fn preview(&self, id: u32) -> Result<Image, UiError> {
        let cached = || lock(&self.previews).iter().find(|(i, _)| *i == id).map(|(_, image)| image.clone());
        if let Some(image) = cached() {
            return Ok(image);
        }
        let _alone = lock(&self.reading);
        // Read meanwhile for the details, or for the window.
        if let Some(image) = cached() {
            return Ok(image);
        }
        let (entry, kind) =
            self.entry(id).ok_or_else(|| UiError::new("notFound", format!("no file {id}")))?;
        let mime = browser_mime(entry.name())
            .filter(|_| kind == MediaKind::Photo.as_str())
            .ok_or_else(|| UiError::new("unsupported", format!("{} cannot be shown", entry.name())))?;
        let bytes = match self.read_whole(&entry) {
            Err(Failed::Source(err)) if self.relocate(&err) => {
                self.read_whole(&self.entry(id).unwrap_or((entry, kind)).0)
            }
            other => other,
        }?;
        let image = Image { bytes: Arc::new(bytes), mime };
        let mut previews = lock(&self.previews);
        previews.push_back((id, image.clone()));
        if previews.len() > PREVIEWS_KEPT {
            previews.pop_front();
        }
        Ok(image)
    }

    fn read_alone(&self, entry: &SourceEntry) -> Result<Vec<u8>, Failed> {
        let _alone = lock(&self.reading);
        self.read_whole(entry)
    }

    /// Call with `reading` held.
    fn read_whole(&self, entry: &SourceEntry) -> Result<Vec<u8>, Failed> {
        if entry.size > MAX_PREVIEW {
            return Err(Failed::Ui(UiError::new(
                "tooBig",
                format!("{} is {} bytes", entry.name(), entry.size),
            )));
        }
        let mut bytes = Vec::with_capacity(entry.size as usize);
        let mut reader = self.source().open(entry).map_err(Failed::Source)?;
        reader.read_to_end(&mut bytes).map_err(|e| match SourceError::from_io(&e) {
            Some(err) => Failed::Source(err.clone()),
            None => Failed::Ui(e.into()),
        })?;
        Ok(bytes)
    }

    /// Date, camera, size and place, read from the file.
    pub fn details(&self, id: u32) -> Result<Details, UiError> {
        let (entry, kind) =
            self.entry(id).ok_or_else(|| UiError::new("notFound", format!("no file {id}")))?;
        let meta = if kind == MediaKind::Photo.as_str() {
            let bytes = match self.preview(id) {
                Ok(image) => image.bytes.as_ref().clone(),
                Err(_) => self.read_alone(&entry)?,
            };
            metadata::read_bytes(bytes).ok()
        } else {
            match &self.handle {
                // A video from the phone would have to be read whole: not for a preview.
                Handle::Folder(folder) => metadata::read(&folder.root().join(&entry.path)).ok(),
                _ => None,
            }
        };
        Ok(details(&entry, meta.as_ref(), self.source()))
    }
}

/// Files found so far, by origin: camera, screenshot, WhatsApp, other.
#[derive(Default)]
struct Counts([AtomicUsize; 4]);

impl Counts {
    fn add(&self, origin: Origin) {
        let i = match origin {
            Origin::Camera => 0,
            Origin::Screenshot => 1,
            Origin::WhatsApp => 2,
            Origin::Other => 3,
        };
        self.0[i].fetch_add(1, Ordering::Relaxed);
    }

    fn event(&self, session: u64, folder_done: usize, folder_total: usize) -> Event {
        let by_origin = [0, 1, 2, 3].map(|i| self.0[i].load(Ordering::Relaxed));
        Event::ListingProgress {
            session,
            found: by_origin.iter().sum(),
            by_origin,
            folder_done,
            folder_total,
        }
    }
}

/// Why a file could not be read: a source error may be worth a retry.
enum Failed {
    Source(SourceError),
    Ui(UiError),
}

impl From<Failed> for UiError {
    fn from(failed: Failed) -> UiError {
        match failed {
            Failed::Source(err) => err.into(),
            Failed::Ui(err) => err,
        }
    }
}

fn details(entry: &SourceEntry, meta: Option<&Metadata>, source: &dyn Source) -> Details {
    let taken = dating::taken(entry.name(), meta, entry.modified, source.clock());
    Details {
        taken: taken.as_ref().map(|t| t.local.seconds()),
        offset: taken.as_ref().and_then(|t| t.offset),
        has_time: taken.as_ref().is_some_and(|t| t.has_time),
        date_source: taken.as_ref().map(|t| t.source.as_str()),
        make: meta.and_then(|m| m.make.clone()),
        model: meta.and_then(|m| m.model.clone()),
        width: meta.and_then(|m| m.width),
        height: meta.and_then(|m| m.height),
        latitude: meta.and_then(|m| m.location).map(|l| l.0),
        longitude: meta.and_then(|m| m.location).map(|l| l.1),
        duration_ms: meta.and_then(|m| m.duration_ms),
    }
}

/// The type of an image file the browser can show, from its name.
fn browser_mime(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    })
}
