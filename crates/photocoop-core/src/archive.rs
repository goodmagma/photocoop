//! The archive: the folder the user chose, where photos are kept in year and month folders.
//!
//! A marker file at its root, `.photocoop-archive`, holds the archive's id. It lets PhotoCoop
//! recognise the archive when its drive letter changes (an external disk), and tell it apart
//! from another archive later placed at the same path.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::iter;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::datetime::DateTime;
use crate::platform;

/// The marker file at the root of an archive.
pub const MARKER: &str = ".photocoop-archive";
/// The folder for files being copied, inside the destination so the final rename is atomic.
pub const TMP_DIR: &str = ".photocoop-tmp";

const MARKER_HEADER: &str =
    "PhotoCoop archive. Do not delete this file: PhotoCoop uses it to recognise this folder.";

/// An archive folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    root: PathBuf,
    id: String,
}

impl Archive {
    /// Opens the archive at `root`. `None` if the folder is not an archive (no marker).
    pub fn open(root: &Path) -> io::Result<Option<Archive>> {
        match fs::read_to_string(root.join(MARKER)) {
            Ok(text) => match parse_marker(&text) {
                Some(id) => Ok(Some(Archive { root: root.to_path_buf(), id })),
                None => Err(io::Error::new(io::ErrorKind::InvalidData, "the archive marker file is damaged")),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Opens the archive at `root`, or makes `root` an archive: creates the folder if needed
    /// and writes the marker. Files already in the folder stay where they are.
    pub fn open_or_create(root: &Path) -> io::Result<Archive> {
        if let Some(archive) = Archive::open(root)? {
            return Ok(archive);
        }
        fs::create_dir_all(root)?;
        let id = new_id(root);
        let marker = root.join(MARKER);
        match OpenOptions::new().write(true).create_new(true).open(&marker) {
            Ok(mut file) => {
                file.write_all(format!("{MARKER_HEADER}\nversion=1\nid={id}\n").as_bytes())?;
                file.sync_all()?;
            }
            // Another PhotoCoop created it in the meantime: use that one.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        platform::hide(&marker);
        Archive::open(root)?.ok_or_else(|| io::Error::other("the archive marker vanished"))
    }

    /// Looks again for an archive whose disk was away, known by its id, one of `ids`: at `root`,
    /// or at the same path under another drive letter, since Windows may give an external disk a
    /// new one. Another folder found there is left alone.
    pub fn find_again(root: &Path, ids: &[String]) -> Option<PathBuf> {
        platform::without_disk_prompts(|| {
            iter::once(root.to_path_buf())
                .chain(platform::on_other_drives(root))
                .find(|path| matches!(Archive::open(path), Ok(Some(found)) if ids.contains(&found.id)))
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The archive's id, from its marker.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The folder for temporary files, on the same disk as the archive.
    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join(TMP_DIR)
    }

    /// The full path of a path relative to the root, as stored in the index.
    pub fn path_of(&self, relative: &str) -> PathBuf {
        self.root.join(relative.split('/').collect::<PathBuf>())
    }

    /// The path of `path` relative to the root, with `/` separators. `None` if `path` is not
    /// inside the archive.
    pub fn relative(&self, path: &Path) -> Option<String> {
        let rest = path.strip_prefix(&self.root).ok()?;
        let mut parts = Vec::new();
        for component in rest.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_str()?),
                _ => return None,
            }
        }
        (!parts.is_empty()).then(|| parts.join("/"))
    }
}

/// The folder, relative to the root, for a photo taken at `taken`: `YYYY/MM` when splitting by
/// date, the root itself otherwise.
pub fn folder_for(taken: &DateTime, split_by_date: bool) -> PathBuf {
    if split_by_date {
        Path::new(&format!("{:04}", taken.year)).join(format!("{:02}", taken.month))
    } else {
        PathBuf::new()
    }
}

/// Creates the temporary folder in `dir` and removes what an interrupted copy left in it.
pub fn prepare_tmp_dir(dir: &Path) -> io::Result<PathBuf> {
    let tmp = dir.join(TMP_DIR);
    fs::create_dir_all(&tmp)?;
    platform::hide(&tmp);
    for entry in fs::read_dir(&tmp)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "part") {
            let _ = fs::remove_file(path);
        }
    }
    Ok(tmp)
}

/// Removes the temporary folder in `dir` if it is empty.
pub fn remove_tmp_dir(dir: &Path) {
    let _ = fs::remove_dir(dir.join(TMP_DIR));
}

fn parse_marker(text: &str) -> Option<String> {
    let id = text.lines().find_map(|line| line.trim().strip_prefix("id="))?.trim();
    (id.len() >= 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

/// A new random-enough id: a hash of the time, the process, the path and a stack address.
fn new_id(root: &Path) -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    let local = 0u8;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&nanos.to_le_bytes());
    hasher.update(&std::process::id().to_le_bytes());
    hasher.update(&(&local as *const u8 as usize).to_le_bytes());
    hasher.update(root.as_os_str().as_encoded_bytes());
    hasher.finalize().to_hex()[..32].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_then_recognises() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Foto di famiglia");
        assert_eq!(Archive::open(&root).unwrap(), None);
        let created = Archive::open_or_create(&root).unwrap();
        assert_eq!(created.id().len(), 32);
        assert!(root.join(MARKER).is_file());
        assert_eq!(Archive::open_or_create(&root).unwrap(), created);

        // Moved to another drive letter: same id.
        let moved = dir.path().join("Moved");
        fs::rename(&root, &moved).unwrap();
        assert_eq!(Archive::open(&moved).unwrap().unwrap().id(), created.id());
    }

