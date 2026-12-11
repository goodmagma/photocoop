//! Copying the chosen files: into the archive, by date or into a folder of the user, or into
//! another folder.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use photocoop_core::archive::Archive;
use photocoop_core::import::{self, Destination, FailReason, ImportError, Stop, Summary};
use photocoop_core::index::Index;
use serde::{Deserialize, Serialize};

use crate::error::UiError;

/// Byte counts are sent at most this often.
pub(crate) const BYTES_EVERY: Duration = Duration::from_millis(100);

/// Where the user wants the files.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DestRequest {
    /// The archive: into `folder` of the user (relative to the archive folder), or by date,
    /// with or without one folder per year and month.
    Archive {
        split_by_date: bool,
        #[serde(default)]
        folder: Option<String>,
    },
    /// Another folder: everything, straight into it.
    Folder { path: PathBuf },
}

/// What the copy dialog shows before the copy starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanInfo {
    /// Files to copy.
    pub files: usize,
    pub bytes: u64,
    /// Files skipped because the archive has them, in that folder when copying into one.
    pub already: usize,
    /// Free space on the destination disk, when known.
    pub free: Option<u64>,
    /// Space needed, with a margin.
    pub needed: u64,
    pub fits: bool,
    pub destination: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedFile {
    pub name: String,
    pub folder: String,
    /// `notFound`, `changed`, `unreadable`, `verification` or `write`.
    pub reason: &'static str,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopySummary {
    pub copied: usize,
    pub bytes_copied: u64,
    /// Files of the archive moved from the year and month folders into the folder of the user.
    pub moved: usize,
    pub already: usize,
    pub failed: Vec<FailedFile>,
    pub reconnections: u32,
    pub waited_ms: u64,
    /// Why the copy stopped before the end, if it did: `cancelled`, `destinationFull`,
    /// `destination`, `phoneGone` or `index`.
    pub stopped: Option<UiError>,
    pub destination: String,
}

/// An open destination.
pub(crate) enum Dest {
    Archive { archive: Archive, index: Index, split_by_date: bool, folder: Option<String> },
    Folder(PathBuf),
}

impl Dest {
    /// Another folder, outside `source_folder` if the files come from a folder.
    pub fn folder(path: &Path, source_folder: Option<&Path>) -> Result<Dest, UiError> {
        if let Some(source) = source_folder
            && path.starts_with(source)
        {
            return Err(UiError::new("insideSource", path.display().to_string()));
        }
        Ok(Dest::Folder(path.to_path_buf()))
    }

    pub fn destination(&self) -> Destination<'_> {
        match self {
            Dest::Archive { archive, index, split_by_date, folder } => Destination::Archive {
                archive,
                index,
                split_by_date: *split_by_date,
                folder: folder.as_deref(),
            },
            Dest::Folder(dir) => Destination::Folder(dir),
        }
    }

    pub fn root(&self) -> &Path {
        match self {
            Dest::Archive { archive, .. } => archive.root(),
            Dest::Folder(dir) => dir,
        }
    }

    /// Where the files go, for the user.
    fn shown(&self) -> PathBuf {
        match self {
            Dest::Archive { archive, folder: Some(folder), .. } => archive.path_of(folder),
            _ => self.root().to_path_buf(),
        }
    }
}

pub(crate) fn plan_info(plan: &import::Plan, reserve: u64, dest: &Dest) -> PlanInfo {
    PlanInfo {
        files: plan.to_copy.len(),
        bytes: plan.bytes,
        already: plan.already.len(),
        free: plan.free,
        needed: plan.bytes.saturating_add(reserve),
        fits: plan.fits(reserve),
        destination: dest.shown().display().to_string(),
    }
}

impl From<ImportError> for UiError {
    fn from(err: ImportError) -> UiError {
        match err {
            ImportError::NotEnoughSpace { .. } => UiError::new("notEnoughSpace", err.to_string()),
            ImportError::Destination(e) => UiError::new("destination", e.to_string()),
            ImportError::Index(e) => e.into(),
            ImportError::Folder(e) => e.into(),
        }
    }
}

fn reason(reason: FailReason) -> &'static str {
    match reason {
        FailReason::NotFound => "notFound",
        FailReason::Changed => "changed",
        FailReason::Unreadable => "unreadable",
        FailReason::Verification => "verification",
        FailReason::Write => "write",
    }
}

pub(crate) fn summary(summary: Summary, dest: &Dest) -> CopySummary {
    let stopped = summary.stopped.map(|stop| match stop {
        Stop::Cancelled => UiError::new("cancelled", "cancelled"),
        Stop::DestinationFull => UiError::new("destinationFull", "the destination disk is full"),
        Stop::Destination(detail) => UiError::new("destination", detail),
        Stop::SourceGone(err) => UiError::new("phoneGone", err.to_string()),
        Stop::Index(detail) => UiError::new("index", detail),
    });
    CopySummary {
        copied: summary.copied,
        bytes_copied: summary.bytes_copied,
        moved: summary.moved,
        already: summary.already,
        failed: summary
            .failed
            .into_iter()
            .map(|(entry, why, detail)| FailedFile {
                name: entry.name().to_string(),
                folder: entry.path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string(),
                reason: reason(why),
                detail,
            })
            .collect(),
        reconnections: summary.reconnections,
        waited_ms: summary.waited.as_millis() as u64,
        stopped,
        destination: dest.shown().display().to_string(),
    }
}

/// Lets through one call in `every`, and always the last one.
pub(crate) struct Throttle {
    every: Duration,
    last: Option<Instant>,
}

impl Throttle {
    pub fn new(every: Duration) -> Throttle {
        Throttle { every, last: None }
    }

    pub fn ready(&mut self, last: bool) -> bool {
        let now = Instant::now();
        if last || self.last.is_none_or(|t| now.duration_since(t) >= self.every) {
            self.last = Some(now);
            return true;
        }
        false
    }
}
