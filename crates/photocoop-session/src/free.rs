//! Deleting from the phone open now, in the background: to free space, what is safe in the
//! archive ([`Engine::plan_free`]), or the files the user chose, copied or not
//! ([`Engine::plan_delete`]).
//!
//! Every file that goes, or stays for a reason, is written at once to a text file in the
//! `logs` folder of the data folder, in the language of the window, so that the user can read
//! what was deleted: a file for each time space is freed, and one a day for the files chosen.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use photocoop_core::archive::Archive;
use photocoop_core::datetime::DateTime;
use photocoop_core::free::{
    self, FreeError, FreeFile, FreeOptions, FreeRules, FreeSummary, Outcome, Skip, Stop, Tally,
};
use photocoop_core::import::Cancel;
use photocoop_core::index::Index;
use photocoop_core::platform;
use photocoop_core::source::SourceEntry;
use serde::{Deserialize, Serialize};

use crate::error::UiError;
use crate::session::Session;
use crate::{Engine, Event, Inner, lock};

/// What the user chose to keep on the phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeRequest {
    /// Files of the last days stay; 0 keeps none.
    pub keep_days: u32,
    /// Whether WhatsApp files go too.
    pub whatsapp: bool,
}

/// A number of files and their size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Count {
    pub files: usize,
    pub bytes: u64,
}

impl From<Tally> for Count {
    fn from(t: Tally) -> Count {
        Count { files: t.files, bytes: t.bytes }
    }
}

/// The files that would go in one month.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeMonth {
    /// `2025-03`, or `None` for files without a date.
    pub month: Option<String>,
    pub files: usize,
    pub bytes: u64,
}

/// What the screen shows before anything is deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeInfo {
    /// Files that would be deleted, and their size.
    pub files: usize,
    pub bytes: u64,
    /// By month, oldest first.
    pub months: Vec<FreeMonth>,
    /// What stays on the phone: recent, from WhatsApp, not (or no longer) in the archive.
    pub recent: Count,
    pub whatsapp: Count,
    pub not_archived: Count,
    /// Taken out of the archive by the user.
    pub discarded: Count,
    /// The archive folder, where the files stay.
    pub archive: String,
}

/// What deleting the files chosen would do, for the question to the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteInfo {
    pub files: usize,
    pub bytes: u64,
    /// Those with no copy in the archive: they are lost for good. All of them when there is no
    /// archive to look in.
    pub lost: Vec<u32>,
    /// Whether the archive could be looked at: `ready`, `unset` when none was chosen, or
    /// `missing`, when nobody can tell which files have a copy.
    pub archive: &'static str,
}

/// The archive and what is known of it. A file the user chose goes from the phone without it too.
type Vault = Option<(Archive, Index)>;

/// What to delete from the phone.
enum Job {
    /// What is safe in the archive; worked out just before deleting.
    Free(FreeRequest),
    /// What the user chose, and whether the archive could be asked about it: no archive at all
    /// has no copies, while one that is missing may have some.
    Chosen(Vec<FreeFile>, bool),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptFile {
    pub name: String,
    pub folder: String,
    /// `copyMissing`, `copyDamaged`, `changed` or `failed`.
    pub reason: &'static str,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeReport {
    pub deleted: usize,
    pub bytes: u64,
    /// Files that were no longer on the phone.
    pub gone: usize,
    /// Files left on the phone, and why.
    pub kept: Vec<KeptFile>,
    /// Files still to do when it stopped early.
    pub left: usize,
    /// Why it stopped before the end, if it did: `cancelled`, `phoneGone`, `index` or `io`.
    pub stopped: Option<UiError>,
    /// The text file listing what was deleted.
    pub log: String,
    /// The archive folder; empty when there was none.
    pub archive: String,
}

fn month_of(date: Option<i64>) -> Option<String> {
    date.map(|d| DateTime::from_seconds(d).to_string()[..7].to_string())
}

impl Engine {
    /// The phone open now, for deleting from it.
    fn phone_to_free(&self) -> Result<Arc<Session>, UiError> {
        let session = self.session()?;
        if !session.is_phone() {
            return Err(UiError::new("noPhone", "the source open is not a phone"));
        }
        if !session.is_listed() {
            return Err(UiError::new("busy", "the files are still being listed"));
        }
        Ok(session)
    }

