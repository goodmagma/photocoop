//! [`MockSource`]: an in-memory phone for tests, which can fail on demand.
//!
//! It behaves like a phone over MTP: modification times are wall-clock times, files have
//! locators that stop working after a reconnection, and the cable can be "pulled" in the
//! middle of a file. Files can be deleted, through a [`Deleter`] that counts as write access.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::scan::ScanRules;
use crate::source::{
    Clock, Deleted, Deleter, ErrorKind, ListProgress, Source, SourceEntry, SourceError, tell_progress,
};
use crate::walk::{Node, WalkStats, walk_tree};

/// Files whose details are read at once while a folder is listed, as from a phone.
const LIST_BATCH: usize = 50;

/// A failure to inject. Each fires once, the first time its file is opened or read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Opening the file fails with `kind`.
    Open { path: String, kind: ErrorKind },
    /// Reading the file fails with `kind` after `after` bytes.
    Read { path: String, after: u64, kind: ErrorKind },
    /// The cable is pulled after `after` bytes of the file: everything fails with
    /// [`ErrorKind::Disconnected`] until [`Source::reconnect`].
    Unplug { path: String, after: u64 },
    /// The file ends after `after` bytes, as if the phone rewrote it during the copy.
    Truncate { path: String, after: u64 },
    /// Deleting the file fails with `kind`, and nothing is deleted. With
    /// [`ErrorKind::Disconnected`] the cable is pulled too.
    Delete { path: String, kind: ErrorKind },
}

impl Fault {
    fn path(&self) -> &str {
        match self {
            Fault::Open { path, .. }
            | Fault::Read { path, .. }
            | Fault::Unplug { path, .. }
            | Fault::Truncate { path, .. }
            | Fault::Delete { path, .. } => path,
        }
    }
}

#[derive(Clone, Debug)]
struct MockFile {
    data: Arc<Vec<u8>>,
    modified: Option<i64>,
}

#[derive(Debug, Default)]
struct State {
    files: BTreeMap<String, MockFile>,
    faults: Vec<Fault>,
    connected: bool,
    /// Bumped at every reconnection: locators from before stop working.
    generation: u32,
    /// Reconnection attempts that fail before one succeeds, and how long each one takes.
    failing_reconnects: u32,
    reconnect_delay: Duration,
    piece_delay: Duration,
    list_delay: Duration,
    opened: Vec<String>,
    pieces: Vec<String>,
    reconnects: u32,
    deleted: Vec<String>,
    /// Deleters open now, and opened so far.
    writers: u32,
    writers_opened: u32,
}

/// An in-memory source for tests.
pub struct MockSource {
    id: String,
    label: String,
    state: Mutex<State>,
}

impl MockSource {
    pub fn new(id: &str, label: &str) -> MockSource {
        MockSource {
            id: id.to_string(),
            label: label.to_string(),
            state: Mutex::new(State { connected: true, ..State::default() }),
        }
    }

    /// Adds a file. `modified` is a wall-clock time in seconds, as a phone reports it.
    pub fn with_file(self, path: &str, data: impl Into<Vec<u8>>, modified: Option<i64>) -> MockSource {
        self.add_file(path, data, modified);
        self
    }

    pub fn add_file(&self, path: &str, data: impl Into<Vec<u8>>, modified: Option<i64>) {
        let file = MockFile { data: Arc::new(data.into()), modified };
        self.state().files.insert(path.to_string(), file);
    }

    pub fn remove_file(&self, path: &str) {
        self.state().files.remove(path);
    }

    pub fn add_fault(&self, fault: Fault) {
        self.state().faults.push(fault);
    }

    /// The next `n` reconnection attempts fail.
    pub fn fail_reconnects(&self, n: u32) {
        self.state().failing_reconnects = n;
    }

    /// Each failing reconnection attempt waits `delay` (at most its own wait), like a phone
    /// that is really gone: to show the waiting in a demo.
    pub fn slow_reconnects(&self, delay: Duration) {
        self.state().reconnect_delay = delay;
    }

