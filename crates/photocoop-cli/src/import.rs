//! `photocoop import` and `photocoop rescan`: the import of the app, from the command line, to
//! test it on a real phone. The phone is opened read-only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Args;
use photocoop_core::archive::Archive;
use photocoop_core::import::{self, Cancel, Destination, Event, FileResult, ImportOptions};
use photocoop_core::index::Index;
use photocoop_core::listing::{self, Listed, PhoneOptions};
use photocoop_core::local::LocalSource;
use photocoop_core::platform;
use photocoop_core::scan::{Origin, ScanRules};
use photocoop_core::{Source, dating};

use crate::{fmt, mtp};

#[derive(Args)]
pub struct ImportArgs {
    #[command(flatten)]
    conn: mtp::ConnArgs,
    /// Import from this folder instead of the phone.
    #[arg(long)]
    from: Option<PathBuf>,
    /// Copy into this archive folder (created if needed).
    #[arg(long, conflicts_with = "to", required_unless_present = "to")]
    archive: Option<PathBuf>,
    /// Copy into this folder instead: an extra copy of everything, straight into it. The
    /// archive and the index are not touched.
    #[arg(long)]
    to: Option<PathBuf>,
    /// Put the files straight into the archive folder, not into year and month folders.
    #[arg(long)]
    no_split: bool,
    /// Leave out WhatsApp.
    #[arg(long)]
    no_whatsapp: bool,
    /// Include the photos sent on WhatsApp.
    #[arg(long)]
    whatsapp_sent: bool,
    /// Only the files under this folder of the source, e.g. `DCIM/Camera`.
    #[arg(long)]
    only: Option<String>,
    /// At most this many files, the newest.
    #[arg(long)]
    limit: Option<usize>,
    /// The index database. Default: in the user profile.
    #[arg(long)]
    index: Option<PathBuf>,
    /// Show what would be copied, then stop.
    #[arg(long)]
    plan: bool,
    /// Seconds to wait for the phone after a disconnection.
    #[arg(long, default_value_t = 600)]
    wait: u64,
    /// Print every file.
    #[arg(long, short)]
    verbose: bool,
}

#[derive(Args)]
pub struct RescanArgs {
    /// The archive folder.
    archive: PathBuf,
    /// The index database. Default: in the user profile.
    #[arg(long)]
    index: Option<PathBuf>,
}

pub fn open_index(path: Option<&Path>) -> Result<Index> {
    let path = match path {
        Some(p) => p.to_path_buf(),
        None => platform::default_index_path().context("cannot find the user profile: use --index")?,
    };
    println!("index: {}", path.display());
    Ok(Index::open(&path)?)
}

pub fn rescan(args: RescanArgs) -> Result<()> {
    let archive = Archive::open(&args.archive)?
        .with_context(|| format!("{} is not a PhotoCoop archive", args.archive.display()))?;
    let index = open_index(args.index.as_deref())?;
    let start = Instant::now();
    let report = index.rescan(&archive, &mut |n, total| {
        if n > 0 && n % 500 == 0 {
            println!("  {n} of {total} file(s)…");
        }
    })?;
    println!(
        "{} unchanged, {} added, {} removed, {} error(s) in {}",
        report.unchanged,
        report.added,
        report.removed,
        report.errors.len(),
        fmt::secs(start.elapsed())
    );
    for (path, err) in report.errors.iter().take(20) {
        println!("  {path}: {err}");
    }
    Ok(())
}

