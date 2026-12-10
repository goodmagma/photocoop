//! The albums of the archive shown in the gallery: folders `Album/<name>` (see
//! [`photocoop_core::album`]).

use std::path::PathBuf;
use std::sync::Arc;

use photocoop_core::album::{ALBUM_DIR, AlbumError, Albums, NameError};
use photocoop_core::archive::Archive;
use photocoop_core::index::Index;
use serde::Serialize;

use crate::error::UiError;
use crate::session::Session;
use crate::{Engine, Event, lock};

/// An album as the gallery shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumInfo {
    pub id: i64,
    pub name: String,
    /// The files of the gallery in the album, by id.
    pub ids: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumList {
    pub albums: Vec<AlbumInfo>,
    /// The disk of the archive has hard links: albums take no extra space.
    pub links: bool,
    /// The folder of the albums.
    pub folder: String,
}

/// What adding files to an album did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumAdded {
    /// Added, as hard links or as copies.
    pub added: usize,
    /// Of those, the copies, on a disk without hard links.
    pub copied: usize,
    /// Already in the album.
    pub already: usize,
    /// Not added: their file could not be read or written.
    pub failed: usize,
}

/// What taking files out of an album, or deleting it, did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRemoved {
    pub removed: usize,
    /// Left in the album folder: the only copy in the archive, or changed by hand.
    pub kept: usize,
    /// Deleting: the folder is still there, with files that are not copies of the archive.
    pub folder_left: bool,
}

impl From<AlbumError> for UiError {
    fn from(err: AlbumError) -> UiError {
        let detail = err.to_string();
        match err {
            AlbumError::Name(name) => UiError::new(name_code(name), detail),
            AlbumError::Exists => UiError::new("albumExists", detail),
            AlbumError::NotFound => UiError::new("notFound", detail),
            AlbumError::Index(err) => err.into(),
            AlbumError::Io(err) => err.into(),
        }
    }
}

fn name_code(err: NameError) -> &'static str {
    match err {
        NameError::Empty => "albumEmpty",
        NameError::TooLong => "albumTooLong",
        NameError::Character => "albumCharacter",
        NameError::Dot => "albumDot",
        NameError::Reserved => "albumReserved",
    }
}

impl Engine {
    /// The gallery `generation` and its archive.
    fn gallery_of(&self, generation: u64) -> Result<(Arc<Session>, Archive), UiError> {
        let session = self.session_of(generation)?;
        let archive = session.archive().cloned().ok_or_else(|| UiError::new("other", "not the archive"))?;
        Ok((session, archive))
    }

    /// The albums of the archive shown in gallery `generation`, by name.
    pub fn albums(&self, generation: u64) -> Result<AlbumList, UiError> {
        let (session, archive) = self.gallery_of(generation)?;
        let index = Index::open(&self.index_path())?;
        let albums = index
            .albums(index.archive_id(&archive)?)?
            .into_iter()
            .map(|(album, ids)| AlbumInfo {
                id: album.id,
                name: album.name,
                ids: ids.into_iter().map(|id| id as u32).collect(),
            })
            .collect();
        Ok(AlbumList {
            albums,
            links: session.links_supported(&archive),
            folder: archive.root().join(ALBUM_DIR).display().to_string(),
        })
    }

    /// Runs `change` on the albums, with the index locked for writing.
    fn change_albums<T>(
        &self,
        generation: u64,
        change: impl FnOnce(&Albums<'_>) -> Result<T, AlbumError>,
    ) -> Result<T, UiError> {
        let (_, archive) = self.gallery_of(generation)?;
        let _writing = lock(&self.inner.write_lock);
        let index = Index::open(&self.index_path())?;
        let albums = Albums::new(&archive, &index)?;
        Ok(change(&albums)?)
    }

    /// Creates an empty album; its id.
    pub fn create_album(&self, generation: u64, name: &str) -> Result<i64, UiError> {
        self.change_albums(generation, |albums| albums.create(name))
    }

    /// Puts files of the gallery into an album.
    pub fn add_to_album(&self, generation: u64, album: i64, ids: &[u32]) -> Result<AlbumAdded, UiError> {
        let ids: Vec<i64> = ids.iter().map(|&id| i64::from(id)).collect();
        let report = self.change_albums(generation, |albums| albums.add(album, &ids))?;
        Ok(AlbumAdded {
            added: report.linked + report.copied,
            copied: report.copied,
            already: report.already,
            failed: report.failed.len(),
        })
    }

    /// Takes files of the gallery out of an album. Their month folders are not touched.
    pub fn remove_from_album(
        &self,
        generation: u64,
        album: i64,
        ids: &[u32],
    ) -> Result<AlbumRemoved, UiError> {
        let ids: Vec<i64> = ids.iter().map(|&id| i64::from(id)).collect();
        let report = self.change_albums(generation, |albums| albums.remove(album, &ids))?;
        Ok(AlbumRemoved { removed: report.removed, kept: report.kept.len(), folder_left: false })
    }

    /// Renames an album and its folder.
    pub fn rename_album(&self, generation: u64, album: i64, name: &str) -> Result<(), UiError> {
        self.change_albums(generation, |albums| albums.rename(album, name))?;
        // Files found only in this album moved with its folder.
        self.reload_gallery(generation)
    }

    /// Deletes an album: its folder, not the photos of the months.
    pub fn delete_album(&self, generation: u64, album: i64) -> Result<AlbumRemoved, UiError> {
        let report = self.change_albums(generation, |albums| albums.delete(album))?;
        Ok(AlbumRemoved { removed: report.removed, kept: report.kept.len(), folder_left: report.folder_left })
    }

    /// The folder of an album, to open it in the file manager.
    pub fn album_folder(&self, generation: u64, album: i64) -> Result<PathBuf, UiError> {
        let (_, archive) = self.gallery_of(generation)?;
        let index = Index::open(&self.index_path())?;
        let found = index
            .album(index.archive_id(&archive)?, album)?
            .ok_or_else(|| UiError::new("notFound", format!("no album {album}")))?;
        Ok(archive.root().join(ALBUM_DIR).join(found.name))
    }

    /// Reads the files of the gallery again from the index and tells the window.
    fn reload_gallery(&self, generation: u64) -> Result<(), UiError> {
        let (session, _) = self.gallery_of(generation)?;
        session.load_gallery(&Index::open(&self.index_path())?)?;
        (self.inner.emit)(Event::ItemsChanged { session: generation });
        Ok(())
    }
}