    /// The phone open now and the archive, for freeing space.
    fn free_parts(&self) -> Result<(Arc<Session>, Archive, Index), UiError> {
        Ok((self.phone_to_free()?, self.archive()?, Index::open(&self.index_path())?))
    }

    fn free_plan(
        session: &Session,
        archive: &Archive,
        index: &Index,
        request: FreeRequest,
    ) -> Result<free::FreePlan, UiError> {
        let rules =
            FreeRules { keep_days: request.keep_days, whatsapp: request.whatsapp, now: platform::wall_now() };
        Ok(free::plan(archive, index, session.source().id(), session.free_candidates(None), &rules)?)
    }

    /// What freeing space on the phone open now would delete, and what would stay.
    pub fn plan_free(&self, request: FreeRequest) -> Result<FreeInfo, UiError> {
        let (session, archive, index) = self.free_parts()?;
        let plan = Self::free_plan(&session, &archive, &index, request)?;
        let mut months: Vec<FreeMonth> = Vec::new();
        for file in &plan.files {
            let month = month_of(file.date);
            match months.last_mut() {
                Some(last) if last.month == month => {
                    last.files += 1;
                    last.bytes += file.entry.size;
                }
                _ => months.push(FreeMonth { month, files: 1, bytes: file.entry.size }),
            }
        }
        Ok(FreeInfo {
            files: plan.files.len(),
            bytes: plan.bytes,
            months,
            recent: plan.recent.into(),
            whatsapp: plan.whatsapp.into(),
            not_archived: plan.not_archived.into(),
            discarded: plan.discarded.into(),
            archive: archive.root().display().to_string(),
        })
    }

    /// Deletes from the phone, in the background, what [`Engine::plan_free`] proposes: the plan
    /// is worked out again first. [`Event`]s tell how it goes. `language` is the one of the
    /// window, for the log.
    pub fn start_free(&self, request: FreeRequest, language: &str) -> Result<(), UiError> {
        let (session, archive, index) = self.free_parts()?;
        self.start_job(session, Some((archive, index)), Job::Free(request), language)
    }

    /// The files `ids` of the phone `generation`, to delete them, and which of them are lost. An
    /// archive not chosen yet, or on a disk that is not connected, is no reason to refuse: the
    /// user is told, and decides.
    fn chosen(
        &self,
        generation: u64,
        ids: &[u32],
    ) -> Result<(Arc<Session>, Vault, Vec<FreeFile>, DeleteInfo), UiError> {
        let session = self.phone_to_free()?;
        if session.generation() != generation {
            return Err(UiError::new("noSession", format!("source {generation} is closed")));
        }
        let (vault, state) = match self.archive() {
            Ok(archive) => (Some((archive, Index::open(&self.index_path())?)), "ready"),
            Err(err) if err.code == "noArchive" => (None, "unset"),
            Err(err) if err.code == "archiveMissing" => (None, "missing"),
            Err(err) => return Err(err),
        };
        let files = free::chosen(
            vault.as_ref().map(|(archive, index)| (archive, index)),
            session.source().id(),
            session.free_candidates(Some(ids)),
        )?;
        if files.is_empty() {
            return Err(UiError::new("notFound", "the files are no longer in the list"));
        }
        let by_path = session.ids_by_path();
        let info = DeleteInfo {
            files: files.len(),
            bytes: files.iter().map(|f| f.entry.size).sum(),
            lost: files
                .iter()
                .filter(|f| f.archived.is_none())
                .filter_map(|f| by_path.get(&f.entry.path).copied())
                .collect(),
            archive: state,
        };
        Ok((session, vault, files, info))
    }

    /// What deleting the files `ids` from the phone `generation` would do.
    pub fn plan_delete(&self, generation: u64, ids: &[u32]) -> Result<DeleteInfo, UiError> {
        Ok(self.chosen(generation, ids)?.3)
    }

