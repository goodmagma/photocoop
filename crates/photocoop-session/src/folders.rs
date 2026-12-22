//! The folders of the archive: by year and month, or chosen by the user (see
//! [`photocoop_core::folders`]).

use std::path::PathBuf;

use photocoop_core::archive::Archive;
use photocoop_core::folders::{self, FolderError, NameError};
use photocoop_core::index::Index;
use serde::Serialize;

use crate::error::UiError;
use crate::{Engine, Event, lock};

/// Folders remembered as the last used, for the copy dialog.
const RECENT: usize = 20;

/// A folder of the user, with the files of the archive in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderInfo {
    /// Relative to the archive folder, with `/` between its parts.
    pub path: String,
    /// The files in it, by id in the index, newest first.
    pub ids: Vec<u32>,
}

/// What moving files to a folder did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Moved {
    pub moved: usize,
    /// Already in that folder.
    pub already: usize,
    /// Not moved: their file could not be moved.
    pub failed: usize,
}

impl From<FolderError> for UiError {
    fn from(err: FolderError) -> UiError {
        match err {
            FolderError::Name(name) => name.into(),
            FolderError::Index(err) => err.into(),
            FolderError::Io(err) => err.into(),
        }
    }
}

impl From<NameError> for UiError {
    fn from(err: NameError) -> UiError {
        let code = match err {
            NameError::Empty => "folderEmpty",
            NameError::TooLong => "folderTooLong",
            NameError::Character => "folderCharacter",
            NameError::Dot => "folderDot",
            NameError::Reserved => "folderReserved",
            NameError::Year => "folderYear",
        };
        UiError::new(code, err.to_string())
    }
}

impl Engine {
    /// The archive folder of the settings, which must be there: a folder with the same path on
    /// another disk, which took the letter of the disk of the archive, is not it.
    pub(crate) fn archive(&self) -> Result<Archive, UiError> {
        let root =
            self.settings().archive.ok_or_else(|| UiError::new("noArchive", "no archive folder chosen"))?;
        let missing = || UiError::new("archiveMissing", root.display().to_string());
        if !root.is_dir() {
            return Err(missing());
        }
        let known = Index::open(&self.index_path())?.archives_at(&root)?;
        if known.is_empty() {
            return Ok(Archive::open_or_create(&root)?);
        }
        Archive::open(&root)?.filter(|a| known.iter().any(|id| id == a.id())).ok_or_else(missing)
    }

    /// The folders of the user in the archive that hold photos: the last used first, then by
    /// name.
    pub fn folders(&self) -> Result<Vec<FolderInfo>, UiError> {
        let archive = self.archive()?;
        let index = Index::open(&self.index_path())?;
        let mut found: Vec<FolderInfo> = Vec::new();
        for p in index.gallery(index.archive_id(&archive)?)? {
            let Some(dir) = folders::folder_of(&p.photo.rel_path) else { continue };
            match found.iter_mut().find(|f| f.path.eq_ignore_ascii_case(dir)) {
                Some(folder) => folder.ids.push(p.photo.id as u32),
                None => found.push(FolderInfo { path: dir.to_string(), ids: vec![p.photo.id as u32] }),
            }
        }
        let recent = self.settings().recent_folders;
        let rank =
            |f: &FolderInfo| recent.iter().position(|r| r.eq_ignore_ascii_case(&f.path)).unwrap_or(RECENT);
        found.sort_by(|a, b| {
            rank(a).cmp(&rank(b)).then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
        });
        Ok(found)
    }

    /// A folder name as it will be written, or why it cannot be one.
    pub(crate) fn check_folder(&self, folder: &str) -> Result<String, UiError> {
        Ok(folders::check_path(folder)?)
    }

