//! [`LocalSource`]: a folder on the computer, an external disk or a memory card, as a
//! [`Source`].

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::scan::ScanRules;
use crate::source::{ErrorKind, Source, SourceEntry, SourceError};
use crate::walk::{Node, WalkStats, walk_tree};

/// A folder on the computer, opened read-only.
pub struct LocalSource {
    id: String,
    label: String,
    root: PathBuf,
}

impl LocalSource {
    /// Opens the folder `root`, which must exist.
    pub fn open(root: impl Into<PathBuf>) -> Result<LocalSource, SourceError> {
        let root = root.into();
        if !fs::metadata(&root)?.is_dir() {
            return Err(SourceError::new(ErrorKind::NotFound, format!("{} is not a folder", root.display())));
        }
        let label = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string());
        Ok(LocalSource { id: format!("folder:{}", root.display()), label, root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The local path of a source path. Refuses paths that would leave the root.
    fn local_path(&self, path: &str) -> Result<PathBuf, SourceError> {
        let relative = Path::new(path);
        let safe = relative.components().all(|c| matches!(c, Component::Normal(_)));
        if !safe {
            return Err(SourceError::new(ErrorKind::NotFound, format!("invalid path \"{path}\"")));
        }
        Ok(self.root.join(relative))
    }

    fn list(&self, dir: &Path, is_root: bool) -> Result<Vec<Node<PathBuf>>, SourceError> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            // A folder the user cannot open, e.g. "System Volume Information" at the root of a
            // disk, is left out rather than stopping the whole scan.
            Err(err) if !is_root && err.kind() == io::ErrorKind::PermissionDenied => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry?;
            let file_type = entry.file_type()?;
            // Links could lead outside the folder or into a loop.
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if file_type.is_dir() {
                out.push(Node::Dir { name, handle: entry.path() });
            } else if file_type.is_file() {
                let meta = entry.metadata()?;
                out.push(Node::File {
                    name,
                    size: meta.len(),
                    modified: modified(&meta),
                    handle: entry.path(),
                });
            }
        }
        Ok(out)
    }

    /// The file at `path`, without walking through the folder.
    pub fn entry(&self, path: &str) -> Result<SourceEntry, SourceError> {
        let meta = fs::metadata(self.local_path(path)?)?;
        if !meta.is_file() {
            return Err(io::Error::from(io::ErrorKind::NotFound).into());
        }
        Ok(SourceEntry { path: path.into(), size: meta.len(), modified: modified(&meta), locator: None })
    }
}

fn modified(meta: &fs::Metadata) -> Option<i64> {
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_secs() as i64)
}

impl Source for LocalSource {
    fn id(&self) -> &str {
        &self.id
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn walk(
        &self,
        root: &str,
        rules: &ScanRules,
        visit: &mut dyn FnMut(SourceEntry),
    ) -> Result<WalkStats, SourceError> {
        let root = root.trim_matches('/');
        let start = self.local_path(root)?;
        walk_tree(
            root,
            start.clone(),
            rules,
            &mut |dir: &PathBuf, _| self.list(dir, *dir == start),
            &|_| None,
            visit,
        )
    }

    fn open(&self, entry: &SourceEntry) -> Result<Box<dyn Read + Send + '_>, SourceError> {
        Ok(Box::new(File::open(self.local_path(&entry.path)?)?))
    }

    fn read_at(&self, entry: &SourceEntry, offset: u64, len: usize) -> Result<Vec<u8>, SourceError> {
        let mut file = File::open(self.local_path(&entry.path)?)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut out = Vec::new();
        file.take(len as u64).read_to_end(&mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (tempfile::TempDir, LocalSource) {
        let dir = tempfile::tempdir().unwrap();
        for (path, data) in [
            ("DCIM/Camera/IMG_20261127_201003.jpg", "a"),
            ("DCIM/Camera/.trashed-1-IMG.jpg", "b"),
            ("DCIM/Camera/notes.txt", "c"),
            ("Vacanze/Sent/IMG_2.jpg", "dd"),
        ] {
            let full = dir.path().join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, data).unwrap();
        }
        let source = LocalSource::open(dir.path()).unwrap();
        (dir, source)
    }

    #[test]
    fn walks_and_reads() {
        let (_dir, source) = tree();
        let mut entries = Vec::new();
        let stats = source.walk("", &ScanRules::folder(), &mut |e| entries.push(e)).unwrap();
        let paths: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["DCIM/Camera/IMG_20261127_201003.jpg", "Vacanze/Sent/IMG_2.jpg"]);
        assert_eq!(stats.skipped_files, 2);
        assert_eq!(entries[1].size, 2);
        assert!(entries[0].modified.unwrap() > 1_600_000_000);

        let mut data = String::new();
        source.open(&entries[1]).unwrap().read_to_string(&mut data).unwrap();
        assert_eq!(data, "dd");
        assert_eq!(source.read_at(&entries[1], 1, 10).unwrap(), b"d");
        assert_eq!(source.read_at(&entries[1], 9, 10).unwrap(), b"");
    }

    #[test]
    fn walks_a_subfolder() {
        let (_dir, source) = tree();
        let mut paths = Vec::new();
        source.walk("DCIM/Camera", &ScanRules::folder(), &mut |e| paths.push(e.path)).unwrap();
        assert_eq!(paths, ["DCIM/Camera/IMG_20261127_201003.jpg"]);
    }

    #[test]
    fn refuses_paths_outside_the_root() {
        let (_dir, source) = tree();
        let entry = SourceEntry { path: "../secret.jpg".into(), size: 1, modified: None, locator: None };
        assert_eq!(source.open(&entry).err().map(|e| e.kind), Some(ErrorKind::NotFound));
        let missing = SourceEntry { path: "DCIM/none.jpg".into(), ..entry };
        assert_eq!(source.open(&missing).err().map(|e| e.kind), Some(ErrorKind::NotFound));
    }

    #[test]
    fn a_file_is_not_a_folder() {
        let (dir, _source) = tree();
        let file = dir.path().join("DCIM/Camera/notes.txt");
        assert_eq!(LocalSource::open(file).err().map(|e| e.kind), Some(ErrorKind::NotFound));
    }
}
