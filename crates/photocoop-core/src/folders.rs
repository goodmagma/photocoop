//! The folders of the archive. Every file of the archive is in one folder:
//!
//! - an automatic folder, the year and month it was taken (`2026/12`), or the root when the
//!   user turned the split by date off;
//! - or a folder the user chose, such as `Vacanze di natale 2026`, at any depth: one made by
//!   PhotoCoop, or by hand in the file manager.
//!
//! A photo put into a folder of the user leaves the automatic folders: it is moved. A photo
//! already in another folder of the user is copied, so that each folder holds real files that
//! any program can open, and a photo in two folders is two files. The folders are the truth:
//! [`Index::rescan`] reads them again.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use crate::archive::{self, Archive};
use crate::dating;
use crate::index::{Index, IndexError, Photo};
use crate::paths::RESERVED_NAMES;
use crate::platform;
use crate::verified_copy::{self, CopyError, Outcome, Placement, hash_file};

/// The longest folder name, in characters.
pub const MAX_NAME: usize = 80;

/// Why a name cannot be the name of a folder.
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
    #[error("the name is a year: those folders are kept by date")]
    Year,
}

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error(transparent)]
    Name(#[from] NameError),
    #[error(transparent)]
    Index(#[from] IndexError),
    #[error("folder: {0}")]
    Io(#[from] io::Error),
}

/// A folder of the user, relative to the archive root with `/` between its parts, as it will
/// be written: each part a valid folder name, the whole not an automatic folder.
pub fn check_path(path: &str) -> Result<String, NameError> {
    let parts: Vec<&str> = path.split(['/', '\\']).map(str::trim).collect();
    let mut checked = Vec::with_capacity(parts.len());
    for part in parts {
        checked.push(check_part(part)?);
    }
    let path = checked.join("/");
    if is_automatic(&path) {
        return Err(NameError::Year);
    }
    Ok(path)
}

fn check_part(name: &str) -> Result<String, NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_NAME {
        return Err(NameError::TooLong);
    }
    if name.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control()) {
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

/// Whether `dir`, relative to the archive root, is a folder PhotoCoop fills by date: the root,
/// a year (`2026`) or a month of a year (`2026/12`).
pub fn is_automatic(dir: &str) -> bool {
    let year = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit());
    let month = |s: &str| s.len() == 2 && s.parse::<u8>().is_ok_and(|m| (1..=12).contains(&m));
    match dir.split_once('/') {
        None => dir.is_empty() || year(dir),
        Some((y, m)) => year(y) && month(m),
    }
}

/// The folder of the user that file `rel_path` is in, or `None` for an automatic folder.
pub fn folder_of(rel_path: &str) -> Option<&str> {
    let dir = rel_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    (!is_automatic(dir)).then_some(dir)
}

/// The folder of `rel_path`, automatic or not.
fn parent(rel_path: &str) -> &str {
    rel_path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// How a file can get into a folder, from the copies the archive has of its content.
#[derive(Clone, Debug, PartialEq)]
pub enum Placing {
    /// A copy is in the folder already.
    There(Photo),
    /// A copy in an automatic folder can be moved there.
    Move(Photo),
    /// The only copies are in other folders of the user: this one is copied.
    Copy(Photo),
    /// The archive does not have it.
    New,
}

/// The files of the archive with content `hash` that are still there, the first recorded
/// first.
pub fn copies(
    archive: &Archive,
    index: &Index,
    archive_id: i64,
    hash: &blake3::Hash,
) -> Result<Vec<Photo>, IndexError> {
    Ok(index
        .photos_with_hash(archive_id, hash)?
        .into_iter()
        .filter(|p| {
            fs::metadata(archive.path_of(&p.rel_path)).is_ok_and(|m| m.is_file() && m.len() == p.size)
        })
        .collect())
}

/// How content `hash` gets into folder `dir`. Copies whose file is gone are left out.
pub fn placing(
    archive: &Archive,
    index: &Index,
    archive_id: i64,
    hash: &blake3::Hash,
    dir: &str,
) -> Result<Placing, IndexError> {
    let copies = copies(archive, index, archive_id, hash)?;
    let same = |p: &&Photo| parent(&p.rel_path).eq_ignore_ascii_case(dir);
    Ok(if let Some(p) = copies.iter().find(same) {
        Placing::There(p.clone())
    } else if let Some(p) = copies.iter().find(|p| folder_of(&p.rel_path).is_none()) {
        Placing::Move(p.clone())
    } else if let Some(p) = copies.into_iter().next() {
        Placing::Copy(p)
    } else {
        Placing::New
    })
}

/// Moves file `photo` of the archive into folder `dir` (relative to the root), under its name
/// or a numbered one if the name is taken by another file. If `dir` holds the same content
/// under that name, the file is dropped instead, as a duplicate. The automatic folders it
/// leaves empty are removed. Its path in the archive afterwards.
pub fn move_photo(archive: &Archive, index: &Index, photo: &Photo, dir: &str) -> Result<String, FolderError> {
    let from_dir = parent(&photo.rel_path);
    if from_dir.eq_ignore_ascii_case(dir) {
        return Ok(photo.rel_path.clone());
    }
    let source = archive.path_of(&photo.rel_path);
    let name = photo.rel_path.rsplit('/').next().unwrap_or(&photo.rel_path);
    let dest = archive.path_of(&join(dir, name));
    let rel_path = match verified_copy::place(&dest, photo.hash, photo.size)? {
        Placement::Same => {
            // Only a true duplicate goes: not a file changed by hand since it was recorded.
            if hash_file(&source)?.0 != photo.hash {
                return Err(
                    io::Error::other(format!("{} changed since it was recorded", source.display())).into()
                );
            }
            let rel_path = relative(archive, &dest)?;
            fs::remove_file(&source)?;
            match index.find_by_path(index.archive_id(archive)?, &rel_path)? {
                Some(_) => index.remove_photo(photo.id)?,
                None => index.move_photo(photo.id, &rel_path)?,
            }
            rel_path
        }
        Placement::Free(path) => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::rename(&source, &path)?;
            let rel_path = relative(archive, &path)?;
            index.move_photo(photo.id, &rel_path)?;
            rel_path
        }
    };
    remove_empty_automatic(archive, from_dir);
    Ok(rel_path)
}

/// Copies file `photo` of the archive into folder `dir`, verified, and records the copy. Its
/// path in the archive.
pub fn copy_photo(archive: &Archive, index: &Index, photo: &Photo, dir: &str) -> Result<String, FolderError> {
    let source = archive.path_of(&photo.rel_path);
    let name = photo.rel_path.rsplit('/').next().unwrap_or(&photo.rel_path);
    let mut reader = File::open(&source)?;
    let modified = dating::time_of_copy(photo.taken.as_ref())
        .or_else(|| fs::metadata(&source).and_then(|m| m.modified()).ok());
    let tmp = archive.tmp_dir();
    let staged = verified_copy::stage(&mut reader, &tmp, name, Some(photo.size), modified, &mut |_| {})
        .map_err(io_error)?;
    platform::hide(&tmp);
    let copied = staged.commit(&archive.path_of(&join(dir, name))).map_err(io_error)?;
    let rel_path = relative(archive, &copied.path)?;
    let archive_id = index.archive_id(archive)?;
    if copied.outcome == Outcome::Copied || index.find_by_path(archive_id, &rel_path)?.is_none() {
        index.copy_photo(photo.id, &rel_path)?;
    }
    Ok(rel_path)
}

/// What [`move_to`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MoveReport {
    pub moved: usize,
    /// Already in that folder.
    pub already: usize,
    /// Not moved: path in the archive, error.
    pub failed: Vec<(String, String)>,
}