    /// Moves files of the gallery `generation` into `folder`, or back into the year and month
    /// folders when `None`.
    pub fn move_to_folder(
        &self,
        generation: u64,
        ids: &[u32],
        folder: Option<&str>,
    ) -> Result<Moved, UiError> {
        let session = self.session_of(generation)?;
        let archive = session.archive().cloned().ok_or_else(|| UiError::new("other", "not the archive"))?;
        let ids: Vec<i64> = ids.iter().map(|&id| i64::from(id)).collect();
        let split_by_date = self.settings().split_by_date;
        let report = {
            let _writing = lock(&self.inner.write_lock);
            let index = Index::open(&self.index_path())?;
            let report = folders::move_to(&archive, &index, &ids, folder, split_by_date)?;
            session.load_gallery(&index)?;
            report
        };
        if let Some(folder) = folder {
            self.remember_folder(&folders::check_path(folder)?)?;
        }
        (self.inner.emit)(Event::ItemsChanged { session: generation });
        Ok(Moved { moved: report.moved, already: report.already, failed: report.failed.len() })
    }

    /// Puts a file of the gallery `generation` in the Recycle Bin. The phone keeps its own.
    pub fn delete_photo(&self, generation: u64, id: u32) -> Result<(), UiError> {
        let session = self.session_of(generation)?;
        let archive = session.archive().cloned().ok_or_else(|| UiError::new("other", "not the archive"))?;
        // A deletion that frees space relies on the files of the archive.
        if self.is_busy() {
            return Err(UiError::new("copyRunning", "a copy or a deletion is running"));
        }
        let source = lock(&self.inner.session).clone();
        let marked = {
            let _writing = lock(&self.inner.write_lock);
            let index = Index::open(&self.index_path())?;
            let path = folders::discard(&archive, &index, i64::from(id), &*self.inner.bin)?;
            lock(&self.inner.deleted).push(path);
            session.load_gallery(&index)?;
            // The list of the phone tells what is in the archive.
            source.filter(|s| s.is_listed() && s.mark_archived(&archive, &index).is_ok())
        };
        (self.inner.emit)(Event::ItemsChanged { session: generation });
        if let Some(source) = marked {
            (self.inner.emit)(Event::ItemsChanged { session: source.generation() });
        }
        self.inner.search.wake();
        Ok(())
    }

    /// Looks whether files deleted since the app started were taken back from the bin, and shows
    /// them again. Those of the times before are found by the check of the archive.
    pub fn take_back(&self) -> Result<(), UiError> {
        let gallery = lock(&self.inner.gallery).clone();
        let Some((gallery, archive)) = gallery.and_then(|g| Some((g.clone(), g.archive()?.clone()))) else {
            return Ok(());
        };
        let mut back = lock(&self.inner.deleted).clone();
        back.retain(|path| path.is_file());
        // During a copy, or a deletion on the phone, they wait for the next time.
        if back.is_empty() || self.is_busy() {
            return Ok(());
        }
        let added = {
            let _writing = lock(&self.inner.write_lock);
            let index = Index::open(&self.index_path())?;
            let rel_paths: Vec<String> = back.iter().filter_map(|path| archive.relative(path)).collect();
            let added = index.take_back(&archive, &rel_paths)?;
            if added > 0 {
                gallery.load_gallery(&index)?;
            }
            added
        };
        lock(&self.inner.deleted).retain(|path| !back.contains(path));
        if added > 0 {
            (self.inner.emit)(Event::ItemsChanged { session: gallery.generation() });
            self.inner.search.wake();
        }
        Ok(())
    }

    /// Puts `folder` first among the last used.
    pub(crate) fn remember_folder(&self, folder: &str) -> Result<(), UiError> {
        self.update_settings(|s| {
            s.recent_folders.retain(|f| !f.eq_ignore_ascii_case(folder));
            s.recent_folders.insert(0, folder.to_string());
            s.recent_folders.truncate(RECENT);
        })
    }

    /// The full path of a folder of the archive, to open it in the file manager.
    pub fn folder_path(&self, folder: &str) -> Result<PathBuf, UiError> {
        let archive = self.archive()?;
        let path = archive.path_of(&folders::check_path(folder)?);
        if !path.is_dir() {
            return Err(UiError::new("notFound", path.display().to_string()));
        }
        Ok(path)
    }
}