    /// Deletes the files `ids` from the phone `generation`, in the background, copied or not.
    /// `lost` are those the user was told are lost: when another one has no copy any more, nothing
    /// is deleted, and the user has to be asked again. [`Event`]s tell how it goes, as when
    /// freeing space.
    pub fn start_delete(
        &self,
        generation: u64,
        ids: &[u32],
        lost: &[u32],
        language: &str,
    ) -> Result<(), UiError> {
        let (session, vault, files, info) = self.chosen(generation, ids)?;
        let told: HashSet<u32> = lost.iter().copied().collect();
        if info.lost.iter().any(|id| !told.contains(id)) {
            return Err(UiError::new("copyGone", "a copy is no longer in the archive"));
        }
        self.start_job(session, vault, Job::Chosen(files, info.archive != "missing"), language)
    }

    fn start_job(
        &self,
        session: Arc<Session>,
        vault: Vault,
        job: Job,
        language: &str,
    ) -> Result<(), UiError> {
        let mut running = lock(&self.inner.copy);
        if running.is_some() {
            return Err(UiError::new("copyRunning", "a copy or a deletion is running"));
        }
        let cancel = Cancel::new();
        *running = Some(cancel.clone());
        drop(running);
        self.inner.search.busy(true);
        self.inner.thumbs.clear();
        let inner = self.inner.clone();
        let words = Words::of(language);
        thread::Builder::new()
            .name("photocoop-free".into())
            .spawn(move || {
                let event = match delete_files(&inner, &session, vault.as_ref(), job, words, &cancel) {
                    Ok(summary) => Event::FreeDone { summary },
                    Err(error) => Event::FreeFailed { error },
                };
                *lock(&inner.copy) = None;
                inner.search.busy(false);
                (inner.emit)(event);
            })
            .map_err(|e| UiError::new("other", e.to_string()))?;
        Ok(())
    }

    /// Stops deleting after the file being deleted.
    pub fn cancel_free(&self) {
        self.cancel_copy();
    }

