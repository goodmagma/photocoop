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

/// How far above the others a photo must be to stand out, in standard deviations. In our
/// trials it kept 100 of the 106 right photos, and fewer than 2 wrong ones a search.
const STANDS_OUT: f32 = 2.5;

/// How much two lists of numbers point the same way, up to 1.
fn likeness(a: impl Iterator<Item = f32>, b: &[f32]) -> f32 {
    a.zip(b).map(|(x, y)| x * y).sum()
}

/// How many of the scores, highest first, are far above the others. None when nothing matches,
/// but also when a large part of the photos does.
pub fn standing_out(scores: &[f32]) -> usize {
    let count = scores.len().max(1) as f32;
    let mean = scores.iter().sum::<f32>() / count;
    let deviation = (scores.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / count).sqrt();
    scores.iter().take_while(|s| **s - mean > STANDS_OUT * deviation).count()
}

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
        Ok(bytes.map(|b| numbers(&b).collect()))
    }

    /// How close each photo looked at is to these numbers, up to 1: the highest show what they
    /// describe. The photos are read one at a time: no list of them all is kept in memory.
    pub fn closeness(&self, wanted: &[f32]) -> Result<Vec<(blake3::Hash, f32)>, IndexError> {
        let mut stmt = self.conn.prepare("SELECT hash, numbers FROM vector WHERE length(numbers) = ?1")?;
        let mut rows = stmt.query([4 * wanted.len() as i64])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let hash = blake3::Hash::from_bytes(row.get(0)?);
            let bytes = row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?;
            found.push((hash, likeness(numbers(bytes), wanted)));
        }
        Ok(found)
    }
}

fn numbers(bytes: &[u8]) -> impl Iterator<Item = f32> {
    bytes.as_chunks::<4>().0.iter().map(|n| f32::from_le_bytes(*n))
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

    #[test]
    fn the_closest_photos_are_those_whose_numbers_point_the_same_way() {
        let dir = tempfile::tempdir().unwrap();
        let vectors = Vectors::open(&dir.path().join("seen.sqlite"), "model").unwrap();
        let (sea, hills, broken) = (blake3::hash(b"sea"), blake3::hash(b"hills"), blake3::hash(b"broken"));
        vectors.put(&sea, &[0.6, 0.8]).unwrap();
        vectors.put(&hills, &[1.0, 0.0]).unwrap();
        vectors.put(&broken, &[1.0]).unwrap();
        let mut found = vectors.closeness(&[0.0, 1.0]).unwrap();
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        assert_eq!(found, [(sea, 0.8), (hills, 0.0)]);
    }

    #[test]
    fn only_scores_far_above_the_others_stand_out() {
        let mut scores = vec![0.7, 0.69];
        scores.extend((0..80).map(|i| 0.6 - i as f32 * 0.0005));
        assert_eq!(standing_out(&scores), 2);
        assert_eq!(standing_out(&scores[2..]), 0);
        assert_eq!(standing_out(&[0.5; 9]), 0);
        assert_eq!(standing_out(&[]), 0);
    }
}