pub fn run(args: ImportArgs) -> Result<()> {
    let source: Box<dyn Source> = match &args.from {
        Some(dir) => Box::new(LocalSource::open(dir)?),
        None => Box::new(mtp::open(&args.conn, None)?),
    };
    let source = source.as_ref();

    let start = Instant::now();
    let mut found = list(source, &args)?;
    println!("{} photo(s) and video(s) listed in {}", found.len(), fmt::secs(start.elapsed()));
    print_overview(&found);
    if let Some(limit) = args.limit {
        found.sort_by_key(|l| std::cmp::Reverse(l.taken.map(|t| t.local)));
        found.truncate(limit);
    }
    let entries = found.into_iter().map(|l| l.entry).collect();

    let index;
    let archive;
    let dest = match (&args.archive, &args.to) {
        (Some(root), None) => {
            archive = Archive::open_or_create(root)?;
            index = open_index(args.index.as_deref())?;
            Destination::Archive {
                archive: &archive,
                index: &index,
                split_by_date: !args.no_split,
                folder: None,
            }
        }
        (None, Some(dir)) => Destination::Folder(dir),
        _ => bail!("choose one of --archive and --to"),
    };

    let plan = import::plan(source, entries, &dest)?;
    let options =
        ImportOptions { reconnect_wait: Some(Duration::from_secs(args.wait)), ..ImportOptions::default() };
    println!(
        "to copy: {} file(s), {}; already in the archive: {}; free: {}",
        plan.to_copy.len(),
        fmt::bytes(plan.bytes),
        plan.already.len(),
        plan.free.map(fmt::bytes).unwrap_or("?".into())
    );
    if !plan.fits(options.reserve) {
        bail!("not enough space on the destination");
    }
    if args.plan {
        for entry in &plan.to_copy {
            println!("  {}  {}", fmt::bytes(entry.size), entry.path);
        }
        return Ok(());
    }

    let start = Instant::now();
    let mut last_print = Instant::now();
    let summary = import::run(source, plan, &dest, &options, &Cancel::new(), &mut |event| match event {
        Event::Bytes { done, total } if last_print.elapsed() >= Duration::from_secs(2) => {
            last_print = Instant::now();
            let pct = (done * 100).checked_div(total).unwrap_or(100);
            println!(
                "  {pct}%  {} of {}  {}",
                fmt::bytes(done),
                fmt::bytes(total),
                fmt::speed(done, start.elapsed())
            );
        }
        Event::Done { index, entry, result } => match result {
            FileResult::Failed { reason, detail } => {
                println!("  [{}] {}: FAILED, {reason:?}: {detail}", index + 1, entry.path)
            }
            FileResult::Copied(path) if args.verbose => {
                println!("  [{}] {} -> {}", index + 1, entry.path, path.display())
            }
            FileResult::AlreadyThere(path) if args.verbose => {
                println!("  [{}] {}: already at {}", index + 1, entry.path, path.display())
            }
            _ => {}
        },
        Event::Waiting { error } => println!("  waiting for the phone: {error}"),
        Event::Relisting => println!("  the phone is back, listing its folders again"),
        Event::Resumed => println!("  resuming"),
        _ => {}
    })?;

    let elapsed = start.elapsed();
    let copying = elapsed.saturating_sub(summary.waited);
    println!(
        "\ncopied: {} ({}) in {}, {} (waiting for the phone not counted)",
        summary.copied,
        fmt::bytes(summary.bytes_copied),
        fmt::secs(copying),
        fmt::speed(summary.bytes_copied, copying)
    );
    println!("already there: {}", summary.already);
    println!("failed: {}", summary.failed.len());
    println!("reconnections: {} ({} waiting)", summary.reconnections, fmt::secs(summary.waited));
    if let Some(stop) = &summary.stopped {
        println!("STOPPED: {stop:?}");
    }
    Ok(())
}

fn list(source: &dyn Source, args: &ImportArgs) -> Result<Vec<Listed>> {
    let mut found = Vec::new();
    match (&args.only, &args.from) {
        (Some(root), _) => {
            let rules = ScanRules { whatsapp_sent: args.whatsapp_sent, ..ScanRules::default() };
            source.walk(root, &rules, &mut |entry| {
                let name = entry.name();
                found.push(Listed {
                    origin: Origin::of_path(&entry.path),
                    kind: photocoop_core::scan::media_kind(name)
                        .unwrap_or(photocoop_core::scan::MediaKind::Photo),
                    taken: dating::taken(name, None, entry.modified, source.clock()),
                    entry,
                })
            })?;
        }
        (None, Some(_)) => {
            listing::list_folder(source, &mut |l| found.push(l))?;
        }
        (None, None) => {
            let options = PhoneOptions { whatsapp: !args.no_whatsapp, whatsapp_sent: args.whatsapp_sent };
            listing::list_phone(source, &options, &|_, _, _| true, &mut |l| found.push(l))?;
        }
    }
    Ok(found)
}

/// Counts by origin and by year, as the gallery will group them.
fn print_overview(found: &[Listed]) {
    let mut origins: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
    let mut years: BTreeMap<String, usize> = BTreeMap::new();
    for l in found {
        let slot = origins.entry(l.origin.as_str()).or_default();
        slot.0 += 1;
        slot.1 += l.entry.size;
        let year = l.taken.map(|t| t.local.year.to_string()).unwrap_or_else(|| "no date".into());
        *years.entry(year).or_default() += 1;
    }
    for (origin, (n, bytes)) in &origins {
        println!("  {origin}: {n}, {}", fmt::bytes(*bytes));
    }
    let years: Vec<_> = years.iter().map(|(y, n)| format!("{y}: {n}")).collect();
    println!("  by year: {}", years.join(", "));
}
