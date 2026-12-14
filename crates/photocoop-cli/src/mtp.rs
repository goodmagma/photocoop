//! `photocoop mtp …`: explore a phone over USB and measure MTP speed and stability (M0).
//!
//! The phone is opened read-only. `pull` copies files to a local folder through a temporary
//! name, verified with BLAKE3, and survives disconnections by waiting for the phone to come
//! back.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use photocoop_core::paths::local_relative_path;
use photocoop_core::scan::{ANDROID_FOLDERS, MediaKind, ScanRules, media_kind};
use photocoop_core::verified_copy::{CopyError, Outcome, copy_verified};
use photocoop_core::{ErrorKind, Source, SourceEntry, SourceError};
use photocoop_mtp::{DeviceInfo, MtpOptions, MtpSource, PropsMode, Timeouts, list_devices};

use crate::fmt;
#[cfg(windows)]
use crate::shell_thumbs;

#[derive(Args)]
pub struct MtpArgs {
    #[command(flatten)]
    conn: ConnArgs,
    #[command(subcommand)]
    command: MtpCommand,
}

#[derive(Args)]
pub struct ConnArgs {
    /// Which device: its number in `photocoop mtp devices`, or part of its name. Needed only
    /// when several devices are connected.
    #[arg(long, short, global = true)]
    device: Option<String>,
    /// Which storage, by the start of its name. Default: the first one (internal memory).
    #[arg(long, global = true)]
    storage: Option<String>,
    /// How to read file properties when listing folders.
    #[arg(long, value_enum, default_value_t = Props::Bulk, global = true)]
    props: Props,
    /// Seconds allowed to open the device.
    #[arg(long, default_value_t = 30, global = true)]
    connect_timeout: u64,
    /// Seconds allowed to list a folder or read the properties of a batch of files.
    #[arg(long, default_value_t = 60, global = true)]
    list_timeout: u64,
    /// Seconds allowed to open a file or read one chunk of it.
    #[arg(long, default_value_t = 30, global = true)]
    read_timeout: u64,
}

#[derive(Clone, Copy, ValueEnum)]
enum Props {
    /// Many files per request, when the phone supports it.
    Bulk,
    /// One request per file.
    PerObject,
}

#[derive(Subcommand)]
enum MtpCommand {
    /// List the connected portable devices and their storages.
    Devices,
    /// List one folder of the phone (not recursive), hidden files included.
    Ls {
        /// Folder path from the storage root, e.g. `DCIM/Camera`. Empty for the root.
        #[arg(default_value = "")]
        path: String,
    },
    /// Count photos and videos in the usual Android folders (or in PATH) and time the listing.
    Scan {
        /// Folder to scan instead of the Android presets.
        path: Option<String>,
        /// Count every file, not only photos and videos.
        #[arg(long)]
        all_files: bool,
    },
    /// Copy the files under PATH to DEST, verified with BLAKE3. The phone is not modified.
    Pull {
        /// Folder path from the storage root, e.g. `DCIM/Camera`.
        path: String,
        /// Local destination folder. The phone's folder structure is kept below it.
        #[arg(long)]
        dest: PathBuf,
        /// Copy at most this many files.
        #[arg(long)]
        limit: Option<usize>,
        /// Pick the most recent files first (by the phone's modification date).
        #[arg(long)]
        newest: bool,
        /// Seconds to wait for the phone to come back after a disconnection.
        #[arg(long, default_value_t = 120)]
        wait: u64,
        /// Give up after this many reconnections.
        #[arg(long, default_value_t = 10)]
        max_reconnects: u32,
        /// Read and hash the files without writing them: measures the phone alone.
        #[arg(long)]
        dry_run: bool,
        /// Copy every file, not only photos and videos.
        #[arg(long)]
        all_files: bool,
        /// Kilobytes read from the phone per call.
        #[arg(long, default_value_t = 1024)]
        chunk_kb: usize,
    },
    /// Read the thumbnails the phone keeps for the newest files under PATH, and time them.
    Thumbs {
        /// Folder path from the storage root.
        #[arg(default_value = "DCIM/Camera")]
        path: String,
        /// How many files, newest first.
        #[arg(long, default_value_t = 100)]
        limit: usize,
        /// Save the thumbnails in this folder, to look at them.
        #[arg(long)]
        save: Option<PathBuf>,
    },
    /// Ask Windows for the thumbnails File Explorer shows for the newest videos under PATH, and
    /// time them. Windows makes them by reading the files; the phone is not modified.
    #[cfg(windows)]
    ShellThumbs {
        /// Folder path from the storage root.
        #[arg(default_value = "DCIM/Camera")]
        path: String,
        /// How many videos, newest first.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// How many photos, to compare.
        #[arg(long, default_value_t = 5)]
        photos: usize,
        /// Save the thumbnails in this folder, to look at them.
        #[arg(long)]
        save: Option<PathBuf>,
        /// Look for PATH in this folder of the computer instead of the phone, to try the
        /// command.
        #[arg(long)]
        local: Option<PathBuf>,
    },
}

