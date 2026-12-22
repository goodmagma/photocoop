//! The few things the standard library does not offer: the local time zone, the free space of
//! a disk, the other disks, hidden files, whether two paths name the same file, whether the
//! computer runs on its battery.
//!
//! Windows uses its own API; Linux and macOS use the C library (`localtime_r`, `statvfs`).
//! Files are hidden only on Windows: elsewhere a name starting with a dot hides them.

use std::io;
use std::path::{Path, PathBuf};

/// The offset of the computer's time zone from UTC, in seconds, at the instant `utc` (Unix
/// seconds). Accounts for daylight saving time as it applies at that instant.
pub fn local_offset_at(utc: i64) -> i32 {
    imp::local_offset_at(utc)
}

/// Now, as the local wall-clock time in seconds since 1970 as if it were UTC: the way the dates
/// of photos are kept.
pub fn wall_now() -> i64 {
    let utc = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    utc + i64::from(local_offset_at(utc))
}

/// The bytes available to the user on the disk that holds `path`. `path` does not need to
/// exist: its nearest existing ancestor is used.
pub fn available_space(path: &Path) -> io::Result<Option<u64>> {
    let mut existing = path;
    while !existing.exists() {
        match existing.parent() {
            Some(parent) => existing = parent,
            None => return Err(io::Error::new(io::ErrorKind::NotFound, "no part of the path exists")),
        }
    }
    imp::available_space(existing)
}

/// Where the index lives by default: the application data folder of the user profile.
///
/// - Windows: `%APPDATA%\PhotoCoop\index.sqlite`
/// - macOS: `~/Library/Application Support/PhotoCoop/index.sqlite`
/// - Linux: `$XDG_DATA_HOME/photocoop/index.sqlite`, or `~/.local/share/photocoop/index.sqlite`
pub fn default_index_path() -> Option<PathBuf> {
    let env = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        env("APPDATA")?.join("PhotoCoop")
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support/PhotoCoop")
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))?.join("photocoop")
    };
    Some(dir.join("index.sqlite"))
}

/// Where PhotoCoop keeps what it can make again, such as thumbnails and map tiles:
///
/// - Windows: `%LOCALAPPDATA%\PhotoCoop`
/// - macOS: `~/Library/Caches/PhotoCoop`
/// - Linux: `$XDG_CACHE_HOME/photocoop`, or `~/.cache/photocoop`
pub fn default_cache_dir() -> Option<PathBuf> {
    let env = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        Some(env("LOCALAPPDATA")?.join("PhotoCoop"))
    } else if cfg!(target_os = "macos") {
        Some(env("HOME")?.join("Library/Caches/PhotoCoop"))
    } else {
        Some(env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache")))?.join("photocoop"))
    }
}

/// Hides a file or folder from the file manager, so it is not deleted by mistake. Best effort.
pub fn hide(path: &Path) {
    imp::hide(path)
}

/// `path` under each of the other drive letters in use, network drives and CDs left out. None
/// where there are no drive letters, or when `path` does not start with one.
pub fn on_other_drives(path: &Path) -> Vec<PathBuf> {
    imp::on_other_drives(path)
}

/// Does `work`, which looks at drives that may hold no disk, without Windows asking the user to
/// insert one.
pub fn without_disk_prompts<T>(work: impl FnOnce() -> T) -> T {
    imp::without_disk_prompts(work)
}

/// Whether the computer runs on its battery now. Known on Windows only: elsewhere, never.
pub fn on_battery() -> bool {
    imp::on_battery()
}