    /// Each [`Source::read_at`] waits `delay`, like a real phone: to show the reading in a demo.
    pub fn slow_pieces(&self, delay: Duration) {
        self.state().piece_delay = delay;
    }

    /// Counting the files of a folder, and reading the details of each 50 of them, wait
    /// `delay`, like a phone just plugged in: to show the listing in a demo.
    pub fn slow_lists(&self, delay: Duration) {
        self.state().list_delay = delay;
    }

    /// Pulls the cable now.
    pub fn unplug(&self) {
        self.state().connected = false;
    }

    /// Paths opened so far, in order.
    pub fn opened(&self) -> Vec<String> {
        self.state().opened.clone()
    }

    /// Paths read with [`Source::read_at`] so far, in order, once for each piece.
    pub fn pieces(&self) -> Vec<String> {
        self.state().pieces.clone()
    }

    /// Successful reconnections so far.
    pub fn reconnects(&self) -> u32 {
        self.state().reconnects
    }

    /// Paths deleted so far, in order.
    pub fn deleted(&self) -> Vec<String> {
        self.state().deleted.clone()
    }

    /// Whether a [`Deleter`] is open now, and how many were opened so far.
    pub fn writers(&self) -> (bool, u32) {
        let state = self.state();
        (state.writers > 0, state.writers_opened)
    }

    /// Whether the phone has the file at `path`.
    pub fn has_file(&self, path: &str) -> bool {
        self.state().files.contains_key(path)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn check_connected(state: &State) -> Result<(), SourceError> {
        if state.connected {
            Ok(())
        } else {
            Err(SourceError::new(ErrorKind::Disconnected, "the mock phone is unplugged"))
        }
    }

    fn take_fault(state: &mut State, path: &str, open: bool) -> Option<Fault> {
        let i = state.faults.iter().position(|f| {
            f.path() == path && !matches!(f, Fault::Delete { .. }) && matches!(f, Fault::Open { .. }) == open
        })?;
        Some(state.faults.remove(i))
    }

    fn check_locator(state: &State, entry: &SourceEntry) -> Result<(), SourceError> {
        match &entry.locator {
            Some(locator) if *locator != Self::locator(state.generation, &entry.path) => {
                Err(SourceError::new(ErrorKind::NotFound, "stale locator"))
            }
            _ => Ok(()),
        }
    }

    fn locator(generation: u32, path: &str) -> String {
        format!("{generation}:{path}")
    }

    /// Lists the children of folder `dir` (empty for the root).
    /// The children of a folder, as slowly as [`MockSource::slow_lists`] asks for.
    fn list(&self, dir: &str, progress: &ListProgress<'_>) -> Result<Vec<Node<String>>, SourceError> {
        let wait = || std::thread::sleep(self.state().list_delay);
        tell_progress(progress, dir, 0, 0)?;
        wait();
        let children = {
            let state = self.state();
            Self::check_connected(&state)?;
            Self::children(&state, dir)
        };
        for done in (0..children.len()).step_by(LIST_BATCH) {
            tell_progress(progress, dir, done, children.len())?;
            wait();
        }
        tell_progress(progress, dir, children.len(), children.len())?;
        Ok(children)
    }

    fn children(state: &State, dir: &str) -> Vec<Node<String>> {
        let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        let mut dirs = BTreeSet::new();
        let mut out = Vec::new();
        for (path, file) in state.files.range(prefix.clone()..) {
            let Some(rest) = path.strip_prefix(&prefix) else { break };
            match rest.split_once('/') {
                Some((sub, _)) => {
                    dirs.insert(sub.to_string());
                }
                None => out.push(Node::File {
                    name: rest.to_string(),
                    size: file.data.len() as u64,
                    modified: file.modified,
                    handle: path.clone(),
                }),
            }
        }
        out.extend(dirs.into_iter().map(|name| Node::Dir { handle: format!("{prefix}{name}"), name }));
        out
    }
}

impl Source for MockSource {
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
        self.walk_slowly(root, rules, &|_, _, _| true, visit)
    }

