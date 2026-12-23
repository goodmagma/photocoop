//! Windows Portable Devices: thin, synchronous wrappers over the COM calls PhotoCoop needs.
//!
//! Everything here runs on one worker thread (see `worker.rs`): COM objects are created, used
//! and released on the thread that owns the [`Device`].

mod bulk;
mod pieces;

use std::collections::HashMap;
use std::iter::once;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use photocoop_core::{ErrorKind, SourceError};
use windows::Win32::Devices::PortableDevices::*;
use windows::Win32::Foundation::{PROPERTYKEY, S_FALSE, S_OK};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemAlloc,
    CoTaskMemFree, CoUninitialize, IStream, STGM_READ,
};
use windows::Win32::System::Variant::{VT_DATE, VT_ERROR, VT_LPWSTR};
use windows::core::{GUID, HRESULT, Interface, PCWSTR, PWSTR, w};

use crate::hresult::classify;
use crate::{DeviceDetails, DeviceInfo, ListedObject, PropsMode, StorageInfo, ole_date_to_unix};

/// `GENERIC_READ`: the phone is opened read-only.
const GENERIC_READ: u32 = 0x8000_0000;
/// `GENERIC_WRITE`: added only for the connection that frees space ([`Device::open_for_writing`]).
const GENERIC_WRITE: u32 = 0x4000_0000;
/// `SECURITY_IMPERSONATION`, as the WPD samples pass it.
const SECURITY_IMPERSONATION: u32 = 0x0002_0000;

/// Turns a COM error into a [`SourceError`], keeping the HRESULT.
pub(crate) fn com_err(err: windows::core::Error, what: &str) -> SourceError {
    let code = err.code().0;
    let message = err.message();
    let message = if message.is_empty() { what.to_string() } else { format!("{what}: {message}") };
    SourceError::new(classify(code), message).with_code(code)
}

/// COM initialised (multithreaded) for the current thread until dropped.
pub(crate) struct Com(());

impl Com {
    pub(crate) fn init() -> Result<Com, SourceError> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| com_err(e, "initialising COM"))?;
        Ok(Com(()))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

/// Reads a string allocated by COM and frees it.
unsafe fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

/// A `VT_LPWSTR` PROPVARIANT whose string is allocated with `CoTaskMemAlloc`, as
/// `PropVariantClear` expects. The caller must clear it.
fn string_propvariant(s: &str) -> Result<PROPVARIANT, SourceError> {
    let units = wide(s);
    let bytes = units.len() * size_of::<u16>();
    let buf = unsafe { CoTaskMemAlloc(bytes) }.cast::<u16>();
    if buf.is_null() {
        return Err(SourceError::new(ErrorKind::Other, "out of memory"));
    }
    unsafe { std::ptr::copy_nonoverlapping(units.as_ptr(), buf, units.len()) };
    let mut value = PROPVARIANT::default();
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_LPWSTR;
        inner.Anonymous.pwszVal = PWSTR(buf);
    }
    Ok(value)
}

/// The first of the results of a deletion, one for each object asked for.
fn first_result(results: &IPortableDevicePropVariantCollection) -> Option<HRESULT> {
    let mut value = PROPVARIANT::default();
    // Written by the call, although the wrapper takes it as a constant.
    unsafe { results.GetAt(0, &raw mut value) }.ok()?;
    let result = unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt == VT_ERROR { Some(HRESULT(inner.Anonymous.scode)) } else { None }
    };
    let _ = unsafe { PropVariantClear(&mut value) };
    result
}

/// Whether a file was deleted, from the answer to the deletion and the result of that file.
fn deleted(answer: HRESULT, result: Option<HRESULT>) -> Result<(), SourceError> {
    match result.filter(|r| r.is_err()).unwrap_or(answer) {
        S_OK => Ok(()),
        failed if failed.is_err() => Err(com_err(failed.into(), "deleting a file")),
        _ => Err(SourceError::new(ErrorKind::Other, "the phone did not delete the file")),
    }
}

