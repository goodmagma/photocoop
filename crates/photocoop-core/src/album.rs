//! Albums: folders `Album/<name>` of the archive that gather the photos of a moment.
//!
//! An album folder holds a second name (a hard link) of each of its files: the photo stays in
//! its month folder, takes no extra space, and the album is an ordinary folder any program can
//! open. Where the disk has no hard links (exFAT, FAT, some network drives), the album holds
//! verified copies instead.
//!
//! The folders are the truth: [`Index::rescan`] reads them again, so a file put into an album
//! folder by hand shows up in that album. A file found only in album folders is a file of the
//! archive like any other, and shows in the gallery.
//!
//! Taking files out of an album, or deleting an album, removes only files of the album folder
//! that are another name or an identical copy of a file still in the archive. A file that is
//! the only copy is never removed. The month folders are never touched.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use crate::archive::{self, Archive};
use crate::index::{Album, AlbumFile, Index, IndexError};
use crate::paths::{RESERVED_NAMES, numbered_name};
use crate::platform;
use crate::verified_copy::{self, hash_file};

/// The folder of the albums, at the root of the archive.
pub const ALBUM_DIR: &str = "Album";
/// The longest album name, in characters.
pub const MAX_NAME: usize = 80;
/// Files Windows writes by itself into folders: deleting an album deletes them too.
const SYSTEM_FILES: &[&str] = &["Thumbs.db", "desktop.ini"];

/// Why a name cannot be the name of an album folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("the name is empty")]
    Empty,
    #[error("the name is longer than {MAX_NAME} characters")]
    TooLong,
    #[error("the name contains a character Windows does not allow in folder names")]
    Character,
    #[error("the name starts or ends with a dot")]
    Dot,
    #[error("the name is reserved by Windows")]
    Reserved,
}

/// The name of an album as it will be written, without spaces around it, or why it cannot be.
pub fn check_name(name: &str) -> Result<String, NameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_NAME {
        return Err(NameError::TooLong);
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control())
    {
        return Err(NameError::Character);
    }
    // A leading dot hides the folder; Windows drops a trailing one.
    if name.starts_with('.') || name.ends_with('.') {
        return Err(NameError::Dot);
    }
    let stem = name.split('.').next().unwrap_or("").trim_end();
    if RESERVED_NAMES.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        return Err(NameError::Reserved);
    }
    Ok(name.to_string())
}

/// For a path relative to the archive root inside an album folder, `Album/<name>/<inner>`:
/// the album's name and the path inside its folder.
pub fn album_path(rel_path: &str) -> Option<(&str, &str)> {
    let (first, rest) = rel_path.split_once('/')?;
    if !first.eq_ignore_ascii_case(ALBUM_DIR) {
        return None;
    }
    let (name, inner) = rest.split_once('/')?;
    (!name.is_empty() && !inner.is_empty()).then_some((name, inner))
}

#[derive(Debug, thiserror::Error)]
pub enum AlbumError {
    #[error(transparent)]
    Name(#[from] NameError),
    #[error("an album with this name already exists")]
    Exists,
    #[error("there is no such album")]
    NotFound,
    #[error(transparent)]
    Index(#[from] IndexError),
    #[error("album folder: {0}")]
    Io(#[from] io::Error),
}

/// What adding files to an album did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddReport {
    /// Added as hard links: no extra space.
    pub linked: usize,
    /// Added as copies, on a disk without hard links.
    pub copied: usize,
    /// Already in the album.
    pub already: usize,
    /// Not added, with the reason: path in the archive, error.
    pub failed: Vec<(String, String)>,
}

/// What taking files out of an album, or deleting it, did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoveReport {
    /// Files removed from the album folder.
    pub removed: usize,
    /// Files left in the album folder: the only copy in the archive, or changed by hand.
    pub kept: Vec<String>,
    /// Deleting: the album folder is still there, with those files or files of other kinds.
    pub folder_left: bool,
}

/// What happened to one file put into an album.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Put {
    Linked,
    Copied,
    Already,
}

