//! Reading a piece of a file from any offset.
//!
//! The stream WPD gives for a file starts from the beginning, and on many phones cannot jump
//! ahead. Android phones have an MTP operation that reads from an offset: WPD passes it on to
//! the phone with its commands for vendor operations. The MTP driver accepts those that read on
//! a read-only connection.

use photocoop_core::{ErrorKind, SourceError};
use windows::Win32::Devices::PortableDevices::*;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::PCWSTR;

use super::{Device, com_err, create, get_string, get_u64, wide};
use crate::hresult::mtp_response;

/// Android's `GetPartialObject64`: object handle, offset (low and high half), length.
const GET_PARTIAL_OBJECT_64: u32 = 0x95C1;
/// The MTP answer "OK".
const RESPONSE_OK: u32 = 0x2001;
/// `FILE_READ_ACCESS`: the command only reads.
const READ_ACCESS: u32 = 1;
/// Bytes asked to the driver per call, at most.
const CHUNK: u32 = 1 << 20;

impl Device {
    /// Reads up to `len` bytes of a file from `offset`; fewer only at the end of the file.
    pub(crate) fn read_at(&mut self, object_id: &str, offset: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        let handle = object_handle(object_id).ok_or_else(|| {
            SourceError::new(ErrorKind::Unsupported, "the driver names files in a way that is not known")
        })?;
        let what = "reading a piece of a file";
        let err = |e| com_err(e, what);

        let begin = command(&WPD_COMMAND_MTP_EXT_EXECUTE_COMMAND_WITH_DATA_TO_READ)?;
        let params: IPortableDevicePropVariantCollection =
            create(&PortableDevicePropVariantCollection, what)?;
        for value in [handle, offset as u32, (offset >> 32) as u32, len] {
            unsafe { params.Add(&PROPVARIANT::from(value)) }.map_err(err)?;
        }
        unsafe {
            begin
                .SetUnsignedIntegerValue(&WPD_PROPERTY_MTP_EXT_OPERATION_CODE, GET_PARTIAL_OBJECT_64)
                .map_err(err)?;
            begin
                .SetIPortableDevicePropVariantCollectionValue(&WPD_PROPERTY_MTP_EXT_OPERATION_PARAMS, &params)
                .map_err(err)?;
        }
        let begun = self.send(&begin, what)?;
        let context = get_string(&begun, &WPD_PROPERTY_MTP_EXT_TRANSFER_CONTEXT)
            .ok_or_else(|| SourceError::new(ErrorKind::Other, "the driver did not start the transfer"))?;

        // Less than asked when the file ends before; nothing when the phone refuses. `u32::MAX`
        // means that the phone did not say.
        let total = get_u64(&begun, &WPD_PROPERTY_MTP_EXT_TRANSFER_TOTAL_DATA_SIZE)
            .filter(|total| *total != u64::from(u32::MAX));

        // The transfer must be ended even when reading fails, or the phone waits for it.
        let expected = total.map_or(len, |total| total.min(len.into()) as u32);
        let read = self.transfer(&context, expected, total.is_some());
        let ended = self.end(&context);
        let data = read?;
        ended?;
        Ok(data)
    }

    /// Reads the data of the transfer `context`: `len` bytes, or at most `len` when the phone
    /// did not say how many (`exact` is false).
    fn transfer(&self, context: &str, len: u32, exact: bool) -> Result<Vec<u8>, SourceError> {
        let what = "reading a piece of a file";
        let err = |e| com_err(e, what);
        let mut out = Vec::with_capacity(len as usize);
        // The driver wants a buffer as large as what it may read, but answers with its own.
        let buffer = vec![0u8; len.min(CHUNK) as usize];
        while out.len() < len as usize {
            let ask = (len as usize - out.len()).min(buffer.len());
            let read = command(&WPD_COMMAND_MTP_EXT_READ_DATA)?;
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
    fn end(&self, context: &str) -> Result<(), SourceError> {
        let what = "reading a piece of a file";
        let end = command(&WPD_COMMAND_MTP_EXT_END_DATA_TRANSFER)?;
        let context = wide(context);
        unsafe { end.SetStringValue(&WPD_PROPERTY_MTP_EXT_TRANSFER_CONTEXT, PCWSTR(context.as_ptr())) }
            .map_err(|e| com_err(e, what))?;
        let answer = self.send(&end, what)?;
        match unsafe { answer.GetUnsignedIntegerValue(&WPD_PROPERTY_MTP_EXT_RESPONSE_CODE) } {
            Ok(RESPONSE_OK) => Ok(()),
            Ok(code) => Err(mtp_response(code, what)),
            Err(e) => Err(com_err(e, what)),
        }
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

/// The parameters of a driver command that only reads, with only its name. Without the access
/// Windows takes a vendor command for one that writes, and refuses it on a read-only connection.
fn command(key: &PROPERTYKEY) -> Result<IPortableDeviceValues, SourceError> {
    let what = "preparing a command";
    let values: IPortableDeviceValues = create(&PortableDeviceValues, what)?;
    unsafe {
        values
            .SetGuidValue(&WPD_PROPERTY_COMMON_COMMAND_CATEGORY, &key.fmtid)
            .and_then(|()| values.SetUnsignedIntegerValue(&WPD_PROPERTY_COMMON_COMMAND_ID, key.pid))
            .and_then(|()| values.SetUnsignedIntegerValue(&WPD_API_OPTION_IOCTL_ACCESS, READ_ACCESS))
    }
    .map_err(|e| com_err(e, what))?;
    Ok(values)
}

/// The MTP handle of a file: the driver names objects `o` and the handle in hexadecimal.
fn object_handle(object_id: &str) -> Option<u32> {
    u32::from_str_radix(object_id.strip_prefix('o')?, 16).ok()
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
    }
}
