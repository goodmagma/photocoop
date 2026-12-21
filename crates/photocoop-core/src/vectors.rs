//! What the search by description keeps of each photo it looked at: a list of numbers, the same
//! for every copy of the photo, so it is kept by content (BLAKE3) and not by path. A photo
//! moved to another folder is not looked at again.
//!
//! It is a database of its own, not part of the [`crate::index`]: deleting its file is all it
//! takes to remove it, and an older PhotoCoop still opens the index.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use crate::index::IndexError;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS made_by (name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS vector (hash BLOB PRIMARY KEY, numbers BLOB NOT NULL);
"#;

pub struct Vectors {
    conn: Connection,
}

impl Vectors {
    /// Opens the numbers at `path`, creating the file if needed. `made_by` names the model and
    /// how it looks at a photo: numbers made in another way cannot be compared, and are dropped.
    pub fn open(path: &Path, made_by: &str) -> Result<Vectors, IndexError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(SCHEMA)?;
        let before: Option<String> = tx.query_row("SELECT name FROM made_by", [], |r| r.get(0)).optional()?;
        if before.as_deref() != Some(made_by) {
            tx.execute("DELETE FROM vector", [])?;
            tx.execute("DELETE FROM made_by", [])?;
            tx.execute("INSERT INTO made_by (name) VALUES (?1)", [made_by])?;
        }
        tx.commit()?;
        Ok(Vectors { conn })
    }

    /// The photos looked at so far.
    pub fn hashes(&self) -> Result<HashSet<blake3::Hash>, IndexError> {
        let mut stmt = self.conn.prepare("SELECT hash FROM vector")?;
        let rows = stmt.query_map([], |r| Ok(blake3::Hash::from_bytes(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keeps the numbers of a photo.
    pub fn put(&self, hash: &blake3::Hash, numbers: &[f32]) -> Result<(), IndexError> {
        let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO vector (hash, numbers) VALUES (?1, ?2)")?
            .execute(params![hash.as_bytes(), bytes])?;
        Ok(())
    }

    /// The numbers of a photo, if it was looked at.
    pub fn get(&self, hash: &blake3::Hash) -> Result<Option<Vec<f32>>, IndexError> {
        let bytes: Option<Vec<u8>> = self
            .conn
            .prepare_cached("SELECT numbers FROM vector WHERE hash = ?1")?
            .query_row([hash.as_bytes()], |r| r.get(0))
            .optional()?;
        Ok(bytes.map(|b| b.as_chunks::<4>().0.iter().map(|n| f32::from_le_bytes(*n)).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_kept_by_content_until_they_are_made_in_another_way() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("search").join("seen.sqlite");
        let (a, b) = (blake3::hash(b"a"), blake3::hash(b"b"));
        let vectors = Vectors::open(&path, "model 1").unwrap();
        vectors.put(&a, &[0.5, -1.0, f32::MIN_POSITIVE]).unwrap();
        vectors.put(&b, &[0.0]).unwrap();
        vectors.put(&b, &[1.0]).unwrap();
        drop(vectors);

        let vectors = Vectors::open(&path, "model 1").unwrap();
        assert_eq!(vectors.hashes().unwrap(), HashSet::from([a, b]));
        assert_eq!(vectors.get(&a).unwrap().unwrap(), [0.5, -1.0, f32::MIN_POSITIVE]);
        assert_eq!(vectors.get(&b).unwrap().unwrap(), [1.0]);
        assert_eq!(vectors.get(&blake3::hash(b"c")).unwrap(), None);
        drop(vectors);

        assert!(Vectors::open(&path, "model 2").unwrap().hashes().unwrap().is_empty());
    }
}
