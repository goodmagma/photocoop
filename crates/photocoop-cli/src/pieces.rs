//! `photocoop mtp pieces`: how much of a phone's files can be known by reading only a piece of
//! them. Videos: the index and the first frame, turned into a thumbnail by Windows. Photos: the
//! first bytes, where the place and the date are.
//!
//! The phone is opened read-only. The output holds no file names, places or ids of the phone.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use photocoop_core::local::LocalSource;
use photocoop_core::scan::{MediaKind, ScanRules, media_kind};
use photocoop_core::thumbnail::HEAD_LEN;
use photocoop_core::{Source, SourceEntry, SourceError, metadata, video_start};
use photocoop_mtp::MtpSource;

use crate::{fmt, shell_image};

pub struct Options<'a> {
    /// Videos to try, newest first.
    pub videos: usize,
    /// Photos to try, newest first.
    pub photos: usize,
    /// Where to save the thumbnails of the videos, to look at them.
    pub save: Option<&'a Path>,
}

/// Reads up to some bytes of a file from an offset.
type ReadAt<'a> = dyn Fn(&SourceEntry, u64, usize) -> Result<Vec<u8>, SourceError> + 'a;

/// Tries the files under `path` on the phone.
pub fn phone(source: &MtpSource, path: &str, options: &Options<'_>) -> Result<()> {
    run(source, path, &|entry, offset, len| source.read_at(entry, offset, len), options)
}

/// Tries the files under `path` in a folder of this computer, to check the command.
pub fn local(root: &Path, path: &str, options: &Options<'_>) -> Result<()> {
    let source = LocalSource::open(root)?;
    let read_at = |entry: &SourceEntry, offset: u64, len: usize| -> Result<Vec<u8>, SourceError> {
        let mut file = File::open(root.join(&entry.path))?;
        file.seek(SeekFrom::Start(offset))?;
        let mut out = Vec::new();
        file.take(len as u64).read_to_end(&mut out)?;
        Ok(out)
    };
    run(&source, path, &read_at, options)
}

