//! Mapping Windows error codes (HRESULTs) from WPD calls to [`ErrorKind`]s.
//!
//! The list comes from the codes WPD and the MTP driver return on disconnection, standby and
//! locked phones. Codes not listed are `Other`; the M0 measurements add the ones seen in
//! practice.

use photocoop_core::{ErrorKind, SourceError};

/// HRESULTs wrapping Win32 errors have the form `0x8007xxxx`.
const fn win32(code: u32) -> u32 {
    0x8007_0000 | code
}

const E_ACCESSDENIED: u32 = win32(5);
const E_NOTIMPL: u32 = 0x8000_4001;
const E_ABORT: u32 = 0x8000_4004;
/// The MTP driver passes on the phone's MTP response codes as `0x8004_xxxx`: seen with
/// `0x8004_2009` (Invalid_ObjectHandle) when reading a file just deleted.
const fn mtp(response: u32) -> u32 {
    0x8004_0000 | response
}

const E_WPD_DEVICE_NOT_OPEN: u32 = 0x802A_0002;
const E_WPD_DEVICE_IS_HUNG: u32 = 0x802A_0006;

/// The error for an MTP response code other than "OK", as the driver reports them.
pub fn mtp_response(code: u32, what: &str) -> SourceError {
    let hresult = mtp(code & 0xFFFF) as i32;
    SourceError::new(classify(hresult), format!("{what}: the phone refused")).with_code(hresult)
}

/// Classifies an HRESULT.
pub fn classify(hresult: i32) -> ErrorKind {
    match hresult as u32 {
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_NOT_FOUND
        c if c == win32(2) || c == win32(3) || c == win32(1168) => ErrorKind::NotFound,
        // MTP Invalid_ObjectHandle: the file is no longer there.
        c if c == mtp(0x2009) => ErrorKind::NotFound,
        E_ACCESSDENIED => ErrorKind::AccessDenied,
        // MTP Object_WriteProtected, Store_Read_Only, Access_Denied
        c if c == mtp(0x200D) || c == mtp(0x200E) || c == mtp(0x200F) => ErrorKind::AccessDenied,
        // MTP Device_Busy
        c if c == mtp(0x2019) => ErrorKind::Busy,
        // ERROR_NOT_READY, ERROR_GEN_FAILURE ("device not functioning"), ERROR_DEV_NOT_EXIST,
        // ERROR_NO_SUCH_DEVICE, ERROR_IO_DEVICE, ERROR_DEVICE_NOT_CONNECTED, ERROR_DEVICE_REMOVED
        c if [21, 31, 55, 433, 1117, 1167, 1617].iter().any(|&w| c == win32(w)) => ErrorKind::Disconnected,
        E_WPD_DEVICE_NOT_OPEN => ErrorKind::Disconnected,
        // ERROR_SEM_TIMEOUT, ERROR_TIMEOUT
        c if c == win32(121) || c == win32(1460) => ErrorKind::Timeout,
        E_WPD_DEVICE_IS_HUNG => ErrorKind::Timeout,
        // ERROR_BUSY
        c if c == win32(170) => ErrorKind::Busy,
        // ERROR_CANCELLED
        c if c == win32(1223) => ErrorKind::Cancelled,
        E_ABORT => ErrorKind::Cancelled,
        // ERROR_NOT_SUPPORTED
        c if c == win32(50) => ErrorKind::Unsupported,
        // MTP Operation_Not_Supported
        c if c == mtp(0x2005) => ErrorKind::Unsupported,
        E_NOTIMPL => ErrorKind::Unsupported,
        _ => ErrorKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(code: u32) -> i32 {
        code as i32
    }

    #[test]
    fn disconnection_codes() {
        for code in
            [0x8007_001F, 0x8007_0015, 0x8007_048F, 0x8007_01B1, 0x8007_045D, 0x8007_0651, 0x802A_0002]
        {
            assert_eq!(classify(h(code)), ErrorKind::Disconnected, "0x{code:08X}");
        }
    }

    #[test]
    fn timeout_codes() {
        for code in [0x8007_0079, 0x8007_05B4, 0x802A_0006] {
            assert_eq!(classify(h(code)), ErrorKind::Timeout, "0x{code:08X}");
        }
    }

    #[test]
    fn other_codes() {
        assert_eq!(classify(h(0x8007_0005)), ErrorKind::AccessDenied);
        assert_eq!(classify(h(0x8007_0002)), ErrorKind::NotFound);
        assert_eq!(classify(h(0x8007_0490)), ErrorKind::NotFound);
        assert_eq!(classify(h(0x8004_2009)), ErrorKind::NotFound);
        assert_eq!(classify(h(0x8004_200F)), ErrorKind::AccessDenied);
        assert_eq!(classify(h(0x8004_2019)), ErrorKind::Busy);
        assert_eq!(classify(h(0x8004_2002)), ErrorKind::Other);
        assert_eq!(classify(h(0x8007_00AA)), ErrorKind::Busy);
        assert_eq!(classify(h(0x8007_04C7)), ErrorKind::Cancelled);
        assert_eq!(classify(h(0x8000_4001)), ErrorKind::Unsupported);
        assert_eq!(classify(h(0x8004_2005)), ErrorKind::Unsupported);
        assert_eq!(classify(h(0x8000_4005)), ErrorKind::Other);
        assert_eq!(classify(0), ErrorKind::Other);
    }
}
