//! Copying a file so that it ends up either complete and verified at its final path, or not
//! there at all.
//!
//! 1. Read the source in chunks, hashing with BLAKE3 while writing a temporary file.
//! 2. Flush the temporary file to disk.
//! 3. Read the temporary file back and hash it again: the two hashes must match.
//! 4. Rename it into place. The rename is atomic when the temporary folder is on the same
//!    volume as the destination, so a crash or a disconnection never leaves a partial file
//!    under the final name.
//!
//! Steps 1 to 3 ([`stage`]) and step 4 ([`Staged::commit`]) can be called apart, to look at
//! the verified file (its hash, its metadata) before choosing where it goes.
//!
//! Limit: step 3 may be served from the operating system's cache rather than from the disk.
//! It catches errors in our own copy, not a disk that loses data after the write.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use crate::paths::numbered_name;
use crate::source::SourceError;

const BUF_SIZE: usize = 256 * 1024;

/// What happened to a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The file was copied and verified.
    Copied,
    /// The destination already held identical content: nothing was written.
    AlreadyPresent,
}

/// A successful copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    /// Where the file is: the destination, or a numbered name if the destination was taken
    /// by a different file.
    pub path: PathBuf,
    pub hash: blake3::Hash,
    pub bytes: u64,
    pub outcome: Outcome,
}

/// Why a copy failed. In every case nothing is left behind: neither the final file nor the
/// temporary one.
#[derive(Debug, thiserror::Error)]
pub enum CopyError {
    #[error("reading the source failed: {0}")]
    Read(#[source] io::Error),
    #[error("writing the copy failed: {0}")]
    Write(#[source] io::Error),
    #[error("size mismatch: the source announced {expected} bytes, {actual} were read")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("verification failed: the copy on disk differs from what was read")]
    VerifyMismatch,
}

impl CopyError {
    /// The source's error, when reading failed because of the source (e.g. a disconnection).
    pub fn source_error(&self) -> Option<&SourceError> {
        match self {
            CopyError::Read(err) => SourceError::from_io(err),
            _ => None,
        }
    }
}

/// Copies `reader` to `dest` through a temporary file in `tmp_dir`, verifying the result.
///
/// `tmp_dir` must be on the same volume as `dest` for the final rename to be atomic; it is
/// created if missing. `expected_size`, when known, is checked against the bytes read.
/// `progress` receives the number of bytes copied so far.
///
/// If `dest` already exists with the same content, nothing is written
/// ([`Outcome::AlreadyPresent`]). If it exists with different content, the file is stored
/// under a numbered name (`IMG_1 (1).jpg`).
pub fn copy_verified(
    reader: &mut dyn Read,
    tmp_dir: &Path,
    dest: &Path,
    expected_size: Option<u64>,
    progress: &mut dyn FnMut(u64),
) -> Result<Copied, CopyError> {
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    stage(reader, tmp_dir, name, expected_size, None, progress)?.commit(dest)
}

/// A file copied under a temporary name and verified, not yet at its final path. Dropping it
/// deletes the temporary file.
pub struct Staged {
    tmp: TempFile,
    hash: blake3::Hash,
    bytes: u64,
}

impl Staged {
    /// The temporary file, e.g. to read its metadata.
    pub fn path(&self) -> &Path {
        &self.tmp.path
    }

    pub fn hash(&self) -> blake3::Hash {
        self.hash
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Changes the modification time of the file. Best effort: only the file manager shows it.
    pub fn set_modified(&self, time: SystemTime) {
        let _ = File::options().write(true).open(&self.tmp.path).and_then(|file| file.set_modified(time));
    }

    /// Moves the file to `dest`, creating its folder. If `dest` holds the same content,
    /// nothing is written ([`Outcome::AlreadyPresent`]); if it holds different content, the
    /// file gets a numbered name (`IMG_1 (1).jpg`).
    pub fn commit(self, dest: &Path) -> Result<Copied, CopyError> {
        let (hash, bytes) = (self.hash, self.bytes);
        let final_path = match place(dest, hash, bytes).map_err(CopyError::Write)? {
            Placement::Same => {
                return Ok(Copied {
                    path: dest.to_path_buf(),
                    hash,
                    bytes,
                    outcome: Outcome::AlreadyPresent,
                });
            }
            Placement::Free(path) => path,
        };
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent).map_err(CopyError::Write)?;
        }
        fs::rename(&self.tmp.path, &final_path).map_err(CopyError::Write)?;
        self.tmp.disarm();
        Ok(Copied { path: final_path, hash, bytes, outcome: Outcome::Copied })
    }
}

/// Copies `reader` to a temporary file in `tmp_dir` (created if missing) and verifies it.
/// `name` is the file name, used for the temporary name. `expected_size`, when known, is
/// checked against the bytes read. `modified` becomes the file's modification time.
/// `progress` receives the number of bytes copied so far.
pub fn stage(
    reader: &mut dyn Read,
    tmp_dir: &Path,
    name: &str,
    expected_size: Option<u64>,
    modified: Option<SystemTime>,
    progress: &mut dyn FnMut(u64),
) -> Result<Staged, CopyError> {
    stage_with_hook(reader, tmp_dir, name, expected_size, modified, progress, &mut |_| {})
}

fn stage_with_hook(
    reader: &mut dyn Read,
    tmp_dir: &Path,
    name: &str,
    expected_size: Option<u64>,
    modified: Option<SystemTime>,
    progress: &mut dyn FnMut(u64),
    before_verify: &mut dyn FnMut(&Path),
) -> Result<Staged, CopyError> {
    fs::create_dir_all(tmp_dir).map_err(CopyError::Write)?;
    let tmp = TempFile::new(tmp_dir, name);

    let (hash, bytes) = write_hashed(reader, &tmp.path, modified, progress)?;
    if let Some(expected) = expected_size
        && expected != bytes
    {
        return Err(CopyError::SizeMismatch { expected, actual: bytes });
    }

    before_verify(&tmp.path);
    let (check, check_len) = hash_file(&tmp.path).map_err(CopyError::Write)?;
    if check != hash || check_len != bytes {
        return Err(CopyError::VerifyMismatch);
    }
    Ok(Staged { tmp, hash, bytes })
}

/// Reads everything from `reader` into a new file at `path`, returning its hash and length.
fn write_hashed(
    reader: &mut dyn Read,
    path: &Path,
    modified: Option<SystemTime>,
    progress: &mut dyn FnMut(u64),
) -> Result<(blake3::Hash, u64), CopyError> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(CopyError::Write)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; BUF_SIZE];
    let mut total = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(CopyError::Read(err)),
        };
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(CopyError::Write)?;
        total += n as u64;
        progress(total);
    }
    if let Some(time) = modified {
        // Cosmetic: the copy shows the same date as the original in the file manager.
        let _ = file.set_modified(time);
    }
    file.sync_all().map_err(CopyError::Write)?;
    Ok((hasher.finalize(), total))
}

