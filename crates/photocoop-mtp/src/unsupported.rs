//! Placeholder for platforms without an MTP backend yet (Linux and macOS use libmtp from M5).

use std::convert::Infallible;
use std::io::Read;
use std::time::Duration;

use photocoop_core::scan::ScanRules;
use photocoop_core::walk::WalkStats;
use photocoop_core::{ErrorKind, Source, SourceEntry, SourceError};

use crate::{DeviceDetails, DeviceInfo, ListProgress, ListedObject, MtpOptions, StorageInfo};

fn unsupported() -> SourceError {
    SourceError::new(ErrorKind::Unsupported, "MTP is supported only on Windows for now")
}

pub fn list_devices(_timeout: Duration) -> Result<Vec<DeviceInfo>, SourceError> {
    Err(unsupported())
}

/// Cannot be built on this platform: [`MtpSource::open`] always fails.
pub struct MtpSource {
    never: Infallible,
}

impl MtpSource {
    pub fn open(_pnp_id: &str, _options: MtpOptions) -> Result<MtpSource, SourceError> {
        Err(unsupported())
    }

    pub fn details(&self) -> &DeviceDetails {
        match self.never {}
    }

    pub fn storage(&self) -> StorageInfo {
        match self.never {}
    }

    pub fn reconnect(&self, _wait: Duration) -> Result<(), SourceError> {
        match self.never {}
    }

    pub fn set_list_progress(&self, _progress: Option<ListProgress>) {}

    pub fn list(&self, _path: &str) -> Result<Vec<ListedObject>, SourceError> {
        match self.never {}
    }

    pub fn thumbnail(&self, _entry: &SourceEntry) -> Result<Vec<u8>, SourceError> {
        match self.never {}
    }

    pub fn read_at(&self, _entry: &SourceEntry, _offset: u64, _len: usize) -> Result<Vec<u8>, SourceError> {
        match self.never {}
    }
}

impl Source for MtpSource {
    fn id(&self) -> &str {
        match self.never {}
    }

    fn label(&self) -> &str {
        match self.never {}
    }

    fn walk(
        &self,
        _root: &str,
        _rules: &ScanRules,
        _visit: &mut dyn FnMut(SourceEntry),
    ) -> Result<WalkStats, SourceError> {
        match self.never {}
    }

    fn open(&self, _entry: &SourceEntry) -> Result<Box<dyn Read + Send + '_>, SourceError> {
        match self.never {}
    }
}
