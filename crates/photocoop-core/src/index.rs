//! The index: a SQLite database in the user's profile that knows what each archive holds.
//!
//! It is a cache. The archive folder is the truth, and the index can be rebuilt from it
//! ([`Index::rescan`]). It records:
//!
//! - every archived file, with its BLAKE3 hash and metadata;
//! - the files of each source that have been archived, with their hash, so the photos of a
//!   phone can be marked "already in the archive" without reading them again;
//! - the albums, folders `Album/<name>`, and the files in them (see [`crate::album`]).
//!
//! They are joined by hash, so rebuilding the list of archived files keeps the others.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use crate::album::{self, ALBUM_DIR};
use crate::archive::Archive;
use crate::datetime::DateTime;
use crate::dating::{self, DateSource, Taken};
use crate::local::LocalSource;
use crate::metadata::{self, Metadata};
use crate::scan::{MediaKind, Origin, ScanRules, media_kind};
use crate::source::{Clock, Source, SourceEntry, SourceError};
use crate::verified_copy::hash_file;

/// Schema migrations, in order. `PRAGMA user_version` counts those applied.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE archive (
    id INTEGER PRIMARY KEY,
    uid TEXT NOT NULL UNIQUE,
    root TEXT NOT NULL,
    first_seen INTEGER NOT NULL
);

CREATE TABLE photo (
    id INTEGER PRIMARY KEY,
    archive_id INTEGER NOT NULL REFERENCES archive (id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    hash BLOB NOT NULL,
    size INTEGER NOT NULL,
    kind TEXT NOT NULL,
    origin TEXT NOT NULL,
    taken_local INTEGER,
    taken_offset INTEGER,
    taken_has_time INTEGER,
    taken_source TEXT,
    width INTEGER,
    height INTEGER,
    orientation INTEGER,
    duration_ms INTEGER,
    latitude REAL,
    longitude REAL,
    make TEXT,
    model TEXT,
    added_at INTEGER NOT NULL,
    UNIQUE (archive_id, rel_path)
);
CREATE INDEX photo_hash ON photo (archive_id, hash);
CREATE INDEX photo_taken ON photo (archive_id, taken_local);

CREATE TABLE source_file (
    archive_id INTEGER NOT NULL REFERENCES archive (id) ON DELETE CASCADE,
    source_id TEXT NOT NULL,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER,
    hash BLOB NOT NULL,
    seen_at INTEGER NOT NULL,
    PRIMARY KEY (archive_id, source_id, path)
) WITHOUT ROWID;
"#,
    r#"
CREATE TABLE album (
    id INTEGER PRIMARY KEY,
    archive_id INTEGER NOT NULL REFERENCES archive (id) ON DELETE CASCADE,
    name TEXT NOT NULL COLLATE NOCASE,
    UNIQUE (archive_id, name)
);

CREATE TABLE album_file (
    album_id INTEGER NOT NULL REFERENCES album (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    hash BLOB NOT NULL,
    PRIMARY KEY (album_id, name)
) WITHOUT ROWID;
"#,
    r#"
CREATE TABLE freed_file (
    id INTEGER PRIMARY KEY,
    archive_id INTEGER NOT NULL REFERENCES archive (id) ON DELETE CASCADE,
    source_id TEXT NOT NULL,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER,
    hash BLOB NOT NULL,
    archived_as TEXT NOT NULL,
    freed_at INTEGER NOT NULL
);
"#,
];

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("index database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("index: {0}")]
    Io(#[from] io::Error),
    #[error("index: {0}")]
    Source(#[from] SourceError),
    #[error("the index was written by a newer PhotoCoop (schema {found}, this one knows {known})")]
    TooNew { found: i64, known: i64 },
}

/// A file in the archive, as the index knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Photo {
    pub id: i64,
    /// Path relative to the archive root, with `/` separators.
    pub rel_path: String,
    pub hash: blake3::Hash,
    pub size: u64,
    pub kind: MediaKind,
    pub origin: Origin,
    pub taken: Option<Taken>,
}

/// A file in the archive with all the index knows about it, for the gallery.
#[derive(Clone, Debug, PartialEq)]
pub struct ArchivedPhoto {
    pub photo: Photo,
    /// Size, place, camera and duration as read when the file was recorded. The capture
    /// times are in [`Photo::taken`]: `exif_taken` and `video_created` stay empty.
    pub meta: Metadata,
    /// One of the source files with this content was in a WhatsApp `Sent` folder.
    pub sent: bool,
}

/// A file to record in the index.
#[derive(Clone, Debug)]
pub struct NewPhoto<'a> {
    pub rel_path: &'a str,
    pub hash: blake3::Hash,
    pub size: u64,
    pub kind: MediaKind,
    pub origin: Origin,
    pub taken: Option<Taken>,
    pub meta: Option<&'a Metadata>,
}

/// An album: a folder `Album/<name>` of the archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    pub id: i64,
    pub name: String,
}

