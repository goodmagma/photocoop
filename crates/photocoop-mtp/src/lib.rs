//! Phones over USB (MTP) as a PhotoCoop [`Source`](photocoop_core::Source).
//!
//! - Windows: Windows Portable Devices (WPD), the COM API behind Explorer's phone view. No extra
//!   driver is needed.
//! - Linux and macOS: not implemented yet (libmtp, milestone M5). [`list_devices`] and
//!   [`MtpSource::open`] return [`ErrorKind::Unsupported`](photocoop_core::ErrorKind).
//!
//! The phone is opened read-only. The one exception is freeing space: a second connection,
//! opened for writing only while it runs, deletes files that are safe in the archive (see
//! [`photocoop_core::free`]).
//!
//! MTP is slow and unreliable: the phone goes to standby, asks the user to allow access, or
//! gets unplugged. Every call runs on a worker thread with a timeout ([`Timeouts`]), errors
//! are classified into [`ErrorKind`](photocoop_core::ErrorKind)s, and
//! [`MtpSource::reconnect`] waits for the same phone to come back.

// The worker and the date conversion are used only by the Windows backend for now.
#![cfg_attr(not(windows), allow(dead_code))]

pub mod hresult;
mod worker;

#[cfg(windows)]
mod source;
#[cfg(windows)]
mod wpd;

#[cfg(not(windows))]
mod unsupported;

use std::sync::Arc;
use std::time::Duration;

#[cfg(windows)]
pub use source::{MtpSource, list_devices};
#[cfg(not(windows))]
pub use unsupported::{MtpSource, list_devices};

/// Called while a folder is listed, with the number of files whose details were read so far
/// and the number of files found in the folder. The first listing of a big folder can take
/// minutes: this lets the user see that it moves.
pub type ListProgress = Arc<dyn Fn(usize, usize) + Send + Sync>;

/// A portable device as Windows lists it, before opening it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The Plug and Play id used to open the device.
    pub pnp_id: String,
    pub friendly_name: String,
    pub manufacturer: String,
    pub description: String,
}

/// What an open device says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceDetails {
    pub friendly_name: String,
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    /// E.g. `MTP: 1.00`.
    pub protocol: String,
    /// The storages the phone exposes. Empty while the phone is locked or not set to file
    /// transfer.
    pub storages: Vec<StorageInfo>,
    /// Whether the driver can read the properties of many files in one request.
    pub bulk_properties: bool,
}

/// A storage of the phone: the internal memory, an SD card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageInfo {
    /// WPD object id of the storage.
    pub id: String,
    /// E.g. "Internal shared storage", in the phone's language.
    pub description: String,
    pub capacity: Option<u64>,
    pub free: Option<u64>,
}

/// An object in a folder of the phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedObject {
    /// WPD object id.
    pub id: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Device wall-clock time stored as if it were UTC (see
    /// [`SourceEntry::modified`](photocoop_core::SourceEntry::modified)).
    pub modified: Option<i64>,
}

/// How file properties (name, size, date) are read when listing a folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PropsMode {
    /// One request per file.
    PerObject,
    /// One request for many files, when the driver supports it; otherwise one per file.
    #[default]
    Bulk,
}

/// How long each kind of call may take before the connection is considered stuck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// Opening the device.
    pub connect: Duration,
    /// Listing a folder, or reading the properties of a batch of files.
    pub list: Duration,
    /// Opening a file or reading one chunk of it.
    pub read: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            connect: Duration::from_secs(30),
            list: Duration::from_secs(60),
            read: Duration::from_secs(30),
        }
    }
}

/// Options for [`MtpSource::open`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtpOptions {
    pub timeouts: Timeouts,
    pub props: PropsMode,
    /// The storage to use, matched against [`StorageInfo::description`] (case-insensitive
    /// prefix). `None` picks the first one, the internal memory on every phone seen so far.
    pub storage: Option<String>,
    /// Bytes read per call when copying a file.
    pub chunk_size: usize,
}

impl Default for MtpOptions {
    fn default() -> Self {
        MtpOptions {
            timeouts: Timeouts::default(),
            props: PropsMode::default(),
            storage: None,
            chunk_size: 1 << 20,
        }
    }
}

/// Converts an OLE automation date (days since 1899-12-30, the `VT_DATE` WPD uses) to Unix
/// seconds. Zero or negative dates mean "no date".
pub(crate) fn ole_date_to_unix(days: f64) -> Option<i64> {
    const UNIX_EPOCH_IN_OLE_DAYS: f64 = 25_569.0;
    if !days.is_finite() || days <= 0.0 {
        return None;
    }
    Some(((days - UNIX_EPOCH_IN_OLE_DAYS) * 86_400.0).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ole_dates() {
        assert_eq!(ole_date_to_unix(25_569.0), Some(0));
        // 2026-08-06 14:30:12 = 1786026612 Unix seconds.
        let days = 25_569.0 + 1_786_026_612.0 / 86_400.0;
        assert_eq!(ole_date_to_unix(days), Some(1_786_026_612));
        assert_eq!(ole_date_to_unix(0.0), None);
        assert_eq!(ole_date_to_unix(-1.0), None);
        assert_eq!(ole_date_to_unix(f64::NAN), None);
    }
}
