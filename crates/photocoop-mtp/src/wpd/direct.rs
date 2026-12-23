//! MTP operations sent straight to the phone.
//!
//! WPD passes them on with its commands for vendor operations, without looking at what they do.
//! That is what reading from an offset needs, which WPD does not have, and deleting too: when WPD
//! deletes a file it tells every program, and Windows then reads the whole phone again.
//!
//! The driver keeps what it read of the phone, and does not learn of a file deleted this way. It
//! goes on listing it until the phone is unplugged: [`Device::on_the_phone`] tells what is there.

use std::collections::HashSet;

use photocoop_core::{ErrorKind, SourceError};
use windows::Win32::Devices::PortableDevices::*;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::PCWSTR;

use super::{Device, com_err, create, get_string, get_u64, wide};
use crate::hresult::mtp_response;

/// `GetObjectHandles`: storage, format (0 for all), parent.
const GET_OBJECT_HANDLES: u32 = 0x1007;
/// `GetObjectInfo`: object handle.
const GET_OBJECT_INFO: u32 = 0x1008;
/// `DeleteObject`: object handle, format (0: not used).
const DELETE_OBJECT: u32 = 0x100B;
/// For `GetObjectHandles`: every storage, and the root of a storage as the parent.
const ALL: u32 = u32::MAX;
/// The MTP answer "OK".
const RESPONSE_OK: u32 = 0x2001;
/// `FILE_READ_ACCESS`: the command only reads.
const READ_ACCESS: u32 = 1;
/// `FILE_READ_ACCESS | FILE_WRITE_ACCESS`: accepted only on a connection opened for writing.
const WRITE_ACCESS: u32 = 3;
/// Bytes asked to the driver per call, at most.
const CHUNK: u32 = 1 << 20;
/// The longest answer taken for a list of handles or for what the phone says of a file.
const MAX_ANSWER: u32 = 16 << 20;

/// What the phone says of an object.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ObjectInfo {
    pub(super) name: String,
    pub(super) is_dir: bool,
    /// `None` for a file of 4 GB or more: the phone cannot tell its size here.
    pub(super) size: Option<u32>,
}

impl Device {
    /// Deletes one file. The phone may delete a folder with all it holds: never call this on one.
    pub(crate) fn delete(&self, object_id: &str) -> Result<(), SourceError> {
        self.execute(DELETE_OBJECT, &[handle_of(object_id)?, 0], "deleting a file")
    }

    /// What the phone says now of a file: the driver may answer with what it read before.
    pub(super) fn info_now(&self, object_id: &str) -> Result<ObjectInfo, SourceError> {
        let what = "reading file properties";
        let data = self.fetch(GET_OBJECT_INFO, &[handle_of(object_id)?], None, what)?;
        object_info(&data)
            .ok_or_else(|| SourceError::new(ErrorKind::Other, "the phone's answer is not whole"))
    }

    /// Those of `ids`, the children of `parent` for the driver, that the phone still has.
    pub(crate) fn on_the_phone(&self, parent: &str, ids: Vec<String>) -> Result<Vec<String>, SourceError> {
        let what = "listing a folder";
        let (storage, folder) = match (storage_number(parent), object_handle(parent)) {
            (Some(storage), _) => (storage, ALL),
            (_, Some(folder)) => (ALL, folder),
            _ => return Ok(ids),
        };
        let data = self.fetch(GET_OBJECT_HANDLES, &[storage, 0, folder], None, what)?;
        let handles = handles(&data)
            .ok_or_else(|| SourceError::new(ErrorKind::Other, "the phone's answer is not whole"))?;
        Ok(ids.into_iter().filter(|id| object_handle(id).is_none_or(|h| handles.contains(&h))).collect())
    }

    /// Runs an operation without data.
    fn execute(&self, operation: u32, params: &[u32], what: &str) -> Result<(), SourceError> {
        let run = command(&WPD_COMMAND_MTP_EXT_EXECUTE_COMMAND_WITHOUT_DATA_PHASE, WRITE_ACCESS)?;
        set_operation(&run, operation, params, what)?;
        let answer = self.send(&run, what)?;
        check_response(&answer, what)
    }

    /// Runs an operation that reads data: all of it, or `len` bytes at most.
    pub(super) fn fetch(
        &self,
        operation: u32,
        params: &[u32],
        len: Option<u32>,
        what: &str,
    ) -> Result<Vec<u8>, SourceError> {
        let begin = command(&WPD_COMMAND_MTP_EXT_EXECUTE_COMMAND_WITH_DATA_TO_READ, READ_ACCESS)?;
        set_operation(&begin, operation, params, what)?;
        let begun = self.send(&begin, what)?;
        let context = get_string(&begun, &WPD_PROPERTY_MTP_EXT_TRANSFER_CONTEXT)
            .ok_or_else(|| SourceError::new(ErrorKind::Other, "the driver did not start the transfer"))?;

        // Less than asked when the file ends before; nothing when the phone refuses. `u32::MAX`
        // means that the phone did not say.
        let total = get_u64(&begun, &WPD_PROPERTY_MTP_EXT_TRANSFER_TOTAL_DATA_SIZE)
            .filter(|total| *total != u64::from(u32::MAX));

        // The transfer must be ended even when reading fails, or the phone waits for it.
        let len = len.unwrap_or(MAX_ANSWER);
        let expected = total.map_or(len, |total| total.min(len.into()) as u32);
        let read = self.transfer(&context, expected, total.is_some(), what);
        let ended = self.end(&context, what);
        let data = read?;
        ended?;
        Ok(data)
    }