    /// The text file with what was deleted last, to open it.
    pub fn free_log(&self) -> Option<PathBuf> {
        lock(&self.inner.free_log).clone()
    }
}

fn delete_files(
    inner: &Inner,
    session: &Session,
    vault: Option<&(Archive, Index)>,
    job: Job,
    words: &'static Words,
    cancel: &Cancel,
) -> Result<FreeReport, UiError> {
    let _writing = lock(&inner.write_lock);
    let _still = session.still();
    let (files, freeing, asked) = match job {
        Job::Free(request) => {
            let (archive, index) =
                vault.ok_or_else(|| UiError::new("noArchive", "no archive to compare with"))?;
            (Engine::free_plan(session, archive, index, request)?.files, true, true)
        }
        Job::Chosen(files, asked) => (files, false, asked),
    };
    let root = vault.map(|(archive, _)| archive.root().display().to_string()).unwrap_or_default();
    let total = files.len();
    let ids: HashMap<String, u32> = session.ids_by_path();
    let (log_path, file) =
        if freeing { open_log(&inner.data_dir, words)? } else { open_day_log(&inner.data_dir, words)? };
    *lock(&inner.free_log) = Some(log_path.clone());
    let log = RefCell::new(file);
    let write = |line: String| -> io::Result<()> {
        let mut log = log.borrow_mut();
        writeln!(log, "{line}")?;
        log.flush()
    };
    let phone = format!("{} {}", words.phone, session.source().label());
    if freeing {
        write(phone)?;
        write(format!("{} {}", words.archive, root))?;
        write(format!("{} {}\n", words.started, local_time()))?;
    } else {
        write(format!("\n{}  {phone}", local_time()))?;
    }

    let emit = &inner.emit;
    let mut gone_from_phone: HashSet<String> = HashSet::new();
    let (mut done, mut freed) = (0usize, 0u64);
    let result = free::run(
        session.source(),
        vault.map(|(archive, index)| (archive, index)),
        files,
        &FreeOptions::default(),
        cancel,
        &mut |entry, outcome| write(words.line(entry, outcome, asked)),
        &mut |e| match e {
            free::Event::File { index, total, entry } => emit(Event::FreeFile {
                index,
                total,
                id: ids.get(&entry.path).copied(),
                name: entry.name().to_string(),
            }),
            free::Event::Done { entry, outcome, .. } => {
                done += 1;
                if matches!(outcome, Outcome::Deleted { .. }) {
                    freed += entry.size;
                }
                if matches!(outcome, Outcome::Deleted { .. } | Outcome::Gone) {
                    gone_from_phone.insert(entry.path.clone());
                }
                emit(Event::FreeProgress { done, total, freed });
            }
            free::Event::Waiting { error } => {
                let _ = write(format!("{} ({error})", words.waiting));
                emit(Event::FreeWaiting { error: error.into() });
            }
            free::Event::Resumed => {
                let _ = write(words.resumed.to_string());
                emit(Event::FreeResumed);
            }
        },
    );
    // What went is no longer listed, whatever happened next.
    if !gone_from_phone.is_empty() && session.forget_paths(&gone_from_phone) && !session.is_closed() {
        emit(Event::ItemsChanged { session: session.generation() });
    }
    // The gallery warns before one of these is deleted there too.
    if !gone_from_phone.is_empty()
        && let Some((_, index)) = vault
        && let Some(gallery) = lock(&inner.gallery).clone()
    {
        let _ = gallery.load_gallery(index);
    }
    let summary = match result {
        Ok(summary) => summary,
        Err(err) => {
            let _ = write(format!("\n{} {err}", words.failed));
            return Err(match err {
                FreeError::Source(err) => err.into(),
                FreeError::Index(err) => err.into(),
            });
        }
    };
    if freeing || summary.stopped.is_some() {
        let _ = write(words.footer(&summary, total));
    }
    Ok(done_info(summary, total, &log_path, root))
}

fn done_info(summary: FreeSummary, total: usize, log: &Path, archive: String) -> FreeReport {
    let handled = summary.deleted + summary.gone + summary.skipped.len();
    FreeReport {
        deleted: summary.deleted,
        bytes: summary.bytes,
        gone: summary.gone,
        left: total.saturating_sub(handled),
        kept: summary
            .skipped
            .into_iter()
            .map(|(entry, why)| KeptFile {
                name: entry.name().to_string(),
                folder: entry.path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string(),
                reason: match why {
                    Skip::CopyMissing => "copyMissing",
                    Skip::CopyDamaged => "copyDamaged",
                    Skip::Changed => "changed",
                    Skip::Failed(_) => "failed",
                },
                detail: match why {
                    Skip::Failed(detail) => detail,
                    _ => String::new(),
                },
            })
            .collect(),
        stopped: summary.stopped.map(|stop| match stop {
            Stop::Cancelled => UiError::new("cancelled", "cancelled"),
            Stop::SourceGone(err) => UiError::new("phoneGone", err.to_string()),
            Stop::Index(detail) => UiError::new("index", detail),
            Stop::Log(detail) => UiError::new("io", detail),
        }),
        log: log.display().to_string(),
        archive,
    }
}

fn local_time() -> String {
    DateTime::from_seconds(platform::wall_now()).to_string()
}

/// Opens the log of the files chosen today, in `<data>/logs`: they may be deleted one by one, and
/// a file for each would be of no use.
fn open_day_log(data_dir: &Path, words: &Words) -> Result<(PathBuf, File), UiError> {
    let dir = data_dir.join("logs");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{} {}.txt", &local_time()[..10], words.chosen_file));
    let mut file = File::options().create(true).append(true).open(&path)?;
    if file.metadata()?.len() == 0 {
        // A BOM, as in `open_log`.
        writeln!(file, "\u{feff}{}", words.chosen_title)?;
    }
    Ok((path, file))
}

/// Creates the log in `<data>/logs`, named after the time, and writes its title.
fn open_log(data_dir: &Path, words: &Words) -> Result<(PathBuf, File), UiError> {
    let dir = data_dir.join("logs");
    fs::create_dir_all(&dir)?;
    // `2026-12-10 18.30.05 spazio liberato.txt`: no `:` in Windows file names.
    let stamp = local_time().replace(':', ".");
    let mut n = 1;
    loop {
        let name = if n == 1 {
            format!("{stamp} {}.txt", words.file)
        } else {
            format!("{stamp} {} ({n}).txt", words.file)
        };
        let path = dir.join(name);
        match File::create_new(&path) {
            Ok(mut file) => {
                // A BOM, so that Notepad reads the accents right on any Windows.
                file.write_all("\u{feff}".as_bytes())?;
                writeln!(file, "{}\n", words.title)?;
                return Ok((path, file));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(err) => return Err(err.into()),
        }
    }
}

/// The words of the log, in the language of the window.
struct Words {
    /// The decimal separator.
    point: char,
    /// A million bytes: `MB`, or `Mo` in French.
    mb: &'static str,
    file: &'static str,
    title: &'static str,
    /// The name and the title of the log of the files chosen.
    chosen_file: &'static str,
    chosen_title: &'static str,
    phone: &'static str,
    archive: &'static str,
    started: &'static str,
    deleted: &'static str,
    gone: &'static str,
    kept: &'static str,
    copy_in: &'static str,
    no_copy: &'static str,
    /// The archive was not there: it may have a copy.
    not_asked: &'static str,
    no_longer: &'static str,
    copy_missing: &'static str,
    copy_damaged: &'static str,
    changed: &'static str,
    failed_file: &'static str,
    waiting: &'static str,
    resumed: &'static str,
    failed: &'static str,
    done: &'static str,
    stopped: &'static str,
    deleted_n: &'static str,
    kept_n: &'static str,
    left_n: &'static str,
}

const IT: Words = Words {
    point: ',',
    mb: "MB",
    file: "spazio liberato",
    title: "PhotoCoop: spazio liberato sul telefono",
    chosen_file: "eliminate dal telefono",
    chosen_title: "PhotoCoop: foto e video che hai eliminato dal telefono",
    phone: "Telefono:",
    archive: "Archivio:",
    started: "Iniziato il",
    deleted: "CANCELLATO",
    gone: "NON C'ERA PIÙ",
    kept: "LASCIATO",
    copy_in: "la copia è nell'archivio in",
    no_copy: "non era nell'archivio",
    not_asked: "l'archivio non era collegato: non so se ce n'è una copia",
    no_longer: "non era più sul telefono",
    copy_missing: "la copia non è più nell'archivio",
    copy_damaged: "la copia nell'archivio non è integra",
    changed: "sul telefono è cambiato nel frattempo",
    failed_file: "il telefono non l'ha cancellato:",
    waiting: "Il telefono non risponde: aspetto che torni.",
    resumed: "Il telefono è tornato: continuo.",
    failed: "Non sono riuscito a continuare:",
    done: "Finito il",
    stopped: "Interrotto il",
    deleted_n: "Cancellati dal telefono:",
    kept_n: "Lasciati sul telefono per un problema:",
    left_n: "Non ancora fatti, ancora sul telefono:",
};

const EN: Words = Words {
    point: '.',
    mb: "MB",
    file: "freed space",
    title: "PhotoCoop: space freed on the phone",
    chosen_file: "deleted from the phone",
    chosen_title: "PhotoCoop: photos and videos you deleted from the phone",
    phone: "Phone:",
    archive: "Archive:",
    started: "Started on",
    deleted: "DELETED",
    gone: "NO LONGER THERE",
    kept: "KEPT",
    copy_in: "its copy is in the archive as",
    no_copy: "it was not in the archive",
    not_asked: "the archive was not connected: there may be a copy or not",
    no_longer: "it was no longer on the phone",
    copy_missing: "its copy is no longer in the archive",
    copy_damaged: "its copy in the archive is not intact",
    changed: "it changed on the phone in the meantime",
    failed_file: "the phone did not delete it:",
    waiting: "The phone does not answer: waiting for it.",
    resumed: "The phone is back: going on.",
    failed: "Could not go on:",
    done: "Finished on",
    stopped: "Stopped on",
    deleted_n: "Deleted from the phone:",
    kept_n: "Kept on the phone because of a problem:",
    left_n: "Not done yet, still on the phone:",
};

const DE: Words = Words {
    point: ',',
    mb: "MB",
    file: "freigegebener Speicher",
    title: "PhotoCoop: Speicher auf dem Handy freigegeben",
    chosen_file: "vom Handy gelöscht",
    chosen_title: "PhotoCoop: Fotos und Videos, die du vom Handy gelöscht hast",
    phone: "Handy:",
    archive: "Archiv:",
    started: "Begonnen am",
    deleted: "GELÖSCHT",
    gone: "NICHT MEHR DA",
    kept: "BEHALTEN",
    copy_in: "die Kopie liegt im Archiv unter",
    no_copy: "es war nicht im Archiv",
    not_asked: "das Archiv war nicht verbunden: ob es eine Kopie gibt, ist nicht bekannt",
    no_longer: "es war nicht mehr auf dem Handy",
    copy_missing: "die Kopie ist nicht mehr im Archiv",
    copy_damaged: "die Kopie im Archiv ist nicht intakt",
    changed: "es hat sich inzwischen auf dem Handy geändert",
    failed_file: "das Handy hat es nicht gelöscht:",
    waiting: "Das Handy antwortet nicht: ich warte, bis es wieder da ist.",
    resumed: "Das Handy ist wieder da: es geht weiter.",
    failed: "Konnte nicht weitermachen:",
    done: "Fertig am",
    stopped: "Abgebrochen am",
    deleted_n: "Vom Handy gelöscht:",
    kept_n: "Wegen eines Problems auf dem Handy behalten:",
    left_n: "Noch nicht erledigt, noch auf dem Handy:",
};

const ES: Words = Words {
    point: ',',
    mb: "MB",
    file: "espacio liberado",
    title: "PhotoCoop: espacio liberado en el teléfono",
    chosen_file: "borradas del teléfono",
    chosen_title: "PhotoCoop: fotos y vídeos que has borrado del teléfono",
    phone: "Teléfono:",
    archive: "Archivo:",
    started: "Empezado el",
    deleted: "BORRADO",
    gone: "YA NO ESTABA",
    kept: "CONSERVADO",
    copy_in: "su copia está en el archivo como",
    no_copy: "no estaba en el archivo",
    not_asked: "el archivo no estaba conectado: no sé si hay una copia",
    no_longer: "ya no estaba en el teléfono",
    copy_missing: "su copia ya no está en el archivo",
    copy_damaged: "su copia en el archivo no está íntegra",
    changed: "cambió en el teléfono mientras tanto",
    failed_file: "el teléfono no lo ha borrado:",
    waiting: "El teléfono no responde: espero a que vuelva.",
    resumed: "El teléfono ha vuelto: sigo.",
    failed: "No he podido seguir:",
    done: "Terminado el",
    stopped: "Interrumpido el",
    deleted_n: "Borrados del teléfono:",
    kept_n: "Conservados en el teléfono por un problema:",
    left_n: "Aún sin hacer, siguen en el teléfono:",
};

const FR: Words = Words {
    point: ',',
    mb: "Mo",
    file: "espace libéré",
    title: "PhotoCoop : espace libéré sur le téléphone",
    chosen_file: "supprimées du téléphone",
    chosen_title: "PhotoCoop : photos et vidéos que vous avez supprimées du téléphone",
    phone: "Téléphone :",
    archive: "Archive :",
    started: "Commencé le",
    deleted: "SUPPRIMÉ",
    gone: "N'ÉTAIT PLUS LÀ",
    kept: "CONSERVÉ",
    copy_in: "sa copie est dans l'archive sous",
    no_copy: "il n'était pas dans l'archive",
    not_asked: "l'archive n'était pas branchée : je ne sais pas s'il y en a une copie",
    no_longer: "il n'était plus sur le téléphone",
    copy_missing: "sa copie n'est plus dans l'archive",
    copy_damaged: "sa copie dans l'archive n'est pas intacte",
    changed: "il a changé sur le téléphone entre-temps",
    failed_file: "le téléphone ne l'a pas supprimé :",
    waiting: "Le téléphone ne répond pas : j'attends qu'il revienne.",
    resumed: "Le téléphone est revenu : je continue.",
    failed: "Impossible de continuer :",
    done: "Terminé le",
    stopped: "Interrompu le",
    deleted_n: "Supprimés du téléphone :",
    kept_n: "Conservés sur le téléphone à cause d'un problème :",
    left_n: "Pas encore traités, toujours sur le téléphone :",
};

const PT: Words = Words {
    point: ',',
    mb: "MB",
    file: "espaço liberado",
    title: "PhotoCoop: espaço liberado no celular",
    chosen_file: "excluídas do celular",
    chosen_title: "PhotoCoop: fotos e vídeos que você excluiu do celular",
    phone: "Celular:",
    archive: "Arquivo:",
    started: "Iniciado em",
    deleted: "EXCLUÍDO",
    gone: "NÃO ESTAVA MAIS LÁ",
    kept: "MANTIDO",
    copy_in: "a cópia está no arquivo como",
    no_copy: "não estava no arquivo",
    not_asked: "o arquivo não estava conectado: não sei se há uma cópia",
    no_longer: "não estava mais no celular",
    copy_missing: "a cópia não está mais no arquivo",
    copy_damaged: "a cópia no arquivo não está íntegra",
    changed: "mudou no celular nesse meio-tempo",
    failed_file: "o celular não o excluiu:",
    waiting: "O celular não responde: aguardando que volte.",
    resumed: "O celular voltou: continuando.",
    failed: "Não foi possível continuar:",
    done: "Concluído em",
    stopped: "Interrompido em",
    deleted_n: "Excluídos do celular:",
    kept_n: "Mantidos no celular por causa de um problema:",
    left_n: "Ainda não feitos, ainda no celular:",
};

impl Words {
    fn of(language: &str) -> &'static Words {
        match language.get(..2) {
            Some("de") => &DE,
            Some("es") => &ES,
            Some("fr") => &FR,
            Some("it") => &IT,
            Some("pt") => &PT,
            _ => &EN,
        }
    }

    /// A line of the log. `asked` tells whether the archive could be asked for the copies.
    fn line(&self, entry: &SourceEntry, outcome: &Outcome, asked: bool) -> String {
        let size = self.mb(entry.size);
        match outcome {
            Outcome::Deleted { archived_as } => {
                let copy = match archived_as {
                    Some(path) => format!("{} {}", self.copy_in, path.replace('/', "\\")),
                    None if asked => self.no_copy.to_string(),
                    None => self.not_asked.to_string(),
                };
                format!("{}\t{}\t{size}\t{copy}", self.deleted, entry.path)
            }
            Outcome::Gone => format!("{}\t{}\t{size}\t{}", self.gone, entry.path, self.no_longer),
            Outcome::Skipped(skip) => {
                let why = match skip {
                    Skip::CopyMissing => self.copy_missing.to_string(),
                    Skip::CopyDamaged => self.copy_damaged.to_string(),
                    Skip::Changed => self.changed.to_string(),
                    Skip::Failed(detail) => format!("{} {detail}", self.failed_file),
                };
                format!("{}\t{}\t{size}\t{why}", self.kept, entry.path)
            }
        }
    }

    /// A size: `3,2 MB` in Italian.
    fn mb(&self, bytes: u64) -> String {
        let size = format!("{:.1}", bytes as f64 / 1e6).replace('.', &self.point.to_string());
        format!("{size} {}", self.mb)
    }

    fn footer(&self, summary: &FreeSummary, total: usize) -> String {
        let handled = summary.deleted + summary.gone + summary.skipped.len();
        let when = if summary.stopped.is_some() { self.stopped } else { self.done };
        let mut out = format!(
            "\n{when} {}\n{} {} ({})\n{} {}",
            local_time(),
            self.deleted_n,
            summary.deleted,
            self.mb(summary.bytes),
            self.kept_n,
            summary.skipped.len()
        );
        if handled < total {
            out += &format!("\n{} {}", self.left_n, total - handled);
        }
        out
    }
}
