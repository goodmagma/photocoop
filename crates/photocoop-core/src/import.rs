//! Copying photos from a source, into the archive or into another folder.
//!
//! **Into the archive**, files already there are skipped: first by the index (the same source
//! file, unchanged: nothing is read), then by hash once copied (the same photo under another
//! name, or from another phone). Each new file goes to its year and month folder, or straight
//! into the archive folder, and is recorded in the index.
//!
//! **Into a folder of the archive** chosen by the user, every file ends up in that folder (see
//! [`crate::folders`]): a new one is copied there; one in the year and month folders is moved
//! there; one only in other folders of the user is copied there as well. A file the index
//! knows is moved or copied within the archive, without reading the source.
//!
//! **Into another folder**, every file is copied straight into it, including those already in
//! the archive. The index is not touched.
//!
//! Every file is verified ([`crate::verified_copy`]). The copy can be cancelled. When the
//! phone goes away it waits for it, then resumes from the file it was copying. An interrupted
//! import resumes when run again with the same files: those copied are skipped.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::archive::{self, Archive};
use crate::datetime::DateTime;
use crate::dating;
use crate::folders::{self, FolderError, NameError, Placing};
use crate::index::{Index, IndexError, NewPhoto};
use crate::metadata;
use crate::paths::sanitize_component;
use crate::platform;
use crate::scan::{MediaKind, Origin, media_kind};
use crate::source::{ErrorKind, Source, SourceEntry, SourceError};
use crate::thumbnail::HEAD_LEN;
use crate::verified_copy::{CopyError, Outcome, Staged, stage};

/// How long one reconnection attempt may take before the cancel flag is checked again.
const RECONNECT_STEP: Duration = Duration::from_secs(5);
/// Successful reconnections tolerated for one file before it is given up.
const RECONNECTS_PER_FILE: u32 = 3;
/// Write failures in a row that stop the import: the destination is probably gone.
const WRITE_FAILURES_IN_A_ROW: u32 = 3;
/// Tolerance when comparing modification times: FAT32 stores them to 2 seconds.
const MTIME_TOLERANCE: Duration = Duration::from_secs(2);

/// Where the files go.
pub enum Destination<'a> {
    /// Into the archive: files already there are skipped; the index is updated. With a
    /// `folder` of the user (relative to the root, see [`folders::check_path`]), everything
    /// goes into it.
    Archive { archive: &'a Archive, index: &'a Index, split_by_date: bool, folder: Option<&'a str> },
    /// Straight into a folder: everything is copied; the index is not touched.
    Folder(&'a Path),
}

impl Destination<'_> {
    fn root(&self) -> &Path {
        match self {
            Destination::Archive { archive, .. } => archive.root(),
            Destination::Folder(dir) => dir,
        }
    }
}

/// Stops an import from another thread.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Cancel {
        Cancel::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportOptions {
    /// How long to wait for a source that went away. `None` waits until cancelled.
    pub reconnect_wait: Option<Duration>,
    /// Attempts per file when the verification fails.
    pub attempts: u32,
    /// Bytes to leave free on the destination disk.
    pub reserve: u64,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions { reconnect_wait: None, attempts: 3, reserve: 100 * 1024 * 1024 }
    }
}

/// What an import will do, worked out before it starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// Files to copy.
    pub to_copy: Vec<SourceEntry>,
    /// Files already in the archive, by the index, with their path there.
    pub already: Vec<(SourceEntry, String)>,
    /// Bytes to copy, at most: some may turn out to be in the archive already.
    pub bytes: u64,
    /// Free bytes on the destination disk, if known.
    pub free: Option<u64>,
}

impl Plan {
    /// Whether the copy fits on the destination disk, leaving `reserve` bytes free.
    pub fn fits(&self, reserve: u64) -> bool {
        self.free.is_none_or(|free| self.bytes.saturating_add(reserve) <= free)
    }
}

/// Why a file was not copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailReason {
    /// The file is no longer on the source.
    NotFound,
    /// The file changed on the source during the copy.
    Changed,
    /// The source could not read it.
    Unreadable,
    /// The copy kept failing verification.
    Verification,
    /// It could not be written to the destination.
    Write,
}

/// What happened to one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileResult {
    /// Copied to this path.
    Copied(PathBuf),
    /// The archive had it in the year and month folders: moved to this path, in the folder
    /// of the user.
    Moved(PathBuf),
    /// The same content is already at this path: nothing was written.
    AlreadyThere(PathBuf),
    /// Not copied.
    Failed { reason: FailReason, detail: String },
}

/// Why an import stopped before the end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    /// The destination disk is full.
    DestinationFull,
    /// Writing kept failing: the destination is probably gone.
    Destination(String),
    /// The source went away and did not come back in time.
    SourceGone(SourceError),
    /// The index could not be updated.
    Index(String),
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub copied: usize,
    pub bytes_copied: u64,
    /// Files of the archive moved into the folder of the user.
    pub moved: usize,
    /// Files skipped because they were already at the destination, by the index or by hash.
    pub already: usize,
    pub failed: Vec<(SourceEntry, FailReason, String)>,
    pub reconnections: u32,
    /// Time spent waiting for the source and listing its folders again.
    pub waited: Duration,
    /// Set when the import stopped before the end.
    pub stopped: Option<Stop>,
}

