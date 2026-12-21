//! `photocoop free --plan`: what freeing space on the phone would delete, and what would stay.
//! It only lists: nothing is deleted. Deleting is done from the app, after the user confirms.

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Args;
use photocoop_core::Source;
use photocoop_core::archive::Archive;
use photocoop_core::datetime::DateTime;
use photocoop_core::free::{self, Candidate, FreeRules, Tally};
use photocoop_core::listing::{self, PhoneOptions};
use photocoop_core::local::LocalSource;
use photocoop_core::platform;

use crate::import::open_index;
use crate::{fmt, mtp};

#[derive(Args)]
pub struct FreeArgs {
    #[command(flatten)]
    conn: mtp::ConnArgs,
    /// Only show the plan. Required: this command never deletes.
    #[arg(long, required = true)]
    plan: bool,
    /// The archive folder the files were copied into.
    #[arg(long)]
    archive: PathBuf,
    /// The index database. Default: in the user profile.
    #[arg(long)]
    index: Option<PathBuf>,
    /// Files of the last this many days stay on the phone; 0 keeps none.
    #[arg(long, default_value_t = 30)]
    keep_days: u32,
    /// Propose WhatsApp files too.
    #[arg(long)]
    whatsapp: bool,
    /// Plan for this folder instead of the phone, to try the command.
    #[arg(long)]
    from: Option<PathBuf>,
    /// Print every file that would go.
    #[arg(long, short)]
    verbose: bool,
}

pub fn run(args: FreeArgs) -> Result<()> {
    if !args.plan {
        bail!("only --plan is supported: deleting is done from the app");
    }
    let archive = Archive::open(&args.archive)?
        .with_context(|| format!("{} is not a PhotoCoop archive", args.archive.display()))?;
    let index = open_index(args.index.as_deref())?;
    let source: Box<dyn Source> = match &args.from {
        Some(dir) => Box::new(LocalSource::open(dir)?),
        None => Box::new(mtp::open(&args.conn, None)?),
    };
    let source = source.as_ref();

    let start = Instant::now();
    let mut candidates = Vec::new();
    let mut push = |l: listing::Listed| {
        candidates.push(Candidate {
            origin: l.origin,
            date: l.taken.map(|t| t.local.seconds()).or(l.entry.modified),
            entry: l.entry,
        })
    };
    match &args.from {
        Some(_) => {
            listing::list_folder(source, &mut push)?;
        }
        None => {
            listing::list_phone(
                source,
                &PhoneOptions { whatsapp: true, whatsapp_sent: true },
                &|_, _, _| true,
                &mut push,
            )?;
        }
    }
    println!("{} photo(s) and video(s) listed in {}", candidates.len(), fmt::secs(start.elapsed()));

    let rules = FreeRules { keep_days: args.keep_days, whatsapp: args.whatsapp, now: platform::wall_now() };
    let plan = free::plan(&archive, &index, source.id(), candidates, &rules)?;

    println!("\nwould delete from the phone: {} file(s), {}", plan.files.len(), fmt::bytes(plan.bytes));
    // By month, oldest first, as the plan is sorted.
    let mut months: Vec<(Option<String>, Vec<&free::FreeFile>)> = Vec::new();
    for file in &plan.files {
        let key = file.date.map(|d| DateTime::from_seconds(d).to_string()[..7].to_string());
        match months.last_mut() {
            Some((month, files)) if *month == key => files.push(file),
            _ => months.push((key, vec![file])),
        }
    }
    for (month, files) in &months {
        let bytes: u64 = files.iter().map(|f| f.entry.size).sum();
        println!("  {:<8} {:>6}  {}", month.as_deref().unwrap_or("no date"), files.len(), fmt::bytes(bytes));
        if args.verbose {
            for file in files {
                let day = file.date.map(|d| DateTime::from_seconds(d).to_string()[..10].to_string());
                let day = day.as_deref().unwrap_or("no date");
                println!("      {day:<10}  {:>9}  {}", fmt::bytes(file.entry.size), file.entry.path);
            }
        }
    }

    println!("\nstays on the phone:");
    let line = |what: &str, t: Tally| println!("  {what}: {} file(s), {}", t.files, fmt::bytes(t.bytes));
    if args.keep_days > 0 {
        line(&format!("from the last {} days", args.keep_days), plan.recent);
    }
    if !args.whatsapp {
        line("from WhatsApp", plan.whatsapp);
    }
    line("not in this archive, or changed since the copy", plan.not_archived);
    line("taken out of the archive by the user", plan.discarded);
    println!("\nNothing was deleted: freeing space is done from the app.");
    Ok(())
}
