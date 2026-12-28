//! Deleting files from a phone: those that are safe in the archive, to free space, or those the
//! user chose.
//!
//! **Which files.** To free space, only those copied into this archive from this source and unchanged since
//! (the same size and modification time, as the index recorded them), whose copy is still in
//! the archive. Recent files and WhatsApp files stay on the phone unless the user says
//! otherwise ([`FreeRules`]). The files the user chose ([`chosen`]) may have no copy at all,
//! and there may be no archive either: they are lost for good, and only the caller knows whether
//! the user was told.
//!
//! **Before each deletion** the copy in the archive, if there was one, is read again and its
//! BLAKE3 hash compared with the one recorded when it was copied: a copy that is missing or
//! different leaves the file on the phone. The phone checks that its file is still the one listed (the same name,
//! size and date) before deleting it; its content is not read again.
//!
//! **One at a time.** Files are deleted one by one, each written to the log and recorded in
//! the index as it goes. The phone is opened for writing only while [`run`] runs. Stopping, or
//! a phone that goes away, leaves nothing half done: [`run`] waits for the phone and goes on,
//! and a new [`plan`] proposes only what is left.

use std::fmt;
use std::io;
use std::time::{Duration, Instant};

use crate::archive::Archive;
use crate::import::Cancel;
use crate::index::{Index, IndexError};
use crate::scan::Origin;
use crate::source::{Deleted, Deleter, ErrorKind, Source, SourceEntry, SourceError};
use crate::verified_copy::hash_file;

/// How long one reconnection attempt may take before the cancel flag is checked again.
const RECONNECT_STEP: Duration = Duration::from_secs(5);
/// Reconnections tolerated for one file before it is left on the phone.
const RECONNECTS_PER_FILE: u32 = 3;
const DAY: i64 = 86_400;

/// What stays on the phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreeRules {
    /// Files of the last `keep_days` days stay; 0 keeps none.
    pub keep_days: u32,
    /// Whether WhatsApp files may go too: deleting them takes them out of the chats.
    pub whatsapp: bool,
    /// Now, as a wall-clock time like the dates of the files, in seconds.
    pub now: i64,
}

/// A file of the phone, with what the listing found out about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub entry: SourceEntry,
    pub origin: Origin,
    /// When it was taken, or else last modified: a wall-clock time in seconds.
    pub date: Option<i64>,
}

/// A number of files and their size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub files: usize,
    pub bytes: u64,
}

impl Tally {
    fn add(&mut self, entry: &SourceEntry) {
        self.files += 1;
        self.bytes += entry.size;
    }
}

/// A file that can go.
#[derive(Clone, Debug, PartialEq)]
pub struct FreeFile {
    pub entry: SourceEntry,
    pub date: Option<i64>,
    /// What makes it safe to. `None` only for a file the user chose ([`chosen`]): the phone has
    /// the only one.
    pub archived: Option<Archived>,
}

/// The copies of a file in the archive.
#[derive(Clone, Debug, PartialEq)]
pub struct Archived {
    /// The content recorded when it was copied.
    pub hash: blake3::Hash,
    /// The files of the archive with that content, those in the month folders first.
    pub copies: Vec<String>,
}

/// What freeing space would delete, and what stays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FreePlan {
    /// The files to delete, oldest first.
    pub files: Vec<FreeFile>,
    pub bytes: u64,
    /// Safe in the archive, but taken in the last days.
    pub recent: Tally,
    /// Safe in the archive, but from WhatsApp.
    pub whatsapp: Tally,
    /// Not copied into the archive yet, changed since they were, or whose copy is gone.
    pub not_archived: Tally,
    /// The user took them out of the archive: only the phone has them.
    pub discarded: Tally,
}

/// The copies that each of `entries` has in the archive now: `None` if it was not copied, if it
/// changed since, or if its copy is gone.
fn copies_of(
    archive: &Archive,
    index: &Index,
    archive_id: i64,
    source_id: &str,
    entries: &[SourceEntry],
) -> Result<Vec<Option<Archived>>, IndexError> {
    let found = index.archived_copies(archive_id, source_id, entries)?;
    Ok(found
        .into_iter()
        .map(|found| {
            let (hash, mut copies) = found?;
            copies.retain(|p| archive.path_of(p).is_file());
            (!copies.is_empty()).then_some(Archived { hash, copies })
        })
        .collect())
}