fn run(source: &dyn Source, path: &str, read_at: &ReadAt<'_>, options: &Options<'_>) -> Result<()> {
    shell_image::init()?;
    println!("listing {path} (it may take a couple of minutes)…");
    let start = Instant::now();
    let mut entries = Vec::new();
    source.walk(path, &ScanRules::default(), &mut |e| entries.push(e))?;
    println!("{} file(s) listed in {}", entries.len(), fmt::secs(start.elapsed()));
    entries.sort_by_key(|e| std::cmp::Reverse(e.modified));
    let (videos, photos): (Vec<SourceEntry>, Vec<SourceEntry>) =
        entries.into_iter().partition(|e| media_kind(e.name()) == Some(MediaKind::Video));
    if let Some(dir) = options.save {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    try_videos(&videos, read_at, options)?;
    try_photos(&photos, read_at, options.photos)
}

fn try_videos(videos: &[SourceEntry], read_at: &ReadAt<'_>, options: &Options<'_>) -> Result<()> {
    println!("\nvideos: {}, trying {}", videos.len(), videos.len().min(options.videos));
    let clip = TempFile(std::env::temp_dir().join(format!("photocoop-clip-{}.mp4", std::process::id())));
    let (mut reading, mut drawing) = (Times::default(), Times::default());
    let (mut places, mut failures) = (0, Failures::default());
    for (i, entry) in videos.iter().take(options.videos).enumerate() {
        let (mut bytes, mut calls) = (0, 0);
        let start = Instant::now();
        let found = video_start::read(entry.size, &mut |offset, len| {
            let piece = read_at(entry, offset, len).map_err(io::Error::from)?;
            bytes += piece.len();
            calls += 1;
            Ok(piece)
        });
        let read = start.elapsed();
        print!(
            "  {:>3}  {:>9}: read {:>9} in {calls} piece(s), {:>5} ms",
            i + 1,
            fmt::bytes(entry.size),
            fmt::bytes(bytes as u64),
            read.as_millis()
        );
        let found = match found {
            Ok(found) => found,
            Err(err) => {
                let err = SourceError::from(err);
                println!("  failed: {err}");
                if err.kind.is_transient() {
                    bail!("the phone stopped answering: unplug it, plug it in again and retry");
                }
                failures.add(err.to_string());
                continue;
            }
        };
        let Some(found) = found else {
            println!("  no index");
            failures.add("no index found".into());
            continue;
        };
        let place = metadata::read_bytes(found.index).is_ok_and(|meta| meta.location.is_some());
        places += usize::from(place);
        let place = if place { "with a place" } else { "no place" };
        let Some(data) = found.clip else {
            println!("  {place}, no first frame");
            failures.add("no first frame".into());
            continue;
        };
        let start = Instant::now();
        fs::write(&clip.0, data).context("cannot write the temporary video")?;
        match shell_image::thumbnail(&clip.0) {
            Ok((width, height, bmp)) => {
                drawing.add(start.elapsed());
                reading.add(read);
                println!("  + {:>4} ms  {width}x{height}  {place}", start.elapsed().as_millis());
                if let Some(dir) = options.save {
                    fs::write(dir.join(format!("video-{:03}.bmp", i + 1)), bmp)?;
                }
            }
            Err(err) => {
                println!("  {place}, no picture: {err}");
                failures.add(format!("Windows made no picture: {err}"));
            }
        }
    }
    println!("  = {} picture(s), {places} with a place", reading.0.len());
    println!("  = reading: {reading}; making the picture: {drawing}");
    failures.print();
    Ok(())
}

fn try_photos(photos: &[SourceEntry], read_at: &ReadAt<'_>, limit: usize) -> Result<()> {
    println!("\nphotos: {}, reading the start of {}", photos.len(), photos.len().min(limit));
    let mut reading = Times::default();
    let (mut places, mut without, mut failures) = (0, 0, Failures::default());
    for entry in photos.iter().take(limit) {
        let start = Instant::now();
        match read_at(entry, 0, HEAD_LEN) {
            Ok(head) => {
                reading.add(start.elapsed());
                match metadata::read_bytes(head) {
                    Ok(meta) if meta.location.is_some() => places += 1,
                    Ok(_) => without += 1,
                    Err(err) => failures.add(format!("no details: {err}")),
                }
            }
            Err(err) if err.kind.is_transient() => bail!("the phone stopped answering: {err}"),
            Err(err) => failures.add(err.to_string()),
        }
    }
    println!("  = {places} with a place, {without} without");
    println!("  = reading: {reading}");
    failures.print();
    if let Some(each) = reading.0.iter().sum::<Duration>().checked_div(reading.0.len() as u32) {
        println!(
            "  = all {} photos would take about {}",
            photos.len(),
            fmt::secs(each * photos.len() as u32)
        );
    }
    Ok(())
}

#[derive(Default)]
struct Times(Vec<Duration>);

impl Times {
    fn add(&mut self, time: Duration) {
        self.0.push(time);
    }
}

impl std::fmt::Display for Times {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut times = self.0.clone();
        times.sort();
        match (times.get(times.len() / 2), times.last()) {
            (Some(median), Some(slowest)) => {
                write!(f, "median {} ms, slowest {} ms", median.as_millis(), slowest.as_millis())
            }
            _ => write!(f, "none"),
        }
    }
}

/// What went wrong, and how many times.
#[derive(Default)]
struct Failures(BTreeMap<String, usize>);

impl Failures {
    fn add(&mut self, what: String) {
        *self.0.entry(what).or_default() += 1;
    }

    fn print(&self) {
        for (what, n) in &self.0 {
            println!("  = failed {n}: {what}");
        }
    }
}

/// A temporary file of this computer, deleted at the end.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