pub fn run(args: MtpArgs) -> Result<()> {
    let conn = &args.conn;
    match args.command {
        MtpCommand::Devices => devices(conn),
        MtpCommand::Ls { path } => ls(&open(conn, None)?, &path),
        MtpCommand::Scan { path, all_files } => scan(&open(conn, None)?, conn, path, all_files),
        MtpCommand::Pull {
            path,
            dest,
            limit,
            newest,
            wait,
            max_reconnects,
            dry_run,
            all_files,
            chunk_kb,
        } => {
            let source = open(conn, Some(chunk_kb * 1024))?;
            let options = PullOptions {
                limit,
                newest,
                wait: Duration::from_secs(wait),
                max_reconnects,
                dry_run,
                all_files,
            };
            pull(&source, &path, &dest, &options)
        }
        MtpCommand::Thumbs { path, limit, save } => thumbs(&open(conn, None)?, &path, limit, save.as_deref()),
        #[cfg(windows)]
        MtpCommand::ShellThumbs { path, limit, photos, save, local } => {
            let options = shell_thumbs::Options {
                storage: conn.storage.as_deref(),
                limit,
                photos,
                save: save.as_deref(),
            };
            match local {
                Some(root) => shell_thumbs::local(&root, &path, &options),
                None => shell_thumbs::phone(&select_device(conn)?.pnp_id, &path, &options),
            }
        }
    }
}

fn options(conn: &ConnArgs, chunk_size: Option<usize>) -> MtpOptions {
    let defaults = MtpOptions::default();
    MtpOptions {
        timeouts: Timeouts {
            connect: Duration::from_secs(conn.connect_timeout),
            list: Duration::from_secs(conn.list_timeout),
            read: Duration::from_secs(conn.read_timeout),
        },
        props: match conn.props {
            Props::Bulk => PropsMode::Bulk,
            Props::PerObject => PropsMode::PerObject,
        },
        storage: conn.storage.clone(),
        chunk_size: chunk_size.unwrap_or(defaults.chunk_size),
    }
}

fn hint(err: &SourceError) -> &'static str {
    match err.kind {
        ErrorKind::AccessDenied => {
            "\n  Hint: unlock the phone, pull down the notifications, tap the USB notification and choose \
             \"File transfer\". If a prompt asks to allow access to phone data, tap \"Allow\"."
        }
        ErrorKind::Disconnected => {
            "\n  Hint: check the cable and that the phone is switched on and unlocked."
        }
        ErrorKind::Timeout => {
            "\n  Hint: the phone stopped answering. Unlock it, or unplug and plug it in again."
        }
        _ => "",
    }
}