/// Progress, for the user interface.
#[derive(Debug)]
pub enum Event<'a> {
    /// A file starts (again, after a reconnection): number `index` (from 0) of `total`.
    File { index: usize, total: usize, entry: &'a SourceEntry },
    /// Bytes processed so far, out of `total`.
    Bytes { done: u64, total: u64 },
    /// A file is done.
    Done { index: usize, entry: &'a SourceEntry, result: &'a FileResult },
    /// The source went away: waiting for it.
    Waiting { error: &'a SourceError },
    /// The source is back; listing again the folders of the files left. On a phone this can
    /// take minutes for a big folder.
    Relisting,
    /// Copying again.
    Resumed,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("not enough space: {needed} bytes needed, {free} free")]
    NotEnoughSpace { needed: u64, free: u64 },
    #[error("cannot use the destination: {0}")]
    Destination(#[from] io::Error),
    #[error(transparent)]
    Index(#[from] IndexError),
    #[error(transparent)]
    Folder(#[from] NameError),
}

/// Works out what an import of `entries` from `source` to `dest` will copy.
pub fn plan(
    source: &dyn Source,
    entries: Vec<SourceEntry>,
    dest: &Destination<'_>,
) -> Result<Plan, ImportError> {
    let (to_copy, already) = match dest {
        Destination::Archive { archive, index, folder, .. } => {
            if let Some(dir) = folder
                && folders::check_path(dir)? != *dir
            {
                return Err(NameError::Character.into());
            }
            let archive_id = index.archive_id(archive)?;
            let found = index.archived_copies(archive_id, source.id(), &entries)?;
            let mut to_copy = Vec::new();
            let mut already = Vec::new();
            for (entry, found) in entries.into_iter().zip(found) {
                let there = match (found, folder) {
                    (None, _) => None,
                    (Some((hash, _)), None) => {
                        folders::copies(archive, index, archive_id, &hash)?.into_iter().next()
                    }
                    (Some((hash, _)), Some(dir)) => {
                        match folders::placing(archive, index, archive_id, &hash, dir)? {
                            Placing::There(photo) => Some(photo),
                            _ => None,
                        }
                    }
                };
                match there {
                    Some(photo) => already.push((entry, photo.rel_path)),
                    None => to_copy.push(entry),
                }
            }
            (to_copy, already)
        }
        Destination::Folder(_) => (entries, Vec::new()),
    };
    let bytes = to_copy.iter().map(|e| e.size).sum();
    Ok(Plan { to_copy, already, bytes, free: platform::available_space(dest.root())? })
}

/// What one attempt at a file can end with, besides a result.
enum Failure {
    /// The source went away or did not answer: wait for it, then try the file again.
    Transient(SourceError),
    /// May work if tried again at once.
    Retry(FailReason, String),
    /// This file cannot be copied: go on with the next.
    File(FailReason, String),
    Write(io::Error),
    Cancelled,
    Index(IndexError),
}

impl From<SourceError> for Failure {
    fn from(err: SourceError) -> Failure {
        match err.kind {
            ErrorKind::Cancelled => Failure::Cancelled,
            kind if kind.is_transient() => Failure::Transient(err),
            ErrorKind::NotFound => Failure::File(FailReason::NotFound, err.to_string()),
            _ => Failure::File(FailReason::Unreadable, err.to_string()),
        }
    }
}

impl From<CopyError> for Failure {
    fn from(err: CopyError) -> Failure {
        match err {
            CopyError::Read(io_err) => match SourceError::from_io(&io_err) {
                Some(source_err) => source_err.clone().into(),
                None => Failure::File(FailReason::Unreadable, io_err.to_string()),
            },
            CopyError::Write(io_err) => Failure::Write(io_err),
            err @ CopyError::SizeMismatch { .. } => Failure::File(FailReason::Changed, err.to_string()),
            err @ CopyError::VerifyMismatch => Failure::Retry(FailReason::Verification, err.to_string()),
        }
    }
}

impl From<IndexError> for Failure {
    fn from(err: IndexError) -> Failure {
        Failure::Index(err)
    }
}

impl From<FolderError> for Failure {
    fn from(err: FolderError) -> Failure {
        match err {
            FolderError::Index(err) => Failure::Index(err),
            FolderError::Io(err) => Failure::Write(err),
            FolderError::Name(err) => Failure::File(FailReason::Write, err.to_string()),
        }
    }
}

/// Runs an import worked out by [`plan`].
///
/// Fails before copying anything if the files do not fit. Problems during the copy end up
/// in the [`Summary`]: files that failed, and why the import stopped early, if it did.
pub fn run(
    source: &dyn Source,
    plan: Plan,
    dest: &Destination<'_>,
    options: &ImportOptions,
    cancel: &Cancel,
    events: &mut dyn FnMut(Event<'_>),
) -> Result<Summary, ImportError> {
    if let Some(free) = plan.free
        && !plan.fits(options.reserve)
    {
        return Err(ImportError::NotEnoughSpace { needed: plan.bytes.saturating_add(options.reserve), free });
    }
    let archive_id = match dest {
        Destination::Archive { archive, index, .. } => Some(index.archive_id(archive)?),
        Destination::Folder(dir) => {
            fs::create_dir_all(dir)?;
            None
        }
    };
    let tmp = archive::prepare_tmp_dir(dest.root())?;

    let mut entries = plan.to_copy;
    let total = entries.len();
    let total_bytes = plan.bytes;
    let mut done_bytes = 0u64;
    let mut summary = Summary { already: plan.already.len(), ..Summary::default() };
    let (mut attempts, mut reconnects, mut write_failures) = (0u32, 0u32, 0u32);
    let mut looked_up = false;
    let mut i = 0;
    while i < entries.len() {
        if cancel.is_cancelled() {
            summary.stopped = Some(Stop::Cancelled);
            break;
        }
        let entry = entries[i].clone();
        events(Event::File { index: i, total, entry: &entry });
        let mut progress = |n: u64| events(Event::Bytes { done: done_bytes + n, total: total_bytes });
        let attempt = match (dest, archive_id) {
            (Destination::Archive { archive, index, split_by_date, folder }, Some(id)) => {
                let target = ArchiveTarget {
                    archive,
                    index,
                    archive_id: id,
                    split_by_date: *split_by_date,
                    folder: *folder,
                };
                copy_to_archive(source, &entry, &target, &tmp, cancel, &mut progress)
            }
            (Destination::Folder(dir), _) => copy_to_folder(source, &entry, dir, &tmp, cancel, &mut progress),
            (Destination::Archive { .. }, None) => unreachable!("the archive was registered above"),
        };
        let result = match attempt {
            Ok(result) => result,
            Err(Failure::Transient(error)) if reconnects < RECONNECTS_PER_FILE => {
                events(Event::Bytes { done: done_bytes, total: total_bytes });
                let waiting = Instant::now();
                let waited = wait_for_source(source, &error, &mut entries[i..], options, cancel, events);
                summary.waited += waiting.elapsed();
                match waited {
                    Ok(()) => {
                        summary.reconnections += 1;
                        reconnects += 1;
                        continue;
                    }
                    Err(stop) => {
                        summary.stopped = Some(stop);
                        break;
                    }
                }
            }
            Err(Failure::Transient(error)) => {
                FileResult::Failed { reason: FailReason::Unreadable, detail: error.to_string() }
            }
            Err(Failure::Retry(reason, detail)) => {
                attempts += 1;
                if attempts < options.attempts.max(1) {
                    continue;
                }
                FileResult::Failed { reason, detail }
            }
            Err(Failure::File(FailReason::NotFound, detail)) if entry.locator.is_some() && !looked_up => {
                // The source may have given its files new ids since they were listed (it went
                // away and came back meanwhile): look them up again, then try once more.
                looked_up = true;
                if source.refresh(&mut entries[i..]).is_ok() && entries[i].locator.is_some() {
                    continue;
                }
                FileResult::Failed { reason: FailReason::NotFound, detail }
            }
            Err(Failure::File(reason, detail)) => FileResult::Failed { reason, detail },
            Err(Failure::Write(err)) => {
                if err.kind() == io::ErrorKind::StorageFull {
                    summary.stopped = Some(Stop::DestinationFull);
                    break;
                }
                write_failures += 1;
                if write_failures >= WRITE_FAILURES_IN_A_ROW {
                    summary.stopped = Some(Stop::Destination(err.to_string()));
                    break;
                }
                FileResult::Failed { reason: FailReason::Write, detail: err.to_string() }
            }
            Err(Failure::Cancelled) => {
                summary.stopped = Some(Stop::Cancelled);
                break;
            }
            Err(Failure::Index(err)) => {
                summary.stopped = Some(Stop::Index(err.to_string()));
                break;
            }
        };

        match &result {
            FileResult::Copied(_) => {
                summary.copied += 1;
                summary.bytes_copied += entry.size;
                write_failures = 0;
            }
            FileResult::Moved(_) => {
                summary.moved += 1;
                write_failures = 0;
            }
            FileResult::AlreadyThere(_) => {
                summary.already += 1;
                write_failures = 0;
            }
            FileResult::Failed { reason, detail } => {
                summary.failed.push((entry.clone(), *reason, detail.clone()))
            }
        }
        done_bytes += entry.size;
        events(Event::Bytes { done: done_bytes, total: total_bytes });
        events(Event::Done { index: i, entry: &entry, result: &result });
        (attempts, reconnects, looked_up) = (0, 0, false);
        i += 1;
    }
    archive::remove_tmp_dir(dest.root());
    Ok(summary)
}

struct ArchiveTarget<'a> {
    archive: &'a Archive,
    index: &'a Index,
    archive_id: i64,
    split_by_date: bool,
    folder: Option<&'a str>,
}

fn copy_to_archive(
    source: &dyn Source,
    entry: &SourceEntry,
    target: &ArchiveTarget<'_>,
    tmp: &Path,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u64),
) -> Result<FileResult, Failure> {
    let ArchiveTarget { archive, index, archive_id, split_by_date, folder } = *target;
    // Into a folder of the user, a file the index knows is taken from the archive: the
    // source is not read.
    if let Some(dir) = folder
        && let Some(Some((hash, _))) =
            index.archived_copies(archive_id, source.id(), std::slice::from_ref(entry))?.pop()
    {
        match folders::placing(archive, index, archive_id, &hash, dir)? {
            Placing::There(photo) => return Ok(FileResult::AlreadyThere(archive.path_of(&photo.rel_path))),
            Placing::Move(photo) => {
                let rel_path = folders::move_photo(archive, index, &photo, dir)?;
                return Ok(FileResult::Moved(archive.path_of(&rel_path)));
            }
            Placing::Copy(photo) => {
                let rel_path = folders::copy_photo(archive, index, &photo, dir)?;
                return Ok(FileResult::Copied(archive.path_of(&rel_path)));
            }
            Placing::New => {}
        }
    }

    let staged = stage_from(source, entry, tmp, cancel, progress)?;
    let hash = staged.hash();

    // The same photo may be in the archive under another name, or from another phone.
    let copies = folders::copies(archive, index, archive_id, &hash)?;
    match folder {
        None => {
            if let Some(photo) = copies.first() {
                index.record_source_file(archive_id, source.id(), entry, &hash)?;
                return Ok(FileResult::AlreadyThere(archive.path_of(&photo.rel_path)));
            }
        }
        Some(dir) => match folders::placing(archive, index, archive_id, &hash, dir)? {
            Placing::There(photo) => {
                index.record_source_file(archive_id, source.id(), entry, &hash)?;
                return Ok(FileResult::AlreadyThere(archive.path_of(&photo.rel_path)));
            }
            Placing::Move(photo) => {
                let rel_path = folders::move_photo(archive, index, &photo, dir)?;
                index.record_source_file(archive_id, source.id(), entry, &hash)?;
                return Ok(FileResult::Moved(archive.path_of(&rel_path)));
            }
            // The copy read from the source goes into the folder.
            Placing::Copy(_) | Placing::New => {}
        },
    }
    // Removed from the folder behind PhotoCoop's back: forget them and copy again.
    if copies.is_empty() {
        for photo in index.photos_with_hash(archive_id, &hash)? {
            index.remove_photo(photo.id)?;
        }
    }

    let name = entry.name();
    let meta = metadata::read(staged.path()).ok();
    let taken = dating::taken(name, meta.as_ref(), entry.modified, source.clock());
    if let Some(time) = dating::time_of_copy(taken.as_ref()) {
        staged.set_modified(time);
    }
    let day = taken.map(|t| t.local).unwrap_or_else(today);
    let dir = match folder {
        Some(dir) => archive.path_of(dir),
        None => archive.root().join(archive::folder_for(&day, split_by_date)),
    };
    let dest = dir.join(safe_name(name));
    let copied = staged.commit(&dest)?;
    let rel_path = archive.relative(&copied.path).ok_or_else(|| {
        Failure::File(FailReason::Write, format!("{} is outside the archive", copied.path.display()))
    })?;
    let photo = NewPhoto {
        rel_path: &rel_path,
        hash,
        size: copied.bytes,
        kind: media_kind(name).unwrap_or(MediaKind::Photo),
        origin: Origin::of_path(&entry.path),
        taken,
        meta: meta.as_ref(),
    };
    index.add_photo(archive_id, &photo, Some((source.id(), entry)))?;
    Ok(match copied.outcome {
        Outcome::Copied => FileResult::Copied(copied.path),
        Outcome::AlreadyPresent => FileResult::AlreadyThere(copied.path),
    })
}

fn copy_to_folder(
    source: &dyn Source,
    entry: &SourceEntry,
    dir: &Path,
    tmp: &Path,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u64),
) -> Result<FileResult, Failure> {
    let dest = dir.join(safe_name(entry.name()));
    if copied_before(source, entry, &dest)? {
        return Ok(FileResult::AlreadyThere(dest));
    }
    let staged = stage_from(source, entry, tmp, cancel, progress)?;
    if let Some(time) = date_of_copy(source, entry, staged.path()) {
        staged.set_modified(time);
    }
    let copied = staged.commit(&dest)?;
    Ok(match copied.outcome {
        Outcome::Copied => FileResult::Copied(copied.path),
        Outcome::AlreadyPresent => FileResult::AlreadyThere(copied.path),
    })
}

/// Whether an earlier run copied `entry` to `dest`: same size, and the date PhotoCoop gave it.
/// Up to 0.3.2 that was the one of the source. Now it is the date of the photo, which says
/// nothing about the file of the source: the start of both must be the same too.
fn copied_before(source: &dyn Source, entry: &SourceEntry, dest: &Path) -> Result<bool, Failure> {
    let Ok(meta) = fs::metadata(dest) else { return Ok(false) };
    let Ok(found) = meta.modified() else { return Ok(false) };
    if meta.len() != entry.size {
        return Ok(false);
    }
    if modified_time(source, entry).is_some_and(|time| close(found, time)) {
        return Ok(true);
    }
    if !date_of_copy(source, entry, dest).is_some_and(|time| close(found, time)) {
        return Ok(false);
    }
    let start = match source.read_at(entry, 0, HEAD_LEN) {
        Err(err) if err.kind == ErrorKind::Unsupported => return Ok(false),
        start => start?,
    };
    let mut copy = Vec::with_capacity(HEAD_LEN);
    let read = File::open(dest).and_then(|file| file.take(HEAD_LEN as u64).read_to_end(&mut copy));
    Ok(read.is_ok() && copy == start)
}

/// The date of the photo of `entry` for its copy at `path`, if there is one better than the date
/// of the file.
fn date_of_copy(source: &dyn Source, entry: &SourceEntry, path: &Path) -> Option<SystemTime> {
    let meta = metadata::read(path).ok();
    dating::time_of_copy(dating::taken(entry.name(), meta.as_ref(), entry.modified, source.clock()).as_ref())
}

fn stage_from(
    source: &dyn Source,
    entry: &SourceEntry,
    tmp: &Path,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u64),
) -> Result<Staged, Failure> {
    let mut reader = Cancellable { inner: source.open(entry)?, cancel };
    let modified = modified_time(source, entry);
    Ok(stage(&mut reader, tmp, &safe_name(entry.name()), Some(entry.size), modified, progress)?)
}