/// The files of the source `source_id` that the user chose to delete, in the order given. Those
/// not in the archive have no [`FreeFile::archived`]: [`run`] deletes them all the same, so the
/// user must be told first that they are lost. Without an archive that is so for every file.
pub fn chosen(
    archive: Option<(&Archive, &Index)>,
    source_id: &str,
    candidates: Vec<Candidate>,
) -> Result<Vec<FreeFile>, IndexError> {
    let copies = match archive {
        Some((archive, index)) => {
            let entries: Vec<SourceEntry> = candidates.iter().map(|c| c.entry.clone()).collect();
            copies_of(archive, index, index.archive_id(archive)?, source_id, &entries)?
        }
        None => vec![None; candidates.len()],
    };
    Ok(candidates
        .into_iter()
        .zip(copies)
        .map(|(c, archived)| FreeFile { entry: c.entry, date: c.date, archived })
        .collect())
}

/// Works out which `candidates` of the source `source_id` can be deleted to free space.
pub fn plan(
    archive: &Archive,
    index: &Index,
    source_id: &str,
    candidates: Vec<Candidate>,
    rules: &FreeRules,
) -> Result<FreePlan, IndexError> {
    let archive_id = index.archive_id(archive)?;
    let entries: Vec<SourceEntry> = candidates.iter().map(|c| c.entry.clone()).collect();
    let copies = copies_of(archive, index, archive_id, source_id, &entries)?;
    let discarded = index.discarded(archive_id, source_id, &entries)?;
    let since = rules.now - i64::from(rules.keep_days) * DAY;
    let mut plan = FreePlan::default();
    for ((candidate, archived), discarded) in candidates.into_iter().zip(copies).zip(discarded) {
        if archived.is_none() {
            let kept = if discarded { &mut plan.discarded } else { &mut plan.not_archived };
            kept.add(&candidate.entry);
            continue;
        }
        if rules.keep_days > 0 && candidate.date.is_some_and(|d| d >= since) {
            plan.recent.add(&candidate.entry);
        } else if candidate.origin == Origin::WhatsApp && !rules.whatsapp {
            plan.whatsapp.add(&candidate.entry);
        } else {
            plan.bytes += candidate.entry.size;
            plan.files.push(FreeFile { entry: candidate.entry, date: candidate.date, archived });
        }
    }
    plan.files.sort_by(|a, b| {
        (a.date.is_none(), a.date, &a.entry.path).cmp(&(b.date.is_none(), b.date, &b.entry.path))
    });
    Ok(plan)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FreeOptions {
    /// How long to wait for a phone that went away. `None` waits until cancelled.
    pub reconnect_wait: Option<Duration>,
}

/// Why a file was left on the phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Its copy is no longer in the archive.
    CopyMissing,
    /// Its copy in the archive is not what was copied: damaged, or changed by hand.
    CopyDamaged,
    /// The file changed on the phone since it was copied.
    Changed,
    /// The phone could not delete it.
    Failed(String),
}

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Skip::CopyMissing => f.write_str("its copy is no longer in the archive"),
            Skip::CopyDamaged => f.write_str("its copy in the archive is not intact"),
            Skip::Changed => f.write_str("it changed on the phone since it was copied"),
            Skip::Failed(detail) => write!(f, "the phone could not delete it: {detail}"),
        }
    }
}

/// What happened to one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Deleted from the phone, after checking its copy at this path of the archive; `None` for a
    /// file that had no copy.
    Deleted { archived_as: Option<String> },
    /// It was no longer on the phone.
    Gone,
    /// Left on the phone.
    Skipped(Skip),
}

/// Why [`run`] stopped before the end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    /// The phone went away and did not come back in time.
    SourceGone(SourceError),
    /// The index could not record a deletion.
    Index(String),
    /// The log could not be written: nothing more is deleted without a record.
    Log(String),
}

/// What [`run`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FreeSummary {
    pub deleted: usize,
    pub bytes: u64,
    /// Files that were no longer on the phone.
    pub gone: usize,
    pub skipped: Vec<(SourceEntry, Skip)>,
    pub reconnections: u32,
    /// Set when it stopped before the end: the files left stay on the phone.
    pub stopped: Option<Stop>,
}