/// A file in an album folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumFile {
    /// Its path inside the album folder, with `/` separators: usually just its name.
    pub name: String,
    pub size: u64,
    pub hash: blake3::Hash,
}

/// The content a source file had when it was copied, and the files of the archive with it.
pub type Copies = (blake3::Hash, Vec<String>);

/// A file deleted from a source to free space on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Freed {
    pub source_id: String,
    /// Its path on the source.
    pub path: String,
    pub size: u64,
    pub hash: blake3::Hash,
    /// The file of the archive checked just before deleting it.
    pub archived_as: String,
    /// Unix seconds.
    pub freed_at: i64,
}

/// What [`Index::rescan`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RescanReport {
    /// Files already in the index with the same size.
    pub unchanged: usize,
    /// Files added to the index, or updated because their size changed.
    pub added: usize,
    /// Index entries removed because their file is gone.
    pub removed: usize,
    /// Albums and files of albums found or gone.
    pub album_changes: usize,
    /// Files that could not be read, with the error.
    pub errors: Vec<(String, String)>,
}

impl RescanReport {
    /// Whether the gallery or the albums must be read again.
    pub fn changed(&self) -> bool {
        self.added + self.removed + self.album_changes > 0
    }
}

/// The index database.
pub struct Index {
    conn: Connection,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default()
}