/// Waits for the source to come back, then refreshes the locators of the files left.
fn wait_for_source(
    source: &dyn Source,
    error: &SourceError,
    remaining: &mut [SourceEntry],
    options: &ImportOptions,
    cancel: &Cancel,
    events: &mut dyn FnMut(Event<'_>),
) -> Result<(), Stop> {
    events(Event::Waiting { error });
    let start = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        match source.reconnect(RECONNECT_STEP) {
            Ok(()) => {
                events(Event::Relisting);
                // A failure here means the source went away again: wait for it again.
                if source.refresh(remaining).is_ok() {
                    events(Event::Resumed);
                    return Ok(());
                }
            }
            Err(err) if err.kind == ErrorKind::Unsupported => return Err(Stop::SourceGone(error.clone())),
            Err(_) => {}
        }
        if options.reconnect_wait.is_some_and(|limit| start.elapsed() >= limit) {
            return Err(Stop::SourceGone(error.clone()));
        }
    }
}

/// A reader that stops when the import is cancelled.
struct Cancellable<'a, 'c> {
    inner: Box<dyn Read + Send + 'a>,
    cancel: &'c Cancel,
}

impl Read for Cancellable<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(SourceError::new(ErrorKind::Cancelled, "cancelled").into());
        }
        self.inner.read(buf)
    }
}

