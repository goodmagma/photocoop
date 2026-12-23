//! One source opened by the user, or the archive shown in the gallery: its files, and what
//! the grid and the viewer read from them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use photocoop_core::archive::Archive;
use photocoop_core::dating;
use photocoop_core::index::{ArchivedPhoto, Index};
use photocoop_core::listing::{self, Listed, PhoneOptions};
use photocoop_core::local::LocalSource;
use photocoop_core::metadata::{self, Metadata};
use photocoop_core::scan::{MediaKind, Origin};
use photocoop_core::thumbnail::{self, HEAD_LEN};
use photocoop_core::video_start::{self, ReadAt, VideoStart};
use photocoop_core::{ErrorKind, Source, SourceEntry, SourceError};
use photocoop_mtp::MtpSource;
use serde::Serialize;

use crate::error::UiError;
use crate::items::{self, Item, Mark};
use crate::places::{Location, Place, Town};
use crate::recycle;
use crate::shell;
use crate::thumbs::{DiskCache, Image};
use crate::{Emit, Event, ListingStep};

/// Events about the listing are sent at most this often.
pub(crate) const PROGRESS_EVERY: Duration = Duration::from_millis(150);
/// Larger photos get no preview: reading them from a phone would take too long.
const MAX_PREVIEW: u64 = 200 << 20;
/// Files without an EXIF thumbnail are shown whole in the grid up to this size.
const MAX_WHOLE_THUMBNAIL: u64 = 25 << 20;
/// The same from a phone, where reading is slower and competes with the other thumbnails.
const MAX_PHONE_WHOLE_THUMBNAIL: u64 = 2 << 20;
/// Longer side of the thumbnails made by the system, in pixels: sharp in the largest tiles of
/// the grid on a high-density screen.
const THUMB_SIZE: u32 = 320;
/// Longer side of the large image of what the window cannot show itself: a HEIC photo, the
/// first frame of a video.
const PREVIEW_SIZE: u32 = 2048;
/// Previews kept in memory: the one shown and the ones next to it.
const PREVIEWS_KEPT: usize = 3;
/// The files of a phone are looked up again at most this often after failures.
const RELOCATE_EVERY: Duration = Duration::from_secs(10);

/// Where the files come from.
pub(crate) enum Handle {
    Phone(Arc<MtpSource>),
    Folder(Arc<LocalSource>),
    /// The archive, as the gallery shows it: its files come from the index.
    Archive(Arc<LocalSource>, Archive),
    /// Any other source, as a phone: the mock phone of the tests and of the demo.
    Other(Arc<dyn Source + Send + Sync>),
}

impl Handle {
    pub fn source(&self) -> &(dyn Source + Send + Sync) {
        match self {
            Handle::Phone(s) => s.as_ref(),
            Handle::Folder(s) => s.as_ref(),
            Handle::Archive(s, _) => s.as_ref(),
            Handle::Other(s) => s.as_ref(),
        }
    }

    /// The folder the files are in, for a folder or the archive.
    fn local(&self) -> Option<&LocalSource> {
        match self {
            Handle::Folder(s) | Handle::Archive(s, _) => Some(s),
            _ => None,
        }
    }
}

/// What the source is, for the user interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Changes with every source opened; part of the thumbnail addresses.
    pub session: u64,
    /// `phone`, `folder` or `archive`.
    pub kind: &'static str,
    /// The phone's name or the folder's path.
    pub label: String,
    /// The archive is being checked against its folder: an `archiveChecked` event follows.
    pub checking: bool,
    /// Its files can be deleted, one at a time: there is a bin to put them in.
    pub can_delete: bool,
}

/// More about one file, read from the file itself or, in the archive, from the index.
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
    /// Size in pixels as shown, turned when the photo is.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// The town at these coordinates.
    pub town: Option<Town>,
    pub duration_ms: Option<u64>,
    /// In the archive: how many more files have the same content.
    pub copies: usize,
    /// In the archive: it was deleted from the phone to free space.
    pub freed: bool,
}