/// Whether `a` and `b` are two names of the same file (hard links), not two copies.
pub fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(imp::file_id(a)? == imp::file_id(b)?)
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Path, PathBuf, Prefix};

    use windows::Win32::Foundation::{HANDLE, SYSTEMTIME};
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, FILE_FLAGS_AND_ATTRIBUTES, GetDiskFreeSpaceExW,
        GetDriveTypeW, GetFileAttributesW, GetFileInformationByHandle, GetLogicalDrives,
        INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
    };
    use windows::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SetThreadErrorMode, THREAD_ERROR_MODE,
    };
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
    use windows::core::PCWSTR;

    use crate::datetime::DateTime;

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    pub fn local_offset_at(utc: i64) -> i32 {
        let t = DateTime::from_seconds(utc);
        if !(1601..=30_000).contains(&t.year) {
            return 0;
        }
        let universal = SYSTEMTIME {
            wYear: t.year as u16,
            wMonth: t.month.into(),
            wDayOfWeek: 0,
            wDay: t.day.into(),
            wHour: t.hour.into(),
            wMinute: t.minute.into(),
            wSecond: t.second.into(),
            wMilliseconds: 0,
        };
        let mut local = SYSTEMTIME::default();
        // SAFETY: both pointers point to SYSTEMTIME values that live for the whole call.
        if unsafe { SystemTimeToTzSpecificLocalTime(None, &universal, &mut local) }.is_err() {
            return 0;
        }
        let local = DateTime::new(
            i32::from(local.wYear),
            local.wMonth as u8,
            local.wDay as u8,
            local.wHour as u8,
            local.wMinute as u8,
            local.wSecond as u8,
        );
        local.map(|l| (l.seconds() - utc) as i32).unwrap_or(0)
    }

    pub fn available_space(path: &Path) -> io::Result<Option<u64>> {
        let name = wide(path);
        let mut free = 0u64;
        // SAFETY: `name` is a NUL-terminated wide string and `free` outlives the call.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(name.as_ptr()), Some(&mut free), None, None) }
            .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
        Ok(Some(free))
    }

    pub fn on_other_drives(path: &Path) -> Vec<PathBuf> {
        // Kinds of drive, as GetDriveTypeW tells them. Most external disks are "fixed".
        const REMOVABLE: u32 = 2;
        const FIXED: u32 = 3;
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else { return Vec::new() };
        let Prefix::Disk(own) = prefix.kind() else { return Vec::new() };
        // SAFETY: no arguments; a bit for each letter, from A.
        let letters = unsafe { GetLogicalDrives() };
        (b'A'..=b'Z')
            .filter(|letter| letters & (1 << (letter - b'A')) != 0 && !letter.eq_ignore_ascii_case(&own))
            .map(|letter| PathBuf::from(format!("{}:\\", char::from(letter))))
            .filter(|drive| {
                let name = wide(drive);
                // SAFETY: `name` is a NUL-terminated wide string that outlives the call.
                matches!(unsafe { GetDriveTypeW(PCWSTR(name.as_ptr())) }, REMOVABLE | FIXED)
            })
            .map(|drive| drive.join(parts.as_path().strip_prefix("\\").unwrap_or(parts.as_path())))
            .collect()
    }

    pub fn without_disk_prompts<T>(work: impl FnOnce() -> T) -> T {
        let mut before = THREAD_ERROR_MODE::default();
        // SAFETY: `before` outlives the call.
        let changed = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&mut before)) }.is_ok();
        let done = work();
        if changed {
            // SAFETY: the mode this thread had.
            let _ = unsafe { SetThreadErrorMode(before, None) };
        }
        done
    }

    /// The volume and the number of a file on it: the same for all its hard links.
    pub fn file_id(path: &Path) -> io::Result<(u32, u64)> {
        let file = std::fs::File::open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle stays open for the whole call and `info` outlives it.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
        let number = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Ok((info.dwVolumeSerialNumber, number))
    }

    pub fn on_battery() -> bool {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: `status` outlives the call. 0 is "not plugged in"; 255, not known.
        unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == 0
    }

    pub fn hide(path: &Path) {
        let name = wide(path);
        // SAFETY: `name` is a NUL-terminated wide string that outlives both calls.
        unsafe {
            let attributes = GetFileAttributesW(PCWSTR(name.as_ptr()));
            if attributes != INVALID_FILE_ATTRIBUTES {
                let hidden = FILE_FLAGS_AND_ATTRIBUTES(attributes) | FILE_ATTRIBUTE_HIDDEN;
                let _ = SetFileAttributesW(PCWSTR(name.as_ptr()), hidden);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::{Path, PathBuf};

    #[cfg(unix)]
    pub fn local_offset_at(utc: i64) -> i32 {
        let time = utc as libc::time_t;
        // SAFETY: an all-zero `tm` is a valid value; it is only written by `localtime_r`.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are valid for the call; `localtime_r` keeps no reference.
        if unsafe { libc::localtime_r(&time, &mut tm) }.is_null() {
            return 0;
        }
        tm.tm_gmtoff as i32
    }

    #[cfg(not(unix))]
    pub fn local_offset_at(_utc: i64) -> i32 {
        0
    }

    #[cfg(unix)]
    pub fn available_space(path: &Path) -> io::Result<Option<u64>> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL byte in the path"))?;
        // SAFETY: an all-zero `statvfs` is a valid value; it is only written by `statvfs`.
        let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `path` is a valid C string and `stats` a valid place to write.
        if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // The blocks available to a user who is not root, as `df` counts them.
        Ok(Some((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64)))
    }

    #[cfg(not(unix))]
    pub fn available_space(_path: &Path) -> io::Result<Option<u64>> {
        Ok(None)
    }

    pub fn on_other_drives(_path: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn without_disk_prompts<T>(work: impl FnOnce() -> T) -> T {
        work()
    }

    pub fn hide(_path: &Path) {}

    pub fn on_battery() -> bool {
        false
    }

    pub fn file_id(path: &Path) -> io::Result<(u64, u64)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::metadata(path)?;
            Ok((meta.dev(), meta.ino()))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Err(io::Error::new(io::ErrorKind::Unsupported, "no file identity on this system"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_path_is_tried_under_the_other_drive_letters() {
        let system = std::env::var("SystemDrive").unwrap();
        let other = if system.eq_ignore_ascii_case("Z:") { "Y:" } else { "Z:" };
        let found = on_other_drives(Path::new(&format!("{other}\\Foto\\Casa")));
        assert!(found.contains(&PathBuf::from(format!("{system}\\Foto\\Casa"))), "{found:?}");

        let own = on_other_drives(Path::new(&format!("{}\\Foto", system.to_lowercase())));
        assert!(!own.contains(&PathBuf::from(format!("{system}\\Foto"))), "{own:?}");
        assert!(on_other_drives(Path::new("\\\\nas\\foto")).is_empty());
    }

    #[test]
    fn offset_is_within_a_day() {
        for utc in [0, 1_700_000_000, 1_795_810_203] {
            assert!(local_offset_at(utc).abs() <= 14 * 3600);
        }
    }

    #[test]
    fn offset_follows_the_time_zone() {
        // Checked when the tests run with TZ=America/New_York, as the CI does on Linux and macOS.
        if cfg!(unix) && std::env::var("TZ").as_deref() == Ok("America/New_York") {
            assert_eq!(local_offset_at(1_768_000_000), -5 * 3600); // 9 January 2026
            assert_eq!(local_offset_at(1_783_000_000), -4 * 3600); // 2 July 2026, summer time
        }
    }

    #[test]
    fn index_lives_in_the_profile() {
        if let Some(path) = default_index_path() {
            assert!(path.ends_with("index.sqlite"));
            assert!(path.is_absolute());
        }
    }

    #[test]
    fn cache_is_apart_from_the_index() {
        if let (Some(cache), Some(index)) = (default_cache_dir(), default_index_path()) {
            assert!(cache.is_absolute());
            assert!(!index.starts_with(&cache));
        }
    }

    #[test]
    fn hard_links_are_the_same_file_copies_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (dir.path().join("a.jpg"), dir.path().join("b.jpg"), dir.path().join("c.jpg"));
        std::fs::write(&a, b"photo").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        std::fs::copy(&a, &c).unwrap();
        assert!(same_file(&a, &b).unwrap());
        assert!(!same_file(&a, &c).unwrap());
        assert!(same_file(&a, &dir.path().join("missing.jpg")).is_err());
    }

    #[test]
    fn space_of_a_missing_folder_comes_from_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("a").join("b");
        let free = available_space(&missing).unwrap();
        if cfg!(any(windows, unix)) {
            assert!(free.unwrap() > 0);
        }
    }
}
