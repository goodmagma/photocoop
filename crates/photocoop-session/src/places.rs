//! Where the files of a source were taken, with the name of the town. The archive knows it from
//! its index. From a phone, or a folder not copied yet, the start of each file is read, newest
//! first, and what it says is kept on this computer: the next time only new files are read.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use photocoop_core::metadata;
use photocoop_core::places;
use photocoop_core::scan::MediaKind;
use photocoop_core::thumbnail::HEAD_LEN;
use photocoop_core::{ErrorKind, SourceEntry, SourceError, video_start};
use serde::Serialize;

use crate::error::UiError;
use crate::session::{PROGRESS_EVERY, Session, lock};
use crate::{Emit, Event};

/// How often a reading that gave way to something else looks whether it can go on.
const GIVE_WAY: Duration = Duration::from_millis(100);
/// A file the phone says is busy is asked for this many times.
const MAX_BUSY: u32 = 5;
/// After this many files in a row that cannot be read, the phone is the problem.
const MAX_FAILED: u32 = 5;

/// Latitude and longitude in decimal degrees; `None` for a file that has no place.
pub(crate) type Location = Option<(f64, f64)>;

/// The town of a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Town {
    pub name: &'static str,
    /// The province of an Italian town, two letters.
    pub province: Option<&'static str>,
    /// ISO 3166 code, two letters.
    pub country: &'static str,
}

impl Town {
    pub(crate) fn at(location: Location) -> Option<Town> {
        let (lat, lon) = location?;
        let places::Town { name, province, country } = places::town_at(lat, lon)?;
        Some(Town { name, province, country })
    }
}

/// A file that has a place.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub id: u32,
    pub lat: f64,
    pub lon: f64,
    /// `None` far from any town.
    pub town: Option<Town>,
}

impl Place {
    pub(crate) fn new(id: u32, location: Location) -> Option<Place> {
        let (lat, lon) = location?;
        Some(Place { id, lat, lon, town: Town::at(location) })
    }
}

/// The places of the files of a source.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Places {
    pub places: Vec<Place>,
    /// Files whose place is not known yet, or could not be read. Those in neither list have none.
    pub unread: Vec<u32>,
}

/// The places read so far, from any phone and any folder, in a text file: for each file a line
/// with its key and, when it has a place, latitude and longitude.
pub(crate) struct PlaceCache {
    path: PathBuf,
    /// Held while the file is read or written.
    access: Mutex<()>,
}

impl PlaceCache {
    pub fn new(dir: PathBuf) -> PlaceCache {
        PlaceCache { path: dir.join("places.txt"), access: Mutex::default() }
    }

    fn load(&self) -> HashMap<String, Location> {
        let _access = lock(&self.access);
        let text = fs::read_to_string(&self.path).unwrap_or_default();
        // A line cut off while it was written has no end: that file is read again.
        let whole = text.rfind('\n').map_or("", |end| &text[..end]);
        whole
            .lines()
            .filter_map(|line| {
                let mut parts = line.split(' ');
                let key = parts.next()?.to_string();
                let location = match (parts.next(), parts.next()) {
                    (None, _) => None,
                    (Some(lat), Some(lon)) => Some((lat.parse().ok()?, lon.parse().ok()?)),
                    _ => return None,
                };
                Some((key, location))
            })
            .collect()
    }

    /// Best effort: a place that cannot be kept is read again next time.
    fn writer(&self) -> Option<File> {
        fs::create_dir_all(self.path.parent()?).ok()?;
        OpenOptions::new().create(true).append(true).open(&self.path).ok()
    }

    fn put(&self, file: &mut File, key: &str, location: Location) {
        let _access = lock(&self.access);
        let _ = match location {
            Some((lat, lon)) => file.write_all(format!("{key} {lat} {lon}\n").as_bytes()),
            None => file.write_all(format!("{key}\n").as_bytes()),
        };
    }
}

/// A file to read the place of.
struct Unread {
    id: u32,
    entry: SourceEntry,
    kind: &'static str,
    /// Its path in the archive, when it is there already.
    archived: Option<String>,
}

/// How the reading of one file went.
enum Outcome {
    Read(Location),
    /// Gone or damaged: only this file.
    Failed(SourceError),
    /// The source was closed meanwhile.
    Closed,
}

impl Session {
    /// The places known so far. WhatsApp removes them from its files, and screenshots have none:
    /// those are never read.
    pub fn places(&self) -> Places {
        if self.archive().is_some() {
            return Places { places: self.archive_places(), unread: Vec::new() };
        }
        let known = lock(&self.locations);
        let mut found = Places::default();
        for item in self.items() {
            match known.get(&item.id) {
                Some(&location) => found.places.extend(Place::new(item.id, location)),
                None if may_have_place(item.origin) => found.unread.push(item.id),
                None => {}
            }
        }
        found
    }