fn select_device(conn: &ConnArgs) -> Result<DeviceInfo> {
    let devices = list_devices(Duration::from_secs(conn.connect_timeout))?;
    if devices.is_empty() {
        bail!(
            "no phone found. Connect it with a USB data cable, unlock it and choose \"File transfer\" \
             in the USB notification."
        );
    }
    let pick = match &conn.device {
        None if devices.len() == 1 => devices.into_iter().next(),
        None => {
            let names: Vec<_> = devices
                .iter()
                .enumerate()
                .map(|(i, d)| format!("  {}. {}", i + 1, d.friendly_name))
                .collect();
            bail!("several devices are connected; choose one with --device:\n{}", names.join("\n"));
        }
        Some(sel) => match sel.parse::<usize>() {
            Ok(n) => devices.into_iter().nth(n.wrapping_sub(1)),
            Err(_) => {
                let sel = sel.to_lowercase();
                let mut found: Vec<_> = devices
                    .into_iter()
                    .filter(|d| {
                        [&d.friendly_name, &d.manufacturer, &d.description, &d.pnp_id]
                            .iter()
                            .any(|s| s.to_lowercase().contains(&sel))
                    })
                    .collect();
                if found.len() > 1 {
                    bail!(
                        "\"{sel}\" matches {} devices: use its number from `photocoop mtp devices`",
                        found.len()
                    );
                }
                found.pop()
            }
        },
    };
    pick.context("no device matches --device; see `photocoop mtp devices`")
}

pub fn open(conn: &ConnArgs, chunk_size: Option<usize>) -> Result<MtpSource> {
    let device = select_device(conn)?;
    let start = Instant::now();
    let source = MtpSource::open(&device.pnp_id, options(conn, chunk_size))
        .map_err(|e| anyhow::anyhow!("cannot open {}: {e}{}", device.friendly_name, hint(&e)))?;
    let storage = source.storage();
    println!(
        "{} — {} ({} free of {}), opened in {}",
        source.label(),
        storage.description,
        storage.free.map(fmt::bytes).unwrap_or("?".into()),
        storage.capacity.map(fmt::bytes).unwrap_or("?".into()),
        fmt::secs(start.elapsed())
    );
    Ok(source)
}

fn devices(conn: &ConnArgs) -> Result<()> {
    let start = Instant::now();
    let devices = list_devices(Duration::from_secs(conn.connect_timeout))?;
    println!("{} portable device(s), listed in {}", devices.len(), fmt::secs(start.elapsed()));
    for (i, device) in devices.iter().enumerate() {
        println!("\n{}. {} ({})", i + 1, device.friendly_name, device.manufacturer);
        println!("   description: {}", device.description);
        println!("   pnp id:      {}", device.pnp_id);
        let start = Instant::now();
        match MtpSource::open(&device.pnp_id, options(conn, None)) {
            Ok(source) => {
                let d = source.details();
                println!("   model:       {}", d.model);
                println!("   serial:      {}", d.serial);
                println!("   protocol:    {}", d.protocol);
                println!("   bulk props:  {}", if d.bulk_properties { "yes" } else { "no" });
                for s in &d.storages {
                    println!(
                        "   storage:     {} ({} free of {}) [{}]",
                        s.description,
                        s.free.map(fmt::bytes).unwrap_or("?".into()),
                        s.capacity.map(fmt::bytes).unwrap_or("?".into()),
                        s.id
                    );
                }
                println!("   opened in {}", fmt::secs(start.elapsed()));
            }
            Err(e) => println!("   cannot open: {e}{}", hint(&e)),
        }
    }
    Ok(())
}

fn ls(source: &MtpSource, path: &str) -> Result<()> {
    let start = Instant::now();
    source.set_list_progress(Some(std::sync::Arc::new(move |done, found| {
        eprintln!("  {:>8}  details read: {done} of {found}", fmt::secs(start.elapsed()));
    })));
    let items = source.list(path)?;
    let elapsed = start.elapsed();
    for o in &items {
        if o.is_dir {
            println!("  {:>10}  {:19}  {}/", "", "", o.name);
        } else {
            let date = o.modified.map(fmt::datetime).unwrap_or_else(|| "-".into());
            println!("  {:>10}  {:19}  {}", fmt::bytes(o.size), date, o.name);
        }
    }
    let dirs = items.iter().filter(|o| o.is_dir).count();
    println!(
        "{dirs} folder(s), {} file(s), listed in {} ({} objects)",
        items.len() - dirs,
        fmt::secs(elapsed),
        fmt::rate(items.len(), elapsed)
    );
    Ok(())
}