    #[test]
    fn an_archive_is_found_again_by_its_marker() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Foto");
        let ids = [Archive::open_or_create(&root).unwrap().id().to_string()];
        assert_eq!(Archive::find_again(&root, &ids), Some(root.clone()));

        // The disk is away, then another one is there, with a folder of the same name.
        fs::rename(&root, dir.path().join("Away")).unwrap();
        assert_eq!(Archive::find_again(&root, &ids), None);
        fs::create_dir(&root).unwrap();
        assert_eq!(Archive::find_again(&root, &ids), None);
        assert!(!root.join(MARKER).exists());
        Archive::open_or_create(&root).unwrap();
        assert_eq!(Archive::find_again(&root, &ids), None);
    }

    #[test]
    fn two_archives_have_different_ids() {
        let dir = tempfile::tempdir().unwrap();
        let a = Archive::open_or_create(&dir.path().join("a")).unwrap();
        let b = Archive::open_or_create(&dir.path().join("b")).unwrap();
        assert_ne!(a.id(), b.id());
    }

    #[test]
    fn damaged_marker_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(MARKER), "hello").unwrap();
        assert_eq!(Archive::open(dir.path()).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open_or_create(dir.path()).unwrap();
        let path = archive.path_of("2026/11/IMG_1.jpg");
        assert_eq!(path, dir.path().join("2026").join("11").join("IMG_1.jpg"));
        assert_eq!(archive.relative(&path).as_deref(), Some("2026/11/IMG_1.jpg"));
        assert_eq!(archive.relative(dir.path()), None);
        assert_eq!(archive.relative(Path::new("elsewhere/x.jpg")), None);
    }

    #[test]
    fn year_and_month_folders() {
        let t = DateTime::new(2026, 3, 9, 10, 0, 0).unwrap();
        assert_eq!(folder_for(&t, true), Path::new("2026").join("03"));
        assert_eq!(folder_for(&t, false), PathBuf::new());
    }

    #[test]
    fn tmp_dir_is_cleaned_of_parts_only() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = prepare_tmp_dir(dir.path()).unwrap();
        fs::write(tmp.join("IMG_1.jpg.123-0.part"), "x").unwrap();
        fs::write(tmp.join("keep.txt"), "x").unwrap();
        prepare_tmp_dir(dir.path()).unwrap();
        assert!(!tmp.join("IMG_1.jpg.123-0.part").exists());
        assert!(tmp.join("keep.txt").exists());
        remove_tmp_dir(dir.path());
        assert!(tmp.exists());
        fs::remove_file(tmp.join("keep.txt")).unwrap();
        remove_tmp_dir(dir.path());
        assert!(!tmp.exists());
    }
}