    fn walk_slowly(
        &self,
        root: &str,
        rules: &ScanRules,
        progress: &ListProgress<'_>,
        visit: &mut dyn FnMut(SourceEntry),
    ) -> Result<WalkStats, SourceError> {
        let root = root.trim_matches('/');
        let generation = {
            let state = self.state();
            Self::check_connected(&state)?;
            let prefix = format!("{root}/");
            if !root.is_empty() && !state.files.keys().any(|p| p.starts_with(&prefix)) {
                return Err(SourceError::new(ErrorKind::NotFound, format!("\"{root}\" not found")));
            }
            state.generation
        };
        walk_tree(
            root,
            root.to_string(),
            rules,
            &mut |dir: &String, _| self.list(dir, progress),
            &|path| Some(Self::locator(generation, path)),
            visit,
        )
    }

    fn open(&self, entry: &SourceEntry) -> Result<Box<dyn Read + Send + '_>, SourceError> {
        let mut state = self.state();
        Self::check_connected(&state)?;
        Self::check_locator(&state, entry)?;
        let file =
            state.files.get(&entry.path).cloned().ok_or_else(|| {
                SourceError::new(ErrorKind::NotFound, format!("\"{}\" not found", entry.path))
            })?;
        if let Some(Fault::Open { kind, .. }) = Self::take_fault(&mut state, &entry.path, true) {
            return Err(SourceError::new(kind, "injected open failure"));
        }
        let fault = Self::take_fault(&mut state, &entry.path, false);
        state.opened.push(entry.path.clone());
        Ok(Box::new(MockReader {
            source: self,
            data: file.data,
            pos: 0,
            fault,
            generation: state.generation,
        }))
    }

    /// A fault of the file fires at its first piece, wherever it is.
    fn read_at(&self, entry: &SourceEntry, offset: u64, len: usize) -> Result<Vec<u8>, SourceError> {
        let delay = self.state().piece_delay;
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let mut state = self.state();
        Self::check_connected(&state)?;
        Self::check_locator(&state, entry)?;
        let data =
            state.files.get(&entry.path).map(|f| f.data.clone()).ok_or_else(|| {
                SourceError::new(ErrorKind::NotFound, format!("\"{}\" not found", entry.path))
            })?;
        state.pieces.push(entry.path.clone());
        let fault = Self::take_fault(&mut state, &entry.path, true)
            .or_else(|| Self::take_fault(&mut state, &entry.path, false));
        let mut end = data.len();
        match fault {
            Some(Fault::Open { kind, .. } | Fault::Read { kind, .. }) => {
                return Err(SourceError::new(kind, "injected read failure"));
            }
            Some(Fault::Unplug { .. }) => {
                state.connected = false;
                return Err(SourceError::new(ErrorKind::Disconnected, "the mock phone was unplugged"));
            }
            Some(Fault::Truncate { after, .. }) => end = end.min(after as usize),
            _ => {}
        }
        let start = usize::try_from(offset).unwrap_or(end).min(end);
        Ok(data[start..end.min(start.saturating_add(len))].to_vec())
    }

    fn clock(&self) -> Clock {
        Clock::WallClock
    }

    fn reconnect(&self, wait: Duration) -> Result<(), SourceError> {
        let mut state = self.state();
        if state.failing_reconnects > 0 {
            state.failing_reconnects -= 1;
            let delay = state.reconnect_delay.min(wait);
            drop(state);
            std::thread::sleep(delay);
            return Err(SourceError::new(ErrorKind::Disconnected, "the mock phone is still unplugged"));
        }
        state.connected = true;
        state.generation += 1;
        state.reconnects += 1;
        Ok(())
    }

    fn refresh(&self, entries: &mut [SourceEntry]) -> Result<(), SourceError> {
        let state = self.state();
        Self::check_connected(&state)?;
        for entry in entries {
            entry.locator =
                state.files.contains_key(&entry.path).then(|| Self::locator(state.generation, &entry.path));
        }
        Ok(())
    }

    fn deleter(&self) -> Result<Box<dyn Deleter + '_>, SourceError> {
        let mut state = self.state();
        Self::check_connected(&state)?;
        state.writers += 1;
        state.writers_opened += 1;
        Ok(Box::new(MockDeleter { source: self }))
    }
}