impl Index {
    /// Opens the index at `path`, creating it and its folder if needed.
    pub fn open(path: &Path) -> Result<Index, IndexError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Index::init(Connection::open(path)?)
    }

    /// An index in memory, for tests.
    pub fn open_in_memory() -> Result<Index, IndexError> {
        Index::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Index, IndexError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let known = MIGRATIONS.len() as i64;
        if version > known {
            return Err(IndexError::TooNew { found: version, known });
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i as i64 + 1)?;
            tx.commit()?;
        }
        Ok(Index { conn })
    }

    /// The row id of an archive, registering it the first time. Records where it is now.
    pub fn archive_id(&self, archive: &Archive) -> Result<i64, IndexError> {
        let root = archive.root().to_string_lossy();
        Ok(self.conn.query_row(
            "INSERT INTO archive (uid, root, first_seen) VALUES (?1, ?2, ?3)
             ON CONFLICT (uid) DO UPDATE SET root = excluded.root
             RETURNING id",
            params![archive.id(), root, now()],
            |r| r.get(0),
        )?)
    }

    /// A file of the archive with this content, if there is one.
    pub fn find_by_hash(&self, archive_id: i64, hash: &blake3::Hash) -> Result<Option<Photo>, IndexError> {
        let sql = format!(
            "SELECT {PHOTO_COLUMNS} FROM photo WHERE archive_id = ?1 AND hash = ?2 ORDER BY id LIMIT 1"
        );
        Ok(self
            .conn
            .prepare_cached(&sql)?
            .query_row(params![archive_id, hash.as_bytes()], photo_row)
            .optional()?)
    }

    /// The file of the archive at `rel_path`, if the index knows it.
    pub fn find_by_path(&self, archive_id: i64, rel_path: &str) -> Result<Option<Photo>, IndexError> {
        let sql = format!("SELECT {PHOTO_COLUMNS} FROM photo WHERE archive_id = ?1 AND rel_path = ?2");
        Ok(self.conn.prepare_cached(&sql)?.query_row(params![archive_id, rel_path], photo_row).optional()?)
    }

    /// The file of the archive with this id.
    pub fn photo(&self, archive_id: i64, id: i64) -> Result<Option<Photo>, IndexError> {
        let sql = format!("SELECT {PHOTO_COLUMNS} FROM photo WHERE archive_id = ?1 AND id = ?2");
        Ok(self.conn.prepare_cached(&sql)?.query_row(params![archive_id, id], photo_row).optional()?)
    }

    /// All the files of the archive with this content, oldest record first.
    pub fn photos_with_hash(&self, archive_id: i64, hash: &blake3::Hash) -> Result<Vec<Photo>, IndexError> {
        let sql =
            format!("SELECT {PHOTO_COLUMNS} FROM photo WHERE archive_id = ?1 AND hash = ?2 ORDER BY id");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![archive_id, hash.as_bytes()], photo_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// All the files of an archive, by capture time.
    pub fn photos(&self, archive_id: i64) -> Result<Vec<Photo>, IndexError> {
        let sql =
            format!("SELECT {PHOTO_COLUMNS} FROM photo WHERE archive_id = ?1 ORDER BY taken_local, rel_path");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![archive_id], photo_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// All the files of an archive with what is known about them, newest first; files
    /// without a date last.
    pub fn gallery(&self, archive_id: i64) -> Result<Vec<ArchivedPhoto>, IndexError> {
        let sent: HashSet<Vec<u8>> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT DISTINCT hash FROM source_file WHERE archive_id = ?1 AND path LIKE '%/Sent/%'",
            )?;
            let rows = stmt.query_map(params![archive_id], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let sql = format!(
            "SELECT {PHOTO_COLUMNS}, width, height, orientation, duration_ms, latitude, longitude, make, model
             FROM photo WHERE archive_id = ?1 ORDER BY taken_local DESC, rel_path"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![archive_id], |r| {
            let photo = photo_row(r)?;
            let location = match (r.get::<_, Option<f64>>(14)?, r.get::<_, Option<f64>>(15)?) {
                (Some(lat), Some(lon)) => Some((lat, lon)),
                _ => None,
            };
            let meta = Metadata {
                width: r.get(10)?,
                height: r.get(11)?,
                orientation: r.get(12)?,
                duration_ms: r.get::<_, Option<i64>>(13)?.map(|d| d as u64),
                location,
                make: r.get(16)?,
                model: r.get(17)?,
                ..Metadata::default()
            };
            let sent = sent.contains(photo.hash.as_bytes().as_slice());
            Ok(ArchivedPhoto { photo, meta, sent })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many files the archive has.
    pub fn count(&self, archive_id: i64) -> Result<usize, IndexError> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM photo WHERE archive_id = ?1",
            params![archive_id],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// Records a file of the archive and, if it came from a source, that source file. Both in
    /// one transaction. A file already recorded at the same path is updated.
    pub fn add_photo(
        &self,
        archive_id: i64,
        photo: &NewPhoto<'_>,
        from: Option<(&str, &SourceEntry)>,
    ) -> Result<i64, IndexError> {
        let tx = self.conn.unchecked_transaction()?;
        let id = self.upsert_photo(archive_id, photo)?;
        if let Some((source_id, entry)) = from {
            self.record_source_file(archive_id, source_id, entry, &photo.hash)?;
        }
        tx.commit()?;
        Ok(id)
    }

    fn upsert_photo(&self, archive_id: i64, p: &NewPhoto<'_>) -> Result<i64, IndexError> {
        let meta = p.meta.cloned().unwrap_or_default();
        let taken = p.taken.as_ref();
        Ok(self
            .conn
            .prepare_cached(
                "INSERT INTO photo (archive_id, rel_path, hash, size, kind, origin,
                 taken_local, taken_offset, taken_has_time, taken_source,
                 width, height, orientation, duration_ms, latitude, longitude, make, model, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT (archive_id, rel_path) DO UPDATE SET
                 hash = excluded.hash, size = excluded.size, kind = excluded.kind,
                 taken_local = excluded.taken_local, taken_offset = excluded.taken_offset,
                 taken_has_time = excluded.taken_has_time, taken_source = excluded.taken_source,
                 width = excluded.width, height = excluded.height, orientation = excluded.orientation,
                 duration_ms = excluded.duration_ms, latitude = excluded.latitude,
                 longitude = excluded.longitude, make = excluded.make, model = excluded.model
             RETURNING id",
            )?
            .query_row(
                params![
                    archive_id,
                    p.rel_path,
                    p.hash.as_bytes(),
                    p.size as i64,
                    p.kind.as_str(),
                    p.origin.as_str(),
                    taken.map(|t| t.local.seconds()),
                    taken.and_then(|t| t.offset),
                    taken.map(|t| t.has_time),
                    taken.map(|t| t.source.as_str()),
                    meta.width,
                    meta.height,
                    meta.orientation,
                    meta.duration_ms.map(|d| d as i64),
                    meta.location.map(|l| l.0),
                    meta.location.map(|l| l.1),
                    meta.make,
                    meta.model,
                    now(),
                ],
                |r| r.get(0),
            )?)
    }

    /// Records that a source file has the content `hash`, e.g. when it was already in the
    /// archive under another name.
    pub fn record_source_file(
        &self,
        archive_id: i64,
        source_id: &str,
        entry: &SourceEntry,
        hash: &blake3::Hash,
    ) -> Result<(), IndexError> {
        self.conn
            .prepare_cached(
                "INSERT INTO source_file (archive_id, source_id, path, size, modified, hash, seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (archive_id, source_id, path) DO UPDATE SET
                     size = excluded.size, modified = excluded.modified,
                     hash = excluded.hash, seen_at = excluded.seen_at",
            )?
            .execute(params![
                archive_id,
                source_id,
                entry.path,
                entry.size as i64,
                entry.modified,
                hash.as_bytes(),
                now()
            ])?;
        Ok(())
    }

    /// For each entry of a source, the path in the archive of the same file, if it was
    /// archived before and is still there. Unchanged size and modification time mean
    /// unchanged content: nothing is read.
    pub fn archived(
        &self,
        archive_id: i64,
        source_id: &str,
        entries: &[SourceEntry],
    ) -> Result<Vec<Option<String>>, IndexError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.rel_path FROM source_file s
             JOIN photo p ON p.archive_id = s.archive_id AND p.hash = s.hash
             WHERE s.archive_id = ?1 AND s.source_id = ?2 AND s.path = ?3
               AND s.size = ?4 AND s.modified IS ?5
             ORDER BY p.id LIMIT 1",
        )?;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let found = stmt
                .query_row(
                    params![archive_id, source_id, entry.path, entry.size as i64, entry.modified],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            out.push(found);
        }
        Ok(out)
    }

    /// For each entry of a source, if it was copied into the archive as it is now (the same
    /// size and modification time): the content recorded then, and the files of the archive
    /// with that content, those in the month folders first. Nothing is read.
    pub fn archived_copies(
        &self,
        archive_id: i64,
        source_id: &str,
        entries: &[SourceEntry],
    ) -> Result<Vec<Option<Copies>>, IndexError> {
        let mut source = self.conn.prepare_cached(
            "SELECT hash FROM source_file
             WHERE archive_id = ?1 AND source_id = ?2 AND path = ?3 AND size = ?4 AND modified IS ?5",
        )?;
        let mut copies = self.conn.prepare_cached(
            "SELECT rel_path FROM photo WHERE archive_id = ?1 AND hash = ?2
             ORDER BY rel_path LIKE 'Album/%', id",
        )?;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let hash = source
                .query_row(
                    params![archive_id, source_id, entry.path, entry.size as i64, entry.modified],
                    |r| hash_column(r, 0),
                )
                .optional()?;
            let found = match hash {
                Some(hash) => {
                    let paths = copies
                        .query_map(params![archive_id, hash.as_bytes()], |r| r.get::<_, String>(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    (!paths.is_empty()).then_some((hash, paths))
                }
                None => None,
            };
            out.push(found);
        }
        Ok(out)
    }

    /// Records that a file was deleted from a source, its copy `archived_as` checked first.
    pub fn record_freed(
        &self,
        archive_id: i64,
        source_id: &str,
        entry: &SourceEntry,
        hash: &blake3::Hash,
        archived_as: &str,
    ) -> Result<(), IndexError> {
        self.conn
            .prepare_cached(
                "INSERT INTO freed_file (archive_id, source_id, path, size, modified, hash, archived_as, freed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(params![
                archive_id,
                source_id,
                entry.path,
                entry.size as i64,
                entry.modified,
                hash.as_bytes(),
                archived_as,
                now()
            ])?;
        Ok(())
    }

    /// The files deleted from sources to free space, oldest first.
    pub fn freed(&self, archive_id: i64) -> Result<Vec<Freed>, IndexError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT source_id, path, size, hash, archived_as, freed_at FROM freed_file
             WHERE archive_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![archive_id], |r| {
            Ok(Freed {
                source_id: r.get(0)?,
                path: r.get(1)?,
                size: r.get::<_, i64>(2)? as u64,
                hash: hash_column(r, 3)?,
                archived_as: r.get(4)?,
                freed_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Forgets a file of the archive.
    pub fn remove_photo(&self, photo_id: i64) -> Result<(), IndexError> {
        self.conn.execute("DELETE FROM photo WHERE id = ?1", params![photo_id])?;
        Ok(())
    }

    /// Records that a file of the archive moved to `rel_path`.
    pub fn move_photo(&self, photo_id: i64, rel_path: &str) -> Result<(), IndexError> {
        self.conn.execute("UPDATE photo SET rel_path = ?2 WHERE id = ?1", params![photo_id, rel_path])?;
        Ok(())
    }

    /// The albums of an archive by name, each with the files of the archive it holds: for
    /// each file of the album folder, the file of the archive with the same content, one in
    /// the month folders if there is one.
    pub fn albums(&self, archive_id: i64) -> Result<Vec<(Album, Vec<i64>)>, IndexError> {
        let mut out: Vec<(Album, Vec<i64>)> = Vec::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT a.id, a.name, f.hash FROM album a LEFT JOIN album_file f ON f.album_id = a.id
             WHERE a.archive_id = ?1 ORDER BY a.name, a.id, f.name",
        )?;
        let rows = stmt.query_map(params![archive_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<Vec<u8>>>(2)?))
        })?;
        let mut found: HashMap<Vec<u8>, Option<i64>> = HashMap::new();
        for row in rows {
            let (id, name, hash) = row?;
            if out.last().is_none_or(|(a, _)| a.id != id) {
                out.push((Album { id, name }, Vec::new()));
            }
            let Some(hash) = hash else { continue };
            let photo = match found.get(&hash) {
                Some(photo) => *photo,
                None => {
                    let photo = self.photo_for_hash(archive_id, &hash)?;
                    found.insert(hash, photo);
                    photo
                }
            };
            let ids = &mut out.last_mut().expect("pushed above").1;
            if let Some(photo) = photo.filter(|p| !ids.contains(p)) {
                ids.push(photo);
            }
        }
        Ok(out)
    }

    /// The file of the archive with this content, preferring one outside the albums.
    fn photo_for_hash(&self, archive_id: i64, hash: &[u8]) -> Result<Option<i64>, IndexError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, rel_path FROM photo WHERE archive_id = ?1 AND hash = ?2 ORDER BY id",
        )?;
        let rows =
            stmt.query_map(params![archive_id, hash], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let photos: Vec<(i64, String)> = rows.collect::<Result<_, _>>()?;
        Ok(photos
            .iter()
            .find(|(_, path)| album::album_path(path).is_none())
            .or(photos.first())
            .map(|(id, _)| *id))
    }

    /// The album with this id.
    pub fn album(&self, archive_id: i64, id: i64) -> Result<Option<Album>, IndexError> {
        Ok(self
            .conn
            .prepare_cached("SELECT id, name FROM album WHERE archive_id = ?1 AND id = ?2")?
            .query_row(params![archive_id, id], |r| Ok(Album { id: r.get(0)?, name: r.get(1)? }))
            .optional()?)
    }

    /// The album with this name, whatever the case of its letters.
    pub fn album_named(&self, archive_id: i64, name: &str) -> Result<Option<Album>, IndexError> {
        Ok(self
            .conn
            .prepare_cached("SELECT id, name FROM album WHERE archive_id = ?1 AND name = ?2")?
            .query_row(params![archive_id, name], |r| Ok(Album { id: r.get(0)?, name: r.get(1)? }))
            .optional()?)
    }

    /// Records the album `name`, or updates the case of its letters; its id.
    pub fn upsert_album(&self, archive_id: i64, name: &str) -> Result<i64, IndexError> {
        Ok(self
            .conn
            .prepare_cached(
                "INSERT INTO album (archive_id, name) VALUES (?1, ?2)
             ON CONFLICT (archive_id, name) DO UPDATE SET name = excluded.name
             RETURNING id",
            )?
            .query_row(params![archive_id, name], |r| r.get(0))?)
    }

    pub fn rename_album(&self, id: i64, name: &str) -> Result<(), IndexError> {
        self.conn.execute("UPDATE album SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    /// Forgets an album and its files.
    pub fn remove_album(&self, id: i64) -> Result<(), IndexError> {
        self.conn.execute("DELETE FROM album WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// The files of an album folder, by name.
    pub fn album_files(&self, album_id: i64) -> Result<Vec<AlbumFile>, IndexError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT name, size, hash FROM album_file WHERE album_id = ?1 ORDER BY name")?;
        let rows = stmt.query_map(params![album_id], album_file_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn album_file(&self, album_id: i64, name: &str) -> Result<Option<AlbumFile>, IndexError> {
        Ok(self
            .conn
            .prepare_cached("SELECT name, size, hash FROM album_file WHERE album_id = ?1 AND name = ?2")?
            .query_row(params![album_id, name], album_file_row)
            .optional()?)
    }

    pub fn record_album_file(&self, album_id: i64, file: &AlbumFile) -> Result<(), IndexError> {
        self.conn
            .prepare_cached(
                "INSERT INTO album_file (album_id, name, size, hash) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (album_id, name) DO UPDATE SET size = excluded.size, hash = excluded.hash",
            )?
            .execute(params![album_id, file.name, file.size as i64, file.hash.as_bytes()])?;
        Ok(())
    }

    pub fn remove_album_file(&self, album_id: i64, name: &str) -> Result<(), IndexError> {
        self.conn
            .execute("DELETE FROM album_file WHERE album_id = ?1 AND name = ?2", params![album_id, name])?;
        Ok(())
    }

    /// The files of the archive recorded inside an album folder: those found nowhere else.
    pub fn photos_in_albums(&self, archive_id: i64) -> Result<Vec<Photo>, IndexError> {
        let sql =
            format!("SELECT {PHOTO_COLUMNS} FROM photo WHERE archive_id = ?1 AND rel_path LIKE 'Album/%'");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![archive_id], photo_row)?;
        let photos: Vec<Photo> = rows.collect::<Result<_, _>>()?;
        Ok(photos.into_iter().filter(|p| album::album_path(&p.rel_path).is_some()).collect())
    }

    /// Brings the index in line with the archive folder: adds the files it does not know
    /// (hashing them and reading their metadata), and forgets those that are gone. Files
    /// whose size did not change are not read again. The album folders are read again too.
    /// `progress` gets the files seen so far.
    pub fn rescan(
        &self,
        archive: &Archive,
        progress: &mut dyn FnMut(usize),
    ) -> Result<RescanReport, IndexError> {
        let archive_id = self.archive_id(archive)?;
        let source = LocalSource::open(archive.root())?;
        let mut entries = Vec::new();
        source.walk("", &ScanRules::folder(), &mut |e| entries.push(e))?;
        let (in_albums, files): (Vec<SourceEntry>, Vec<SourceEntry>) =
            entries.into_iter().partition(|e| album::album_path(&e.path).is_some());

        let mut report = RescanReport::default();
        let mut seen = HashSet::new();
        let mut done = 0;
        for entry in &files {
            done += 1;
            progress(done);
            seen.insert(entry.path.clone());
            self.rescan_file(archive, archive_id, entry, None, &mut report)?;
        }
        // Before the albums: an album file whose other copy is gone is then a file of its own.
        self.forget_gone(archive_id, &seen, false, &mut report)?;
        self.rescan_albums(archive, archive_id, &in_albums, &mut seen, &mut report, &mut || {
            done += 1;
            progress(done);
        })?;
        self.forget_gone(archive_id, &seen, true, &mut report)?;
        Ok(report)
    }

    /// Records a file of the archive found on disk, unless the index has it with the same size.
    fn rescan_file(
        &self,
        archive: &Archive,
        archive_id: i64,
        entry: &SourceEntry,
        hash: Option<blake3::Hash>,
        report: &mut RescanReport,
    ) -> Result<(), IndexError> {
        if self.find_by_path(archive_id, &entry.path)?.is_some_and(|p| p.size == entry.size) {
            report.unchanged += 1;
            return Ok(());
        }
        let path = archive.path_of(&entry.path);
        let (hash, size) = match hash.map_or_else(|| hash_file(&path), |h| Ok((h, entry.size))) {
            Ok(found) => found,
            Err(err) => {
                report.errors.push((entry.path.clone(), err.to_string()));
                return Ok(());
            }
        };
        let meta = metadata::read(&path).ok();
        let name = entry.name();
        let photo = NewPhoto {
            rel_path: &entry.path,
            hash,
            size,
            kind: media_kind(name).unwrap_or(MediaKind::Photo),
            origin: Origin::guess(name),
            taken: dating::taken(name, meta.as_ref(), entry.modified, Clock::Utc),
            meta: meta.as_ref(),
        };
        self.add_photo(archive_id, &photo, None)?;
        report.added += 1;
        Ok(())
    }

    /// Forgets the files not `seen`: those in album folders, or those outside them.
    fn forget_gone(
        &self,
        archive_id: i64,
        seen: &HashSet<String>,
        in_albums: bool,
        report: &mut RescanReport,
    ) -> Result<(), IndexError> {
        let gone: Vec<i64> = {
            let mut stmt = self.conn.prepare("SELECT id, rel_path FROM photo WHERE archive_id = ?1")?;
            let rows =
                stmt.query_map(params![archive_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            rows.filter_map(Result::ok)
                .filter(|(_, path)| album::album_path(path).is_some() == in_albums && !seen.contains(path))
                .map(|(id, _)| id)
                .collect()
        };
        for id in &gone {
            self.remove_photo(*id)?;
        }
        report.removed += gone.len();
        Ok(())
    }

    /// Reads the album folders again: the albums, empty ones too, and their files. A file
    /// found only in album folders is recorded as a file of the archive, once.
    fn rescan_albums(
        &self,
        archive: &Archive,
        archive_id: i64,
        entries: &[SourceEntry],
        seen: &mut HashSet<String>,
        report: &mut RescanReport,
        progress: &mut dyn FnMut(),
    ) -> Result<(), IndexError> {
        let mut names: Vec<String> = match fs::read_dir(archive.root().join(ALBUM_DIR)) {
            Ok(dir) => dir
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| !name.starts_with('.'))
                .collect(),
            Err(_) => Vec::new(),
        };
        for (name, _) in entries.iter().filter_map(|e| album::album_path(&e.path)) {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        let before: Vec<i64> = self.albums(archive_id)?.into_iter().map(|(a, _)| a.id).collect();
        let mut ids: HashMap<String, i64> = HashMap::new();
        for name in &names {
            let id = self.upsert_album(archive_id, name)?;
            report.album_changes += usize::from(!before.contains(&id));
            ids.insert(name.to_lowercase(), id);
        }
        for gone in before.iter().filter(|id| !ids.values().any(|v| v == *id)) {
            self.remove_album(*gone)?;
            report.album_changes += 1;
        }

        let mut kept: HashSet<(i64, String)> = HashSet::new();
        let mut alone: HashSet<blake3::Hash> = HashSet::new();
        for entry in entries {
            progress();
            let Some((name, inner)) = album::album_path(&entry.path) else { continue };
            let Some(&album_id) = ids.get(&name.to_lowercase()) else { continue };
            kept.insert((album_id, inner.to_string()));
            let hash = match self.album_file(album_id, inner)? {
                Some(known) if known.size == entry.size => known.hash,
                _ => match hash_file(&archive.path_of(&entry.path)) {
                    Ok((hash, size)) => {
                        self.record_album_file(album_id, &AlbumFile { name: inner.to_string(), size, hash })?;
                        report.album_changes += 1;
                        hash
                    }
                    Err(err) => {
                        report.errors.push((entry.path.clone(), err.to_string()));
                        continue;
                    }
                },
            };
            let elsewhere = self
                .photos_with_hash(archive_id, &hash)?
                .iter()
                .any(|p| album::album_path(&p.rel_path).is_none());
            if !elsewhere && alone.insert(hash) {
                seen.insert(entry.path.clone());
                self.rescan_file(archive, archive_id, entry, Some(hash), report)?;
            }
        }
        for &album_id in ids.values() {
            for file in self.album_files(album_id)? {
                if !kept.contains(&(album_id, file.name.clone())) {
                    self.remove_album_file(album_id, &file.name)?;
                    report.album_changes += 1;
                }
            }
        }
        Ok(())
    }
}

const PHOTO_COLUMNS: &str =
    "id, rel_path, hash, size, kind, origin, taken_local, taken_offset, taken_has_time, taken_source";

fn album_file_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AlbumFile> {
    Ok(AlbumFile { name: r.get(0)?, size: r.get::<_, i64>(1)? as u64, hash: hash_column(r, 2)? })
}

fn hash_column(r: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<blake3::Hash> {
    let hash: Vec<u8> = r.get(i)?;
    let hash: [u8; 32] = hash
        .try_into()
        .map_err(|_| rusqlite::Error::InvalidColumnType(i, "hash".into(), rusqlite::types::Type::Blob))?;
    Ok(blake3::Hash::from_bytes(hash))
}

fn photo_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Photo> {
    let taken = match (r.get::<_, Option<i64>>(6)?, r.get::<_, Option<String>>(9)?) {
        (Some(local), Some(source)) => DateSource::parse(&source).map(|source| Taken {
            local: DateTime::from_seconds(local),
            offset: r.get(7).ok().flatten(),
            has_time: r.get::<_, Option<bool>>(8).ok().flatten().unwrap_or(true),
            source,
        }),
        _ => None,
    };
    Ok(Photo {
        id: r.get(0)?,
        rel_path: r.get(1)?,
        hash: hash_column(r, 2)?,
        size: r.get::<_, i64>(3)? as u64,
        kind: MediaKind::parse(&r.get::<_, String>(4)?).unwrap_or(MediaKind::Photo),
        origin: Origin::parse(&r.get::<_, String>(5)?).unwrap_or(Origin::Other),
        taken,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::samples;
    use std::fs;

    fn entry(path: &str, size: u64, modified: Option<i64>) -> SourceEntry {
        SourceEntry { path: path.into(), size, modified, locator: None }
    }

    fn new_photo(rel_path: &str, data: &[u8]) -> NewPhoto<'static> {
        NewPhoto {
            rel_path: Box::leak(rel_path.to_string().into_boxed_str()),
            hash: blake3::hash(data),
            size: data.len() as u64,
            kind: MediaKind::Photo,
            origin: Origin::Camera,
            taken: Some(Taken {
                local: DateTime::new(2026, 11, 27, 20, 10, 3).unwrap(),
                offset: Some(3600),
                has_time: true,
                source: DateSource::Exif,
            }),
            meta: None,
        }
    }

    fn setup() -> (tempfile::TempDir, Archive, Index, i64) {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open_or_create(dir.path()).unwrap();
        let index = Index::open_in_memory().unwrap();
        let id = index.archive_id(&archive).unwrap();
        (dir, archive, index, id)
    }

    #[test]
    fn migrates_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile").join("index.sqlite");
        let archive = Archive::open_or_create(&dir.path().join("archive")).unwrap();
        let id = Index::open(&path).unwrap().archive_id(&archive).unwrap();
        let again = Index::open(&path).unwrap();
        assert_eq!(again.archive_id(&archive).unwrap(), id);
        let version: i64 = again.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);

        again.conn.pragma_update(None, "user_version", 99).unwrap();
        drop(again);
        assert!(matches!(Index::open(&path), Err(IndexError::TooNew { found: 99, .. })));
    }

    #[test]
    fn records_and_finds_photos() {
        let (_dir, _archive, index, id) = setup();
        let photo = new_photo("2026/11/IMG_1.jpg", b"one");
        let photo_id = index.add_photo(id, &photo, None).unwrap();
        let found = index.find_by_hash(id, &blake3::hash(b"one")).unwrap().unwrap();
        assert_eq!(found.id, photo_id);
        assert_eq!(found.rel_path, "2026/11/IMG_1.jpg");
        assert_eq!(found.taken, photo.taken);
        assert_eq!(found.size, 3);
        assert_eq!(index.find_by_hash(id, &blake3::hash(b"two")).unwrap(), None);
        // Same path again: updated, not duplicated.
        assert_eq!(index.add_photo(id, &new_photo("2026/11/IMG_1.jpg", b"uno"), None).unwrap(), photo_id);
        assert_eq!(index.photos(id).unwrap().len(), 1);
        assert_eq!(index.count(id).unwrap(), 1);
    }

    #[test]
    fn source_files_are_matched_by_size_time_and_hash() {
        let (_dir, _archive, index, id) = setup();
        let on_phone = entry("DCIM/Camera/IMG_1.jpg", 3, Some(1_700_000_000));
        index.add_photo(id, &new_photo("2026/11/IMG_1.jpg", b"one"), Some(("mtp:x", &on_phone))).unwrap();

        let other = entry("DCIM/Camera/IMG_2.jpg", 3, Some(1_700_000_000));
        let edited = entry("DCIM/Camera/IMG_1.jpg", 3, Some(1_700_000_999));
        let found = index.archived(id, "mtp:x", &[on_phone.clone(), other, edited]).unwrap();
        assert_eq!(found, [Some("2026/11/IMG_1.jpg".to_string()), None, None]);
        assert_eq!(index.archived(id, "mtp:y", std::slice::from_ref(&on_phone)).unwrap(), [None]);

        // The archived file is forgotten: the phone file is no longer archived.
        let photo = index.find_by_hash(id, &blake3::hash(b"one")).unwrap().unwrap();
        index.remove_photo(photo.id).unwrap();
        assert_eq!(index.archived(id, "mtp:x", &[on_phone]).unwrap(), [None]);
    }

    #[test]
    fn gallery_has_details_newest_first() {
        let (_dir, _archive, index, id) = setup();
        let meta = Metadata {
            width: Some(4000),
            height: Some(3000),
            orientation: Some(6),
            location: Some((43.77, 11.25)),
            make: Some("Fab".into()),
            model: Some("Phone 9".into()),
            ..Metadata::default()
        };
        let old = NewPhoto { meta: Some(&meta), ..new_photo("2026/11/IMG_1.jpg", b"one") };
        index.add_photo(id, &old, None).unwrap();
        let mut newer = new_photo("2026/12/IMG-20261202-WA0002.jpg", b"two");
        newer.taken.as_mut().unwrap().local = DateTime::new(2026, 12, 2, 0, 0, 0).unwrap();
        let sent = entry("WhatsApp/Media/WhatsApp Images/Sent/IMG-20261202-WA0002.jpg", 3, None);
        index.add_photo(id, &newer, Some(("mtp:x", &sent))).unwrap();
        let undated = NewPhoto { taken: None, ..new_photo("misc/a.jpg", b"three") };
        index.add_photo(id, &undated, None).unwrap();

        let gallery = index.gallery(id).unwrap();
        let paths: Vec<&str> = gallery.iter().map(|g| g.photo.rel_path.as_str()).collect();
        assert_eq!(paths, ["2026/12/IMG-20261202-WA0002.jpg", "2026/11/IMG_1.jpg", "misc/a.jpg"]);
        assert_eq!(gallery.iter().map(|g| g.sent).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(gallery[1].meta, meta);
        assert_eq!(gallery[1].photo.taken, old.taken);
        assert_eq!(gallery[0].meta, Metadata::default());
    }

    #[test]
    fn archives_are_kept_apart() {
        let (dir, _archive, index, id) = setup();
        let other = Archive::open_or_create(&dir.path().join("other")).unwrap();
        let other_id = index.archive_id(&other).unwrap();
        assert_ne!(id, other_id);
        index.add_photo(id, &new_photo("a.jpg", b"one"), None).unwrap();
        assert_eq!(index.find_by_hash(other_id, &blake3::hash(b"one")).unwrap(), None);
    }

    #[test]
    fn rescan_adds_and_forgets() {
        let (dir, archive, index, id) = setup();
        fs::create_dir_all(dir.path().join("2026/11")).unwrap();
        fs::write(dir.path().join("2026/11/IMG_1.jpg"), samples::jpeg_with_exif()).unwrap();
        fs::write(dir.path().join("2026/11/IMG-20261125-WA0001.jpg"), b"wa").unwrap();
        fs::write(dir.path().join("notes.txt"), b"not media").unwrap();
        fs::create_dir_all(archive.tmp_dir()).unwrap();
        fs::write(archive.tmp_dir().join("x.jpg"), b"temporary").unwrap();
        index.add_photo(id, &new_photo("2025/01/gone.jpg", b"gone"), None).unwrap();

        let mut seen = 0;
        let report = index.rescan(&archive, &mut |n| seen = n).unwrap();
        assert_eq!((report.added, report.removed, report.unchanged, seen), (2, 1, 0, 2));
        assert!(report.errors.is_empty());

        let photo = index.find_by_path(id, "2026/11/IMG_1.jpg").unwrap().unwrap();
        let taken = photo.taken.unwrap();
        assert_eq!(
            (taken.local, taken.source),
            (DateTime::new(2026, 11, 27, 20, 10, 3).unwrap(), DateSource::Exif)
        );
        let wa = index.find_by_path(id, "2026/11/IMG-20261125-WA0001.jpg").unwrap().unwrap();
        assert_eq!(wa.origin, Origin::WhatsApp);
        assert_eq!(wa.taken.unwrap().source, DateSource::FileName);

        let report = index.rescan(&archive, &mut |_| {}).unwrap();
        assert_eq!((report.added, report.removed, report.unchanged), (0, 0, 2));
    }
}
