//! The folders of the cache: thumbnails and map tiles, which are made again when needed.

use std::fs;
use std::path::Path;

/// The bytes of the files in these folders and below. A folder that does not exist counts 0.
pub(crate) fn size(dirs: &[impl AsRef<Path>]) -> u64 {
    dirs.iter().map(|dir| dir_size(dir.as_ref())).sum()
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            total += dir_size(&entry.path());
        } else if kind.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

/// Deletes what is in `dir`, which stays. Best effort: a file in use is left, with its folder.
pub(crate) fn empty(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                empty(&path);
                let _ = fs::remove_dir(&path);
            }
            Ok(_) => {
                let _ = fs::remove_file(&path);
            }
            Err(_) => {}
        }
    }
}