fn rules(all_files: bool) -> ScanRules {
    ScanRules { media_only: !all_files, ..ScanRules::default() }
}

fn scan(source: &MtpSource, conn: &ConnArgs, path: Option<String>, all_files: bool) -> Result<()> {
    let rules = rules(all_files);
    let bulk = source.details().bulk_properties && matches!(conn.props, Props::Bulk);
    println!("properties read {}", if bulk { "in bulk" } else { "one file at a time" });
    let roots: Vec<String> = match path {
        Some(p) => vec![p],
        None => ANDROID_FOLDERS.iter().map(|p| p.path.to_string()).collect(),
    };

    let (mut total_files, mut total_bytes, mut total_objects) = (0usize, 0u64, 0usize);
    let total_start = Instant::now();
    for root in roots {
        let start = Instant::now();
        let (mut photos, mut videos, mut others, mut bytes) = (0usize, 0usize, 0usize, 0u64);
        let mut extensions: BTreeMap<String, usize> = BTreeMap::new();
        let (mut oldest, mut newest) = (i64::MAX, i64::MIN);
        let result = source.walk(&root, &rules, &mut |e| {
            bytes += e.size;
            match media_kind(e.name()) {
                Some(MediaKind::Photo) => photos += 1,
                Some(MediaKind::Video) => videos += 1,
                None => others += 1,
            }
            let ext = e.name().rsplit_once('.').map(|(_, x)| x.to_lowercase()).unwrap_or_default();
            *extensions.entry(ext).or_default() += 1;
            if let Some(m) = e.modified {
                oldest = oldest.min(m);
                newest = newest.max(m);
            }
        });
        let elapsed = start.elapsed();
        match result {
            Ok(stats) => {
                let objects = stats.dirs + stats.files + stats.skipped_files;
                total_files += stats.files;
                total_bytes += bytes;
                total_objects += objects;
                println!(
                    "\n{root}\n  {} file(s): {photos} photo(s), {videos} video(s), {others} other; {}",
                    stats.files,
                    fmt::bytes(bytes)
                );
                if !extensions.is_empty() {
                    let list: Vec<_> = extensions.iter().map(|(e, n)| format!("{e}: {n}")).collect();
                    println!("  extensions: {}", list.join(", "));
                }
                if oldest <= newest {
                    println!("  dates: {} .. {}", fmt::datetime(oldest), fmt::datetime(newest));
                }
                println!(
                    "  {} folder(s), {} file(s) left out; listed in {} ({} objects)",
                    stats.dirs,
                    stats.skipped_files,
                    fmt::secs(elapsed),
                    fmt::rate(objects, elapsed)
                );
                for (dir, reason) in &stats.skipped_dirs {
                    println!("  skipped {dir} ({reason:?})");
                }
            }
            Err(e) if e.kind == ErrorKind::NotFound => {
                println!("\n{root}\n  not on this phone ({})", fmt::secs(elapsed))
            }
            Err(e) => {
                println!("\n{root}\n  error after {}: {e}{}", fmt::secs(elapsed), hint(&e));
                if e.kind.is_transient() {
                    bail!("the connection was lost: scan stopped");
                }
            }
        }
    }
    let elapsed = total_start.elapsed();
    println!(
        "\nTotal: {total_files} file(s), {}; {total_objects} objects listed in {} ({})",
        fmt::bytes(total_bytes),
        fmt::secs(elapsed),
        fmt::rate(total_objects, elapsed)
    );
    Ok(())
}