#[derive(Default)]
struct Files {
    items: Vec<Item>,
    entries: Vec<SourceEntry>,
    /// In the archive: what the index knows of each file, in the same order.
    known: Vec<Known>,
    /// In the archive, ids are those of the index, so they stay the same when the list is
    /// read again: where each one is. Elsewhere an id is the position.
    positions: HashMap<u32, usize>,
    listed: bool,
}

struct Known {
    details: Details,
    /// The content hash, in hex.
    hash: String,
}

impl Files {
    fn position(&self, id: u32) -> Option<usize> {
        if self.positions.is_empty() {
            Some(id as usize).filter(|&i| i < self.items.len())
        } else {
            self.positions.get(&id).copied()
        }
    }
}

/// Keeps the videos of a [`Session`] from being read for their thumbnails, while it lives.
pub(crate) struct Quiet<'a>(&'a Session);

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        self.0.quiet.store(false, Ordering::Relaxed);
    }
}

/// Keeps anything of a [`Session`] from being read, while it lives.
pub(crate) struct Still<'a> {
    _quiet: Quiet<'a>,
    _reading: MutexGuard<'a, ()>,
}

pub(crate) struct Session {
    generation: u64,
    handle: Handle,
    info: SessionInfo,
    files: Mutex<Files>,
    closed: Arc<AtomicBool>,
    checking: AtomicBool,
    previews: Mutex<VecDeque<(u32, Image)>>,
    /// Whole files are read one at a time: a phone refuses to open a file that is already
    /// open ("busy"), and the preview and the details of a photo ask for it together.
    reading: Mutex<()>,
    relocated: Mutex<Option<Instant>>,
    /// The starts of the videos of a phone read last, for the preview and the details, which
    /// ask for the same one together. `None`: the video has no index.
    videos: Mutex<VecDeque<(u32, Option<Arc<VideoStart>>)>>,
    /// Videos of a phone with no first frame, or none the system can show: not read again.
    no_frame: Mutex<HashSet<u32>>,
    /// The phone does not read files in pieces, or stops answering when asked to.
    pub(crate) no_pieces: AtomicBool,
    /// Videos are not read now: see [`Session::quiet`].
    quiet: AtomicBool,
    /// Callers waiting for `reading` that the user waits for.
    wanted: AtomicUsize,
    /// Where the files were taken, as far as it was read. Not used for the archive.
    pub(crate) locations: Mutex<HashMap<u32, Location>>,
    /// The places are being read: see [`Session::start_places`].
    pub(crate) reading_places: AtomicBool,
    /// The last reading of the places lost the phone.
    pub(crate) lost: AtomicBool,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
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
            Handle::Archive(s, _) => ("archive", s.root().display().to_string()),
            Handle::Other(s) => ("phone", s.label().to_string()),
        };
        Session {
            generation,
            info: SessionInfo {
                session: generation,
                kind,
                label,
                checking: false,
                can_delete: kind == "archive" && recycle::SUPPORTED,
            },
            handle,
            files: Mutex::default(),
            closed: Arc::default(),
            checking: AtomicBool::new(false),
            previews: Mutex::default(),
            reading: Mutex::default(),
            relocated: Mutex::default(),
            videos: Mutex::default(),
            no_frame: Mutex::default(),
            no_pieces: AtomicBool::new(false),
            quiet: AtomicBool::new(false),
            wanted: AtomicUsize::new(0),
            locations: Mutex::default(),
            reading_places: AtomicBool::new(false),
            lost: AtomicBool::new(false),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn info(&self) -> SessionInfo {
        SessionInfo { checking: self.checking.load(Ordering::Relaxed), ..self.info.clone() }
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

    /// Whether the archive is being checked against its folder.
    pub(crate) fn is_checking(&self) -> bool {
        self.checking.load(Ordering::Relaxed)
    }

    /// Whether the folder of the archive can be reached: its disk may be disconnected.
    pub(crate) fn is_there(&self) -> bool {
        self.archive().is_some_and(|a| a.root().is_dir())
    }

    /// The files of the archive, newest first: the hash of each, in hex, and its path in it.
    pub(crate) fn contents(&self) -> Vec<(String, String)> {
        let files = lock(&self.files);
        files.known.iter().zip(&files.entries).map(|(k, e)| (k.hash.clone(), e.path.clone())).collect()
    }

    /// The files of the archive, newest first: the id of each, and its hash, in hex.
    pub(crate) fn hashes(&self) -> Vec<(u32, String)> {
        let files = lock(&self.files);
        files.items.iter().zip(&files.known).map(|(i, k)| (i.id, k.hash.clone())).collect()
    }

    /// Where the file at `path` in a folder or in the archive is on this computer.
    pub(crate) fn full_path(&self, path: &str) -> Option<PathBuf> {
        Some(self.handle.local()?.root().join(photocoop_core::paths::local_relative_path(path)))
    }

    /// Stops what this session does in the background; its events are no longer sent.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
    }

    /// Leaves the phone to a copy or a deletion: from now on no piece of a file is read for a
    /// thumbnail or a place, and the one being read is over.
    pub fn quiet(&self) -> Quiet<'_> {
        self.quiet.store(true, Ordering::Relaxed);
        drop(lock(&self.reading));
        Quiet(self)
    }

    /// Leaves the phone to a deletion alone. What the window asks for meanwhile waits, and then
    /// finds that the files deleted are gone: a phone asked for one of them may stop answering.
    pub fn still(&self) -> Still<'_> {
        Still { _quiet: self.quiet(), _reading: lock(&self.reading) }
    }

    pub(crate) fn is_quiet(&self) -> bool {
        self.quiet.load(Ordering::Relaxed)
    }

    /// Takes `reading` for something the user waits for, before the places still to read.
    fn alone(&self) -> MutexGuard<'_, ()> {
        self.wanted.fetch_add(1, Ordering::Relaxed);
        let alone = lock(&self.reading);
        self.wanted.fetch_sub(1, Ordering::Relaxed);
        alone
    }

    /// Whether the user waits for a file to be read.
    pub(crate) fn is_wanted(&self) -> bool {
        self.wanted.load(Ordering::Relaxed) > 0
    }

    /// The folder the files come from, for a folder on the computer.
    pub fn folder_root(&self) -> Option<PathBuf> {
        match &self.handle {
            Handle::Folder(s) => Some(s.root().to_path_buf()),
            _ => None,
        }
    }

    /// The archive shown, for the gallery.
    pub fn archive(&self) -> Option<&Archive> {
        match &self.handle {
            Handle::Archive(_, archive) => Some(archive),
            _ => None,
        }
    }

    pub fn items(&self) -> Vec<Item> {
        lock(&self.files).items.clone()
    }

    pub fn is_listed(&self) -> bool {
        lock(&self.files).listed
    }

    /// The source files of `ids`, with their ids; unknown ids are left out.
    pub fn entries(&self, ids: &[u32]) -> Vec<(u32, SourceEntry)> {
        let files = lock(&self.files);
        ids.iter().filter_map(|&id| Some((id, files.entries.get(files.position(id)?)?.clone()))).collect()
    }

    fn entry(&self, id: u32) -> Option<(SourceEntry, &'static str)> {
        let files = lock(&self.files);
        let i = files.position(id)?;
        Some((files.entries.get(i)?.clone(), files.items.get(i)?.kind))
    }

    /// The files of a phone, to delete them, or only those of `ids` in their order: dated by when
    /// they were taken, or else by when they were last modified.
    pub fn free_candidates(&self, ids: Option<&[u32]>) -> Vec<photocoop_core::free::Candidate> {
        let files = lock(&self.files);
        let positions: Vec<usize> = match ids {
            Some(ids) => ids.iter().filter_map(|&id| files.position(id)).collect(),
            None => (0..files.items.len()).collect(),
        };
        positions
            .into_iter()
            .filter_map(|i| Some((files.items.get(i)?, files.entries.get(i)?)))
            .map(|(item, entry)| photocoop_core::free::Candidate {
                origin: match item.origin {
                    "camera" => Origin::Camera,
                    "whatsapp" => Origin::WhatsApp,
                    "screenshot" => Origin::Screenshot,
                    _ => Origin::Other,
                },
                date: item.taken.or(entry.modified),
                entry: entry.clone(),
            })
            .collect()
    }

    /// The id of each file, by its path on the source.
    pub fn ids_by_path(&self) -> HashMap<String, u32> {
        let files = lock(&self.files);
        files.items.iter().zip(&files.entries).map(|(item, entry)| (entry.path.clone(), item.id)).collect()
    }

    /// Takes out of the list the files at `paths`, deleted from the source. The others keep
    /// their ids, so the thumbnails already shown stay right. Whether any went.
    pub fn forget_paths(&self, paths: &HashSet<String>) -> bool {
        let mut files = lock(&self.files);
        let keep: Vec<bool> = files.entries.iter().map(|e| !paths.contains(&e.path)).collect();
        if keep.iter().all(|&k| k) {
            return false;
        }
        let mut flags = keep.iter();
        files.items.retain(|_| *flags.next().unwrap_or(&true));
        let mut flags = keep.iter();
        files.entries.retain(|_| *flags.next().unwrap_or(&true));
        if !files.known.is_empty() {
            let mut flags = keep.iter();
            files.known.retain(|_| *flags.next().unwrap_or(&true));
        }
        files.positions = files.items.iter().enumerate().map(|(i, item)| (item.id, i)).collect();
        true
    }

    /// Where file `id` is on this computer, for a folder or the archive.
    pub fn local_path(&self, id: u32) -> Option<PathBuf> {
        self.handle.local()?;
        self.full_path(&self.entry(id)?.0.path)
    }

    /// The files of the archive that have a place.
    pub(crate) fn archive_places(&self) -> Vec<Place> {
        let files = lock(&self.files);
        files
            .items
            .iter()
            .zip(&files.known)
            .filter_map(|(item, known)| {
                Place::new(item.id, known.details.latitude.zip(known.details.longitude))
            })
            .collect()
    }

    /// Reads the files of the archive from the index.
    pub fn load_gallery(&self, index: &Index) -> Result<(), UiError> {
        let archive = self.archive().ok_or_else(|| UiError::new("other", "not the archive"))?;
        let photos = index.gallery(index.archive_id(archive)?)?;
        // A photo in several folders is shown once among all photos: the first recorded.
        let mut first: HashMap<blake3::Hash, (i64, usize)> = HashMap::new();
        for p in &photos {
            let (id, count) = first.entry(p.photo.hash).or_insert((p.photo.id, 0));
            *id = (*id).min(p.photo.id);
            *count += 1;
        }
        let freed = index.freed_hashes(index.archive_id(archive)?)?;
        let mut files = Files { listed: true, ..Files::default() };
        for (i, p) in photos.iter().enumerate() {
            let mut item = items::archived(p);
            let (id, count) = first[&p.photo.hash];
            item.duplicate = id != p.photo.id;
            files.positions.insert(item.id, i);
            files.items.push(item);
            files.entries.push(SourceEntry {
                path: p.photo.rel_path.clone(),
                size: p.photo.size,
                modified: None,
                locator: None,
            });
            let details =
                Details { copies: count - 1, freed: freed.contains(&p.photo.hash), ..archived_details(p) };
            files.known.push(Known { details, hash: p.photo.hash.to_hex().to_string() });
        }
        *lock(&self.files) = files;
        Ok(())
    }

    /// Checks the archive folder in the background for files added, changed or removed by
    /// hand, and reads the list again from the index when something changed.
    pub fn start_check(self: &Arc<Session>, index_path: PathBuf, write_lock: Arc<Mutex<()>>, emit: Emit) {
        let session = self.clone();
        self.checking.store(true, Ordering::Relaxed);
        thread::Builder::new()
            .name("photocoop-check".into())
            .spawn(move || {
                let send = |event: Event| {
                    if !session.is_closed() {
                        emit(event);
                    }
                };
                let generation = session.generation;
                let mut last = Instant::now() - PROGRESS_EVERY;
                let checked = (|| {
                    let archive =
                        session.archive().ok_or_else(|| UiError::new("other", "not the archive"))?;
                    let _writing = lock(&write_lock);
                    let index = Index::open(&index_path)?;
                    let report = index.rescan(archive, &mut |checked, total| {
                        if checked == total || last.elapsed() >= PROGRESS_EVERY {
                            last = Instant::now();
                            send(Event::ArchiveChecking { session: generation, checked, total });
                        }
                    })?;
                    let changed = report.changed();
                    if changed {
                        session.load_gallery(&index)?;
                    }
                    Ok::<_, UiError>(changed)
                })();
                session.checking.store(false, Ordering::Relaxed);
                send(match checked {
                    Ok(changed) => Event::ArchiveChecked { session: generation, changed, warning: None },
                    Err(err) => {
                        Event::ArchiveChecked { session: generation, changed: false, warning: Some(err) }
                    }
                });
            })
            .expect("cannot start the archive check thread");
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
        let marks = self.marks(archive, index, &entries)?;
        let mut files = lock(&self.files);
        for (item, mark) in files.items.iter_mut().zip(marks) {
            (item.archived, item.discarded) = (mark.archived, mark.discarded);
        }
        Ok(())
    }

    /// What the archive knows of these files of the source.
    fn marks(&self, archive: &Archive, index: &Index, entries: &[SourceEntry]) -> Result<Vec<Mark>, UiError> {
        let (archive_id, source) = (index.archive_id(archive)?, self.source().id());
        let archived = index.archived(archive_id, source, entries)?;
        let discarded = index.discarded(archive_id, source, entries)?;
        Ok(archived
            .into_iter()
            .zip(discarded)
            .map(|(path, discarded)| Mark {
                archived: path.filter(|p| archive.path_of(p).is_file()),
                discarded,
            })
            .collect())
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
        let rescan = archive.map(|a| {
            let (tell, closed) = (emit.clone(), self.closed.clone());
            let tell = move |checked, total| {
                if !closed.load(Ordering::Relaxed) {
                    tell(Event::ListingArchive { session, checked, total });
                }
            };
            thread::spawn(move || {
                tell(0, None);
                let _writing = lock(&a.write_lock);
                let index = Index::open(&a.index_path)?;
                let mut last = Instant::now() - PROGRESS_EVERY;
                index.rescan(&a.archive, &mut |checked, total| {
                    if checked == total || last.elapsed() >= PROGRESS_EVERY {
                        last = Instant::now();
                        tell(checked, Some(total));
                    }
                })?;
                Ok::<_, UiError>((a.archive, index))
            })
        });

        let counts = Counts::default();
        let last = Mutex::new(Instant::now() - PROGRESS_EVERY);
        let mut listed: Vec<Listed> = Vec::new();
        let mut visit = |l: Listed| {
            counts.add(l.origin);
            listed.push(l);
            let mut last = lock(&last);
            if last.elapsed() >= PROGRESS_EVERY {
                *last = Instant::now();
                send(counts.event(session, false));
            }
        };
        let result = match &self.handle {
            Handle::Folder(folder) => listing::list_folder(folder.as_ref(), &mut visit),
            Handle::Archive(..) => Err(SourceError::new(ErrorKind::Unsupported, "the archive is not listed")),
            Handle::Phone(_) | Handle::Other(_) => {
                // The phone tells which folder it is reading, and how far it got inside it. It
                // stops there when the user leaves: the next listing has it for itself.
                let progress = |path: &str, done, total| {
                    counts.reading(path, done, total);
                    send(counts.event(session, false));
                    !self.is_closed()
                };
                listing::list_phone(self.source(), &options, &progress, &mut visit)
            }
        };
        if let Err(err) = result {
            send(Event::ListingFailed { session, error: err.into() });
            return;
        }
        send(counts.event(session, true));

        items::sort(&mut listed);
        let entries: Vec<SourceEntry> = listed.iter().map(|l| l.entry.clone()).collect();
        let mut warning = None;
        let mut marks = vec![Mark::default(); entries.len()];
        if let Some(rescan) = rescan {
            let checked =
                rescan.join().unwrap_or_else(|_| Err(UiError::new("other", "the archive check crashed")));
            match checked.and_then(|(archive, index)| self.marks(&archive, &index, &entries)) {
                Ok(found) => marks = found,
                Err(err) => warning = Some(err),
            }
        }
        let items: Vec<Item> = listed
            .iter()
            .zip(marks)
            .enumerate()
            .map(|(i, (l, mark))| items::item(i as u32, l, mark))
            .collect();
        let count = items.len();
        *lock(&self.files) = Files { items, entries, listed: true, ..Files::default() };
        send(Event::ListingDone { session, count, warning });
    }

    /// The thumbnail of a file. On this computer, the system's, kept in `disk`. From a
    /// phone, the phone's; for a video, its first frame, kept in `disk`. Else the one inside the
    /// JPEG, or the whole file when it is small and the browser can show it.
    pub fn thumbnail(&self, id: u32, disk: &DiskCache) -> Option<Image> {
        if self.is_quiet() {
            // Files may be going from the phone: see [`Session::still`].
            drop(self.alone());
        }
        let (entry, kind) = self.entry(id)?;
        if let Some(path) = self.local_path(id) {
            let key = self.thumbnail_key(id, &entry, &path.display().to_string());
            let made = disk.get(&key).or_else(|| {
                let bytes = shell::image(&path, THUMB_SIZE)?;
                disk.put(&key, &bytes);
                Some(bytes)
            });
            if let Some(bytes) = made {
                return Some(Image { bytes: Arc::new(bytes), mime: "image/jpeg" });
            }
        }
        if kind != MediaKind::Photo.as_str() {
            return self.video_thumbnail(id, &entry, disk);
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
            let bytes = self.read_alone(id).ok()?;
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

    /// The first frame of a video that is not on this computer.
    fn video_thumbnail(&self, id: u32, entry: &SourceEntry, disk: &DiskCache) -> Option<Image> {
        if self.handle.local().is_some() {
            return None;
        }
        let image = |bytes| Image { bytes: Arc::new(bytes), mime: "image/jpeg" };
        let key = self.thumbnail_key(id, entry, &format!("{}/{}", self.source().id(), entry.path));
        if let Some(kept) = disk.get(&key) {
            return Some(image(kept));
        }
        if lock(&self.no_frame).contains(&id) {
            return None;
        }
        let video = {
            let _alone = self.alone();
            self.read_video(id).ok()?
        };
        let made = video.and_then(|v| shell::video_image(&v.clip?, THUMB_SIZE));
        match &made {
            Some(bytes) => disk.put(&key, bytes),
            None => drop(lock(&self.no_frame).insert(id)),
        }
        made.map(image)
    }

    /// The start of a video that is not on this computer, kept for a while. Call with `reading`
    /// held.
    fn video_start(&self, id: u32) -> Result<Option<Arc<VideoStart>>, SourceError> {
        if let Some((_, video)) = lock(&self.videos).iter().find(|(i, _)| *i == id) {
            return Ok(video.clone());
        }
        let video = self.read_video(id)?.map(Arc::new);
        let mut videos = lock(&self.videos);
        videos.push_back((id, video.clone()));
        if videos.len() > PREVIEWS_KEPT {
            videos.pop_front();
        }
        Ok(video)
    }

    /// Reads the start of a video from the phone. Call with `reading` held.
    fn read_video(&self, id: u32) -> Result<Option<VideoStart>, SourceError> {
        self.pieces(id, |entry, read_at| video_start::read(entry.size, read_at))
    }

    /// Reads some pieces of a file that is not on this computer, when nothing else is read.
    pub(crate) fn read_pieces<T>(
        &self,
        id: u32,
        read: impl Fn(&SourceEntry, &mut ReadAt<'_>) -> io::Result<T>,
    ) -> Result<T, SourceError> {
        let _alone = lock(&self.reading);
        self.pieces(id, read)
    }

    /// Reads some pieces of a file from the phone, with what `read` does. Call with `reading`
    /// held.
    fn pieces<T>(
        &self,
        id: u32,
        read: impl Fn(&SourceEntry, &mut ReadAt<'_>) -> io::Result<T>,
    ) -> Result<T, SourceError> {
        if self.no_pieces.load(Ordering::Relaxed) {
            return Err(SourceError::new(ErrorKind::Unsupported, "the phone does not read files in pieces"));
        }
        if self.quiet.load(Ordering::Relaxed) {
            return Err(SourceError::new(ErrorKind::Busy, "the phone is busy with the copy"));
        }
        let read = || {
            let (entry, _) = self
                .entry(id)
                .ok_or_else(|| SourceError::new(ErrorKind::NotFound, format!("no file {id}")))?;
            read(&entry, &mut |offset, len| Ok(self.source().read_at(&entry, offset, len)?))
                .map_err(SourceError::from)
        };
        let found = match read() {
            Err(err) if self.relocate(&err) => read(),
            other => other,
        };
        // A phone that stops answering must be opened again, and the photos would wait for it.
        if let Err(err) = &found
            && matches!(err.kind, ErrorKind::Unsupported | ErrorKind::Timeout)
        {
            self.no_pieces.store(true, Ordering::Relaxed);
        }
        found
    }

    /// What names the thumbnail of a file on disk: its content hash in the archive, else where
    /// it is, its size and its modification time.
    fn thumbnail_key(&self, id: u32, entry: &SourceEntry, place: &str) -> String {
        let files = lock(&self.files);
        if let Some(known) = files.position(id).and_then(|i| files.known.get(i)) {
            return known.hash.clone();
        }
        let name = format!("{place}\0{}\0{:?}", entry.size, entry.modified);
        blake3::hash(name.as_bytes()).to_hex().to_string()
    }

    /// The whole photo, or the first frame of a video, for the large preview. A photo the
    /// window cannot show (HEIC) is turned into a large JPEG by the system, when it is on this
    /// computer.
    pub fn preview(&self, id: u32) -> Result<Image, UiError> {
        let cached = || lock(&self.previews).iter().find(|(i, _)| *i == id).map(|(_, image)| image.clone());
        if let Some(image) = cached() {
            return Ok(image);
        }
        let _alone = self.alone();
        // Read meanwhile for the details, or for the window.
        if let Some(image) = cached() {
            return Ok(image);
        }
        let (entry, kind) =
            self.entry(id).ok_or_else(|| UiError::new("notFound", format!("no file {id}")))?;
        let unsupported = || UiError::new("unsupported", format!("{} cannot be shown", entry.name()));
        let photo = kind == MediaKind::Photo.as_str();
        let (bytes, mime) = match (browser_mime(entry.name()).filter(|_| photo), self.local_path(id)) {
            (Some(mime), _) => (self.read_photo(id, &entry)?, mime),
            (None, Some(path)) => (shell::image(&path, PREVIEW_SIZE).ok_or_else(unsupported)?, "image/jpeg"),
            (None, None) if photo => return Err(unsupported()),
            (None, None) => {
                let video = self.video_start(id)?.ok_or_else(unsupported)?;
                let clip = video.clip.as_deref().ok_or_else(unsupported)?;
                (shell::video_image(clip, PREVIEW_SIZE).ok_or_else(unsupported)?, "image/jpeg")
            }
        };
        let image = Image { bytes: Arc::new(bytes), mime };
        let mut previews = lock(&self.previews);
        previews.push_back((id, image.clone()));
        if previews.len() > PREVIEWS_KEPT {
            previews.pop_front();
        }
        Ok(image)
    }

    /// Call with `reading` held.
    fn read_photo(&self, id: u32, entry: &SourceEntry) -> Result<Vec<u8>, UiError> {
        let bytes = match self.read_whole(entry) {
            Err(Failed::Source(err)) if self.relocate(&err) => {
                self.read_whole(&self.entry(id).map_or_else(|| entry.clone(), |e| e.0))
            }
            other => other,
        }?;
        Ok(bytes)
    }

    fn read_alone(&self, id: u32) -> Result<Vec<u8>, Failed> {
        let _alone = self.alone();
        // Looked up only now: it may have been deleted while waiting.
        let (entry, _) =
            self.entry(id).ok_or_else(|| Failed::Ui(UiError::new("notFound", format!("no file {id}"))))?;
        self.read_whole(&entry)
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

    /// Date, camera, size and place, read from the file or, in the archive, from the index.
    pub fn details(&self, id: u32) -> Result<Details, UiError> {
        {
            let files = lock(&self.files);
            if let Some(known) = files.position(id).and_then(|i| files.known.get(i)) {
                return Ok(known.details.clone());
            }
        }
        let (entry, kind) =
            self.entry(id).ok_or_else(|| UiError::new("notFound", format!("no file {id}")))?;
        let meta = if kind == MediaKind::Photo.as_str() {
            let bytes = match self.preview(id) {
                Ok(image) => image.bytes.as_ref().clone(),
                Err(_) => self.read_alone(id)?,
            };
            metadata::read_bytes(bytes).ok()
        } else if let Some(path) = self.local_path(id) {
            metadata::read(&path).ok()
        } else {
            let _alone = self.alone();
            self.video_start(id).ok().flatten().and_then(|v| metadata::read_bytes(v.index.clone()).ok())
        };
        Ok(details(&entry, meta.as_ref(), self.source()))
    }
}

/// How far the listing is.
#[derive(Default)]
struct Counts {
    /// Files found so far, by origin: camera, screenshot, WhatsApp, other.
    found: [AtomicUsize; 4],
    /// The folder of the phone being read, and the path of the last one that had files.
    step: Mutex<Option<(ListingStep, String)>>,
}

impl Counts {
    fn index(origin: Origin) -> usize {
        match origin {
            Origin::Camera => 0,
            Origin::Screenshot => 1,
            Origin::WhatsApp => 2,
            Origin::Other => 3,
        }
    }

    fn add(&self, origin: Origin) {
        self.found[Counts::index(origin)].fetch_add(1, Ordering::Relaxed);
    }

    /// The phone is reading the folder `path`: 0 of 0 while it counts its files.
    fn reading(&self, path: &str, done: usize, total: usize) {
        let place = Counts::index(Origin::of_folder(path));
        let mut step = lock(&self.step);
        let (mut folder, mut last) = match step.take() {
            Some((step, last)) if step.place == place => (step.folder, last),
            _ => (0, String::new()),
        };
        if total > 0 && last != path {
            folder += 1;
            last = path.to_string();
        }
        *step = Some((ListingStep { place, folder, done, total }, last));
    }

    fn event(&self, session: u64, listed: bool) -> Event {
        let by_origin = [0, 1, 2, 3].map(|i| self.found[i].load(Ordering::Relaxed));
        let step = lock(&self.step).as_ref().map(|(step, _)| *step).filter(|_| !listed);
        Event::ListingProgress { session, found: by_origin.iter().sum(), by_origin, step, listed }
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
        ..described(meta)
    }
}

fn archived_details(p: &ArchivedPhoto) -> Details {
    let taken = p.photo.taken.as_ref();
    Details {
        taken: taken.map(|t| t.local.seconds()),
        offset: taken.and_then(|t| t.offset),
        has_time: taken.is_some_and(|t| t.has_time),
        date_source: taken.map(|t| t.source.as_str()),
        ..described(Some(&p.meta))
    }
}

/// The details found in the metadata, apart from the date.
fn described(meta: Option<&Metadata>) -> Details {
    let (mut width, mut height) = (meta.and_then(|m| m.width), meta.and_then(|m| m.height));
    // Orientations 5 to 8 turn the photo a quarter.
    if meta.and_then(|m| m.orientation).is_some_and(|o| (5..=8).contains(&o)) {
        (width, height) = (height, width);
    }
    Details {
        make: meta.and_then(|m| m.make.clone()),
        model: meta.and_then(|m| m.model.clone()),
        width,
        height,
        latitude: meta.and_then(|m| m.location).map(|l| l.0),
        longitude: meta.and_then(|m| m.location).map(|l| l.1),
        town: Town::at(meta.and_then(|m| m.location)),
        duration_ms: meta.and_then(|m| m.duration_ms),
        ..Details::default()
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