    /// Reads the data of the transfer `context`: `len` bytes, or at most `len` when the phone
    /// did not say how many (`exact` is false).
    fn transfer(&self, context: &str, len: u32, exact: bool, what: &str) -> Result<Vec<u8>, SourceError> {
        let err = |e| com_err(e, what);
        let mut out = Vec::with_capacity(len as usize);
        // The driver wants a buffer as large as what it may read, but answers with its own.
        let buffer = vec![0u8; len.min(CHUNK) as usize];
        while out.len() < len as usize {
            let ask = (len as usize - out.len()).min(buffer.len());
            let read = command(&WPD_COMMAND_MTP_EXT_READ_DATA, READ_ACCESS)?;
            let context = wide(context);
            unsafe {
                read.SetStringValue(&WPD_PROPERTY_MTP_EXT_TRANSFER_CONTEXT, PCWSTR(context.as_ptr()))
                    .map_err(err)?;
                read.SetUnsignedIntegerValue(&WPD_PROPERTY_MTP_EXT_TRANSFER_NUM_BYTES_TO_READ, ask as u32)
                    .map_err(err)?;
                read.SetBufferValue(&WPD_PROPERTY_MTP_EXT_TRANSFER_DATA, &buffer[..ask]).map_err(err)?;
            }
            let answer = self.send(&read, what)?;
            let (mut data, mut size) = (std::ptr::null_mut::<u8>(), 0u32);
            let count = unsafe {
                answer
                    .GetBufferValue(&WPD_PROPERTY_MTP_EXT_TRANSFER_DATA, &mut data, &mut size)
                    .map_err(err)?;
                let count = answer
                    .GetUnsignedIntegerValue(&WPD_PROPERTY_MTP_EXT_TRANSFER_NUM_BYTES_READ)
                    .unwrap_or(size);
                let count = if data.is_null() { 0 } else { count.min(size).min(ask as u32) as usize };
                if count > 0 {
                    out.extend_from_slice(std::slice::from_raw_parts(data, count));
                }
                CoTaskMemFree(Some(data.cast()));
                count
            };
            if count == 0 || (!exact && count < ask) {
                break;
            }
        }
        Ok(out)
    }

    /// Ends the transfer `context` and checks what the phone answered.
    fn end(&self, context: &str, what: &str) -> Result<(), SourceError> {
        let end = command(&WPD_COMMAND_MTP_EXT_END_DATA_TRANSFER, READ_ACCESS)?;
        let context = wide(context);
        unsafe { end.SetStringValue(&WPD_PROPERTY_MTP_EXT_TRANSFER_CONTEXT, PCWSTR(context.as_ptr())) }
            .map_err(|e| com_err(e, what))?;
        let answer = self.send(&end, what)?;
        check_response(&answer, what)
    }

    /// Sends a command to the driver; its results, once it says it went well.
    fn send(
        &self,
        command: &IPortableDeviceValues,
        what: &str,
    ) -> Result<IPortableDeviceValues, SourceError> {
        let err = |e| com_err(e, what);
        let results = unsafe { self.device.SendCommand(0, command) }.map_err(err)?;
        unsafe { results.GetErrorValue(&WPD_PROPERTY_COMMON_HRESULT) }.map_err(err)?.ok().map_err(err)?;
        Ok(results)
    }
}

/// The parameters of a driver command, with its name and the access it needs. Without the access
/// Windows takes a vendor command for one that writes, and refuses it on a read-only connection.
fn command(key: &PROPERTYKEY, access: u32) -> Result<IPortableDeviceValues, SourceError> {
    let what = "preparing a command";
    let values: IPortableDeviceValues = create(&PortableDeviceValues, what)?;
    unsafe {
        values
            .SetGuidValue(&WPD_PROPERTY_COMMON_COMMAND_CATEGORY, &key.fmtid)
            .and_then(|()| values.SetUnsignedIntegerValue(&WPD_PROPERTY_COMMON_COMMAND_ID, key.pid))
            .and_then(|()| values.SetUnsignedIntegerValue(&WPD_API_OPTION_IOCTL_ACCESS, access))
    }
    .map_err(|e| com_err(e, what))?;
    Ok(values)
}

/// Adds the MTP operation to run, and its parameters, to a command.
fn set_operation(
    command: &IPortableDeviceValues,
    operation: u32,
    params: &[u32],
    what: &str,
) -> Result<(), SourceError> {
    let err = |e| com_err(e, what);
    let list: IPortableDevicePropVariantCollection = create(&PortableDevicePropVariantCollection, what)?;
    for value in params {
        unsafe { list.Add(&PROPVARIANT::from(*value)) }.map_err(err)?;
    }
    unsafe {
        command
            .SetUnsignedIntegerValue(&WPD_PROPERTY_MTP_EXT_OPERATION_CODE, operation)
            .and_then(|()| {
                command.SetIPortableDevicePropVariantCollectionValue(
                    &WPD_PROPERTY_MTP_EXT_OPERATION_PARAMS,
                    &list,
                )
            })
            .map_err(err)
    }
}

