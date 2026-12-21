//! Freeing space on the phone open now: what would go, and deleting it in the background.
//!
//! Every file that goes, or stays for a reason, is written at once to a text file in the
//! `logs` folder of the data folder, in the language of the window, so that the user can read
//! what was deleted.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;

use photocoop_core::archive::Archive;
use photocoop_core::datetime::DateTime;
use photocoop_core::free::{
    self, FreeError, FreeOptions, FreeRules, FreeSummary, Outcome, Skip, Stop, Tally,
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
    pub archive: String,
}

fn month_of(date: Option<i64>) -> Option<String> {
    date.map(|d| DateTime::from_seconds(d).to_string()[..7].to_string())
}

impl Engine {
    /// The phone open now and the archive, for freeing space.
    fn free_parts(&self) -> Result<(std::sync::Arc<Session>, Archive, Index), UiError> {
        let session = self.session()?;
        if !session.is_phone() {
            return Err(UiError::new("noPhone", "the source open is not a phone"));
        }
        if !session.is_listed() {
            return Err(UiError::new("busy", "the files are still being listed"));
        }
        let root = self.settings().archive.ok_or_else(|| UiError::new("noArchive", "no archive folder"))?;
        if !root.is_dir() {
            return Err(UiError::new("archiveMissing", root.display().to_string()));
        }
        let archive = Archive::open_or_create(&root)?;
        Ok((session, archive, Index::open(&self.index_path())?))
    }

    fn free_plan(
        session: &Session,
        archive: &Archive,
        index: &Index,
        request: FreeRequest,
    ) -> Result<free::FreePlan, UiError> {
        let rules =
            FreeRules { keep_days: request.keep_days, whatsapp: request.whatsapp, now: platform::wall_now() };
        Ok(free::plan(archive, index, session.source().id(), session.free_candidates(), &rules)?)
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
                let event = match free_files(&inner, &session, &archive, &index, request, words, &cancel) {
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

    /// Stops freeing space after the file being deleted.
    pub fn cancel_free(&self) {
        self.cancel_copy();
    }

    /// The text file of the last time space was freed, to open it.
    pub fn free_log(&self) -> Option<PathBuf> {
        lock(&self.inner.free_log).clone()
    }
}

fn free_files(
    inner: &Inner,
    session: &Session,
    archive: &Archive,
    index: &Index,
    request: FreeRequest,
    words: &'static Words,
    cancel: &Cancel,
) -> Result<FreeReport, UiError> {
    let _writing = lock(&inner.write_lock);
    let _quiet = session.quiet();
    let plan = Engine::free_plan(session, archive, index, request)?;
    let total = plan.files.len();
    let ids: HashMap<String, u32> = session.ids_by_path();
    let (log_path, file) = open_log(&inner.data_dir, words)?;
    *lock(&inner.free_log) = Some(log_path.clone());
    let log = RefCell::new(file);
    let write = |line: String| -> io::Result<()> {
        let mut log = log.borrow_mut();
        writeln!(log, "{line}")?;
        log.flush()
    };
    write(format!("{} {}", words.phone, session.source().label()))?;
    write(format!("{} {}", words.archive, archive.root().display()))?;
    write(format!("{} {}\n", words.started, local_time()))?;

    let emit = &inner.emit;
    let mut gone_from_phone: HashSet<String> = HashSet::new();
    let (mut done, mut freed) = (0usize, 0u64);
    let result = free::run(
        session.source(),
        archive,
        index,
        plan.files,
        &FreeOptions::default(),
        cancel,
        &mut |entry, outcome| write(words.line(entry, outcome)),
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
    let _ = write(words.footer(&summary, total));
    Ok(done_info(summary, total, &log_path, archive.root()))
}

fn done_info(summary: FreeSummary, total: usize, log: &Path, archive: &Path) -> FreeReport {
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
        archive: archive.display().to_string(),
    }
}

fn local_time() -> String {
    DateTime::from_seconds(platform::wall_now()).to_string()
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
    phone: &'static str,
    archive: &'static str,
    started: &'static str,
    deleted: &'static str,
    gone: &'static str,
    kept: &'static str,
    copy_in: &'static str,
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
    phone: "Telefono:",
    archive: "Archivio:",
    started: "Iniziato il",
    deleted: "CANCELLATO",
    gone: "NON C'ERA PIÙ",
    kept: "LASCIATO",
    copy_in: "la copia è nell'archivio in",
    no_longer: "non era più sul telefono",
    copy_missing: "la copia non è più nell'archivio",
    copy_damaged: "la copia nell'archivio non è integra",
    changed: "sul telefono è cambiato dopo la copia",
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
    phone: "Phone:",
    archive: "Archive:",
    started: "Started on",
    deleted: "DELETED",
    gone: "NO LONGER THERE",
    kept: "KEPT",
    copy_in: "its copy is in the archive as",
    no_longer: "it was no longer on the phone",
    copy_missing: "its copy is no longer in the archive",
    copy_damaged: "its copy in the archive is not intact",
    changed: "it changed on the phone after it was copied",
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
    phone: "Handy:",
    archive: "Archiv:",
    started: "Begonnen am",
    deleted: "GELÖSCHT",
    gone: "NICHT MEHR DA",
    kept: "BEHALTEN",
    copy_in: "die Kopie liegt im Archiv unter",
    no_longer: "es war nicht mehr auf dem Handy",
    copy_missing: "die Kopie ist nicht mehr im Archiv",
    copy_damaged: "die Kopie im Archiv ist nicht intakt",
    changed: "es hat sich nach dem Kopieren auf dem Handy geändert",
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
    phone: "Teléfono:",
    archive: "Archivo:",
    started: "Empezado el",
    deleted: "BORRADO",
    gone: "YA NO ESTABA",
    kept: "CONSERVADO",
    copy_in: "su copia está en el archivo como",
    no_longer: "ya no estaba en el teléfono",
    copy_missing: "su copia ya no está en el archivo",
    copy_damaged: "su copia en el archivo no está íntegra",
    changed: "cambió en el teléfono después de copiarlo",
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
    phone: "Téléphone :",
    archive: "Archive :",
    started: "Commencé le",
    deleted: "SUPPRIMÉ",
    gone: "N'ÉTAIT PLUS LÀ",
    kept: "CONSERVÉ",
    copy_in: "sa copie est dans l'archive sous",
    no_longer: "il n'était plus sur le téléphone",
    copy_missing: "sa copie n'est plus dans l'archive",
    copy_damaged: "sa copie dans l'archive n'est pas intacte",
    changed: "il a changé sur le téléphone après la copie",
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
    phone: "Celular:",
    archive: "Arquivo:",
    started: "Iniciado em",
    deleted: "EXCLUÍDO",
    gone: "NÃO ESTAVA MAIS LÁ",
    kept: "MANTIDO",
    copy_in: "a cópia está no arquivo como",
    no_longer: "não estava mais no celular",
    copy_missing: "a cópia não está mais no arquivo",
    copy_damaged: "a cópia no arquivo não está íntegra",
    changed: "mudou no celular depois de ser copiado",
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

    fn line(&self, entry: &SourceEntry, outcome: &Outcome) -> String {
        let size = self.mb(entry.size);
        match outcome {
            Outcome::Deleted { archived_as } => {
                format!(
                    "{}\t{}\t{size}\t{} {}",
                    self.deleted,
                    entry.path,
                    self.copy_in,
                    archived_as.replace('/', "\\")
                )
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
