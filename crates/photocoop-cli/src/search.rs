//! `photocoop search`: a trial of the search by description, before it goes into the app.
//!
//! - `measure` tells how long the photos of a folder would take, with the processor and with
//!   the graphics card.
//! - `read` looks at every photo and video once, and keeps what it saw in a file of its own.
//! - `find` asks for descriptions and shows the photos that match best.
//!
//! The files of the folder are only read. The index and the settings of the app are not opened.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use photocoop_core::listing;
use photocoop_core::local::LocalSource;
use photocoop_core::scan::MediaKind;
use photocoop_search::{Detail, Device, Model, Picture, Vector, likeness};

use crate::{fmt, shell_image};

/// Pixels asked to Windows for the longer side: more than the model looks at.
const SIDE: i32 = 768;
/// Numbers in a vector.
const NUMBERS: usize = 768;
/// How far above the others a photo must be to stand out, in standard deviations. In our
/// trials it kept 100 of the 106 right photos, and fewer than 2 wrong ones a search.
const STANDS_OUT: f32 = 2.5;

#[derive(Args)]
pub struct SearchArgs {
    #[command(subcommand)]
    command: SearchCommand,
    /// The folder with the files of the model.
    #[arg(long, global = true, default_value = "target/search-model")]
    model: PathBuf,
    /// The folder for what this trial writes.
    #[arg(long, global = true, default_value = "target/search-trial")]
    work: PathBuf,
    /// How closely to look: more finds smaller things, and takes longer.
    #[arg(long, global = true, value_enum, default_value_t = Look::Medium)]
    detail: Look,
    /// Threads of the processor; 0 lets the runtime choose.
    #[arg(long, global = true, default_value_t = 0)]
    threads: usize,
}