fn create<T: Interface>(clsid: &GUID, what: &str) -> Result<T, SourceError> {
    unsafe { CoCreateInstance(clsid, None, CLSCTX_INPROC_SERVER) }.map_err(|e| com_err(e, what))
}

fn key_collection(keys: &[PROPERTYKEY]) -> Result<IPortableDeviceKeyCollection, SourceError> {
    let collection: IPortableDeviceKeyCollection =
        create(&PortableDeviceKeyCollection, "creating a key list")?;
    for key in keys {
        unsafe { collection.Add(key) }.map_err(|e| com_err(e, "creating a key list"))?;
    }
    Ok(collection)
}

fn get_string(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<String> {
    unsafe { values.GetStringValue(key) }.ok().map(|p| unsafe { take_pwstr(p) })
}

fn get_u64(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<u64> {
    unsafe { values.GetUnsignedLargeIntegerValue(key) }
        .ok()
        .or_else(|| unsafe { values.GetUnsignedIntegerValue(key) }.ok().map(u64::from))
}

fn get_guid(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<GUID> {
    unsafe { values.GetGuidValue(key) }.ok()
}

fn get_date(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<i64> {
    let mut value = unsafe { values.GetValue(key) }.ok()?;
    let result = unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt == VT_DATE { ole_date_to_unix(inner.Anonymous.date) } else { None }
    };
    let _ = unsafe { PropVariantClear(&mut value) };
    result
}

/// The properties read for every object when listing a folder.
const OBJECT_KEYS: [PROPERTYKEY; 6] = [
    WPD_OBJECT_ID,
    WPD_OBJECT_ORIGINAL_FILE_NAME,
    WPD_OBJECT_NAME,
    WPD_OBJECT_CONTENT_TYPE,
    WPD_OBJECT_SIZE,
    WPD_OBJECT_DATE_MODIFIED,
];

/// Builds a [`ListedObject`] from the values WPD returned for it.
fn object_info(values: &IPortableDeviceValues, id: Option<&str>) -> Option<ListedObject> {
    let id = id.map(str::to_string).or_else(|| get_string(values, &WPD_OBJECT_ID))?;
    let name = get_string(values, &WPD_OBJECT_ORIGINAL_FILE_NAME)
        .filter(|n| !n.is_empty())
        .or_else(|| get_string(values, &WPD_OBJECT_NAME))
        .unwrap_or_else(|| id.clone());
    let content_type = get_guid(values, &WPD_OBJECT_CONTENT_TYPE);
    let is_dir = content_type == Some(WPD_CONTENT_TYPE_FOLDER)
        || content_type == Some(WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT);
    Some(ListedObject {
        name,
        is_dir,
        size: if is_dir { 0 } else { get_u64(values, &WPD_OBJECT_SIZE).unwrap_or(0) },
        modified: get_date(values, &WPD_OBJECT_DATE_MODIFIED),
        id,
    })
}

/// Reads a string from the device manager, which uses caller-allocated buffers.
fn manager_string(f: impl Fn(PWSTR, *mut u32) -> windows::core::Result<()>) -> String {
    let mut len = 0u32;
    if f(PWSTR::null(), &mut len).is_err() || len == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize];
    if f(PWSTR(buf.as_mut_ptr()), &mut len).is_err() {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Lists the portable devices currently connected. COM must be initialised on this thread.
pub(crate) fn list_devices() -> Result<Vec<DeviceInfo>, SourceError> {
    let manager: IPortableDeviceManager = create(&PortableDeviceManager, "opening the device manager")?;
    let err = |e| com_err(e, "listing devices");
    unsafe { manager.RefreshDeviceList() }.map_err(err)?;
    let mut count = 0u32;
    unsafe { manager.GetDevices(std::ptr::null_mut(), &mut count) }.map_err(err)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut ids = vec![PWSTR::null(); count as usize];
    unsafe { manager.GetDevices(ids.as_mut_ptr(), &mut count) }.map_err(err)?;

    let mut devices = Vec::new();
    for raw in ids.into_iter().take(count as usize) {
        let pnp_id = unsafe { take_pwstr(raw) };
        let id = wide(&pnp_id);
        let id = PCWSTR(id.as_ptr());
        devices.push(DeviceInfo {
            friendly_name: manager_string(|b, l| unsafe { manager.GetDeviceFriendlyName(id, b, l) }),
            manufacturer: manager_string(|b, l| unsafe { manager.GetDeviceManufacturer(id, b, l) }),
            description: manager_string(|b, l| unsafe { manager.GetDeviceDescription(id, b, l) }),
            pnp_id,
        });
    }
    Ok(devices)
}

/// An open device. Lives on its worker thread.
pub(crate) struct Device {
    device: IPortableDevice,
    content: IPortableDeviceContent,
    properties: IPortableDeviceProperties,
    resources: IPortableDeviceResources,
    bulk: Option<IPortableDevicePropertiesBulk>,
    object_keys: IPortableDeviceKeyCollection,
    streams: HashMap<u64, IStream>,
    next_stream: u64,
    // Declared last: COM is uninitialised after every object above has been released.
    _com: Com,
}

impl Device {
    /// Initialises COM on the current thread and opens the device read-only.
    pub(crate) fn open(pnp_id: &str) -> Result<Device, SourceError> {
        Device::open_with(pnp_id, GENERIC_READ)
    }

    /// Opens the device for reading and writing, to delete files that are safe in the
    /// archive. Nothing else opens it this way.
    pub(crate) fn open_for_writing(pnp_id: &str) -> Result<Device, SourceError> {
        Device::open_with(pnp_id, GENERIC_READ | GENERIC_WRITE)
    }

    fn open_with(pnp_id: &str, access: u32) -> Result<Device, SourceError> {
        let com = Com::init()?;
        let client: IPortableDeviceValues = create(&PortableDeviceValues, "preparing the connection")?;
        let err = |e| com_err(e, "preparing the connection");
        unsafe {
            client.SetStringValue(&WPD_CLIENT_NAME, w!("PhotoCoop")).map_err(err)?;
            client.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 0).map_err(err)?;
            client.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 0).map_err(err)?;
            client.SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 1).map_err(err)?;
            client
                .SetUnsignedIntegerValue(&WPD_CLIENT_SECURITY_QUALITY_OF_SERVICE, SECURITY_IMPERSONATION)
                .map_err(err)?;
            client.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, access).map_err(err)?;
        }

        let device: IPortableDevice = create(&PortableDeviceFTM, "creating the device object")?;
        let id = wide(pnp_id);
        unsafe { device.Open(PCWSTR(id.as_ptr()), &client) }.map_err(|e| com_err(e, "opening the phone"))?;

        let err = |e| com_err(e, "opening the phone's content");
        let content = unsafe { device.Content() }.map_err(err)?;
        let properties = unsafe { content.Properties() }.map_err(err)?;
        let resources = unsafe { content.Transfer() }.map_err(err)?;
        let bulk = properties.cast::<IPortableDevicePropertiesBulk>().ok();
        Ok(Device {
            device,
            content,
            properties,
            resources,
            bulk,
            object_keys: key_collection(&OBJECT_KEYS)?,
            streams: HashMap::new(),
            next_stream: 0,
            _com: com,
        })
    }

    fn get_values(
        &self,
        object_id: &str,
        keys: &IPortableDeviceKeyCollection,
    ) -> windows::core::Result<IPortableDeviceValues> {
        let id = wide(object_id);
        unsafe { self.properties.GetValues(PCWSTR(id.as_ptr()), keys) }
    }

    /// The device's own properties and its storages.
    pub(crate) fn details(&self) -> Result<DeviceDetails, SourceError> {
        let keys = key_collection(&[
            WPD_DEVICE_FRIENDLY_NAME,
            WPD_DEVICE_MANUFACTURER,
            WPD_DEVICE_MODEL,
            WPD_DEVICE_SERIAL_NUMBER,
            WPD_DEVICE_PROTOCOL,
        ])?;
        let values =
            self.get_values("DEVICE", &keys).map_err(|e| com_err(e, "reading the device properties"))?;
        let text = |key| get_string(&values, key).unwrap_or_default();
        Ok(DeviceDetails {
            friendly_name: text(&WPD_DEVICE_FRIENDLY_NAME),
            manufacturer: text(&WPD_DEVICE_MANUFACTURER),
            model: text(&WPD_DEVICE_MODEL),
            serial: text(&WPD_DEVICE_SERIAL_NUMBER),
            protocol: text(&WPD_DEVICE_PROTOCOL),
            storages: self.storages()?,
            bulk_properties: self.bulk.is_some(),
        })
    }

    fn storages(&self) -> Result<Vec<StorageInfo>, SourceError> {
        let keys = key_collection(&[
            WPD_FUNCTIONAL_OBJECT_CATEGORY,
            WPD_STORAGE_DESCRIPTION,
            WPD_OBJECT_NAME,
            WPD_STORAGE_CAPACITY,
            WPD_STORAGE_FREE_SPACE_IN_BYTES,
        ])?;
        let mut storages = Vec::new();
        for id in self.child_ids("DEVICE")? {
            let values = self.get_values(&id, &keys).map_err(|e| com_err(e, "reading the storages"))?;
            if get_guid(&values, &WPD_FUNCTIONAL_OBJECT_CATEGORY) != Some(WPD_FUNCTIONAL_CATEGORY_STORAGE) {
                continue;
            }
            storages.push(StorageInfo {
                description: get_string(&values, &WPD_STORAGE_DESCRIPTION)
                    .filter(|d| !d.is_empty())
                    .or_else(|| get_string(&values, &WPD_OBJECT_NAME))
                    .unwrap_or_else(|| id.clone()),
                capacity: get_u64(&values, &WPD_STORAGE_CAPACITY),
                free: get_u64(&values, &WPD_STORAGE_FREE_SPACE_IN_BYTES),
                id,
            });
        }
        Ok(storages)
    }

    /// The object ids of the children of `parent`.
    pub(crate) fn child_ids(&self, parent: &str) -> Result<Vec<String>, SourceError> {
        let parent = wide(parent);
        let objects =
            unsafe { self.content.EnumObjects(0, PCWSTR(parent.as_ptr()), None::<&IPortableDeviceValues>) }
                .map_err(|e| com_err(e, "listing a folder"))?;
        let mut ids = Vec::new();
        loop {
            let mut batch = [PWSTR::null(); 128];
            let mut fetched = 0u32;
            let hr = unsafe { objects.Next(&mut batch, &mut fetched) };
            for raw in &batch[..fetched as usize] {
                ids.push(unsafe { take_pwstr(*raw) });
            }
            hr.ok().map_err(|e| com_err(e, "listing a folder"))?;
            if hr == S_FALSE || fetched == 0 {
                return Ok(ids);
            }
        }
    }

    /// Name, kind, size and date of the objects `ids`. Objects that vanished meanwhile are
    /// left out.
    pub(crate) fn infos(
        &self,
        ids: &[String],
        mode: PropsMode,
        timeout: Duration,
    ) -> Result<Vec<ListedObject>, SourceError> {
        match (&self.bulk, mode) {
            (Some(bulk), PropsMode::Bulk) => self.infos_bulk(bulk, ids, timeout),
            _ => self.infos_per_object(ids),
        }
    }

    fn infos_per_object(&self, ids: &[String]) -> Result<Vec<ListedObject>, SourceError> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            match self.get_values(id, &self.object_keys) {
                Ok(values) => out.extend(object_info(&values, Some(id))),
                Err(e) if classify(e.code().0) == ErrorKind::NotFound => {}
                Err(e) => return Err(com_err(e, "reading file properties")),
            }
        }
        Ok(out)
    }

    fn infos_bulk(
        &self,
        bulk: &IPortableDevicePropertiesBulk,
        ids: &[String],
        timeout: Duration,
    ) -> Result<Vec<ListedObject>, SourceError> {
        let err = |e| com_err(e, "reading file properties");
        let collection: IPortableDevicePropVariantCollection =
            create(&PortableDevicePropVariantCollection, "creating an object list")?;
        for id in ids {
            let mut value = string_propvariant(id)?;
            // The string must come from the COM allocator: `Add` may take it over and clear
            // `value` (a Rust-owned buffer here was freed twice). Clearing afterwards is right
            // either way: it frees our copy, or does nothing if `Add` already cleared it.
            let added = unsafe { collection.Add(&value) };
            let _ = unsafe { PropVariantClear(&mut value) };
            added.map_err(err)?;
        }

        let (callback, results, done) = bulk::Collector::create();
        let context = unsafe { bulk.QueueGetValuesByObjectList(&collection, &self.object_keys, &callback) }
            .map_err(err)?;
        unsafe { bulk.Start(&context) }.map_err(err)?;
        match done.recv_timeout(timeout) {
            Ok(hr) => hr.ok().map_err(err)?,
            Err(RecvTimeoutError::Timeout) => {
                let _ = unsafe { bulk.Cancel(&context) };
                return Err(SourceError::new(
                    ErrorKind::Timeout,
                    format!("reading file properties took longer than {}s", timeout.as_secs()),
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(SourceError::new(ErrorKind::Other, "the bulk request ended without a result"));
            }
        }
        let collected = std::mem::take(&mut *results.lock().unwrap_or_else(|p| p.into_inner()));
        Ok(collected)
    }

    /// Name, kind, size and date of one object, read from the phone now.
    pub(crate) fn object(&self, object_id: &str) -> Result<ListedObject, SourceError> {
        let values = self
            .get_values(object_id, &self.object_keys)
            .map_err(|e| com_err(e, "reading file properties"))?;
        object_info(&values, Some(object_id))
            .ok_or_else(|| SourceError::new(ErrorKind::Other, "the phone returned no properties"))
    }

    /// Deletes one file, not a folder. WPD reports a file it could not delete as `S_FALSE`, with
    /// the reason in a list of results.
    ///
    /// The phone is not asked for the file afterwards. Deletions were checked that way, and the
    /// phone tested stopped answering after them; it does not when Windows Explorer deletes.
    pub(crate) fn delete(&self, object_id: &str) -> Result<(), SourceError> {
        let ids: IPortableDevicePropVariantCollection =
            create(&PortableDevicePropVariantCollection, "preparing the deletion")?;
        let mut value = string_propvariant(object_id)?;
        let added = unsafe { ids.Add(&value) };
        let _ = unsafe { PropVariantClear(&mut value) };
        added.map_err(|e| com_err(e, "preparing the deletion"))?;
        let mut results: Option<IPortableDevicePropVariantCollection> = None;
        // Called through the table of the interface: the wrapper does not tell `S_FALSE` from `S_OK`.
        let answer = unsafe {
            (Interface::vtable(&self.content).Delete)(
                self.content.as_raw(),
                PORTABLE_DEVICE_DELETE_NO_RECURSION.0 as u32,
                ids.as_raw(),
                (&raw mut results).cast(),
            )
        };
        deleted(answer, results.as_ref().and_then(first_result))
    }

    /// Opens a file for reading; returns a stream handle and the driver's optimal buffer size.
    pub(crate) fn open_stream(&mut self, object_id: &str) -> Result<(u64, u32), SourceError> {
        let id = wide(object_id);
        let mut optimal = 0u32;
        let mut stream: Option<IStream> = None;
        unsafe {
            self.resources.GetStream(
                PCWSTR(id.as_ptr()),
                &WPD_RESOURCE_DEFAULT,
                STGM_READ.0,
                &mut optimal,
                &mut stream,
            )
        }
        .map_err(|e| com_err(e, "opening a file"))?;
        let stream =
            stream.ok_or_else(|| SourceError::new(ErrorKind::Other, "the phone returned no stream"))?;
        let handle = self.next_stream;
        self.next_stream += 1;
        self.streams.insert(handle, stream);
        Ok((handle, optimal))
    }

    /// Reads up to `max` bytes; fewer only at the end of the file.
    pub(crate) fn read(&mut self, handle: u64, max: usize) -> Result<Vec<u8>, SourceError> {
        let stream = self
            .streams
            .get(&handle)
            .ok_or_else(|| SourceError::new(ErrorKind::Other, "reading a file that is not open"))?;
        let mut buf = vec![0u8; max];
        let mut filled = 0usize;
        while filled < max {
            let mut n = 0u32;
            let want = u32::try_from(max - filled).unwrap_or(u32::MAX);
            let hr = unsafe { stream.Read(buf[filled..].as_mut_ptr().cast(), want, Some(&mut n)) };
            hr.ok().map_err(|e| com_err(e, "reading from the phone"))?;
            filled += n as usize;
            if n == 0 || hr == S_FALSE {
                break;
            }
        }
        buf.truncate(filled);
        Ok(buf)
    }

    pub(crate) fn close_stream(&mut self, handle: u64) {
        self.streams.remove(&handle);
    }

    /// Reads the thumbnail the phone keeps for a photo or a video, usually a small JPEG.
    pub(crate) fn thumbnail(&mut self, object_id: &str) -> Result<Vec<u8>, SourceError> {
        /// Thumbnails are a few tens of KB: anything larger is not one.
        const MAX: usize = 4 * 1024 * 1024;
        let id = wide(object_id);
        let mut optimal = 0u32;
        let mut stream: Option<IStream> = None;
        unsafe {
            self.resources.GetStream(
                PCWSTR(id.as_ptr()),
                &WPD_RESOURCE_THUMBNAIL,
                STGM_READ.0,
                &mut optimal,
                &mut stream,
            )
        }
        .map_err(|e| com_err(e, "opening a thumbnail"))?;
        let stream =
            stream.ok_or_else(|| SourceError::new(ErrorKind::Other, "the phone returned no thumbnail"))?;
        let mut out = Vec::new();
        let mut buf = vec![0u8; (optimal as usize).clamp(16 * 1024, 256 * 1024)];
        loop {
            let mut n = 0u32;
            let hr = unsafe { stream.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n)) };
            hr.ok().map_err(|e| com_err(e, "reading a thumbnail"))?;
            out.extend_from_slice(&buf[..n as usize]);
            if n == 0 || hr == S_FALSE {
                break;
            }
            if out.len() > MAX {
                return Err(SourceError::new(ErrorKind::Other, "the thumbnail is too large"));
            }
        }
        Ok(out)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.streams.clear();
        let _ = unsafe { self.device.Close() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deletion_is_told_from_its_answer_and_its_result() {
        let kind = |answer, result| deleted(answer, result).err().map(|e| e.kind);
        let gone = HRESULT(0x8004_2009_u32 as i32);
        let refused = HRESULT(0x8007_0005_u32 as i32);
        assert_eq!(kind(S_OK, None), None);
        assert_eq!(kind(S_OK, Some(S_OK)), None);
        // Not deleted: `S_FALSE`, with the reason in the results, or without.
        assert_eq!(kind(S_FALSE, Some(gone)), Some(ErrorKind::NotFound));
        assert_eq!(kind(S_FALSE, Some(refused)), Some(ErrorKind::AccessDenied));
        assert_eq!(kind(S_FALSE, None), Some(ErrorKind::Other));
        assert_eq!(kind(S_OK, Some(refused)), Some(ErrorKind::AccessDenied));
        assert_eq!(kind(refused, None), Some(ErrorKind::AccessDenied));
    }

    /// The results as Windows gives them. Does nothing on a Windows without the media features.
    #[test]
    fn the_result_of_a_file_is_read() {
        let _com = Com::init().unwrap();
        let Ok(results) =
            create::<IPortableDevicePropVariantCollection>(&PortableDevicePropVariantCollection, "a list")
        else {
            return;
        };
        assert_eq!(first_result(&results), None);
        let mut value = PROPVARIANT::default();
        unsafe {
            let inner = &mut *value.Anonymous.Anonymous;
            inner.vt = VT_ERROR;
            inner.Anonymous.scode = 0x8004_2009_u32 as i32;
            results.Add(&value).unwrap();
        }
        assert_eq!(first_result(&results), Some(HRESULT(0x8004_2009_u32 as i32)));
    }
}