struct PullOptions {
    limit: Option<usize>,
    newest: bool,
    wait: Duration,
    max_reconnects: u32,
    dry_run: bool,
    all_files: bool,
}

/// Copy timings, grouped by file size.
#[derive(Default)]
struct Bucket {
    files: usize,
    bytes: u64,
    time: Duration,
}

#[derive(Default)]
struct PullReport {
    buckets: [Bucket; 3],
    already: usize,
    vanished: usize,
    reconnects: u32,
    reconnect_time: Duration,
    failures: Vec<(String, SourceError)>,
}

const BUCKET_NAMES: [&str; 3] = ["< 1 MB", "1-10 MB", ">= 10 MB"];

impl PullReport {
    fn record(&mut self, bytes: u64, time: Duration) {
        let i = match bytes {
            0..1_000_000 => 0,
            1_000_000..10_000_000 => 1,
            _ => 2,
        };
        let b = &mut self.buckets[i];
        b.files += 1;
        b.bytes += bytes;
        b.time += time;
    }
}

fn list_all(source: &MtpSource, path: &str, rules: &ScanRules) -> Result<Vec<SourceEntry>, SourceError> {
    let mut entries = Vec::new();
    source.walk(path, rules, &mut |e| entries.push(e))?;
    Ok(entries)
}

fn thumbs(source: &MtpSource, path: &str, limit: usize, save: Option<&Path>) -> Result<()> {
    let start = Instant::now();
    let mut entries = list_all(source, path, &ScanRules::default())?;
    println!("{} file(s) listed in {}", entries.len(), fmt::secs(start.elapsed()));
    entries.sort_by_key(|e| std::cmp::Reverse(e.modified));
    entries.truncate(limit);
    if let Some(dir) = save {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }

    let mut times: BTreeMap<&str, Vec<Duration>> = BTreeMap::new();
    let (mut bytes, mut not_jpeg) = (0usize, 0usize);
    let mut sizes: BTreeMap<(u16, u16), usize> = BTreeMap::new();
    let mut failures: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let start = Instant::now();
    for entry in &entries {
        let kind = match media_kind(entry.name()) {
            Some(MediaKind::Video) => "videos",
            _ => "photos",
        };
        let t = Instant::now();
        match source.thumbnail(entry) {
            Ok(data) => {
                times.entry(kind).or_default().push(t.elapsed());
                bytes += data.len();
                match jpeg_size(&data) {
                    Some(size) => *sizes.entry(size).or_default() += 1,
                    None => not_jpeg += 1,
                }
                if let Some(dir) = save {
                    fs::write(dir.join(format!("{}.thumb.jpg", entry.name())), &data)?;
                }
            }
            Err(e) => {
                let slot = failures.entry(format!("{kind}, {:?}", e.kind)).or_insert((0, e.to_string()));
                slot.0 += 1;
                if e.kind.is_transient() {
                    bail!("the connection was lost: {e}{}", hint(&e));
                }
            }
        }
    }
    let total = start.elapsed();
    let ok: usize = times.values().map(Vec::len).sum();
    println!(
        "\n{ok} of {} thumbnail(s) in {} ({}), {} on average",
        entries.len(),
        fmt::secs(total),
        fmt::rate(ok, total),
        bytes.checked_div(ok).map_or("-".into(), |b| fmt::bytes(b as u64))
    );
    for (kind, list) in &mut times {
        list.sort();
        let ms = |d: Duration| format!("{} ms", d.as_millis());
        println!(
            "  {kind}: {}, median {}, slowest {}",
            list.len(),
            ms(list[list.len() / 2]),
            ms(*list.last().unwrap_or(&Duration::ZERO))
        );
    }
    for ((w, h), n) in &sizes {
        println!("  {w}x{h}: {n}");
    }
    if not_jpeg > 0 {
        println!("  not JPEG: {not_jpeg}");
    }
    for (kind, (n, example)) in &failures {
        println!("  failed, {kind}: {n} (e.g. {example})");
    }
    Ok(())
}

