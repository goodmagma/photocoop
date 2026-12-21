//! Errors as the user interface shows them: a code it translates, and a detail in English
//! for the curious and for bug reports.

use std::fmt;
use std::io;

use photocoop_core::index::IndexError;
use photocoop_core::{ErrorKind, SourceError};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UiError {
    /// What went wrong, as a key of the interface texts: `phoneGone`, `phoneLocked`,
    /// `timeout`, `busy`, `notFound`, `io`, `index`, `noPhone`, `noArchive`, `archiveMissing`,
    /// `driveRoot`, `insideSource`, `notEnoughSpace`, `noSession`, `copyRunning`, `folderEmpty`,
    /// `folderTooLong`, `folderCharacter`, `folderDot`, `folderReserved`, `folderYear`,
    /// `network`, `damagedDownload`, `noBin`, `notDeleted`, `other`.
    pub code: &'static str,
    pub detail: String,
}

impl UiError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> UiError {
        UiError { code, detail: detail.into() }
    }
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for UiError {}

impl From<SourceError> for UiError {
    fn from(err: SourceError) -> UiError {
        let code = match err.kind {
            ErrorKind::Disconnected => "phoneGone",
            ErrorKind::AccessDenied => "phoneLocked",
            ErrorKind::Timeout => "timeout",
            ErrorKind::Busy => "busy",
            ErrorKind::NotFound => "notFound",
            ErrorKind::Io => "io",
            _ => "other",
        };
        UiError::new(code, err.to_string())
    }
}

impl From<&SourceError> for UiError {
    fn from(err: &SourceError) -> UiError {
        UiError::from(err.clone())
    }
}

impl From<IndexError> for UiError {
    fn from(err: IndexError) -> UiError {
        UiError::new("index", err.to_string())
    }
}

impl From<io::Error> for UiError {
    fn from(err: io::Error) -> UiError {
        UiError::new("io", err.to_string())
    }
}
