//! Looking for photos by a description. Its words become numbers, as the photos did when the
//! model looked at them (see [`crate::search`]): the photos with the closest ones show what the
//! words say.
//!
//! The part of the model that reads words is loaded at the first search, and kept for a while
//! for the next ones.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use photocoop_core::vectors::{Vectors, standing_out};
use serde::Serialize;

use crate::error::UiError;
use crate::search::{Eyes, MODEL, Mind, SEEN};
use crate::session::{Session, lock};

/// How long the model stays in memory after a search.
const KEEP: Duration = Duration::from_secs(3 * 60);
/// More letters than a description needs.
const LONGEST: usize = 500;

/// What a description found, for the user interface.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Found {
    /// Every file of the gallery the model looked at, the closest to the description first.
    pub ids: Vec<u32>,
    /// How many of them, from the first, are far closer than the others: those worth showing.
    pub clear: usize,
}

pub(crate) struct Finder {
    dir: PathBuf,
    eyes: Arc<dyn Eyes>,
    keep: Duration,
    ready: Arc<Mutex<Ready>>,
}

/// The model between a search and the next.
struct Ready {
    /// The search is on. Off, the files of the model may be on their way out.
    on: bool,
    mind: Option<Box<dyn Mind>>,
    /// When to give its memory back, if nothing is looked for meanwhile.
    until: Instant,
    /// Something waits for that moment.
    timed: bool,
}

impl Finder {
    /// `dir`: the folder of the search.
    pub fn new(dir: PathBuf, eyes: Arc<dyn Eyes>, on: bool) -> Finder {
        let ready = Ready { on, mind: None, until: Instant::now(), timed: false };
        Finder { dir, eyes, keep: KEEP, ready: Arc::new(Mutex::new(ready)) }
    }

    /// Turns the search on or off. Once this returns, off, the files of the model are closed.
    pub fn set(&self, on: bool) {
        let mut ready = lock(&self.ready);
        ready.on = on;
        if !on {
            ready.mind = None;
        }
    }

    /// Looks among the files of the gallery that the model looked at so far.
    pub fn find(&self, gallery: &Session, text: &str) -> Result<Found, UiError> {
        let text: String = text.trim().chars().take(LONGEST).collect();
        if text.is_empty() {
            return Ok(Found::default());
        }
        // One at a time.
        let mut ready = lock(&self.ready);
        if !ready.on {
            return Err(UiError::new("other", "the search is off"));
        }
        let wanted = self.numbers(&mut ready, &text)?;
        let scores = Vectors::open(&self.dir.join(SEEN), self.eyes.made_by())?.closeness(&wanted)?;
        drop(ready);

        let scores: HashMap<blake3::Hash, f32> = scores.into_iter().collect();
        let mut found: Vec<(f32, u32, blake3::Hash)> = gallery
            .hashes()
            .into_iter()
            .filter_map(|(id, hash)| {
                let hash = blake3::Hash::from_hex(&hash).ok()?;
                Some((*scores.get(&hash)?, id, hash))
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        // The copies of a photo count once.
        let mut met = HashSet::new();
        let once: Vec<f32> = found.iter().filter(|f| met.insert(f.2)).map(|f| f.0).collect();
        let clear = match standing_out(&once) {
            0 => 0,
            some => found.iter().take_while(|f| f.0 >= once[some - 1]).count(),
        };
        Ok(Found { ids: found.into_iter().map(|f| f.1).collect(), clear })
    }

    /// The numbers of a description, from the model that is ready or from one loaded now.
    fn numbers(&self, ready: &mut Ready, text: &str) -> Result<Vec<f32>, UiError> {
        let known = ready.mind.as_mut().and_then(|mind| mind.read(text).ok());
        let numbers = match known {
            Some(numbers) => numbers,
            // Also when it stopped by itself since the last search.
            None => {
                ready.mind = None;
                let mut mind = self.eyes.mind(&self.dir.join(MODEL))?;
                let numbers = mind.read(text)?;
                ready.mind = Some(mind);
                numbers
            }
        };
        ready.until = Instant::now() + self.keep;
        if !ready.timed {
            ready.timed = true;
            let (ready, keep) = (Arc::downgrade(&self.ready), self.keep);
            thread::spawn(move || close_later(&ready, keep));
        }
        Ok(numbers)
    }
}

/// Gives the memory of the model back once nothing was looked for in a while.
fn close_later(ready: &Weak<Mutex<Ready>>, mut wait: Duration) {
    loop {
        thread::sleep(wait);
        let Some(ready) = ready.upgrade() else { return };
        let mut ready = lock(&ready);
        wait = ready.until.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            (ready.mind, ready.timed) = (None, false);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Deaf;

    impl Mind for Deaf {
        fn read(&mut self, _words: &str) -> Result<Vec<f32>, UiError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn the_model_is_closed_once_nobody_looks_for_anything() {
        let start = Instant::now();
        let until = start + Duration::from_millis(60);
        let ready = Arc::new(Mutex::new(Ready { on: true, mind: Some(Box::new(Deaf)), until, timed: true }));
        // The first look comes too early: something was looked for meanwhile.
        close_later(&Arc::downgrade(&ready), Duration::from_millis(1));
        assert!(start.elapsed() >= Duration::from_millis(60));
        let ready = lock(&ready);
        assert!(ready.mind.is_none() && !ready.timed && ready.on);
    }
}