/// Moves the files of the archive `photo_ids` into folder `dir` of the user, or back into the
/// automatic folders when `dir` is `None` (by date when `split_by_date`). Unknown ids are left
/// out.
pub fn move_to(
    archive: &Archive,
    index: &Index,
    photo_ids: &[i64],
    dir: Option<&str>,
    split_by_date: bool,
) -> Result<MoveReport, FolderError> {
    let dir = dir.map(check_path).transpose()?;
    let archive_id = index.archive_id(archive)?;
    let mut report = MoveReport::default();
    for &id in photo_ids {
        let Some(photo) = index.photo(archive_id, id)? else { continue };
        let target = match &dir {
            Some(dir) => dir.clone(),
            None => {
                let day = photo.taken.map(|t| t.local).unwrap_or_else(crate::import::today);
                archive::folder_for(&day, split_by_date).to_string_lossy().replace('\\', "/")
            }
        };
        if parent(&photo.rel_path).eq_ignore_ascii_case(&target) {
            report.already += 1;
            continue;
        }
        match move_photo(archive, index, &photo, &target) {
            Ok(_) => report.moved += 1,
            Err(FolderError::Index(err)) => return Err(err.into()),
            Err(err) => report.failed.push((photo.rel_path.clone(), err.to_string())),
        }
    }
    Ok(report)
}