/// Progress, for the user interface.
#[derive(Debug)]
pub enum Event<'a> {
    /// A file starts (again, after a reconnection): number `index` (from 0) of `total`.
    File { index: usize, total: usize, entry: &'a SourceEntry },
    /// A file is done.
    Done { index: usize, entry: &'a SourceEntry, outcome: &'a Outcome },
    /// The phone went away: waiting for it.
    Waiting { error: &'a SourceError },
    /// The phone is back.
    Resumed,
}

#[derive(Debug, thiserror::Error)]
pub enum FreeError {
    /// The phone cannot be opened for writing.
    #[error("cannot delete from the phone: {0}")]
    Source(#[from] SourceError),
    #[error(transparent)]
    Index(#[from] IndexError),
}

/// What the check of the copies of a file found.
enum CopyCheck {
    /// This copy is intact.
    Good(String),
    Missing,
    Damaged,
}

/// Reads the copies of a file of `size` bytes until one has the content recorded at the copy.
fn check_copies(archive: &Archive, archived: &Archived, size: u64) -> CopyCheck {
    let mut damaged = false;
    for rel in &archived.copies {
        match hash_file(&archive.path_of(rel)) {
            Ok((hash, found)) if hash == archived.hash && found == size => {
                return CopyCheck::Good(rel.clone());
            }
            Ok(_) => damaged = true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => damaged = true,
        }
    }
    if damaged { CopyCheck::Damaged } else { CopyCheck::Missing }
}

/// Writes what happened to a file to the log, before the next file starts.
pub type Log<'a> = dyn FnMut(&SourceEntry, &Outcome) -> io::Result<()> + 'a;

/// Deletes the `files` of a [`plan`], or those [`chosen`], from `source`, one at a time.
///
/// What happens to each file goes to `log` at once; a deleted file is recorded in the index
/// too. Problems with single files end up in the [`FreeSummary`]; so does the reason it
/// stopped early, if it did.
///
/// Without an `archive` only files with no copy can go: one that had a copy stays, as nobody can
/// check it.
pub fn run(
    source: &dyn Source,
    archive: Option<(&Archive, &Index)>,
    files: Vec<FreeFile>,
    options: &FreeOptions,
    cancel: &Cancel,
    log: &mut Log<'_>,
    events: &mut dyn FnMut(Event<'_>),
) -> Result<FreeSummary, FreeError> {
    let archive = match archive {
        Some((archive, index)) => Some((archive, index, index.archive_id(archive)?)),
        None => None,
    };
    // A phone that is away now is waited for at the first file, as if it went away there.
    let (mut deleter, mut not_open): (Option<Box<dyn Deleter + '_>>, _) = match source.deleter() {
        Ok(deleter) => (Some(deleter), None),
        Err(err) if err.kind.is_transient() && !files.is_empty() => (None, Some(err)),
        Err(err) => return Err(err.into()),
    };
    let mut files = files;
    let total = files.len();
    let mut summary = FreeSummary::default();
    let (mut reconnects, mut looked_up) = (0u32, false);
    let mut i = 0;
    while i < files.len() {
        if cancel.is_cancelled() {
            summary.stopped = Some(Stop::Cancelled);
            break;
        }
        let file = files[i].clone();
        events(Event::File { index: i, total, entry: &file.entry });
        // Read again just before deleting, also after waiting for the phone.
        let check = file.archived.as_ref().map(|a| match archive {
            Some((archive, ..)) => check_copies(archive, a, file.entry.size),
            None => CopyCheck::Missing,
        });
        let archived_as = match check {
            None => None,
            Some(CopyCheck::Good(path)) => Some(path),
            Some(bad) => {
                let skip =
                    if matches!(bad, CopyCheck::Missing) { Skip::CopyMissing } else { Skip::CopyDamaged };
                if let Err(stop) = finish(&mut summary, &file, Outcome::Skipped(skip), i, log, events) {
                    summary.stopped = Some(stop);
                    break;
                }
                (reconnects, looked_up) = (0, false);
                i += 1;
                continue;
            }
        };
        let attempt = match &deleter {
            Some(d) => d.delete(&file.entry),
            None => Err(not_open.take().unwrap_or_else(|| {
                SourceError::new(ErrorKind::Disconnected, "the phone is not open for writing")
            })),
        };
        let outcome = match attempt {
            Ok(Deleted::Yes) => Outcome::Deleted { archived_as },
            Ok(Deleted::Changed) => Outcome::Skipped(Skip::Changed),
            Err(err) if err.kind == ErrorKind::Cancelled => {
                summary.stopped = Some(Stop::Cancelled);
                break;
            }
            Err(err) if err.kind.is_transient() && reconnects < RECONNECTS_PER_FILE => {
                // The old connection is dead: let it go before waiting for the phone.
                drop(deleter.take());
                match wait_for_source(source, &err, &mut files[i..], options, cancel, events) {
                    Ok(reopened) => {
                        deleter = Some(reopened);
                        summary.reconnections += 1;
                        reconnects += 1;
                        continue;
                    }
                    Err(stop) => {
                        summary.stopped = Some(stop);
                        break;
                    }
                }
            }
            Err(err) if err.kind == ErrorKind::NotFound && file.entry.locator.is_some() && !looked_up => {
                // The phone may have given its files new ids since they were listed: look them
                // up again, then try once more.
                looked_up = true;
                match refresh(source, &mut files[i..]) {
                    Ok(()) if files[i].entry.locator.is_some() => continue,
                    Ok(()) => Outcome::Gone,
                    Err(err) => Outcome::Skipped(Skip::Failed(err.to_string())),
                }
            }
            Err(err) if err.kind == ErrorKind::NotFound => Outcome::Gone,
            Err(err) => Outcome::Skipped(Skip::Failed(err.to_string())),
        };
        if let Outcome::Deleted { archived_as: Some(path) } = &outcome
            && let Some(archived) = &file.archived
            && let Some((_, index, archive_id)) = archive
            && let Err(err) = index.record_freed(archive_id, source.id(), &file.entry, &archived.hash, path)
        {
            // Deleted but not recorded: the log has it; stop before deleting more.
            let _ = finish(&mut summary, &file, outcome, i, log, events);
            summary.stopped = Some(Stop::Index(err.to_string()));
            break;
        }
        if let Err(stop) = finish(&mut summary, &file, outcome, i, log, events) {
            summary.stopped = Some(stop);
            break;
        }
        (reconnects, looked_up) = (0, false);
        i += 1;
    }
    Ok(summary)
}

/// Counts, logs and reports the outcome of a file.
fn finish(
    summary: &mut FreeSummary,
    file: &FreeFile,
    outcome: Outcome,
    index: usize,
    log: &mut Log<'_>,
    events: &mut dyn FnMut(Event<'_>),
) -> Result<(), Stop> {
    let entry = &file.entry;
    match &outcome {
        Outcome::Deleted { .. } => {
            summary.deleted += 1;
            summary.bytes += entry.size;
        }
        Outcome::Gone => summary.gone += 1,
        Outcome::Skipped(skip) => summary.skipped.push((entry.clone(), skip.clone())),
    }
    let written = log(entry, &outcome);
    events(Event::Done { index, entry, outcome: &outcome });
    written.map_err(|e| Stop::Log(e.to_string()))
}

/// Looks up again on the source the files left.
fn refresh(source: &dyn Source, files: &mut [FreeFile]) -> Result<(), SourceError> {
    let mut entries: Vec<SourceEntry> = files.iter().map(|f| f.entry.clone()).collect();
    source.refresh(&mut entries)?;
    for (file, entry) in files.iter_mut().zip(entries) {
        file.entry.locator = entry.locator;
    }
    Ok(())
}

/// Waits for the phone to come back, looks up again the files left and opens it for writing
/// again.
fn wait_for_source<'s>(
    source: &'s dyn Source,
    error: &SourceError,
    remaining: &mut [FreeFile],
    options: &FreeOptions,
    cancel: &Cancel,
    events: &mut dyn FnMut(Event<'_>),
) -> Result<Box<dyn Deleter + 's>, Stop> {
    events(Event::Waiting { error });
    let start = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        match source.reconnect(RECONNECT_STEP) {
            Ok(()) => {
                // A failure here means the phone went away again: wait for it again.
                if refresh(source, remaining).is_ok() {
                    match source.deleter() {
                        Ok(deleter) => {
                            events(Event::Resumed);
                            return Ok(deleter);
                        }
                        Err(err) if !err.kind.is_transient() => return Err(Stop::SourceGone(err)),
                        Err(_) => {}
                    }
                }
            }
            Err(err) if err.kind == ErrorKind::Unsupported => return Err(Stop::SourceGone(error.clone())),
            Err(_) => {}
        }
        if options.reconnect_wait.is_some_and(|limit| start.elapsed() >= limit) {
            return Err(Stop::SourceGone(error.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;

    use super::*;
    use crate::datetime::DateTime;
    use crate::import::{self, Destination, ImportOptions};
    use crate::mock::{Fault, MockSource};
    use crate::scan::ScanRules;

    const CAMERA: &str = "DCIM/Camera";
    const WA: &str = "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/IMG-20250301-WA0001.jpg";

    fn wall(y: i32, mo: u8, d: u8) -> i64 {
        DateTime::new(y, mo, d, 12, 0, 0).unwrap().seconds()
    }

    fn cam(name: &str) -> String {
        format!("{CAMERA}/{name}")
    }

    struct Setup {
        _dir: tempfile::TempDir,
        archive: Archive,
        index: Index,
        phone: MockSource,
    }

    /// A phone whose files are all in the archive: three old photos, a recent one and a
    /// WhatsApp one.
    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open_or_create(&dir.path().join("archive")).unwrap();
        let index = Index::open_in_memory().unwrap();
        let phone = MockSource::new("mock:phone", "Mock phone")
            .with_file(&cam("a.jpg"), vec![1u8; 3000], Some(wall(2025, 1, 10)))
            .with_file(&cam("b.jpg"), vec![2u8; 4000], Some(wall(2025, 2, 10)))
            .with_file(&cam("c.jpg"), vec![3u8; 5000], Some(wall(2025, 3, 10)))
            .with_file(&cam("recent.jpg"), vec![4u8; 6000], Some(wall(2026, 12, 5)))
            .with_file(WA, vec![5u8; 700], Some(wall(2025, 3, 1)));
        let dest =
            Destination::Archive { archive: &archive, index: &index, split_by_date: true, folder: None };
        let plan = import::plan(&phone, listed(&phone), &dest).unwrap();
        let summary =
            import::run(&phone, plan, &dest, &ImportOptions::default(), &Cancel::new(), &mut |_| {}).unwrap();
        assert_eq!(summary.copied, 5);
        Setup { _dir: dir, archive, index, phone }
    }

    fn listed(phone: &MockSource) -> Vec<SourceEntry> {
        let mut out = Vec::new();
        phone.walk("", &ScanRules::default(), &mut |e| out.push(e)).unwrap();
        out
    }

    fn candidates(phone: &MockSource) -> Vec<Candidate> {
        listed(phone)
            .into_iter()
            .map(|entry| Candidate {
                origin: if entry.path.contains("WhatsApp") { Origin::WhatsApp } else { Origin::Camera },
                date: entry.modified,
                entry,
            })
            .collect()
    }

    fn rules(keep_days: u32, whatsapp: bool) -> FreeRules {
        FreeRules { keep_days, whatsapp, now: wall(2026, 12, 10) }
    }

    impl Setup {
        fn plan(&self, rules: &FreeRules) -> FreePlan {
            plan(&self.archive, &self.index, self.phone.id(), candidates(&self.phone), rules).unwrap()
        }

        /// What the user chose, by name.
        fn chosen(&self, names: &[&str]) -> Vec<FreeFile> {
            let all = candidates(&self.phone);
            let find = |n: &&str| all.iter().find(|c| c.entry.name() == *n).unwrap().clone();
            let archive = Some((&self.archive, &self.index));
            chosen(archive, self.phone.id(), names.iter().map(find).collect()).unwrap()
        }

        /// Runs a plan, with the log lines and the events it wrote.
        fn run(&self, files: Vec<FreeFile>, cancel: &Cancel) -> (FreeSummary, Vec<String>, Vec<String>) {
            let lines = RefCell::new(Vec::new());
            let mut events = Vec::new();
            let summary = run(
                &self.phone,
                Some((&self.archive, &self.index)),
                files,
                &FreeOptions { reconnect_wait: Some(Duration::from_secs(5)) },
                cancel,
                &mut |entry, outcome| {
                    lines.borrow_mut().push(format!("{} {outcome:?}", entry.name()));
                    Ok(())
                },
                &mut |e| {
                    events.push(match e {
                        Event::File { entry, .. } => format!("file {}", entry.name()),
                        Event::Done { entry, .. } => format!("done {}", entry.name()),
                        Event::Waiting { .. } => "waiting".into(),
                        Event::Resumed => "resumed".into(),
                    })
                },
            )
            .unwrap();
            (summary, lines.into_inner(), events)
        }

        fn month_copy(&self, name: &str) -> std::path::PathBuf {
            let rel = self.index.photos(self.index.archive_id(&self.archive).unwrap()).unwrap();
            let rel = rel.into_iter().find(|p| p.rel_path.ends_with(name)).unwrap().rel_path;
            self.archive.path_of(&rel)
        }
    }

    fn names(files: &[FreeFile]) -> Vec<&str> {
        files.iter().map(|f| f.entry.name()).collect()
    }

    #[test]
    fn recent_and_whatsapp_files_stay_unless_asked() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        assert_eq!(names(&plan.files), ["a.jpg", "b.jpg", "c.jpg"]);
        assert_eq!(plan.bytes, 12_000);
        assert_eq!(plan.recent, Tally { files: 1, bytes: 6000 });
        assert_eq!(plan.whatsapp, Tally { files: 1, bytes: 700 });
        assert_eq!(plan.not_archived, Tally::default());

        let all = s.plan(&rules(0, true));
        assert_eq!(names(&all.files), ["a.jpg", "b.jpg", "IMG-20250301-WA0001.jpg", "c.jpg", "recent.jpg"]);
        assert_eq!((all.recent, all.whatsapp), (Tally::default(), Tally::default()));
    }

    #[test]
    fn only_files_copied_as_they_are_now_are_proposed() {
        let s = setup();
        // Not copied yet; changed since it was copied; copy gone from the archive.
        s.phone.add_file(&cam("new.jpg"), vec![6u8; 100], Some(wall(2025, 4, 1)));
        s.phone.add_file(&cam("b.jpg"), vec![2u8; 4001], Some(wall(2025, 2, 10)));
        fs::remove_file(s.month_copy("c.jpg")).unwrap();
        let plan = s.plan(&rules(30, false));
        assert_eq!(names(&plan.files), ["a.jpg"]);
        assert_eq!(plan.not_archived, Tally { files: 3, bytes: 100 + 4001 + 5000 });
    }

    #[test]
    fn deletes_one_at_a_time_and_records_each() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        let (summary, lines, events) = s.run(plan.files, &Cancel::new());
        assert_eq!((summary.deleted, summary.bytes, summary.stopped), (3, 12_000, None));
        assert_eq!(s.phone.deleted(), [cam("a.jpg"), cam("b.jpg"), cam("c.jpg")]);
        assert!(s.phone.has_file(&cam("recent.jpg")) && s.phone.has_file(WA));
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("a.jpg Deleted { archived_as: Some(\"2025/01/a.jpg\")"), "{lines:?}");
        assert_eq!(events[..2], ["file a.jpg", "done a.jpg"]);
        // Written to the phone only while running.
        assert_eq!(s.phone.writers(), (false, 1));
        let freed = s.index.freed(s.index.archive_id(&s.archive).unwrap()).unwrap();
        assert_eq!(
            freed.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            [cam("a.jpg"), cam("b.jpg"), cam("c.jpg")]
        );
        assert_eq!(freed[1].archived_as, "2025/02/b.jpg");
        // The archive is untouched; nothing is left to free.
        assert!(s.month_copy("a.jpg").is_file());
        assert!(s.plan(&rules(30, false)).files.is_empty());
    }

    #[test]
    fn a_missing_or_damaged_copy_keeps_the_file_on_the_phone() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        // After the plan: one copy goes, another is damaged with the same size.
        fs::remove_file(s.month_copy("a.jpg")).unwrap();
        fs::write(s.month_copy("b.jpg"), vec![9u8; 4000]).unwrap();
        let (summary, _, _) = s.run(plan.files, &Cancel::new());
        assert_eq!(summary.deleted, 1);
        assert_eq!(
            summary.skipped.iter().map(|(e, why)| (e.name(), why.clone())).collect::<Vec<_>>(),
            [("a.jpg", Skip::CopyMissing), ("b.jpg", Skip::CopyDamaged)]
        );
        assert_eq!(s.phone.deleted(), [cam("c.jpg")]);
    }

    #[test]
    fn a_file_chosen_goes_even_without_a_copy() {
        let s = setup();
        s.phone.add_file(&cam("new.jpg"), vec![6u8; 100], Some(wall(2025, 4, 1)));
        fs::remove_file(s.month_copy("b.jpg")).unwrap();
        let files = s.chosen(&["new.jpg", "recent.jpg", "b.jpg"]);
        // In the order chosen; a copy that is gone from the archive is no copy.
        assert_eq!(names(&files), ["new.jpg", "recent.jpg", "b.jpg"]);
        assert_eq!(files.iter().map(|f| f.archived.is_some()).collect::<Vec<_>>(), [false, true, false]);
        let (summary, lines, _) = s.run(files, &Cancel::new());
        assert_eq!((summary.deleted, summary.skipped.len(), summary.stopped), (3, 0, None));
        assert_eq!(s.phone.deleted(), [cam("new.jpg"), cam("recent.jpg"), cam("b.jpg")]);
        assert!(lines[0].starts_with("new.jpg Deleted { archived_as: None"), "{lines:?}");
        // The index records only what the archive still has.
        let freed = s.index.freed(s.index.archive_id(&s.archive).unwrap()).unwrap();
        assert_eq!(freed.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), [cam("recent.jpg")]);
    }

    #[test]
    fn without_an_archive_only_files_without_a_copy_go() {
        let s = setup();
        let candidate =
            |name: &str| candidates(&s.phone).into_iter().find(|c| c.entry.name() == name).unwrap();
        let mut files = chosen(None, s.phone.id(), vec![candidate("a.jpg"), candidate("b.jpg")]).unwrap();
        assert!(files.iter().all(|f| f.archived.is_none()));
        // Its copy was seen when there was an archive: now nobody can check it.
        files.extend(s.chosen(&["c.jpg"]));
        let summary = run(
            &s.phone,
            None,
            files,
            &FreeOptions::default(),
            &Cancel::new(),
            &mut |_, _| Ok(()),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!((summary.deleted, summary.stopped), (2, None));
        assert_eq!(s.phone.deleted(), [cam("a.jpg"), cam("b.jpg")]);
        assert_eq!(summary.skipped.len(), 1);
        assert_eq!((summary.skipped[0].0.name(), &summary.skipped[0].1), ("c.jpg", &Skip::CopyMissing));
    }

    #[test]
    fn a_file_chosen_for_its_copy_stays_when_the_copy_is_damaged() {
        let s = setup();
        let files = s.chosen(&["a.jpg", "b.jpg", "c.jpg"]);
        fs::write(s.month_copy("a.jpg"), vec![9u8; 3000]).unwrap();
        fs::remove_file(s.month_copy("b.jpg")).unwrap();
        // One without a copy is still checked on the phone.
        s.phone.add_file(&cam("new.jpg"), vec![6u8; 100], Some(wall(2025, 4, 1)));
        let changed = s.chosen(&["new.jpg"]);
        s.phone.add_file(&cam("new.jpg"), vec![6u8; 101], Some(wall(2025, 4, 1)));
        let (summary, _, _) = s.run([files, changed].concat(), &Cancel::new());
        assert_eq!(
            summary.skipped.iter().map(|(e, why)| (e.name(), why.clone())).collect::<Vec<_>>(),
            [("a.jpg", Skip::CopyDamaged), ("b.jpg", Skip::CopyMissing), ("new.jpg", Skip::Changed)]
        );
        assert_eq!(s.phone.deleted(), [cam("c.jpg")]);
    }

    #[test]
    fn another_good_copy_is_enough() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        // The month copy is damaged, but a folder of the user has an intact one.
        let album = s.archive.path_of("Mare/a.jpg");
        fs::create_dir_all(album.parent().unwrap()).unwrap();
        fs::copy(s.month_copy("a.jpg"), &album).unwrap();
        let mut files = plan.files;
        files[0].archived.as_mut().unwrap().copies.push("Mare/a.jpg".into());
        fs::write(s.month_copy("a.jpg"), vec![0u8; 3000]).unwrap();
        let (summary, lines, _) = s.run(files, &Cancel::new());
        assert_eq!(summary.deleted, 3);
        assert!(lines[0].contains("Mare/a.jpg"), "{lines:?}");
    }

    #[test]
    fn a_file_changed_on_the_phone_is_left_alone() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        s.phone.add_file(&cam("b.jpg"), vec![2u8; 4500], Some(wall(2025, 2, 10)));
        s.phone.remove_file(&cam("c.jpg"));
        let (summary, _, _) = s.run(plan.files, &Cancel::new());
        assert_eq!((summary.deleted, summary.gone), (1, 1));
        let skipped: Vec<_> = summary.skipped.iter().map(|(e, why)| (e.name(), why.clone())).collect();
        assert_eq!(skipped, [("b.jpg", Skip::Changed)]);
        assert!(s.phone.has_file(&cam("b.jpg")));
    }

    #[test]
    fn a_phone_unplugged_while_deleting_is_waited_for() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        s.phone.add_fault(Fault::Delete { path: cam("b.jpg"), kind: ErrorKind::Disconnected });
        let (summary, _, events) = s.run(plan.files, &Cancel::new());
        assert_eq!((summary.deleted, summary.reconnections, summary.stopped), (3, 1, None));
        assert!(summary.skipped.is_empty());
        let waiting = events.iter().position(|e| e == "waiting").unwrap();
        assert_eq!(events[waiting - 1..waiting + 3], ["file b.jpg", "waiting", "resumed", "file b.jpg"]);
        // A new connection for writing after the phone came back, closed at the end.
        assert_eq!(s.phone.writers(), (false, 2));
    }

    #[test]
    fn a_phone_away_at_the_start_is_waited_for() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        s.phone.unplug();
        s.phone.fail_reconnects(2);
        let (summary, _, events) = s.run(plan.files, &Cancel::new());
        assert_eq!((summary.deleted, summary.reconnections, summary.stopped), (3, 1, None));
        assert_eq!(events[..4], ["file a.jpg", "waiting", "resumed", "file a.jpg"]);
        assert_eq!(s.phone.writers(), (false, 1));
    }

    #[test]
    fn a_phone_that_does_not_come_back_stops_with_nothing_half_done() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        s.phone.add_fault(Fault::Delete { path: cam("b.jpg"), kind: ErrorKind::Disconnected });
        s.phone.fail_reconnects(u32::MAX);
        let summary = run(
            &s.phone,
            Some((&s.archive, &s.index)),
            plan.files,
            &FreeOptions { reconnect_wait: Some(Duration::ZERO) },
            &Cancel::new(),
            &mut |_, _| Ok(()),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(summary.deleted, 1);
        assert!(matches!(summary.stopped, Some(Stop::SourceGone(_))));
        assert_eq!(s.phone.writers(), (false, 1));
    }

    #[test]
    fn stopped_then_resumed_with_a_new_plan() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        let cancel = Cancel::new();
        let lines = RefCell::new(0);
        let summary = run(
            &s.phone,
            Some((&s.archive, &s.index)),
            plan.files,
            &FreeOptions::default(),
            &cancel,
            &mut |_, _| {
                *lines.borrow_mut() += 1;
                cancel.cancel();
                Ok(())
            },
            &mut |_| {},
        )
        .unwrap();
        assert_eq!((summary.deleted, summary.stopped), (1, Some(Stop::Cancelled)));
        let again = s.plan(&rules(30, false));
        assert_eq!(names(&again.files), ["b.jpg", "c.jpg"]);
        let (summary, _, _) = s.run(again.files, &Cancel::new());
        assert_eq!(summary.deleted, 2);
        assert_eq!(s.phone.deleted().len(), 3);
    }

    #[test]
    fn a_log_that_cannot_be_written_stops_before_the_next_file() {
        let s = setup();
        let plan = s.plan(&rules(30, false));
        let summary = run(
            &s.phone,
            Some((&s.archive, &s.index)),
            plan.files,
            &FreeOptions::default(),
            &Cancel::new(),
            &mut |_, _| Err(io::Error::other("disk full")),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(summary.deleted, 1);
        assert!(matches!(summary.stopped, Some(Stop::Log(_))));
    }

    #[test]
    fn a_read_only_source_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("photos");
        fs::create_dir_all(&folder).unwrap();
        let source = crate::local::LocalSource::open(&folder).unwrap();
        let s = setup();
        let err = run(
            &source,
            Some((&s.archive, &s.index)),
            Vec::new(),
            &FreeOptions::default(),
            &Cancel::new(),
            &mut |_, _| Ok(()),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, FreeError::Source(e) if e.kind == ErrorKind::Unsupported));
    }
}