/// Width and height of a JPEG, from its first frame header.
fn jpeg_size(data: &[u8]) -> Option<(u16, u16)> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 9 < data.len() {
        if data[i] != 0xFF {
            return None;
        }
        let marker = data[i + 1];
        let len = usize::from(u16::from_be_bytes([data[i + 2], data[i + 3]]));
        if matches!(marker, 0xC0..=0xC3) {
            let h = u16::from_be_bytes([data[i + 5], data[i + 6]]);
            let w = u16::from_be_bytes([data[i + 7], data[i + 8]]);
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

/// Removes temporary files left by an interrupted run.
fn clean_stale_parts(tmp: &Path) {
    if let Ok(dir) = fs::read_dir(tmp) {
        for entry in dir.flatten() {
            if entry.file_name().to_string_lossy().ends_with(".part") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn pull(source: &MtpSource, path: &str, dest: &Path, opts: &PullOptions) -> Result<()> {
    let rules = rules(opts.all_files);
    let tmp = dest.join(".photocoop-tmp");
    if !opts.dry_run {
        fs::create_dir_all(dest).with_context(|| format!("cannot create {}", dest.display()))?;
        clean_stale_parts(&tmp);
    }

    let start = Instant::now();
    let mut entries = list_all(source, path, &rules).map_err(|e| anyhow::anyhow!("{e}{}", hint(&e)))?;
    let total_bytes: u64 = entries.iter().map(|e| e.size).sum();
    println!(
        "{} file(s), {}, listed in {}",
        entries.len(),
        fmt::bytes(total_bytes),
        fmt::secs(start.elapsed())
    );

    if opts.newest {
        entries.sort_by_key(|e| std::cmp::Reverse(e.modified.unwrap_or(i64::MIN)));
    }
    if let Some(limit) = opts.limit {
        entries.truncate(limit);
    }
    // The selection is fixed by path: after a reconnection the files are listed again to get
    // fresh object ids, but the same files are copied.
    let selection: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    let mut by_path: HashMap<String, SourceEntry> =
        entries.into_iter().map(|e| (e.path.clone(), e)).collect();
    let mut done: HashSet<String> = HashSet::new();
    let mut report = PullReport::default();
    let n = selection.len();

    let copy_start = Instant::now();
    loop {
        let mut lost: Option<SourceError> = None;
        for (i, path) in selection.iter().enumerate() {
            if done.contains(path) {
                continue;
            }
            let tag = format!("[{}/{n}]", i + 1);
            let Some(entry) = by_path.get(path) else {
                println!("{tag} {path}: no longer on the phone");
                report.vanished += 1;
                done.insert(path.clone());
                continue;
            };
            let target = dest.join(local_relative_path(path));
            if !opts.dry_run && fs::metadata(&target).is_ok_and(|m| m.len() == entry.size) {
                println!("{tag} {path}: already copied");
                report.already += 1;
                done.insert(path.clone());
                continue;
            }
            let t0 = Instant::now();
            match copy_one(source, entry, &tmp, &target, opts.dry_run) {
                Ok((bytes, outcome)) => {
                    let elapsed = t0.elapsed();
                    report.record(bytes, elapsed);
                    let note = if outcome == Outcome::AlreadyPresent {
                        " (identical file already there)"
                    } else {
                        ""
                    };
                    println!(
                        "{tag} {path}: {} in {} ({}){note}",
                        fmt::bytes(bytes),
                        fmt::secs(elapsed),
                        fmt::speed(bytes, elapsed)
                    );
                    done.insert(path.clone());
                }
                Err(err) => {
                    println!("{tag} {path}: FAILED after {}: {err}", fmt::secs(t0.elapsed()));
                    report.failures.push((path.clone(), err.clone()));
                    if err.kind.is_transient() {
                        lost = Some(err);
                        break;
                    }
                    done.insert(path.clone());
                }
            }
        }

        let Some(err) = lost else { break };
        if report.reconnects >= opts.max_reconnects {
            print_report(&report, copy_start.elapsed(), opts.dry_run);
            bail!("gave up after {} reconnection(s)", report.reconnects);
        }
        report.reconnects += 1;
        println!(
            "\nConnection lost ({:?}). Waiting up to {}s for the phone: plug it in again and unlock it…",
            err.kind,
            opts.wait.as_secs()
        );
        let t = Instant::now();
        let reconnected = source.reconnect(opts.wait).and_then(|()| list_all(source, path, &rules));
        report.reconnect_time += t.elapsed();
        match reconnected {
            Ok(fresh) => {
                println!("Reconnected and listed again in {}\n", fmt::secs(t.elapsed()));
                by_path = fresh.into_iter().map(|e| (e.path.clone(), e)).collect();
            }
            Err(e) => {
                print_report(&report, copy_start.elapsed(), opts.dry_run);
                bail!("the phone did not come back: {e}{}", hint(&e));
            }
        }
    }

    let _ = fs::remove_dir(&tmp);
    print_report(&report, copy_start.elapsed(), opts.dry_run);
    Ok(())
}

/// Copies one file, or with `dry_run` only reads and hashes it. Returns the bytes read.
fn copy_one(
    source: &MtpSource,
    entry: &SourceEntry,
    tmp: &Path,
    target: &Path,
    dry_run: bool,
) -> Result<(u64, Outcome), SourceError> {
    let mut reader = source.open(entry)?;
    if dry_run {
        // Hash as `pull` does, so the timing includes the hashing cost.
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total += n as u64;
        }
        hasher.finalize();
        if total != entry.size {
            return Err(SourceError::new(
                ErrorKind::Other,
                format!("size mismatch: the phone announced {} bytes, {total} were read", entry.size),
            ));
        }
        return Ok((total, Outcome::Copied));
    }
    match copy_verified(&mut reader, tmp, target, Some(entry.size), &mut |_| {}) {
        Ok(copied) => Ok((copied.bytes, copied.outcome)),
        Err(CopyError::Read(err)) => Err(SourceError::from(err)),
        Err(CopyError::Write(err)) => {
            Err(SourceError::new(ErrorKind::Io, format!("writing the copy: {err}")))
        }
        Err(other) => Err(SourceError::new(ErrorKind::Other, other.to_string())),
    }
}

fn print_report(report: &PullReport, wall: Duration, dry_run: bool) {
    let copied: usize = report.buckets.iter().map(|b| b.files).sum();
    let bytes: u64 = report.buckets.iter().map(|b| b.bytes).sum();
    let time: Duration = report.buckets.iter().map(|b| b.time).sum();
    let verb = if dry_run { "Read" } else { "Copied and verified" };
    println!(
        "\n{verb}: {copied} file(s), {} in {} ({}, {} files)",
        fmt::bytes(bytes),
        fmt::secs(time),
        fmt::speed(bytes, time),
        fmt::rate(copied, time)
    );
    for (name, b) in BUCKET_NAMES.iter().zip(&report.buckets) {
        if b.files > 0 {
            println!(
                "  {name:>8}: {} file(s), {}, {} ({} files)",
                b.files,
                fmt::bytes(b.bytes),
                fmt::speed(b.bytes, b.time),
                fmt::rate(b.files, b.time)
            );
        }
    }
    println!("Already copied: {}", report.already);
    if report.vanished > 0 {
        println!("No longer on the phone: {}", report.vanished);
    }
    println!("Reconnections: {} ({} waiting)", report.reconnects, fmt::secs(report.reconnect_time));
    println!("Wall time: {}", fmt::secs(wall));
    if !report.failures.is_empty() {
        println!("Errors: {}", report.failures.len());
        for (path, err) in &report.failures {
            println!("  {path}: {err}");
        }
    }
}