/// Hashes a file on disk with BLAKE3, returning the hash and the length.
pub fn hash_file(path: &Path) -> io::Result<(blake3::Hash, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; BUF_SIZE];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hasher.finalize(), total))
}

pub(crate) enum Placement {
    /// The destination already holds this content.
    Same,
    /// A free path to rename to.
    Free(PathBuf),
}

/// Finds where the new file goes: `dest`, or `dest` with a number if the name is taken by
/// different content.
pub(crate) fn place(dest: &Path, hash: blake3::Hash, bytes: u64) -> io::Result<Placement> {
    let file_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let mut candidate = dest.to_path_buf();
    for n in 1.. {
        match fs::metadata(&candidate) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Placement::Free(candidate)),
            Err(err) => return Err(err),
            Ok(meta) if meta.is_file() && meta.len() == bytes && hash_file(&candidate)?.0 == hash => {
                return Ok(Placement::Same);
            }
            Ok(_) => candidate = dest.with_file_name(numbered_name(&file_name, n)),
        }
    }
    unreachable!()
}

/// A temporary file removed on drop unless disarmed.
struct TempFile {
    path: PathBuf,
    armed: bool,
}

impl TempFile {
    fn new(tmp_dir: &Path, name: &str) -> TempFile {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = tmp_dir.join(format!("{name}.{}-{unique}.part", std::process::id()));
        // A leftover from a crashed run with the same pid and counter is garbage.
        let _ = fs::remove_file(&path);
        TempFile { path, armed: true }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{ErrorKind, SourceError};

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join(".tmp");
        let dest = dir.path().join("2026").join("08").join("IMG_1.jpg");
        (dir, tmp, dest)
    }

    fn leftovers(tmp: &Path) -> usize {
        fs::read_dir(tmp).map(|d| d.count()).unwrap_or(0)
    }

    /// Yields `data`, then fails with a disconnection after `fail_after` bytes.
    struct FlakyReader {
        data: Vec<u8>,
        pos: usize,
        fail_after: usize,
    }

