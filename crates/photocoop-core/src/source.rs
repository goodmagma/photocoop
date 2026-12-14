//! Where photos come from: a local folder, a phone over MTP, and later ADB.
//!
//! The API is synchronous. MTP calls block anyway, and callers run imports on worker threads.

use std::fmt;
use std::io::{self, Read};
use std::time::Duration;

use crate::scan::ScanRules;
use crate::walk::WalkStats;

/// A file found on a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceEntry {
    /// Path relative to the source root, with `/` separators, e.g. `DCIM/Camera/IMG_1.jpg`.
    pub path: String,
    /// Size in bytes, as reported by the source.
    pub size: u64,
    /// Last modification time in Unix seconds, if the source reports one. MTP devices report
    /// their local wall-clock time without a zone: it is stored as if it were UTC.
    pub modified: Option<i64>,
    /// Source-specific handle to open the file without resolving `path` again (the WPD object
    /// id for MTP). Valid only while the source stays connected.
    pub locator: Option<String>,
}

impl SourceEntry {
    /// The file name, the last component of [`SourceEntry::path`].
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// What went wrong, in terms the import pipeline and the UI can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The device went away: unplugged, USB reset, phone rebooted.
    Disconnected,
    /// The device is there but its files cannot be reached: screen locked, USB mode not set to
    /// file transfer, or the "Allow access to data" prompt not accepted yet.
    AccessDenied,
    /// A call took longer than its timeout. The connection must be opened again.
    Timeout,
    /// The device is busy with another operation.
    Busy,
    /// The path or object does not exist (any more).
    NotFound,
    /// The source cannot do this (e.g. delete on a read-only source).
    Unsupported,
    /// The operation was cancelled.
    Cancelled,
    /// A local I/O error.
    Io,
    /// Anything else.
    Other,
}

impl ErrorKind {
    /// Whether the same operation may succeed later, possibly after reconnecting.
    pub fn is_transient(self) -> bool {
        matches!(
            self,
            ErrorKind::Disconnected | ErrorKind::AccessDenied | ErrorKind::Timeout | ErrorKind::Busy
        )
    }
}

/// An error from a [`Source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError {
    pub kind: ErrorKind,
    pub message: String,
    /// The platform error code, e.g. the HRESULT of a WPD call.
    pub code: Option<i32>,
}

impl SourceError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        SourceError { kind, message: message.into(), code: None }
    }

    pub fn with_code(mut self, code: i32) -> Self {
        self.code = Some(code);
        self
    }

    /// Recovers a [`SourceError`] carried inside an [`io::Error`] by a source's reader.
    pub fn from_io(err: &io::Error) -> Option<&SourceError> {
        err.get_ref().and_then(|inner| inner.downcast_ref::<SourceError>())
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)?;
        if let Some(code) = self.code {
            write!(f, " (0x{:08X})", code as u32)?;
        }
        Ok(())
    }
}

impl std::error::Error for SourceError {}

impl From<io::Error> for SourceError {
    fn from(err: io::Error) -> Self {
        if let Some(inner) = SourceError::from_io(&err) {
            return inner.clone();
        }
        let kind = match err.kind() {
            io::ErrorKind::NotFound => ErrorKind::NotFound,
            io::ErrorKind::TimedOut => ErrorKind::Timeout,
            _ => ErrorKind::Io,
        };
        let mut out = SourceError::new(kind, err.to_string());
        out.code = err.raw_os_error();
        out
    }
}

impl From<SourceError> for io::Error {
    fn from(err: SourceError) -> Self {
        io::Error::other(err)
    }
}

/// How to read the [`SourceEntry::modified`] times of a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// Real Unix time, e.g. a local file system.
    Utc,
    /// The device's local wall-clock time stored as if it were UTC, e.g. a phone over MTP.
    WallClock,
}

/// A place files can be imported from.
///
/// Implementations never modify the files they list. Deleting goes through a separate
/// [`Deleter`], opened only to free space on the source, for files whose archived copy has
/// been verified (see [`crate::free`]).
pub trait Source {
    /// Stable identifier, e.g. `mtp:<serial>` or `folder:<path>`.
    fn id(&self) -> &str;

    /// Human-readable name, e.g. the phone model.
    fn label(&self) -> &str;

    /// Walks `root` (a path relative to the source root, empty for the whole source)
    /// recursively and calls `visit` for every file that `rules` let through.
    fn walk(
        &self,
        root: &str,
        rules: &ScanRules,
        visit: &mut dyn FnMut(SourceEntry),
    ) -> Result<WalkStats, SourceError>;

    /// Like [`Source::walk`], for sources that can take minutes to list a folder: `progress` is
    /// told how far they are inside each one, and can stop them. The others never call it.
    fn walk_slowly(
        &self,
        root: &str,
        rules: &ScanRules,
        _progress: &ListProgress<'_>,
        visit: &mut dyn FnMut(SourceEntry),
    ) -> Result<WalkStats, SourceError> {
        self.walk(root, rules, visit)
    }