/// The source's modification time as a real instant, to give the copy the same date.
fn modified_time(source: &dyn Source, entry: &SourceEntry) -> Option<SystemTime> {
    let utc = dating::modified_utc(entry.modified?, source.clock());
    (utc > 0).then(|| UNIX_EPOCH + Duration::from_secs(utc as u64))
}

fn close(a: SystemTime, b: SystemTime) -> bool {
    a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|d| d <= MTIME_TOLERANCE)
}

fn safe_name(name: &str) -> String {
    sanitize_component(name).unwrap_or_else(|| "file".to_string())
}

/// The computer's wall-clock time now: the folder for files with no date at all.
/// Today, in the computer's time zone: the folder of a file with no date.
pub(crate) fn today() -> DateTime {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default();
    DateTime::from_seconds(now + i64::from(platform::local_offset_at(now)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::samples;
    use crate::mock::{Fault, MockSource};
    use std::cell::RefCell;

    const CAMERA: &str = "DCIM/Camera";

    fn wall(y: i32, mo: u8, d: u8) -> i64 {
        DateTime::new(y, mo, d, 12, 0, 0).unwrap().seconds()
    }

    /// A phone with a photo whose EXIF date (2026-11-27) differs from its name, a video, a
    /// WhatsApp photo and a big file.
    fn phone() -> MockSource {
        MockSource::new("mock:phone", "Mock phone")
            .with_file(
                &format!("{CAMERA}/IMG_20200101_000000.jpg"),
                samples::jpeg_with_exif(),
                Some(wall(2026, 12, 1)),
            )
            .with_file(
                &format!("{CAMERA}/VID_20250102_101010.mp4"),
                vec![5u8; 50_000],
                Some(wall(2025, 1, 2)),
            )
            .with_file(&format!("{CAMERA}/big.jpg"), vec![7u8; 200_000], Some(wall(2024, 6, 30)))
            .with_file(
                "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/IMG-20240305-WA0001.jpg",
                vec![9u8; 1000],
                Some(wall(2026, 1, 1)),
            )
    }

    fn entries(source: &MockSource) -> Vec<SourceEntry> {
        let mut out = Vec::new();
        source.walk("", &crate::scan::ScanRules::default(), &mut |e| out.push(e)).unwrap();
        out
    }

    struct Setup {
        _dir: tempfile::TempDir,
        archive: Archive,
        index: Index,
        other: PathBuf,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open_or_create(&dir.path().join("archive")).unwrap();
        let other = dir.path().join("usb");
        Setup { archive, index: Index::open_in_memory().unwrap(), other, _dir: dir }
    }

    impl Setup {
        fn dest(&self, split_by_date: bool) -> Destination<'_> {
            Destination::Archive { archive: &self.archive, index: &self.index, split_by_date, folder: None }
        }

        fn folder<'a>(&'a self, dir: &'a str) -> Destination<'a> {
            Destination::Archive {
                archive: &self.archive,
                index: &self.index,
                split_by_date: true,
                folder: Some(dir),
            }
        }

        /// The files of the archive in the index, sorted.
        fn indexed(&self) -> Vec<String> {
            let id = self.index.archive_id(&self.archive).unwrap();
            let mut paths: Vec<String> =
                self.index.photos(id).unwrap().into_iter().map(|p| p.rel_path).collect();
            paths.sort();
            paths
        }

        fn files(&self) -> Vec<String> {
            let mut out = Vec::new();
            let source = crate::local::LocalSource::open(self.archive.root()).unwrap();
            source
                .walk("", &crate::scan::ScanRules::everything(), &mut |e| {
                    if !e.path.starts_with('.') {
                        out.push(e.path)
                    }
                })
                .unwrap();
            out.sort();
            out
        }
    }

    fn import(source: &MockSource, dest: &Destination<'_>, options: &ImportOptions) -> Summary {
        import_with(source, entries(source), dest, options, &Cancel::new(), &mut |_| {})
    }

    fn import_with(
        source: &MockSource,
        entries: Vec<SourceEntry>,
        dest: &Destination<'_>,
        options: &ImportOptions,
        cancel: &Cancel,
        events: &mut dyn FnMut(Event<'_>),
    ) -> Summary {
        let plan = plan(source, entries, dest).unwrap();
        run(source, plan, dest, options, cancel, events).unwrap()
    }

    fn no_leftovers(root: &Path) {
        assert!(!root.join(archive::TMP_DIR).exists(), "temporary folder left in {}", root.display());
    }

    #[test]
    fn sorts_into_year_and_month_and_indexes() {
        let s = setup();
        let source = phone();
        let summary = import(&source, &s.dest(true), &ImportOptions::default());
        assert_eq!((summary.copied, summary.already, summary.stopped), (4, 0, None));
        assert!(summary.failed.is_empty());
        assert_eq!(
            s.files(),
            [
                "2024/03/IMG-20240305-WA0001.jpg",
                "2024/06/big.jpg",
                "2025/01/VID_20250102_101010.mp4",
                "2026/11/IMG_20200101_000000.jpg",
            ]
        );
        let id = s.index.archive_id(&s.archive).unwrap();
        let photos = s.index.photos(id).unwrap();
        assert_eq!(photos.len(), 4);
        let exif = photos.iter().find(|p| p.rel_path.ends_with("IMG_20200101_000000.jpg")).unwrap();
        assert_eq!(exif.origin, Origin::Camera);
        let wa = photos.iter().find(|p| p.rel_path.contains("WA0001")).unwrap();
        assert_eq!(wa.origin, Origin::WhatsApp);
        no_leftovers(s.archive.root());

        // The copies have the dates of the photos, or that of the phone when there is no other.
        for (path, date) in [
            ("2024/03/IMG-20240305-WA0001.jpg", "2024-03-05 00:00:00"),
            ("2024/06/big.jpg", "2024-06-30 12:00:00"),
            ("2025/01/VID_20250102_101010.mp4", "2025-01-02 10:10:10"),
            ("2026/11/IMG_20200101_000000.jpg", "2026-11-27 20:10:03"),
        ] {
            assert_eq!(shown(&s.archive.path_of(path)), date, "{path}");
        }
    }

    /// The date the file manager shows for a file.
    fn shown(path: &Path) -> String {
        let time = fs::metadata(path).unwrap().modified().unwrap();
        let utc = time.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        DateTime::from_seconds(utc + i64::from(platform::local_offset_at(utc))).to_string()
    }

    #[test]
    fn an_edited_photo_goes_by_the_date_in_its_name() {
        let s = setup();
        let source = MockSource::new("mock:phone", "Mock phone")
            .with_file(
                &format!("{CAMERA}/IMG_20200713_101010.jpg"),
                samples::jpeg_edited("2023:08:01 10:00:00"),
                Some(wall(2023, 8, 1)),
            )
            .with_file(
                &format!("{CAMERA}/photo.jpg"),
                samples::jpeg_edited("2022:02:02 10:00:00"),
                Some(wall(2023, 8, 1)),
            );
        import(&source, &s.dest(true), &ImportOptions::default());
        assert_eq!(s.files(), ["2020/07/IMG_20200713_101010.jpg", "2022/02/photo.jpg"]);
        assert_eq!(shown(&s.archive.path_of("2020/07/IMG_20200713_101010.jpg")), "2020-07-13 10:10:10");
    }

    #[test]
    fn a_copy_between_folders_gets_the_date_of_the_photo_too() {
        let s = setup();
        let source = phone();
        import(&source, &s.folder("Mare"), &ImportOptions::default());
        // As a copy made up to 0.3.2: with the date of the phone.
        let old = s.archive.path_of("Mare/IMG-20240305-WA0001.jpg");
        let phone_time = UNIX_EPOCH + Duration::from_secs(wall(2026, 1, 1) as u64);
        File::options().write(true).open(&old).unwrap().set_modified(phone_time).unwrap();
        import(&source, &s.folder("Natale"), &ImportOptions::default());
        assert_eq!(shown(&s.archive.path_of("Natale/IMG-20240305-WA0001.jpg")), "2024-03-05 00:00:00");
        assert_eq!(fs::metadata(old).unwrap().modified().unwrap(), phone_time);
    }

    const IN_NATALE: [&str; 4] = [
        "Natale/IMG-20240305-WA0001.jpg",
        "Natale/IMG_20200101_000000.jpg",
        "Natale/VID_20250102_101010.mp4",
        "Natale/big.jpg",
    ];

    #[test]
    fn new_files_go_straight_into_the_folder() {
        let s = setup();
        let source = phone();
        let summary = import(&source, &s.folder("Natale"), &ImportOptions::default());
        assert_eq!((summary.copied, summary.moved, summary.already, summary.stopped), (4, 0, 0, None));
        assert_eq!(s.files(), IN_NATALE);
        assert_eq!(s.indexed(), IN_NATALE);
        no_leftovers(s.archive.root());

        // Again: all there, nothing read.
        let before = source.opened().len();
        let plan = plan(&source, entries(&source), &s.folder("Natale")).unwrap();
        assert_eq!((plan.to_copy.len(), plan.already.len()), (0, 4));
        let summary = import(&source, &s.folder("natale"), &ImportOptions::default());
        assert_eq!((summary.copied, summary.already), (0, 4));
        assert_eq!(source.opened().len(), before);
        assert_eq!(s.files(), IN_NATALE);
    }

    #[test]
    fn files_in_the_months_are_moved_without_reading_the_phone() {
        let s = setup();
        let source = phone();
        import(&source, &s.dest(true), &ImportOptions::default());
        let before = source.opened().len();
        let summary = import(&source, &s.folder("Natale"), &ImportOptions::default());
        assert_eq!((summary.copied, summary.moved, summary.already), (0, 4, 0));
        assert_eq!(source.opened().len(), before);
        assert_eq!(s.files(), IN_NATALE);
        assert_eq!(s.indexed(), IN_NATALE);
        // The month folders left empty are gone.
        assert!(!s.archive.path_of("2024").exists());

        // Copying into the archive now finds them in the folder: nothing to do.
        let summary = import(&source, &s.dest(true), &ImportOptions::default());
        assert_eq!((summary.copied, summary.already), (0, 4));
        assert_eq!(s.files(), IN_NATALE);
    }

    #[test]
    fn files_in_another_folder_are_copied_there_too() {
        let s = setup();
        let source = phone();
        import(&source, &s.folder("Mare"), &ImportOptions::default());
        let before = source.opened().len();
        let summary = import(&source, &s.folder("Natale"), &ImportOptions::default());
        assert_eq!((summary.copied, summary.moved), (4, 0));
        assert_eq!(source.opened().len(), before);
        let in_mare = IN_NATALE.map(|p| p.replace("Natale/", "Mare/"));
        let both: Vec<String> = in_mare.iter().cloned().chain(IN_NATALE.map(String::from)).collect();
        assert_eq!(s.files(), both);
        assert_eq!(s.indexed(), both);
        assert_eq!(fs::read(s.archive.path_of("Natale/big.jpg")).unwrap(), vec![7u8; 200_000]);
        no_leftovers(s.archive.root());
    }

    #[test]
    fn the_same_photo_from_another_phone_is_moved_from_the_months() {
        let s = setup();
        import(&phone(), &s.dest(true), &ImportOptions::default());
        let other = MockSource::new("mock:other", "Other phone").with_file(
            "DCIM/Camera/copy.jpg",
            vec![7u8; 200_000],
            Some(wall(2024, 6, 30)),
        );
        let summary = import(&other, &s.folder("Natale"), &ImportOptions::default());
        assert_eq!((summary.copied, summary.moved), (0, 1));
        assert!(s.files().contains(&"Natale/big.jpg".to_string()));
        assert!(!s.archive.path_of("2024/06").exists());
        // Known from now on: nothing is read the next time.
        let before = other.opened().len();
        assert_eq!(import(&other, &s.folder("Natale"), &ImportOptions::default()).already, 1);
        assert_eq!(other.opened().len(), before);
    }

    #[test]
    fn copying_into_a_folder_resumes_on_the_next_run() {
        let s = setup();
        let source = phone();
        source.add_fault(Fault::Unplug { path: format!("{CAMERA}/big.jpg"), after: 1000 });
        source.fail_reconnects(1000);
        let options = ImportOptions { reconnect_wait: Some(Duration::ZERO), ..ImportOptions::default() };
        let summary = import(&source, &s.folder("Natale"), &options);
        assert_eq!(summary.copied, 3);
        assert!(matches!(summary.stopped, Some(Stop::SourceGone(_))));
        no_leftovers(s.archive.root());

        source.fail_reconnects(0);
        source.reconnect(Duration::ZERO).unwrap();
        let before = source.opened().len();
        let summary = import(&source, &s.folder("Natale"), &options);
        assert_eq!((summary.copied, summary.already), (1, 3));
        assert_eq!(source.opened()[before..], [format!("{CAMERA}/big.jpg")]);
        assert_eq!(s.files(), IN_NATALE);
    }

    #[test]
    fn a_folder_must_be_a_folder_of_the_user() {
        let s = setup();
        let source = phone();
        for dir in ["2026/11", "a:b", ""] {
            assert!(
                matches!(plan(&source, entries(&source), &s.folder(dir)), Err(ImportError::Folder(_))),
                "{dir}"
            );
        }
    }

    #[test]
    fn second_run_reads_nothing() {
        let s = setup();
        let source = phone();
        import(&source, &s.dest(true), &ImportOptions::default());
        let opened = source.opened().len();
        let plan = plan(&source, entries(&source), &s.dest(true)).unwrap();
        assert_eq!((plan.to_copy.len(), plan.already.len(), plan.bytes), (0, 4, 0));
        let summary =
            run(&source, plan, &s.dest(true), &ImportOptions::default(), &Cancel::new(), &mut |_| {})
                .unwrap();
        assert_eq!((summary.copied, summary.already), (0, 4));
        assert_eq!(source.opened().len(), opened);
    }

    #[test]
    fn without_split_everything_goes_to_the_root() {
        let s = setup();
        import(&phone(), &s.dest(false), &ImportOptions::default());
        assert_eq!(
            s.files(),
            ["IMG-20240305-WA0001.jpg", "IMG_20200101_000000.jpg", "VID_20250102_101010.mp4", "big.jpg"]
        );
    }

    #[test]
    fn same_photo_under_another_name_is_not_copied_twice() {
        let s = setup();
        import(&phone(), &s.dest(true), &ImportOptions::default());
        let other_phone = MockSource::new("mock:other", "Other phone").with_file(
            "DCIM/Camera/copy_of_big.jpg",
            vec![7u8; 200_000],
            Some(wall(2026, 2, 2)),
        );
        let summary = import(&other_phone, &s.dest(true), &ImportOptions::default());
        assert_eq!((summary.copied, summary.already), (0, 1));
        assert_eq!(s.files().len(), 4);
        // Recorded: the next time it is not read at all.
        let plan = plan(&other_phone, entries(&other_phone), &s.dest(true)).unwrap();
        assert_eq!(plan.already[0].1, "2024/06/big.jpg");
    }

    #[test]
    fn different_photo_with_the_same_name_gets_a_number() {
        let s = setup();
        import(&phone(), &s.dest(true), &ImportOptions::default());
        let other_phone = MockSource::new("mock:other", "Other phone").with_file(
            "DCIM/Camera/big.jpg",
            vec![8u8; 10],
            Some(wall(2024, 6, 1)),
        );
        let summary = import(&other_phone, &s.dest(true), &ImportOptions::default());
        assert_eq!(summary.copied, 1);
        assert!(s.files().contains(&"2024/06/big (1).jpg".to_string()));
    }

    #[test]
    fn a_file_deleted_from_the_archive_is_copied_again() {
        let s = setup();
        let source = phone();
        import(&source, &s.dest(true), &ImportOptions::default());
        fs::remove_file(s.archive.path_of("2024/06/big.jpg")).unwrap();
        let summary = import(&source, &s.dest(true), &ImportOptions::default());
        assert_eq!((summary.copied, summary.already), (1, 3));
        assert!(s.archive.path_of("2024/06/big.jpg").is_file());
    }

    #[test]
    fn waits_for_the_pulled_cable_and_resumes() {
        let s = setup();
        let source = phone();
        source.add_fault(Fault::Unplug { path: format!("{CAMERA}/big.jpg"), after: 100_000 });
        source.fail_reconnects(2);
        let log = RefCell::new(Vec::new());
        let summary = import_with(
            &source,
            entries(&source),
            &s.dest(true),
            &ImportOptions::default(),
            &Cancel::new(),
            &mut |e| match e {
                Event::Waiting { error } => log.borrow_mut().push(format!("waiting {:?}", error.kind)),
                Event::Relisting => log.borrow_mut().push("relisting".into()),
                Event::Resumed => log.borrow_mut().push("resumed".into()),
                Event::Done { entry, .. } => log.borrow_mut().push(entry.name().to_string()),
                _ => {}
            },
        );
        assert_eq!((summary.copied, summary.reconnections, summary.stopped), (4, 1, None));
        assert_eq!(
            log.into_inner(),
            [
                "IMG-20240305-WA0001.jpg",
                "IMG_20200101_000000.jpg",
                "VID_20250102_101010.mp4",
                "waiting Disconnected",
                "relisting",
                "resumed",
                "big.jpg",
            ]
        );
        assert_eq!(fs::read(s.archive.path_of("2024/06/big.jpg")).unwrap(), vec![7u8; 200_000]);
        no_leftovers(s.archive.root());
    }

    #[test]
    fn gives_up_waiting_then_resumes_on_the_next_run() {
        let s = setup();
        let source = phone();
        source.add_fault(Fault::Unplug { path: format!("{CAMERA}/big.jpg"), after: 1000 });
        source.fail_reconnects(1000);
        let options = ImportOptions { reconnect_wait: Some(Duration::ZERO), ..ImportOptions::default() };
        let summary = import(&source, &s.dest(true), &options);
        assert_eq!(summary.copied, 3);
        assert!(
            matches!(summary.stopped, Some(Stop::SourceGone(ref e)) if e.kind == ErrorKind::Disconnected)
        );
        no_leftovers(s.archive.root());

        // Plugged in again: the next run copies only what is missing.
        source.fail_reconnects(0);
        source.reconnect(Duration::ZERO).unwrap();
        let before = source.opened().len();
        let summary = import(&source, &s.dest(true), &options);
        assert_eq!((summary.copied, summary.already), (1, 3));
        assert_eq!(source.opened()[before..], [format!("{CAMERA}/big.jpg")]);
    }

    #[test]
    fn files_listed_before_a_reconnection_are_looked_up_again() {
        let s = setup();
        let source = phone();
        let listed = entries(&source);
        // Plugged out and in between the listing and the copy: the old ids are stale.
        source.unplug();
        source.reconnect(Duration::ZERO).unwrap();
        let dest = s.dest(true);
        let plan = plan(&source, listed, &dest).unwrap();
        let summary =
            run(&source, plan, &dest, &ImportOptions::default(), &Cancel::new(), &mut |_| {}).unwrap();
        assert_eq!((summary.copied, summary.failed.len()), (4, 0));
    }

    #[test]
    fn broken_files_are_skipped_and_reported() {
        let s = setup();
        let source = phone();
        source.add_fault(Fault::Truncate { path: format!("{CAMERA}/big.jpg"), after: 500 });
        // Twice: a file not found is looked up again once.
        for _ in 0..2 {
            source.add_fault(Fault::Open {
                path: format!("{CAMERA}/VID_20250102_101010.mp4"),
                kind: ErrorKind::NotFound,
            });
        }
        let summary = import(&source, &s.dest(true), &ImportOptions::default());
        assert_eq!(summary.copied, 2);
        let failed: Vec<_> = summary.failed.iter().map(|(e, reason, _)| (e.name(), *reason)).collect();
        assert_eq!(
            failed,
            [("VID_20250102_101010.mp4", FailReason::NotFound), ("big.jpg", FailReason::Changed)]
        );
        no_leftovers(s.archive.root());
    }

    #[test]
    fn cancel_stops_between_and_during_files() {
        let s = setup();
        let source = phone();
        let cancel = Cancel::new();
        let summary = import_with(
            &source,
            entries(&source),
            &s.dest(true),
            &ImportOptions::default(),
            &cancel,
            &mut |e| {
                // Cancel in the middle of the big file.
                if let Event::Bytes { done, .. } = e
                    && done > 60_000
                {
                    cancel.cancel();
                }
            },
        );
        assert_eq!((summary.copied, summary.stopped), (3, Some(Stop::Cancelled)));
        assert!(!s.archive.path_of("2024/06/big.jpg").exists());
        no_leftovers(s.archive.root());
    }

    #[test]
    fn another_folder_gets_everything_flat_and_resumes() {
        let s = setup();
        let source = phone();
        import(&source, &s.dest(true), &ImportOptions::default());
        let folder = Destination::Folder(&s.other);
        let summary = import(&source, &folder, &ImportOptions::default());
        assert_eq!((summary.copied, summary.already), (4, 0));
        let mut names: Vec<_> = fs::read_dir(&s.other).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(
            names,
            ["IMG-20240305-WA0001.jpg", "IMG_20200101_000000.jpg", "VID_20250102_101010.mp4", "big.jpg"]
        );
        no_leftovers(&s.other);

        assert_eq!(shown(&s.other.join("IMG-20240305-WA0001.jpg")), "2024-03-05 00:00:00");
        assert_eq!(shown(&s.other.join("IMG_20200101_000000.jpg")), "2026-11-27 20:10:03");

        // Run again: recognised by size, date and start, no file is read whole.
        let opened = source.opened().len();
        let summary = import(&source, &folder, &ImportOptions::default());
        assert_eq!((summary.copied, summary.already), (0, 4));
        assert_eq!(source.opened().len(), opened);
        // Not even the start of the one that has the date of the phone.
        assert_eq!(source.pieces().len(), 3);
        // The archive did not change.
        assert_eq!(s.files().len(), 4);
    }

    #[test]
    fn copies_with_the_date_of_the_phone_are_still_recognised() {
        let s = setup();
        let source = phone();
        let folder = Destination::Folder(&s.other);
        import(&source, &folder, &ImportOptions::default());
        for entry in entries(&source) {
            let time = modified_time(&source, &entry).unwrap();
            let copy = File::options().write(true).open(s.other.join(entry.name())).unwrap();
            copy.set_modified(time).unwrap();
        }
        let opened = source.opened().len();
        assert_eq!(import(&source, &folder, &ImportOptions::default()).already, 4);
        assert_eq!((source.opened().len(), source.pieces().len()), (opened, 0));
    }

    #[test]
    fn another_photo_with_the_same_name_size_and_date_is_copied() {
        let s = setup();
        let camera = |byte| {
            MockSource::new("mock:camera", "Mock camera").with_file(
                "DCIM/Camera/IMG_20200713_101010.dng",
                vec![byte; 100_000],
                Some(wall(2023, 8, 1)),
            )
        };
        let folder = Destination::Folder(&s.other);
        import(&camera(1), &folder, &ImportOptions::default());
        let summary = import(&camera(2), &folder, &ImportOptions::default());
        assert_eq!((summary.copied, summary.already), (1, 0));
        assert_eq!(fs::read(s.other.join("IMG_20200713_101010 (1).dng")).unwrap(), vec![2u8; 100_000]);
    }

    #[test]
    fn a_cable_pulled_while_looking_for_earlier_copies_is_waited_for() {
        let s = setup();
        let source = phone();
        let folder = Destination::Folder(&s.other);
        import(&source, &folder, &ImportOptions::default());
        source.add_fault(Fault::Unplug { path: format!("{CAMERA}/VID_20250102_101010.mp4"), after: 0 });
        let summary = import(&source, &folder, &ImportOptions::default());
        assert_eq!((summary.copied, summary.already, summary.reconnections), (0, 4, 1));
        assert_eq!((summary.failed.len(), summary.stopped), (0, None));
    }

    #[test]
    fn refuses_to_start_without_space() {
        let s = setup();
        let source = phone();
        let mut plan = plan(&source, entries(&source), &s.dest(true)).unwrap();
        plan.free = Some(1000);
        assert!(!plan.fits(0));
        let err = run(&source, plan, &s.dest(true), &ImportOptions::default(), &Cancel::new(), &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, ImportError::NotEnoughSpace { free: 1000, .. }));
        assert!(source.opened().is_empty());
    }
}