    impl Read for FlakyReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos >= self.fail_after {
                return Err(SourceError::new(ErrorKind::Disconnected, "unplugged").into());
            }
            let n = buf.len().min(self.fail_after - self.pos).min(1000);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[test]
    fn copies_and_verifies() {
        let (_dir, tmp, dest) = setup();
        let data = vec![7u8; 600_000];
        let mut last = 0;
        let copied = copy_verified(&mut &data[..], &tmp, &dest, Some(600_000), &mut |n| last = n).unwrap();
        assert_eq!(copied.outcome, Outcome::Copied);
        assert_eq!(copied.path, dest);
        assert_eq!(copied.hash, blake3::hash(&data));
        assert_eq!(copied.bytes, 600_000);
        assert_eq!(last, 600_000);
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert_eq!(leftovers(&tmp), 0);
    }

    #[test]
    fn read_failure_leaves_nothing() {
        let (_dir, tmp, dest) = setup();
        let mut reader = FlakyReader { data: vec![1u8; 10_000], pos: 0, fail_after: 5_000 };
        let err = copy_verified(&mut reader, &tmp, &dest, Some(10_000), &mut |_| {}).unwrap_err();
        assert_eq!(err.source_error().map(|e| e.kind), Some(ErrorKind::Disconnected));
        assert!(!dest.exists());
        assert_eq!(leftovers(&tmp), 0);
    }

    #[test]
    fn size_mismatch_leaves_nothing() {
        let (_dir, tmp, dest) = setup();
        let data = [1u8; 100];
        let err = copy_verified(&mut &data[..], &tmp, &dest, Some(200), &mut |_| {}).unwrap_err();
        assert!(matches!(err, CopyError::SizeMismatch { expected: 200, actual: 100 }));
        assert!(!dest.exists());
        assert_eq!(leftovers(&tmp), 0);
    }

    #[test]
    fn corrupted_temp_file_fails_verification() {
        let (_dir, tmp, dest) = setup();
        let data = vec![3u8; 4096];
        let err = stage_with_hook(&mut &data[..], &tmp, "IMG_1.jpg", None, None, &mut |_| {}, &mut |p| {
            fs::write(p, [4u8; 4096]).unwrap();
        })
        .err()
        .unwrap();
        assert!(matches!(err, CopyError::VerifyMismatch));
        assert!(!dest.exists());
        assert_eq!(leftovers(&tmp), 0);
    }

    #[test]
    fn identical_destination_is_already_present() {
        let (_dir, tmp, dest) = setup();
        let data = b"same bytes".to_vec();
        copy_verified(&mut &data[..], &tmp, &dest, None, &mut |_| {}).unwrap();
        let again = copy_verified(&mut &data[..], &tmp, &dest, None, &mut |_| {}).unwrap();
        assert_eq!(again.outcome, Outcome::AlreadyPresent);
        assert_eq!(again.path, dest);
        assert_eq!(leftovers(&tmp), 0);
    }

    #[test]
    fn different_destination_gets_a_numbered_name() {
        let (_dir, tmp, dest) = setup();
        copy_verified(&mut &b"first"[..], &tmp, &dest, None, &mut |_| {}).unwrap();
        let second = copy_verified(&mut &b"second"[..], &tmp, &dest, None, &mut |_| {}).unwrap();
        assert_eq!(second.outcome, Outcome::Copied);
        assert_eq!(second.path, dest.with_file_name("IMG_1 (1).jpg"));
        let third = copy_verified(&mut &b"third!"[..], &tmp, &dest, None, &mut |_| {}).unwrap();
        assert_eq!(third.path, dest.with_file_name("IMG_1 (2).jpg"));
        assert_eq!(fs::read(&dest).unwrap(), b"first");
    }

    #[test]
    fn staged_file_can_be_inspected_then_committed_or_dropped() {
        let (_dir, tmp, dest) = setup();
        let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_795_810_203);
        let staged =
            stage(&mut &b"photo"[..], &tmp, "IMG_1.jpg", Some(5), Some(modified), &mut |_| {}).unwrap();
        assert_eq!(fs::read(staged.path()).unwrap(), b"photo");
        assert_eq!(staged.hash(), blake3::hash(b"photo"));
        assert_eq!(staged.bytes(), 5);
        let copied = staged.commit(&dest).unwrap();
        assert_eq!(copied.outcome, Outcome::Copied);
        assert_eq!(fs::metadata(&dest).unwrap().modified().unwrap(), modified);
        assert_eq!(leftovers(&tmp), 0);

        let dropped = stage(&mut &b"other"[..], &tmp, "IMG_2.jpg", None, None, &mut |_| {}).unwrap();
        assert_eq!(leftovers(&tmp), 1);
        drop(dropped);
        assert_eq!(leftovers(&tmp), 0);
    }

    #[test]
    fn empty_file_is_fine() {
        let (_dir, tmp, dest) = setup();
        let copied = copy_verified(&mut &b""[..], &tmp, &dest, Some(0), &mut |_| {}).unwrap();
        assert_eq!(copied.bytes, 0);
        assert!(dest.exists());
    }
}