    /// Opens a file for reading. Read errors carry a [`SourceError`] (see
    /// [`SourceError::from_io`]).
    fn open(&self, entry: &SourceEntry) -> Result<Box<dyn Read + Send + '_>, SourceError>;

    /// Reads up to `len` bytes of a file from `offset`, without reading what comes before;
    /// fewer only at the end of the file. Sources that can only read a file from its start
    /// answer [`ErrorKind::Unsupported`].
    fn read_at(&self, _entry: &SourceEntry, _offset: u64, _len: usize) -> Result<Vec<u8>, SourceError> {
        Err(SourceError::new(ErrorKind::Unsupported, "this source reads files only from the start"))
    }

    /// How this source reports modification times.
    fn clock(&self) -> Clock {
        Clock::Utc
    }

    /// Waits up to `wait` for the source to be reachable again after a transient error.
    /// Sources that cannot come back answer [`ErrorKind::Unsupported`].
    fn reconnect(&self, _wait: Duration) -> Result<(), SourceError> {
        Err(SourceError::new(ErrorKind::Unsupported, "this source cannot reconnect"))
    }

    /// Updates the [`SourceEntry::locator`] of `entries` after a reconnection, listing only
    /// the folders that hold them. Entries that are gone get no locator.
    fn refresh(&self, _entries: &mut [SourceEntry]) -> Result<(), SourceError> {
        Ok(())
    }

    /// Opens the source for deleting files. A phone gets write access only while the
    /// returned [`Deleter`] lives: listing and copying always stay read-only. Only called after
    /// an explicit confirmation of the user.
    fn deleter(&self) -> Result<Box<dyn Deleter + '_>, SourceError> {
        Err(SourceError::new(ErrorKind::Unsupported, "this source is read-only"))
    }
}

/// Called while a folder is listed, with its path, the number of files whose details were read
/// so far and the number of files found in it: 0 of 0 while they are being counted. The first
/// listing of a big folder of a phone can take minutes: this lets the user see that it moves.
/// The answer `false` stops the listing, with [`ErrorKind::Cancelled`].
pub type ListProgress<'a> = dyn Fn(&str, usize, usize) -> bool + 'a;

/// Calls `progress`, and turns its answer into an error when it stops the listing.
pub fn tell_progress(
    progress: &ListProgress<'_>,
    path: &str,
    done: usize,
    total: usize,
) -> Result<(), SourceError> {
    if progress(path, done, total) {
        Ok(())
    } else {
        Err(SourceError::new(ErrorKind::Cancelled, "the listing was stopped"))
    }
}

/// Deletes files from a [`Source`], one at a time.
pub trait Deleter {
    /// Deletes the file of `entry` if it is still as it was listed: the same name, size and
    /// modification time. A file that is gone is [`ErrorKind::NotFound`].
    fn delete(&self, entry: &SourceEntry) -> Result<Deleted, SourceError>;
}

/// What [`Deleter::delete`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deleted {
    /// The file was deleted.
    Yes,
    /// The file changed since it was listed: it was left alone.
    Changed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_name_is_last_component() {
        let entry =
            SourceEntry { path: "DCIM/Camera/IMG_1.jpg".into(), size: 1, modified: None, locator: None };
        assert_eq!(entry.name(), "IMG_1.jpg");
        let root_file = SourceEntry { path: "a.jpg".into(), ..entry };
        assert_eq!(root_file.name(), "a.jpg");
    }

    #[test]
    fn source_error_survives_a_trip_through_io_error() {
        let original =
            SourceError::new(ErrorKind::Disconnected, "unplugged").with_code(0x8007_048F_u32 as i32);
        let io_err: io::Error = original.clone().into();
        assert_eq!(SourceError::from_io(&io_err), Some(&original));
        assert_eq!(SourceError::from(io_err), original);
    }

    #[test]
    fn plain_io_errors_map_to_kinds() {
        let not_found = SourceError::from(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(not_found.kind, ErrorKind::NotFound);
        let other = SourceError::from(io::Error::other("disk full"));
        assert_eq!(other.kind, ErrorKind::Io);
    }

    #[test]
    fn transient_kinds() {
        assert!(ErrorKind::Disconnected.is_transient());
        assert!(ErrorKind::Timeout.is_transient());
        assert!(!ErrorKind::NotFound.is_transient());
        assert!(!ErrorKind::Io.is_transient());
    }

    #[test]
    fn display_includes_hex_code() {
        let err = SourceError::new(ErrorKind::Timeout, "no answer").with_code(0x8007_0079_u32 as i32);
        assert_eq!(err.to_string(), "Timeout: no answer (0x80070079)");
    }
}