    /// Reads in the background the places not known yet; `PlacesProgress` events tell how far
    /// it got, `PlacesDone` that it is over. One reading at a time: does nothing when it is
    /// under way. `archived` tells the places of the files already in the archive, by their path
    /// in it, which are not read again.
    pub fn start_places(
        self: &Arc<Session>,
        cache: Arc<PlaceCache>,
        archived: impl FnOnce() -> HashMap<String, Location> + Send + 'static,
        emit: Emit,
    ) {
        if self.reading_places.swap(true, Ordering::Relaxed) {
            return;
        }
        let session = self.clone();
        thread::Builder::new()
            .name("photocoop-places".into())
            .spawn(move || {
                let result = session.find_again().and_then(|()| session.read_places(&cache, archived, &emit));
                if let Err(err) = &result {
                    session.lost.store(err.kind != ErrorKind::Unsupported, Ordering::Relaxed);
                }
                let error = result.err().map(|err| match err.kind {
                    ErrorKind::Unsupported => UiError::new("noPlaces", err.to_string()),
                    _ => err.into(),
                });
                session.reading_places.store(false, Ordering::Relaxed);
                if !session.is_closed() {
                    emit(Event::PlacesDone { session: session.generation(), error });
                }
            })
            .expect("cannot start the places thread");
    }

    /// Opens the phone again, when the last reading of the places lost it.
    fn find_again(&self) -> Result<(), SourceError> {
        if self.is_phone() && self.lost.load(Ordering::Relaxed) {
            self.source().reconnect(Duration::ZERO)?;
            self.refresh_entries()?;
            self.no_pieces.store(false, Ordering::Relaxed);
            self.lost.store(false, Ordering::Relaxed);
        }
        Ok(())
    }

    fn read_places(
        &self,
        cache: &PlaceCache,
        archived: impl FnOnce() -> HashMap<String, Location>,
        emit: &Emit,
    ) -> Result<(), SourceError> {
        let files = self.unread_places();
        let total = files.len();
        let (kept, archived) = (cache.load(), archived());
        let mut left = Vec::new();
        {
            let mut known = lock(&self.locations);
            for file in files {
                let place = file.archived.as_ref().and_then(|path| archived.get(path));
                match place.or_else(|| kept.get(&self.place_key(&file.entry))) {
                    Some(&location) => drop(known.insert(file.id, location)),
                    None => left.push(file),
                }
            }
        }
        let already = total - left.len();
        let mut writer = cache.writer();
        let mut last: Option<Instant> = None;
        let mut failed = 0;
        for (done, file) in (already..).zip(left) {
            if last.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) {
                last = Some(Instant::now());
                if !self.is_closed() {
                    emit(Event::PlacesProgress { session: self.generation(), done, total });
                }
            }
            match self.patiently_read_location(&file)? {
                Outcome::Read(location) => {
                    failed = 0;
                    lock(&self.locations).insert(file.id, location);
                    if let Some(writer) = &mut writer {
                        cache.put(writer, &self.place_key(&file.entry), location);
                    }
                }
                Outcome::Failed(err) => {
                    failed += 1;
                    if failed == MAX_FAILED {
                        return Err(err);
                    }
                }
                Outcome::Closed => return Ok(()),
            }
        }
        Ok(())
    }

    /// The files whose place is not known yet, newest first.
    fn unread_places(&self) -> Vec<Unread> {
        let items = self.items();
        let ids: Vec<u32> = {
            let known = lock(&self.locations);
            items
                .iter()
                .filter(|i| may_have_place(i.origin) && !known.contains_key(&i.id))
                .map(|i| i.id)
                .collect()
        };
        let mut items = items.into_iter();
        self.entries(&ids)
            .into_iter()
            .filter_map(|(id, entry)| {
                let item = items.find(|i| i.id == id)?;
                Some(Unread { id, entry, kind: item.kind, archived: item.archived })
            })
            .collect()
    }

    /// Reads the place of a file, waiting while the phone has something better to do. Fails when
    /// the next files would fail too.
    fn patiently_read_location(&self, file: &Unread) -> Result<Outcome, SourceError> {
        let mut busy = 0;
        loop {
            if self.is_closed() {
                return Ok(Outcome::Closed);
            }
            if self.is_wanted() {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            match self.read_location(file) {
                Ok(location) => return Ok(Outcome::Read(location)),
                Err(err) if err.kind == ErrorKind::Busy => {
                    if !self.is_quiet() {
                        busy += 1;
                    }
                    if busy == MAX_BUSY {
                        return Ok(Outcome::Failed(err));
                    }
                    thread::sleep(GIVE_WAY);
                }
                Err(err) if err.kind.is_transient() || err.kind == ErrorKind::Unsupported => return Err(err),
                Err(err) => return Ok(Outcome::Failed(err)),
            }
        }
    }

    fn read_location(&self, file: &Unread) -> Result<Location, SourceError> {
        let described = if let Some(path) = self.local_path(file.id) {
            metadata::read(&path)
        } else {
            let photo = file.kind == MediaKind::Photo.as_str();
            let start = self.read_pieces(file.id, |entry, read_at| {
                if photo {
                    read_at(0, HEAD_LEN.min(entry.size as usize)).map(Some)
                } else {
                    video_start::read_index(entry.size, read_at)
                }
            })?;
            start.map_or(Err(String::new()), metadata::read_bytes)
        };
        Ok(described.ok().and_then(|meta| meta.location))
    }

    /// What names a file in the cache: the source, where the file is, its size and its
    /// modification time, hashed, so that the cache says nothing about them.
    fn place_key(&self, entry: &SourceEntry) -> String {
        let name = format!("{}/{}\0{}\0{:?}", self.source().id(), entry.path, entry.size, entry.modified);
        blake3::hash(name.as_bytes()).to_hex()[..32].to_string()
    }
}

fn may_have_place(origin: &str) -> bool {
    !matches!(origin, "whatsapp" | "screenshot")
}