/// Takes a file out of the archive, on the word of the user: `recycle` puts it where they can take
/// it back. If that fails nothing changes. The other files with the same content stay. Returns the
/// path it had.
pub fn discard<E: From<IndexError> + From<io::Error>>(
    archive: &Archive,
    index: &Index,
    photo_id: i64,
    recycle: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<PathBuf, E> {
    let archive_id = index.archive_id(archive)?;
    let photo = index.photo(archive_id, photo_id)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let path = archive.path_of(&photo.rel_path);
    // Already removed by hand: there is only the index to put right.
    if path.is_file() {
        recycle(&path)?;
    }
    let last = copies(archive, index, archive_id, &photo.hash)?.iter().all(|p| p.id == photo_id);
    index.discard(archive_id, &photo, last)?;
    remove_empty_automatic(archive, parent(&photo.rel_path));
    Ok(path)
}

fn io_error(err: CopyError) -> io::Error {
    match err {
        CopyError::Read(err) | CopyError::Write(err) => err,
        err => io::Error::other(err.to_string()),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

fn relative(archive: &Archive, path: &Path) -> io::Result<String> {
    archive
        .relative(path)
        .ok_or_else(|| io::Error::other(format!("{} is outside the archive", path.display())))
}

/// Removes `dir` and then its year, if they are automatic folders left empty.
fn remove_empty_automatic(archive: &Archive, dir: &str) {
    let mut dir = dir.to_string();
    while !dir.is_empty() && is_automatic(&dir) {
        if fs::remove_dir(archive.path_of(&dir)).is_err() {
            break;
        }
        dir = parent(&dir).to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::DateTime;
    use crate::dating::{DateSource, Taken};
    use crate::index::NewPhoto;
    use crate::scan::{MediaKind, Origin};
    use crate::source::SourceEntry;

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
        /// Writes a file of the archive and records it, taken on 6 December 2026.
        fn add(&self, rel_path: &str, data: &[u8]) -> i64 {
            let path = self.archive.path_of(rel_path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, data).unwrap();
            let taken = Taken {
                local: DateTime { year: 2026, month: 12, day: 6, hour: 10, minute: 0, second: 0 },
                offset: None,
                has_time: true,
                source: DateSource::Exif,
            };
            let photo = NewPhoto {
                rel_path,
                hash: blake3::hash(data),
                size: data.len() as u64,
                kind: MediaKind::Photo,
                origin: Origin::Camera,
                taken: Some(taken),
                meta: None,
            };
            let id = self.index.archive_id(&self.archive).unwrap();
            self.index.add_photo(id, &photo, None).unwrap()
        }

        fn paths(&self) -> Vec<String> {
            let id = self.index.archive_id(&self.archive).unwrap();
            let mut paths: Vec<String> =
                self.index.photos(id).unwrap().into_iter().map(|p| p.rel_path).collect();
            paths.sort();
            paths
        }

        fn exists(&self, rel_path: &str) -> bool {
            self.archive.path_of(rel_path).is_file()
        }
    }

    #[test]
    fn names_and_paths() {
        assert_eq!(check_path("  Vacanze di natale 2026 "), Ok("Vacanze di natale 2026".into()));
        assert_eq!(check_path("Viaggi\\ Giappone"), Ok("Viaggi/Giappone".into()));
        assert_eq!(check_path("2025/Natale"), Ok("2025/Natale".into()));
        assert_eq!(check_path("12"), Ok("12".into()));
        assert_eq!(check_path("   "), Err(NameError::Empty));
        assert_eq!(check_path("a//b"), Err(NameError::Empty));
        assert_eq!(check_path(&"x".repeat(MAX_NAME + 1)), Err(NameError::TooLong));
        assert_eq!(check_path("Mare: 2026"), Err(NameError::Character));
        assert_eq!(check_path(".nascosta"), Err(NameError::Dot));
        assert_eq!(check_path("con"), Err(NameError::Reserved));
        assert_eq!(check_path("2026"), Err(NameError::Year));
        assert_eq!(check_path("2026/12"), Err(NameError::Year));
    }

    #[test]
    fn automatic_folders() {
        for dir in ["", "2026", "2026/01", "2026/12"] {
            assert!(is_automatic(dir), "{dir}");
        }
        for dir in ["Natale", "2026/13", "2026/1", "2026/12/Natale", "202/12", "Album/Mare"] {
            assert!(!is_automatic(dir), "{dir}");
        }
        assert_eq!(folder_of("2026/12/a.jpg"), None);
        assert_eq!(folder_of("a.jpg"), None);
        assert_eq!(folder_of("Natale/a.jpg"), Some("Natale"));
        assert_eq!(folder_of("Viaggi/Giappone/a.jpg"), Some("Viaggi/Giappone"));
        assert_eq!(folder_of("2026/12/Natale/a.jpg"), Some("2026/12/Natale"));
    }

    #[test]
    fn placing_prefers_the_folder_then_the_months() {
        let s = setup();
        let id = s.index.archive_id(&s.archive).unwrap();
        let hash = blake3::hash(b"a");
        assert_eq!(placing(&s.archive, &s.index, id, &hash, "Natale").unwrap(), Placing::New);
        s.add("Mare/a.jpg", b"a");
        assert!(matches!(placing(&s.archive, &s.index, id, &hash, "Natale").unwrap(), Placing::Copy(_)));
        s.add("2026/12/a.jpg", b"a");
        let Placing::Move(p) = placing(&s.archive, &s.index, id, &hash, "Natale").unwrap() else { panic!() };
        assert_eq!(p.rel_path, "2026/12/a.jpg");
        assert!(matches!(placing(&s.archive, &s.index, id, &hash, "mare").unwrap(), Placing::There(_)));
        // A copy whose file is gone does not count.
        fs::remove_file(s.archive.path_of("Mare/a.jpg")).unwrap();
        assert!(matches!(placing(&s.archive, &s.index, id, &hash, "Mare").unwrap(), Placing::Move(_)));
    }

    #[test]
    fn moving_into_a_folder_and_back() {
        let s = setup();
        let a = s.add("2026/12/a.jpg", b"a");
        let b = s.add("2026/12/b.jpg", b"b");
        let report = move_to(&s.archive, &s.index, &[a, b, 999], Some("Natale"), true).unwrap();
        assert_eq!((report.moved, report.already, report.failed.len()), (2, 0, 0));
        assert_eq!(s.paths(), ["Natale/a.jpg", "Natale/b.jpg"]);
        assert!(s.exists("Natale/a.jpg") && !s.exists("2026/12/a.jpg"));
        // The month and the year were left empty: gone.
        assert!(!s.archive.path_of("2026").exists());

        assert_eq!(move_to(&s.archive, &s.index, &[a], Some("natale"), true).unwrap().already, 1);
        // From a folder to another: moved, not copied.
        move_to(&s.archive, &s.index, &[a], Some("Viaggi/Giappone"), true).unwrap();
        assert_eq!(s.paths(), ["Natale/b.jpg", "Viaggi/Giappone/a.jpg"]);
        // Back by date.
        move_to(&s.archive, &s.index, &[a], None, true).unwrap();
        assert_eq!(s.paths(), ["2026/12/a.jpg", "Natale/b.jpg"]);
        move_to(&s.archive, &s.index, &[b], None, false).unwrap();
        assert_eq!(s.paths(), ["2026/12/a.jpg", "b.jpg"]);
        assert!(s.exists("b.jpg"));
        // A folder of the user that was emptied stays: it is the user's.
        assert!(s.archive.path_of("Natale").is_dir());

        assert!(matches!(
            move_to(&s.archive, &s.index, &[a], Some("2026"), true),
            Err(FolderError::Name(NameError::Year))
        ));
    }

    #[test]
    fn moving_onto_a_name_in_use() {
        let s = setup();
        let a = s.add("2026/12/a.jpg", b"new");
        s.add("Natale/a.jpg", b"other");
        move_to(&s.archive, &s.index, &[a], Some("Natale"), true).unwrap();
        assert_eq!(s.paths(), ["Natale/a (1).jpg", "Natale/a.jpg"]);
        // The same content under the same name: the moved file was a duplicate, it goes.
        let b = s.add("2026/12/b.jpg", b"same");
        s.add("Natale/b.jpg", b"same");
        move_to(&s.archive, &s.index, &[b], Some("Natale"), true).unwrap();
        assert_eq!(s.paths(), ["Natale/a (1).jpg", "Natale/a.jpg", "Natale/b.jpg"]);
        assert!(!s.exists("2026/12/b.jpg"));
    }

    #[test]
    fn discarding_one_file_at_a_time() {
        let s = setup();
        let a = s.add("2026/12/a.jpg", b"a");
        let copy = s.add("Natale/a.jpg", b"a");
        let hash = blake3::hash(b"a");
        let id = s.index.archive_id(&s.archive).unwrap();
        let discard = |photo, recycle: &dyn Fn(&Path) -> io::Result<()>| {
            discard::<FolderError>(&s.archive, &s.index, photo, |path| Ok(recycle(path)?))
        };
        // Without a bin nothing changes.
        assert!(discard(a, &|_| Err(io::Error::other("no bin"))).is_err());
        assert_eq!(s.paths(), ["2026/12/a.jpg", "Natale/a.jpg"]);
        assert!(s.exists("2026/12/a.jpg"));

        discard(a, &|path| fs::remove_file(path)).unwrap();
        assert_eq!(s.paths(), ["Natale/a.jpg"]);
        assert!(s.exists("Natale/a.jpg") && !s.archive.path_of("2026").exists());
        let phone = SourceEntry { path: "a.jpg".into(), size: 1, modified: None, locator: None };
        s.index.record_source_file(id, "phone", &phone, &hash).unwrap();
        let discarded = || s.index.discarded(id, "phone", std::slice::from_ref(&phone)).unwrap()[0];
        assert!(!discarded());
        // Taken back, with its month, which had been removed.
        fs::create_dir_all(s.archive.path_of("2026/12")).unwrap();
        fs::write(s.archive.path_of("2026/12/a.jpg"), b"a").unwrap();
        let gone = || ["2026/12/a.jpg".to_string(), "2026/12/b.jpg".to_string()];
        assert_eq!(s.index.take_back(&s.archive, &gone()).unwrap(), 1);
        assert_eq!(s.index.take_back(&s.archive, &gone()).unwrap(), 0);
        assert_eq!(s.paths(), ["2026/12/a.jpg", "Natale/a.jpg"]);
        let back = s.index.find_by_path(id, "2026/12/a.jpg").unwrap().unwrap().id;
        assert!(back > copy);
        discard(back, &|path| fs::remove_file(path)).unwrap();

        // The last one, already removed by hand.
        fs::remove_file(s.archive.path_of("Natale/a.jpg")).unwrap();
        discard(copy, &|_| panic!("nothing to recycle")).unwrap();
        assert!(s.paths().is_empty() && discarded());
        assert!(matches!(discard(copy, &|_| Ok(())), Err(FolderError::Io(_))));
    }

    #[test]
    fn copying_into_a_second_folder() {
        let s = setup();
        let a = s.add("Mare/a.jpg", b"a");
        let photo = s.index.photo(s.index.archive_id(&s.archive).unwrap(), a).unwrap().unwrap();
        assert_eq!(copy_photo(&s.archive, &s.index, &photo, "Natale").unwrap(), "Natale/a.jpg");
        assert_eq!(s.paths(), ["Mare/a.jpg", "Natale/a.jpg"]);
        assert_eq!(fs::read(s.archive.path_of("Natale/a.jpg")).unwrap(), b"a");
        let id = s.index.archive_id(&s.archive).unwrap();
        let copy = s.index.find_by_path(id, "Natale/a.jpg").unwrap().unwrap();
        assert_eq!((copy.hash, copy.taken), (photo.hash, photo.taken));
        // Again: nothing new.
        copy_photo(&s.archive, &s.index, &photo, "Natale").unwrap();
        assert_eq!(s.paths().len(), 2);
    }
}