/// Checks what the phone answered to an operation.
fn check_response(answer: &IPortableDeviceValues, what: &str) -> Result<(), SourceError> {
    match unsafe { answer.GetUnsignedIntegerValue(&WPD_PROPERTY_MTP_EXT_RESPONSE_CODE) } {
        Ok(RESPONSE_OK) => Ok(()),
        Ok(code) => Err(mtp_response(code, what)),
        Err(e) => Err(com_err(e, what)),
    }
}

/// The MTP handle of a file: the driver names objects `o` and the handle in hexadecimal.
fn object_handle(object_id: &str) -> Option<u32> {
    u32::from_str_radix(object_id.strip_prefix('o')?, 16).ok()
}

/// The MTP number of a storage: the driver names storages `s` and the number in hexadecimal.
fn storage_number(object_id: &str) -> Option<u32> {
    u32::from_str_radix(object_id.strip_prefix('s')?, 16).ok()
}

pub(super) fn handle_of(object_id: &str) -> Result<u32, SourceError> {
    object_handle(object_id).ok_or_else(|| {
        SourceError::new(ErrorKind::Unsupported, "the driver names files in a way that is not known")
    })
}

/// The handles in the answer to `GetObjectHandles`: how many, then each; `None` if some miss.
fn handles(data: &[u8]) -> Option<HashSet<u32>> {
    let (count, rest) = data.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count) as usize;
    let (all, _) = rest.as_chunks::<4>();
    Some(all.get(..count)?.iter().map(|b| u32::from_le_bytes(*b)).collect())
}

/// The answer to `GetObjectInfo`: numbers at fixed places, then the name.
fn object_info(data: &[u8]) -> Option<ObjectInfo> {
    const FOLDER: u16 = 0x3001;
    let format = u16::from_le_bytes(*data.get(4..)?.first_chunk()?);
    let size = u32::from_le_bytes(*data.get(8..)?.first_chunk()?);
    // An MTP string: how many UTF-16 units, the zero at the end included, then the units.
    let (len, units) = data.get(52..)?.split_first()?;
    let (units, _) = units.get(..usize::from(*len) * 2)?.as_chunks::<2>();
    let units: Vec<u16> = units.iter().map(|b| u16::from_le_bytes(*b)).take_while(|u| *u != 0).collect();
    Some(ObjectInfo {
        name: String::from_utf16_lossy(&units),
        is_dir: format == FOLDER,
        size: (size != u32::MAX).then_some(size),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_handles() {
        assert_eq!(object_handle("o1A2B"), Some(0x1A2B));
        assert_eq!(object_handle("oFFFFFFFE"), Some(0xFFFF_FFFE));
        for other in ["s10001", "DEVICE", "o", "o123456789", "oXYZ", ""] {
            assert_eq!(object_handle(other), None, "{other}");
        }
        assert_eq!(storage_number("s10001"), Some(0x10001));
        assert_eq!(storage_number("o10001"), None);
        assert_eq!(handle_of("DEVICE").unwrap_err().kind, ErrorKind::Unsupported);
    }

    #[test]
    fn a_list_of_handles_is_taken_only_whole() {
        let bytes = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        assert_eq!(handles(&bytes(&[2, 7, 0x1A2B])), Some(HashSet::from([7, 0x1A2B])));
        assert_eq!(handles(&bytes(&[0])), Some(HashSet::new()));
        assert_eq!(handles(&bytes(&[3, 7, 8])), None);
        assert_eq!(handles(&bytes(&[2, 7, 8])[..11]), None);
        assert_eq!(handles(&[]), None);
    }

    #[test]
    fn what_the_phone_says_of_a_file() {
        let answer = |format: u16, size: u32, name: &str| {
            let mut data = vec![0u8; 52];
            data[4..6].copy_from_slice(&format.to_le_bytes());
            data[8..12].copy_from_slice(&size.to_le_bytes());
            let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
            data.push(units.len() as u8);
            data.extend(units.iter().flat_map(|u| u.to_le_bytes()));
            data.extend([0, 0, 0]);
            data
        };
        let photo = answer(0x3801, 1234, "perché.jpg");
        let info = |name: &str, is_dir, size| Some(ObjectInfo { name: name.into(), is_dir, size });
        assert_eq!(object_info(&photo), info("perché.jpg", false, Some(1234)));
        assert_eq!(object_info(&answer(0x3001, 0, "Camera")), info("Camera", true, Some(0)));
        assert_eq!(object_info(&answer(0x300B, u32::MAX, "long.mp4")), info("long.mp4", false, None));
        assert_eq!(object_info(&photo[..60]), None);
        assert_eq!(object_info(&[]), None);
    }
}