/// Write access to a [`MockSource`], while it lives.
struct MockDeleter<'a> {
    source: &'a MockSource,
}

impl Deleter for MockDeleter<'_> {
    fn delete(&self, entry: &SourceEntry) -> Result<Deleted, SourceError> {
        let mut state = self.source.state();
        MockSource::check_connected(&state)?;
        MockSource::check_locator(&state, entry)?;
        if let Some(i) =
            state.faults.iter().position(|f| matches!(f, Fault::Delete { path, .. } if *path == entry.path))
            && let Fault::Delete { kind, .. } = state.faults.remove(i)
        {
            if kind == ErrorKind::Disconnected {
                state.connected = false;
            }
            return Err(SourceError::new(kind, "injected delete failure"));
        }
        let file = state
            .files
            .get(&entry.path)
            .ok_or_else(|| SourceError::new(ErrorKind::NotFound, format!("\"{}\" not found", entry.path)))?;
        if file.data.len() as u64 != entry.size || file.modified != entry.modified {
            return Ok(Deleted::Changed);
        }
        state.files.remove(&entry.path);
        state.deleted.push(entry.path.clone());
        Ok(Deleted::Yes)
    }
}

impl Drop for MockDeleter<'_> {
    fn drop(&mut self) {
        self.source.state().writers -= 1;
    }
}

struct MockReader<'a> {
    source: &'a MockSource,
    data: Arc<Vec<u8>>,
    pos: usize,
    fault: Option<Fault>,
    generation: u32,
}