/// The albums of an archive.
pub struct Albums<'a> {
    archive: &'a Archive,
    index: &'a Index,
    archive_id: i64,
    links: bool,
}

impl<'a> Albums<'a> {
    pub fn new(archive: &'a Archive, index: &'a Index) -> Result<Albums<'a>, IndexError> {
        Ok(Albums { archive, index, archive_id: index.archive_id(archive)?, links: true })
    }

    /// Makes copies, never hard links: for tests, as on a disk without them.
    pub fn without_links(mut self) -> Albums<'a> {
        self.links = false;
        self
    }

    /// The folder of album `name`.
    pub fn dir(&self, name: &str) -> PathBuf {
        self.archive.root().join(ALBUM_DIR).join(name)
    }

    fn album(&self, id: i64) -> Result<Album, AlbumError> {
        self.index.album(self.archive_id, id)?.ok_or(AlbumError::NotFound)
    }

    /// Creates an empty album; its id.
    pub fn create(&self, name: &str) -> Result<i64, AlbumError> {
        let name = check_name(name)?;
        if self.index.album_named(self.archive_id, &name)?.is_some() || self.dir(&name).exists() {
            return Err(AlbumError::Exists);
        }
        fs::create_dir_all(self.dir(&name))?;
        Ok(self.index.upsert_album(self.archive_id, &name)?)
    }

    /// Puts the files of the archive `photo_ids` into album `id`. Unknown ids are left out.
    pub fn add(&self, id: i64, photo_ids: &[i64]) -> Result<AddReport, AlbumError> {
        let album = self.album(id)?;
        let dir = self.dir(&album.name);
        fs::create_dir_all(&dir)?;
        let mut have: HashSet<blake3::Hash> =
            self.index.album_files(id)?.into_iter().map(|f| f.hash).collect();
        let mut report = AddReport::default();
        for &photo_id in photo_ids {
            let Some(photo) = self.index.photo(self.archive_id, photo_id)? else { continue };
            if !have.insert(photo.hash) {
                report.already += 1;
                continue;
            }
            let source = self.archive.path_of(&photo.rel_path);
            match self.put(&dir, &source, photo.hash, photo.size) {
                Ok((name, how, hash)) => {
                    self.index.record_album_file(id, &AlbumFile { name, size: photo.size, hash })?;
                    match how {
                        Put::Linked => report.linked += 1,
                        Put::Copied => report.copied += 1,
                        Put::Already => report.already += 1,
                    }
                }
                Err(err) => {
                    have.remove(&photo.hash);
                    report.failed.push((photo.rel_path.clone(), err));
                }
            }
        }
        archive::remove_tmp_dir(self.archive.root());
        Ok(report)
    }

    /// Puts `source` into `dir` under its own name, or a numbered one if the name is taken by
    /// another file: a hard link, else a verified copy. The name used and the hash of what
    /// the album holds.
    fn put(
        &self,
        dir: &Path,
        source: &Path,
        hash: blake3::Hash,
        size: u64,
    ) -> Result<(String, Put, blake3::Hash), String> {
        let text = |e: io::Error| e.to_string();
        let file_name = source.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
        let mut name = file_name.clone();
        for n in 1.. {
            let candidate = dir.join(&name);
            match fs::metadata(&candidate) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => break,
                Err(err) => return Err(text(err)),
                Ok(meta)
                    if meta.is_file()
                        && (platform::same_file(&candidate, source).unwrap_or(false)
                            || (meta.len() == size && hash_file(&candidate).map_err(text)?.0 == hash)) =>
                {
                    return Ok((name, Put::Already, hash));
                }
                Ok(_) => name = numbered_name(&file_name, n),
            }
        }
        let dest = dir.join(&name);
        if self.links {
            match fs::hard_link(source, &dest) {
                Ok(()) => return Ok((name, Put::Linked, hash)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(text(err)),
                // No hard links on this disk: a copy.
                Err(_) => {}
            }
        }
        let mut reader = File::open(source).map_err(text)?;
        let modified = fs::metadata(source).and_then(|m| m.modified()).ok();
        let tmp = self.archive.tmp_dir();
        let staged = verified_copy::stage(&mut reader, &tmp, &name, Some(size), modified, &mut |_| {})
            .map_err(|e| e.to_string())?;
        platform::hide(&tmp);
        let copied = staged.commit(&dest).map_err(|e| e.to_string())?;
        let name = copied.path.file_name().and_then(|n| n.to_str()).unwrap_or(&name).to_string();
        Ok((name, Put::Copied, copied.hash))
    }

    /// Takes the files of the archive `photo_ids` out of album `id`: their files in the album
    /// folder are removed, unless one is the only copy.
    pub fn remove(&self, id: i64, photo_ids: &[i64]) -> Result<RemoveReport, AlbumError> {
        let album = self.album(id)?;
        let mut hashes = HashSet::new();
        for &photo_id in photo_ids {
            if let Some(photo) = self.index.photo(self.archive_id, photo_id)? {
                hashes.insert(photo.hash);
            }
        }
        let mut report = RemoveReport::default();
        for file in self.index.album_files(id)?.into_iter().filter(|f| hashes.contains(&f.hash)) {
            self.take_out(&album, &file, &mut report)?;
        }
        remove_empty_subfolders(&self.dir(&album.name));
        Ok(report)
    }

    /// Removes one file of an album folder if another copy of it stays in the archive.
    fn take_out(&self, album: &Album, file: &AlbumFile, report: &mut RemoveReport) -> Result<(), AlbumError> {
        let rel_path = format!("{ALBUM_DIR}/{}/{}", album.name, file.name);
        let path = self.archive.path_of(&rel_path);
        if let Err(err) = fs::symlink_metadata(&path) {
            if err.kind() != io::ErrorKind::NotFound {
                return Err(err.into());
            }
            // Already gone by hand.
            self.index.remove_album_file(album.id, &file.name)?;
            report.removed += 1;
            return Ok(());
        }
        let others: Vec<PathBuf> = self
            .index
            .photos_with_hash(self.archive_id, &file.hash)?
            .into_iter()
            .filter(|p| !p.rel_path.eq_ignore_ascii_case(&rel_path))
            .map(|p| (self.archive.path_of(&p.rel_path), p.size))
            .filter(|(other, size)| fs::metadata(other).is_ok_and(|m| m.is_file() && m.len() == *size))
            .map(|(other, _)| other)
            .collect();
        if !is_duplicate(&path, file.hash, &others) {
            report.kept.push(file.name.clone());
            return Ok(());
        }
        fs::remove_file(&path)?;
        self.index.remove_album_file(album.id, &file.name)?;
        report.removed += 1;
        Ok(())
    }

    /// Gives album `id` a new name: its folder is renamed.
    pub fn rename(&self, id: i64, name: &str) -> Result<(), AlbumError> {
        let album = self.album(id)?;
        let name = check_name(name)?;
        if name == album.name {
            return Ok(());
        }
        if self.index.album_named(self.archive_id, &name)?.is_some_and(|other| other.id != id) {
            return Err(AlbumError::Exists);
        }
        let (from, to) = (self.dir(&album.name), self.dir(&name));
        // Changing only the case of letters names the same folder on Windows.
        if name.to_lowercase() != album.name.to_lowercase() && to.exists() {
            return Err(AlbumError::Exists);
        }
        if from.exists() {
            fs::rename(&from, &to)?;
        } else {
            fs::create_dir_all(&to)?;
        }
        self.index.rename_album(id, &name)?;
        // The files found only in this album moved with its folder.
        for photo in self.index.photos_in_albums(self.archive_id)? {
            if let Some((old, inner)) = album_path(&photo.rel_path)
                && old.to_lowercase() == album.name.to_lowercase()
            {
                self.index.move_photo(photo.id, &format!("{ALBUM_DIR}/{name}/{inner}"))?;
            }
        }
        Ok(())
    }

    /// Deletes album `id`: removes the files of its folder that are copies of files kept in
    /// the archive, then the folder if nothing else is left in it.
    pub fn delete(&self, id: i64) -> Result<RemoveReport, AlbumError> {
        let album = self.album(id)?;
        let mut report = RemoveReport::default();
        for file in self.index.album_files(id)? {
            self.take_out(&album, &file, &mut report)?;
        }
        let dir = self.dir(&album.name);
        for name in SYSTEM_FILES {
            let _ = fs::remove_file(dir.join(name));
        }
        remove_empty_subfolders(&dir);
        // Fails, as it should, if anything is left.
        let _ = fs::remove_dir(&dir);
        report.folder_left = dir.exists();
        if !report.folder_left {
            self.index.remove_album(id)?;
        }
        Ok(report)
    }
}

