//! The callback WPD calls while answering a bulk property request.
//!
//! Bulk requests ask the phone for the properties of many objects at once (MTP
//! `GetObjectPropList`) instead of one round trip per file. WPD answers asynchronously on its
//! own threads: the collector turns each batch into [`ListedObject`]s and signals the end.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

use windows::Win32::Devices::PortableDevices::{
    IPortableDevicePropertiesBulkCallback, IPortableDevicePropertiesBulkCallback_Impl,
    IPortableDeviceValuesCollection,
};
use windows::core::{GUID, HRESULT, Ref, implement};

use super::object_info;
use crate::ListedObject;

pub(super) type Results = Arc<Mutex<Vec<ListedObject>>>;

#[implement(IPortableDevicePropertiesBulkCallback)]
pub(super) struct Collector {
    results: Results,
    done: Mutex<Option<SyncSender<HRESULT>>>,
}

impl Collector {
    /// A callback to pass to WPD, the list it fills, and the channel that receives the final
    /// status.
    pub(super) fn create() -> (IPortableDevicePropertiesBulkCallback, Results, Receiver<HRESULT>) {
        let results: Results = Arc::default();
        let (tx, rx) = sync_channel(1);
        let callback = Collector { results: results.clone(), done: Mutex::new(Some(tx)) }.into();
        (callback, results, rx)
    }
}

impl IPortableDevicePropertiesBulkCallback_Impl for Collector_Impl {
    fn OnStart(&self, _context: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnProgress(
        &self,
        _context: *const GUID,
        results: Ref<IPortableDeviceValuesCollection>,
    ) -> windows::core::Result<()> {
        let results = results.ok()?;
        let mut count = 0u32;
        // The binding declares the out parameter `*const`, but the callee writes to it.
        unsafe { results.GetCount((&raw mut count).cast_const()) }?;
        let mut out = self.results.lock().unwrap_or_else(|p| p.into_inner());
        for i in 0..count {
            let values = unsafe { results.GetAt(i) }?;
            out.extend(object_info(&values, None));
        }
        Ok(())
    }

    fn OnEnd(&self, _context: *const GUID, status: HRESULT) -> windows::core::Result<()> {
        if let Some(tx) = self.done.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = tx.send(status);
        }
        Ok(())
    }
}