impl Read for MockReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        {
            let state = self.source.state();
            MockSource::check_connected(&state)?;
            if state.generation != self.generation {
                return Err(SourceError::new(ErrorKind::Disconnected, "the connection was reset").into());
            }
        }
        let mut end = self.data.len();
        match &self.fault {
            Some(Fault::Read { after, kind, .. }) if self.pos as u64 >= *after => {
                return Err(SourceError::new(*kind, "injected read failure").into());
            }
            Some(Fault::Unplug { after, .. }) if self.pos as u64 >= *after => {
                self.source.unplug();
                return Err(SourceError::new(ErrorKind::Disconnected, "the mock phone was unplugged").into());
            }
            Some(Fault::Read { after, .. } | Fault::Unplug { after, .. } | Fault::Truncate { after, .. }) => {
                end = end.min(*after as usize);
            }
            _ => {}
        }
        // Small reads, so faults land in the middle of files.
        let n = buf.len().min(end.saturating_sub(self.pos)).min(4096);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone() -> MockSource {
        MockSource::new("mock:phone", "Mock phone")
            .with_file("DCIM/Camera/IMG_1.jpg", vec![1u8; 10_000], Some(1_700_000_000))
            .with_file("DCIM/Camera/IMG_2.jpg", vec![2u8; 100], Some(1_700_000_100))
            .with_file("DCIM/Camera/.trashed-IMG_0.jpg", vec![0u8; 10], None)
            .with_file("Pictures/Screenshots/S_1.png", vec![3u8; 50], None)
    }

    fn list(source: &MockSource, root: &str) -> Result<Vec<SourceEntry>, SourceError> {
        let mut out = Vec::new();
        source.walk(root, &ScanRules::default(), &mut |e| out.push(e))?;
        Ok(out)
    }

    fn read_all(source: &MockSource, entry: &SourceEntry) -> Result<Vec<u8>, SourceError> {
        let mut data = Vec::new();
        source.open(entry)?.read_to_end(&mut data)?;
        Ok(data)
    }

    #[test]
    fn walks_like_a_phone() {
        let source = phone();
        let all = list(&source, "").unwrap();
        let paths: Vec<_> = all.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["DCIM/Camera/IMG_1.jpg", "DCIM/Camera/IMG_2.jpg", "Pictures/Screenshots/S_1.png"]);
        assert_eq!(all[0].locator.as_deref(), Some("0:DCIM/Camera/IMG_1.jpg"));
        assert_eq!(list(&source, "DCIM/Camera").unwrap().len(), 2);
        assert_eq!(list(&source, "WhatsApp").unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(read_all(&source, &all[1]).unwrap(), vec![2u8; 100]);
        assert_eq!(source.opened(), ["DCIM/Camera/IMG_2.jpg"]);
    }

    #[test]
    fn reads_pieces() {
        let source = phone();
        let mut all = list(&source, "DCIM").unwrap();
        assert_eq!(source.read_at(&all[0], 9_990, 100).unwrap(), vec![1u8; 10]);
        assert_eq!(source.read_at(&all[0], 5, 3).unwrap(), vec![1u8; 3]);
        assert_eq!(source.read_at(&all[0], u64::MAX, 3).unwrap(), b"");
        assert_eq!(source.pieces().len(), 3);
        assert!(source.opened().is_empty());

        source.add_fault(Fault::Unplug { path: "DCIM/Camera/IMG_1.jpg".into(), after: 0 });
        assert_eq!(source.read_at(&all[0], 0, 3).unwrap_err().kind, ErrorKind::Disconnected);
        source.reconnect(Duration::ZERO).unwrap();
        assert_eq!(source.read_at(&all[0], 0, 3).unwrap_err().kind, ErrorKind::NotFound);
        source.refresh(&mut all).unwrap();
        assert_eq!(source.read_at(&all[0], 0, 3).unwrap(), vec![1u8; 3]);
    }

    #[test]
    fn unplug_then_reconnect_invalidates_locators() {
        let source = phone();
        let mut all = list(&source, "DCIM").unwrap();
        source.add_fault(Fault::Unplug { path: "DCIM/Camera/IMG_1.jpg".into(), after: 5000 });
        let err = read_all(&source, &all[0]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Disconnected);
        assert_eq!(source.open(&all[1]).err().map(|e| e.kind), Some(ErrorKind::Disconnected));

        source.fail_reconnects(1);
        assert!(source.reconnect(Duration::ZERO).is_err());
        source.reconnect(Duration::ZERO).unwrap();
        assert_eq!(source.open(&all[0]).err().map(|e| e.kind), Some(ErrorKind::NotFound));

        source.remove_file("DCIM/Camera/IMG_2.jpg");
        source.refresh(&mut all).unwrap();
        assert_eq!(all[0].locator.as_deref(), Some("1:DCIM/Camera/IMG_1.jpg"));
        assert_eq!(all[1].locator, None);
        assert_eq!(read_all(&source, &all[0]).unwrap().len(), 10_000);
    }

    #[test]
    fn injected_faults_fire_once() {
        let source = phone();
        let all = list(&source, "DCIM").unwrap();
        source.add_fault(Fault::Open { path: all[1].path.clone(), kind: ErrorKind::Busy });
        source.add_fault(Fault::Read { path: all[0].path.clone(), after: 4096, kind: ErrorKind::Timeout });
        source.add_fault(Fault::Truncate { path: all[1].path.clone(), after: 10 });

        assert_eq!(source.open(&all[1]).err().map(|e| e.kind), Some(ErrorKind::Busy));
        assert_eq!(read_all(&source, &all[1]).unwrap().len(), 10);
        assert_eq!(read_all(&source, &all[1]).unwrap().len(), 100);
        assert_eq!(read_all(&source, &all[0]).unwrap_err().kind, ErrorKind::Timeout);
        assert_eq!(read_all(&source, &all[0]).unwrap().len(), 10_000);
    }
}