/// Whether this computer can make hard links in the archive folder: albums then take no
/// extra space.
pub fn links_supported(archive: &Archive) -> bool {
    let tmp = archive.tmp_dir();
    if fs::create_dir_all(&tmp).is_err() {
        return false;
    }
    platform::hide(&tmp);
    let a = tmp.join(format!("link-test-{}", std::process::id()));
    let b = tmp.join(format!("link-test-{}-2", std::process::id()));
    let supported = fs::write(&a, b"PhotoCoop").is_ok() && fs::hard_link(&a, &b).is_ok();
    let _ = fs::remove_file(&b);
    let _ = fs::remove_file(&a);
    archive::remove_tmp_dir(archive.root());
    supported
}

/// Whether the file at `path` is another name of one of `others`, or has the content `hash`
/// while one of `others` is there to keep it.
fn is_duplicate(path: &Path, hash: blake3::Hash, others: &[PathBuf]) -> bool {
    if others.iter().any(|other| platform::same_file(path, other).unwrap_or(false)) {
        return true;
    }
    !others.is_empty() && hash_file(path).is_ok_and(|(found, _)| found == hash)
}

/// Removes the empty folders below `dir`, not `dir` itself.
fn remove_empty_subfolders(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.filter_map(Result::ok) {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let sub = entry.path();
            remove_empty_subfolders(&sub);
            let _ = fs::remove_dir(&sub);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::NewPhoto;
    use crate::scan::{MediaKind, Origin};

    struct Setup {
        _dir: tempfile::TempDir,
        archive: Archive,
        index: Index,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open_or_create(dir.path()).unwrap();
        let index = Index::open_in_memory().unwrap();
        Setup { _dir: dir, archive, index }
    }

    impl Setup {
        fn albums(&self) -> Albums<'_> {
            Albums::new(&self.archive, &self.index).unwrap()
        }

        fn archive_id(&self) -> i64 {
            self.index.archive_id(&self.archive).unwrap()
        }

        /// A file of the archive in a month folder, recorded in the index; its id.
        fn photo(&self, rel_path: &str, data: &[u8]) -> i64 {
            let path = self.archive.path_of(rel_path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, data).unwrap();
            let photo = NewPhoto {
                rel_path,
                hash: blake3::hash(data),
                size: data.len() as u64,
                kind: MediaKind::Photo,
                origin: Origin::Camera,
                taken: None,
                meta: None,
            };
            self.index.add_photo(self.archive_id(), &photo, None).unwrap()
        }

        fn album_ids(&self, id: i64) -> Vec<i64> {
            let albums = self.index.albums(self.archive_id()).unwrap();
            albums.into_iter().find(|(a, _)| a.id == id).map(|(_, ids)| ids).unwrap_or_default()
        }

        fn rescan(&self) -> crate::index::RescanReport {
            self.index.rescan(&self.archive, &mut |_| {}).unwrap()
        }

        fn path(&self, rel_path: &str) -> PathBuf {
            self.archive.path_of(rel_path)
        }
    }

    #[test]
    fn names() {
        assert_eq!(check_name("  Mare 2025 "), Ok("Mare 2025".to_string()));
        assert_eq!(check_name("Natale à la montagne"), Ok("Natale à la montagne".to_string()));
        assert_eq!(check_name("   "), Err(NameError::Empty));
        assert_eq!(check_name("Gita: Siena"), Err(NameError::Character));
        assert_eq!(check_name("a/b"), Err(NameError::Character));
        assert_eq!(check_name("fine."), Err(NameError::Dot));
        assert_eq!(check_name(".nascosto"), Err(NameError::Dot));
        assert_eq!(check_name("con"), Err(NameError::Reserved));
        assert_eq!(check_name("LPT1.foto"), Err(NameError::Reserved));
        assert_eq!(check_name("Console"), Ok("Console".to_string()));
        assert_eq!(check_name(&"x".repeat(MAX_NAME)).map(|n| n.len()), Ok(MAX_NAME));
        assert_eq!(check_name(&"x".repeat(MAX_NAME + 1)), Err(NameError::TooLong));
    }

    #[test]
    fn album_paths() {
        assert_eq!(album_path("Album/Mare 2025/IMG_1.jpg"), Some(("Mare 2025", "IMG_1.jpg")));
        assert_eq!(album_path("album/Mare/sub/IMG_1.jpg"), Some(("Mare", "sub/IMG_1.jpg")));
        assert_eq!(album_path("Album/IMG_1.jpg"), None);
        assert_eq!(album_path("2025/08/IMG_1.jpg"), None);
        assert_eq!(album_path("Albums/Mare/IMG_1.jpg"), None);
    }

    #[test]
    fn albums_are_hard_links_to_the_months() {
        let s = setup();
        let one = s.photo("2025/08/IMG_1.jpg", b"one");
        let two = s.photo("2025/08/IMG_2.jpg", b"two");
        let albums = s.albums();
        let id = albums.create(" Mare 2025 ").unwrap();
        assert!(s.path("Album/Mare 2025").is_dir());
        assert!(matches!(albums.create("mare 2025"), Err(AlbumError::Exists)));
        assert!(matches!(albums.create("Mare?"), Err(AlbumError::Name(NameError::Character))));

        let report = albums.add(id, &[one, two, one, 999]).unwrap();
        assert_eq!((report.linked, report.copied, report.already), (2, 0, 1));
        assert!(report.failed.is_empty());
        let linked = s.path("Album/Mare 2025/IMG_1.jpg");
        assert!(platform::same_file(&linked, &s.path("2025/08/IMG_1.jpg")).unwrap());
        assert_eq!(s.album_ids(id), [one, two]);
        // Again: nothing new.
        assert_eq!(albums.add(id, &[two]).unwrap().already, 1);
        // The album folders are not files of the archive: the gallery stays the same.
        let report = s.rescan();
        assert_eq!((report.added, report.removed, report.album_changes), (0, 0, 0));
        assert_eq!(s.index.count(s.archive_id()).unwrap(), 2);
        assert_eq!(s.album_ids(id), [one, two]);
    }

    #[test]
    fn without_hard_links_albums_hold_copies() {
        let s = setup();
        let one = s.photo("2025/08/IMG_1.jpg", b"one");
        let albums = s.albums().without_links();
        let id = albums.create("Mare").unwrap();
        let report = albums.add(id, &[one]).unwrap();
        assert_eq!((report.linked, report.copied), (0, 1));
        let copy = s.path("Album/Mare/IMG_1.jpg");
        assert_eq!(fs::read(&copy).unwrap(), b"one");
        assert!(!platform::same_file(&copy, &s.path("2025/08/IMG_1.jpg")).unwrap());
        assert!(!s.archive.tmp_dir().exists());
        assert_eq!(s.album_ids(id), [one]);
        // A copy of a file kept in the months can be taken out.
        let report = albums.remove(id, &[one]).unwrap();
        assert_eq!((report.removed, report.kept.len()), (1, 0));
        assert!(!copy.exists());
        assert!(s.path("2025/08/IMG_1.jpg").exists());
    }

    #[test]
    fn same_name_different_photo_gets_a_number() {
        let s = setup();
        let a = s.photo("2024/05/IMG_0001.jpg", b"may");
        let b = s.photo("2025/08/IMG_0001.jpg", b"august");
        let albums = s.albums();
        let id = albums.create("Best").unwrap();
        assert_eq!(albums.add(id, &[a, b]).unwrap().linked, 2);
        assert_eq!(fs::read(s.path("Album/Best/IMG_0001.jpg")).unwrap(), b"may");
        assert_eq!(fs::read(s.path("Album/Best/IMG_0001 (1).jpg")).unwrap(), b"august");
        let mut ids = s.album_ids(id);
        ids.sort();
        assert_eq!(ids, [a, b]);
    }

    #[test]
    fn removing_never_touches_the_months_nor_the_only_copy() {
        let s = setup();
        let one = s.photo("2025/08/IMG_1.jpg", b"one");
        let two = s.photo("2025/08/IMG_2.jpg", b"two");
        let albums = s.albums();
        let id = albums.create("Mare").unwrap();
        albums.add(id, &[one, two]).unwrap();

        let report = albums.remove(id, &[one]).unwrap();
        assert_eq!((report.removed, report.kept.len()), (1, 0));
        assert!(!s.path("Album/Mare/IMG_1.jpg").exists());
        assert_eq!(fs::read(s.path("2025/08/IMG_1.jpg")).unwrap(), b"one");
        assert_eq!(s.album_ids(id), [two]);

        // The month file is deleted by hand: the album file is now the only copy.
        fs::remove_file(s.path("2025/08/IMG_2.jpg")).unwrap();
        s.rescan();
        let alone = s.index.find_by_path(s.archive_id(), "Album/Mare/IMG_2.jpg").unwrap().unwrap();
        assert_eq!(s.album_ids(id), [alone.id]);
        let report = albums.remove(id, &[alone.id]).unwrap();
        assert_eq!((report.removed, report.kept), (0, vec!["IMG_2.jpg".to_string()]));
        assert!(s.path("Album/Mare/IMG_2.jpg").exists());
        let report = albums.delete(id).unwrap();
        assert_eq!((report.removed, report.kept.len(), report.folder_left), (0, 1, true));
        assert!(s.path("Album/Mare/IMG_2.jpg").exists());
        assert!(s.index.album(s.archive_id(), id).unwrap().is_some());
    }

    #[test]
    fn a_copy_changed_by_hand_is_kept() {
        let s = setup();
        let one = s.photo("2025/08/IMG_1.jpg", b"one");
        let albums = s.albums().without_links();
        let id = albums.create("Mare").unwrap();
        albums.add(id, &[one]).unwrap();
        // Edited in the album, same size: the index does not know yet.
        fs::write(s.path("Album/Mare/IMG_1.jpg"), b"ONE").unwrap();
        let report = albums.remove(id, &[one]).unwrap();
        assert_eq!((report.removed, report.kept.len()), (0, 1));
        assert_eq!(fs::read(s.path("Album/Mare/IMG_1.jpg")).unwrap(), b"ONE");
    }

    #[test]
    fn deleting_an_album_removes_only_its_folder() {
        let s = setup();
        let one = s.photo("2025/08/IMG_1.jpg", b"one");
        let albums = s.albums();
        let id = albums.create("Mare").unwrap();
        albums.add(id, &[one]).unwrap();
        fs::write(s.path("Album/Mare/Thumbs.db"), b"windows").unwrap();
        let report = albums.delete(id).unwrap();
        assert_eq!((report.removed, report.kept.len(), report.folder_left), (1, 0, false));
        assert!(!s.path("Album/Mare").exists());
        assert_eq!(fs::read(s.path("2025/08/IMG_1.jpg")).unwrap(), b"one");
        assert!(s.index.album(s.archive_id(), id).unwrap().is_none());
        assert!(matches!(albums.delete(id), Err(AlbumError::NotFound)));

        // Something else in the folder: it stays, and so does the album.
        let id = albums.create("Siena").unwrap();
        albums.add(id, &[one]).unwrap();
        fs::write(s.path("Album/Siena/note.txt"), b"mine").unwrap();
        let report = albums.delete(id).unwrap();
        assert_eq!((report.removed, report.folder_left), (1, true));
        assert!(s.path("Album/Siena/note.txt").exists());
    }

    #[test]
    fn renaming_moves_the_folder() {
        let s = setup();
        let one = s.photo("2025/08/IMG_1.jpg", b"one");
        let albums = s.albums();
        let id = albums.create("Mare").unwrap();
        let other = albums.create("Siena").unwrap();
        albums.add(id, &[one]).unwrap();
        // Only in this album: it moves with the folder.
        fs::write(s.path("Album/Mare/IMG_9.jpg"), b"nine").unwrap();
        s.rescan();

        assert!(matches!(albums.rename(id, "siena"), Err(AlbumError::Exists)));
        assert!(matches!(albums.rename(id, "a|b"), Err(AlbumError::Name(NameError::Character))));
        albums.rename(id, "Mare 2025").unwrap();
        assert!(!s.path("Album/Mare").exists());
        assert!(s.path("Album/Mare 2025/IMG_1.jpg").is_file());
        assert_eq!(s.index.album(s.archive_id(), id).unwrap().unwrap().name, "Mare 2025");
        let nine = s.index.find_by_path(s.archive_id(), "Album/Mare 2025/IMG_9.jpg").unwrap();
        assert!(nine.is_some());
        // Only the case of the letters.
        albums.rename(other, "SIENA").unwrap();
        assert_eq!(s.index.album(s.archive_id(), other).unwrap().unwrap().name, "SIENA");
        let report = s.rescan();
        assert_eq!((report.added, report.removed, report.album_changes), (0, 0, 0));
        assert_eq!(s.album_ids(id).len(), 2);
    }

    #[test]
    fn the_folders_are_the_truth() {
        let s = setup();
        let one = s.photo("2025/08/IMG_1.jpg", b"one");
        s.photo("2025/08/IMG_2.jpg", b"two");
        // Albums made by hand: a copy of a month file, a file found nowhere else, an empty one.
        fs::create_dir_all(s.path("Album/Gita")).unwrap();
        fs::copy(s.path("2025/08/IMG_1.jpg"), s.path("Album/Gita/copia.jpg")).unwrap();
        fs::write(s.path("Album/Gita/solo qui.jpg"), b"alone").unwrap();
        fs::create_dir_all(s.path("Album/Vuoto")).unwrap();
        fs::write(s.path("Album/not in an album.jpg"), b"loose").unwrap();

        let report = s.rescan();
        assert!(report.changed());
        assert!(report.errors.is_empty());
        let albums = s.index.albums(s.archive_id()).unwrap();
        let names: Vec<&str> = albums.iter().map(|(a, _)| a.name.as_str()).collect();
        assert_eq!(names, ["Gita", "Vuoto"]);
        let alone = s.index.find_by_path(s.archive_id(), "Album/Gita/solo qui.jpg").unwrap().unwrap();
        assert_eq!(albums[0].1, [one, alone.id]);
        assert!(albums[1].1.is_empty());
        // A file right inside the album folder is a file of the archive, in no album.
        assert!(s.index.find_by_path(s.archive_id(), "Album/not in an album.jpg").unwrap().is_some());
        assert_eq!(s.index.count(s.archive_id()).unwrap(), 4);

        // Nothing changed: nothing to do.
        assert!(!s.rescan().changed());

        // The same file in a second album is shown once.
        fs::create_dir_all(s.path("Album/Altro")).unwrap();
        fs::copy(s.path("Album/Gita/solo qui.jpg"), s.path("Album/Altro/solo qui.jpg")).unwrap();
        s.rescan();
        assert_eq!(s.index.count(s.archive_id()).unwrap(), 4);

        // An album folder deleted by hand: the album is gone, and so is its only file.
        fs::remove_dir_all(s.path("Album/Gita")).unwrap();
        fs::remove_dir_all(s.path("Album/Altro")).unwrap();
        let report = s.rescan();
        assert!(report.album_changes > 0);
        let names: Vec<String> =
            s.index.albums(s.archive_id()).unwrap().into_iter().map(|(a, _)| a.name).collect();
        assert_eq!(names, ["Vuoto"]);
        assert_eq!(s.index.count(s.archive_id()).unwrap(), 3);
    }

    #[test]
    fn links_are_supported_here() {
        let s = setup();
        // The temporary folder of the test is on the system disk, NTFS on Windows.
        assert!(links_supported(&s.archive));
        assert!(!s.archive.tmp_dir().exists());
    }
}