#[derive(Subcommand)]
enum SearchCommand {
    /// How long the photos of a folder would take, from a few of them.
    Measure {
        folder: PathBuf,
        /// How many photos to try, and a quarter as many videos.
        #[arg(long, default_value_t = 40)]
        photos: usize,
    },
    /// Looks at every photo and video of a folder. It can be stopped and started again.
    Read {
        folder: PathBuf,
        #[arg(long, value_enum, default_value_t = With::Card)]
        with: With,
        /// At most this many files, spread over the folder.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Asks for descriptions and shows what matches best in a page.
    Find {
        /// One description, instead of asking for them.
        text: Option<String>,
        /// How many photos to show.
        #[arg(long, default_value_t = 24)]
        show: usize,
        /// Do not open the page.
        #[arg(long)]
        no_open: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum With {
    Processor,
    Card,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Look {
    Low,
    Medium,
    High,
}

impl With {
    fn device(self, threads: usize) -> Device {
        match self {
            With::Processor => Device::Processor { threads },
            With::Card => Device::GraphicsCard,
        }
    }
}

impl From<Look> for Detail {
    fn from(look: Look) -> Detail {
        match look {
            Look::Low => Detail::Low,
            Look::Medium => Detail::Medium,
            Look::High => Detail::High,
        }
    }
}

pub fn run(args: SearchArgs) -> Result<()> {
    if !args.model.join("model_quantized.onnx").is_file() {
        bail!("the files of the model are not in {}", args.model.display());
    }
    let detail = args.detail;
    let store = args.work.join(match detail {
        Look::Low => "seen-low.bin",
        Look::Medium => "seen-medium.bin",
        Look::High => "seen-high.bin",
    });
    match args.command {
        SearchCommand::Measure { folder, photos } => {
            measure(&args.model, &folder, photos, detail.into(), args.threads)
        }
        SearchCommand::Read { folder, with, limit } => {
            read(&args.model, &store, &folder, with.device(args.threads), detail.into(), limit)
        }
        SearchCommand::Find { text, show, no_open } => {
            find(&args.model, &store, &args.work, text, show, !no_open)
        }
    }
}

/// The photos and the videos of a folder, subfolders included.
fn files(folder: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let root = std::path::absolute(folder)?;
    let source = LocalSource::open(&root)?;
    let (mut photos, mut videos) = (Vec::new(), Vec::new());
    listing::list_folder(&source, &mut |l| {
        let list = if l.kind == MediaKind::Video { &mut videos } else { &mut photos };
        list.push(root.join(l.entry.path.replace('/', "\\")));
    })?;
    println!("{} photo(s) and {} video(s) in {}", photos.len(), videos.len(), root.display());
    Ok((photos, videos))
}

/// `count` items spread evenly over `all`.
fn spread<T: Clone>(all: &[T], count: usize) -> Vec<T> {
    let count = count.min(all.len());
    (0..count).map(|i| all[i * all.len() / count].clone()).collect()
}

fn picture(path: &Path) -> Result<Picture> {
    let (width, height, rgb) = shell_image::rgb(path, SIDE)?;
    Picture::new(width, height, rgb).context("Windows returned an empty image")
}

/// Makes the pictures of some files and tells how long they took.
fn pictures(paths: &[PathBuf], what: &str) -> (Vec<Picture>, Duration) {
    let start = Instant::now();
    let made: Vec<Picture> = paths.iter().filter_map(|p| picture(p).ok()).collect();
    let each = start.elapsed().checked_div(paths.len() as u32).unwrap_or_default();
    println!("{what}: {} of {} have a picture, {} ms each", made.len(), paths.len(), each.as_millis());
    (made, each)
}

fn measure(model: &Path, folder: &Path, count: usize, detail: Detail, threads: usize) -> Result<()> {
    shell_image::init()?;
    let (photos, videos) = files(folder)?;
    let (mut made, preparing) = pictures(&spread(&photos, count), "photos");
    let (of_videos, _) = pictures(&spread(&videos, count.div_ceil(4)), "videos");
    made.extend(of_videos);
    if made.is_empty() {
        bail!("no pictures to try");
    }
    let mut first: Vec<Vector> = Vec::new();
    for (name, with) in [("processor", With::Processor), ("graphics card", With::Card)] {
        let start = Instant::now();
        let mut model = match Model::load(model, with.device(threads), true) {
            Ok(model) => model,
            Err(err) => {
                println!("{name}: cannot be used: {err}");
                continue;
            }
        };
        let loading = start.elapsed();
        // The first one also prepares the model: not counted.
        model.picture(&made[0], detail)?;
        let start = Instant::now();
        let seen = made.iter().map(|p| model.picture(p, detail)).collect::<Result<Vec<_>, _>>()?;
        let each = start.elapsed() / made.len() as u32;
        println!("{name}: {} ms a picture, after {} to load", each.as_millis(), fmt::secs(loading));
        // Windows makes a picture while the model looks at the one before.
        let total = each.max(preparing) * (photos.len() + videos.len()) as u32;
        println!("  the whole folder: about {} minute(s)", total.as_secs().div_ceil(60));
        if first.is_empty() {
            first = seen;
        } else {
            let worst = first.iter().zip(&seen).map(|(a, b)| likeness(a, b)).fold(1.0, f32::min);
            println!("  same numbers as the processor: {worst:.4} (1 is the same)");
        }
    }
    Ok(())
}

fn read(
    model: &Path,
    store: &Path,
    folder: &Path,
    device: Device,
    detail: Detail,
    limit: Option<usize>,
) -> Result<()> {
    let known: HashSet<PathBuf> = load(store)?.into_iter().map(|seen| seen.path).collect();
    let (mut all, videos) = files(folder)?;
    all.extend(videos);
    let in_folder = all.len();
    if let Some(limit) = limit {
        all = spread(&all, limit);
    }
    let found = all.len();
    all.retain(|path| !known.contains(path));
    println!("{} seen already, {} to look at", found - all.len(), all.len());
    if all.is_empty() {
        return Ok(());
    }
    println!("Stop it with Ctrl+C when you like: the next time it goes on from there.");
    let mut model = Model::load(model, device, true)?;
    if let Some(dir) = store.parent() {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let mut out = BufWriter::new(OpenOptions::new().create(true).append(true).open(store)?);
    let total = all.len();
    let start = Instant::now();
    let (mut seen, mut without) = (0, Vec::new());
    thread::scope(|scope| -> Result<()> {
        // Windows makes the next pictures while the model looks at one.
        let (send, receive) = mpsc::sync_channel(4);
        scope.spawn(move || {
            let ready = shell_image::init();
            for path in all {
                let made = match &ready {
                    Ok(()) => picture(&path),
                    Err(err) => Err(anyhow::anyhow!("{err}")),
                };
                if send.send((path, made)).is_err() {
                    break;
                }
            }
        });
        for (path, made) in receive {
            match made.and_then(|p| Ok(model.picture(&p, detail)?)) {
                Ok(vector) => {
                    save(&mut out, &Seen { path, vector })?;
                    seen += 1;
                }
                Err(err) => without.push((path, err)),
            }
            let done = seen + without.len();
            if done % 10 == 0 || done == total {
                let left = start.elapsed().mul_f64((total - done) as f64 / done as f64);
                // Always on the same line.
                print!("\r  {done} of {total}, about {} minute(s) left   ", left.as_secs().div_ceil(60));
                io::stdout().flush()?;
            }
        }
        Ok(())
    })?;
    let each = start.elapsed() / total as u32;
    println!("\n{seen} seen in {}, {} ms each", fmt::secs(start.elapsed()), each.as_millis());
    println!("{} file(s) seen so far; the folder has {in_folder}", known.len() + seen);
    println!("{} without a picture", without.len());
    for (path, err) in without.iter().take(10) {
        println!("  {}: {err}", path.display());
    }
    println!("kept in {} ({})", store.display(), fmt::bytes(fs::metadata(store)?.len()));
    Ok(())
}

fn find(
    model: &Path,
    store: &Path,
    work: &Path,
    text: Option<String>,
    show: usize,
    open: bool,
) -> Result<()> {
    let all = load(store)?;
    if all.is_empty() {
        bail!("nothing seen yet: run `photocoop search read <folder>` first");
    }
    shell_image::init()?;
    let mut model = Model::load(model, Device::Processor { threads: 0 }, false)?;
    println!("{} photo(s) and video(s) seen", all.len());
    let asking = text.is_none();
    let mut next = text;
    loop {
        let text = match next.take() {
            Some(text) => text,
            None => {
                print!("\nCosa cerchi? (Invio per uscire) ");
                io::stdout().flush()?;
                let mut line = String::new();
                io::stdin().read_line(&mut line)?;
                line.trim().to_string()
            }
        };
        if text.is_empty() {
            return Ok(());
        }
        let start = Instant::now();
        let wanted = model.description(&text)?;
        let mut found: Vec<(f32, &Seen)> = all.iter().map(|s| (likeness(&wanted, &s.vector), s)).collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let clear = standing_out(&found.iter().map(|(score, _)| *score).collect::<Vec<_>>());
        found.truncate(show.max(clear.min(200)));
        let (clear, others) = found.split_at(clear.min(found.len()));
        println!("{} stand out, in {} ms", clear.len(), start.elapsed().as_millis());
        for (score, seen) in found.iter().take(5) {
            println!("  {score:.3}  {}", seen.path.display());
        }
        let page = page(work, &text, all.len(), clear, others)?;
        if open {
            Command::new("explorer").arg(&page).spawn().context("cannot open the page")?;
        } else {
            println!("{}", page.display());
        }
        if !asking {
            return Ok(());
        }
    }
}

/// How many of the scores, highest first, are far above the others. None when nothing matches,
/// but also when a large part of the photos does.
fn standing_out(scores: &[f32]) -> usize {
    let count = scores.len().max(1) as f32;
    let mean = scores.iter().sum::<f32>() / count;
    let deviation = (scores.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / count).sqrt();
    scores.iter().take_while(|s| **s - mean > STANDS_OUT * deviation).count()
}

/// Writes the page with the photos found among `seen` and tells where it is: first those that
/// stand out, then the nearest of the others.
fn page(
    work: &Path,
    text: &str,
    seen: usize,
    clear: &[(f32, &Seen)],
    others: &[(f32, &Seen)],
) -> Result<PathBuf> {
    let dir = std::path::absolute(work)?.join("page");
    fs::create_dir_all(&dir)?;
    let mut html = format!(
        "<!doctype html><meta charset=utf-8><title>{0}</title><style>\
         body{{font:15px system-ui;margin:24px;background:#faf8f4;color:#222}}\
         main{{display:grid;grid-template-columns:repeat(auto-fill,minmax(230px,1fr));gap:14px}}\
         figure{{margin:0}}img{{width:100%;height:190px;object-fit:cover;border-radius:8px}}\
         figcaption{{font-size:12px;overflow-wrap:anywhere;color:#666}}h2{{font-size:17px;margin:26px 0 10px}}</style><h1>{0}</h1><p>Tra {seen} foto e video letti.",
        escape(text)
    );
    // New names for each search: the browser keeps the pictures of the one before.
    let search = std::time::UNIX_EPOCH.elapsed()?.as_millis();
    for old in fs::read_dir(&dir)?.flatten() {
        if old.path().extension().is_some_and(|e| e == "bmp") {
            let _ = fs::remove_file(old.path());
        }
    }
    let mut number = 0;
    for (title, found) in [("Spiccano sulle altre", clear), ("Le più vicine tra le altre", others)] {
        if found.is_empty() {
            if title.starts_with("Spiccano") {
                html += "<h2>Nessuna spicca: forse non c'è, oppure ce ne sono molte simili</h2>";
            }
            continue;
        }
        html += &format!("<h2>{title} ({})</h2><main>", found.len());
        for (score, seen) in found {
            let name = format!("{search}-{number:03}.bmp");
            number += 1;
            if let Ok((_, _, bmp)) = shell_image::thumbnail(&seen.path) {
                fs::write(dir.join(&name), bmp)?;
            }
            let path = escape(&seen.path.display().to_string());
            html += &format!(
                "<figure><img src=\"{name}\" alt=\"\"><figcaption>{score:.3} {path}</figcaption></figure>"
            );
        }
        html += "</main>";
    }
    let page = dir.join("index.html");
    fs::write(&page, html)?;
    Ok(page)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A file the model looked at.
struct Seen {
    path: PathBuf,
    vector: Vector,
}

/// Adds a file: the length of its path, its path, its numbers.
fn save(out: &mut impl Write, seen: &Seen) -> Result<()> {
    let path = seen.path.to_str().context("the path is not valid text")?;
    let mut record = (path.len() as u32).to_le_bytes().to_vec();
    record.extend(path.as_bytes());
    record.extend(seen.vector.iter().flat_map(|v| v.to_le_bytes()));
    out.write_all(&record)?;
    Ok(out.flush()?)
}

/// The files looked at so far. What a stopped run left half-written is cut off.
fn load(store: &Path) -> Result<Vec<Seen>> {
    let Ok(file) = File::open(store) else { return Ok(Vec::new()) };
    let length = file.metadata()?.len();
    let mut file = BufReader::new(file);
    let (mut all, mut whole) = (Vec::new(), 0u64);
    while let Some((seen, size)) = record(&mut file) {
        all.push(seen);
        whole += size;
    }
    if whole < length {
        OpenOptions::new().write(true).open(store)?.set_len(whole)?;
    }
    Ok(all)
}

fn record(file: &mut impl Read) -> Option<(Seen, u64)> {
    let mut length = [0; 4];
    file.read_exact(&mut length).ok()?;
    let length = u32::from_le_bytes(length) as usize;
    let mut path = vec![0; length];
    file.read_exact(&mut path).ok()?;
    let mut numbers = vec![0; NUMBERS * 4];
    file.read_exact(&mut numbers).ok()?;
    let vector = numbers.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let path = PathBuf::from(String::from_utf8(path).ok()?);
    Some((Seen { path, vector }, (4 + length + NUMBERS * 4) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_seen_are_kept_and_a_half_written_one_is_cut() {
        let dir = std::env::temp_dir().join(format!("photocoop-search-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let store = dir.join("seen.bin");
        let mut out = File::create(&store).unwrap();
        for name in ["C:\\Foto\\mare è bello.jpg", "C:\\Foto\\b.mp4"] {
            let vector = (0..NUMBERS).map(|i| i as f32 / 10.0).collect();
            save(&mut out, &Seen { path: name.into(), vector }).unwrap();
        }
        let whole = fs::metadata(&store).unwrap().len();
        out.write_all(&[9, 0, 0, 0, b'C']).unwrap();
        drop(out);
        let all = load(&store).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].path, PathBuf::from("C:\\Foto\\mare è bello.jpg"));
        assert_eq!(all[1].vector[767], 76.7);
        assert_eq!(fs::metadata(&store).unwrap().len(), whole);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_scores_far_above_the_others_stand_out() {
        let mut scores = vec![0.7, 0.69];
        scores.extend((0..80).map(|i| 0.6 - i as f32 * 0.0005));
        assert_eq!(standing_out(&scores), 2);
        assert_eq!(standing_out(&scores[2..]), 0);
        assert_eq!(standing_out(&[0.5; 9]), 0);
        assert_eq!(standing_out(&[]), 0);
    }

    #[test]
    fn spread_takes_from_the_whole_list() {
        assert_eq!(spread(&[0, 1, 2, 3, 4, 5, 6, 7], 4), [0, 2, 4, 6]);
        assert_eq!(spread(&[0, 1], 5), [0, 1]);
        assert!(spread::<i32>(&[], 5).is_empty());
    }
}
