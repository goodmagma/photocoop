use std::fs;
use std::sync::atomic::AtomicBool;
use std::sync::{Condvar, mpsc};
use std::time::{Duration, Instant};

use photocoop_core::mock::{Fault, MockSource};
use photocoop_core::{ErrorKind, Source};

use super::*;
use crate::fetch::ModelFile;
use crate::fetch::tests::{Does, FakeHub, WEIGHTS, weights};
use crate::search::{Eye, Mind};
use crate::shell::Pixels;
use crate::tiles::tests::{FakeNet, PNG};

const CAMERA: &str = "DCIM/Camera";
const WHATSAPP: &str = "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images";

#[derive(Default)]
struct Events {
    list: Mutex<Vec<Event>>,
    added: Condvar,
}

impl Events {
    /// The first event since the last call that matches, waiting up to 10 s for it.
    fn wait(&self, wanted: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut list = lock(&self.list);
        loop {
            if let Some(i) = list.iter().position(&wanted) {
                let event = list[i].clone();
                list.drain(..=i);
                return event;
            }
            let left = deadline.checked_duration_since(Instant::now()).expect("event not received in time");
            list = self.added.wait_timeout(list, left).unwrap().0;
        }
    }
}

struct Setup {
    engine: Engine,
    events: Arc<Events>,
    net: Arc<FakeNet>,
    hub: Arc<FakeHub>,
    eyes: Arc<FakeEyes>,
    /// Dropped after the engine, which keeps files of it open.
    dir: tempfile::TempDir,
}

/// A model that sees what is written in a file.
#[derive(Default)]
struct FakeEyes {
    looked: Mutex<Vec<String>>,
    loaded: AtomicU64,
    /// The next photos wait.
    held: AtomicBool,
    battery: AtomicBool,
    broken: AtomicBool,
    /// How many times the part that reads words was loaded, and whether it stops at the next ones.
    minds: AtomicU64,
    stopped: AtomicBool,
}

struct FakeEye(Arc<FakeEyes>);
struct FakeMind(Arc<FakeEyes>);

/// The numbers of something: what it says of each of these.
fn numbers(of: &str) -> Vec<f32> {
    ["sea", "dog", "snow"].iter().map(|word| f32::from(of.contains(word))).collect()
}

impl Eyes for Arc<FakeEyes> {
    fn supported(&self) -> bool {
        true
    }

    fn made_by(&self) -> &'static str {
        "fake"
    }

    fn files(&self) -> &'static [ModelFile] {
        weights()
    }

    fn picture(&self, path: &Path) -> Option<Pixels> {
        let rgb = fs::read(path).ok().filter(|b| !b.starts_with(b"damaged"))?;
        Some(Pixels { width: 1, height: 1, rgb })
    }

    fn open(&self, folder: &Path) -> Result<Box<dyn Eye>, UiError> {
        assert_eq!(fs::read(folder.join("weights")).unwrap(), WEIGHTS);
        self.loaded.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(FakeEye(self.clone())))
    }

    fn mind(&self, folder: &Path) -> Result<Box<dyn Mind>, UiError> {
        assert_eq!(fs::read(folder.join("weights")).unwrap(), WEIGHTS);
        self.minds.fetch_add(1, Ordering::Relaxed);
        self.stopped.store(false, Ordering::Relaxed);
        Ok(Box::new(FakeMind(self.clone())))
    }

    fn on_battery(&self) -> bool {
        self.battery.load(Ordering::Relaxed)
    }
}

impl Eye for FakeEye {
    fn look(&mut self, picture: Pixels) -> Result<Option<Vec<f32>>, UiError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.0.held.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        if self.0.broken.load(Ordering::Relaxed) {
            return Err(UiError::new("other", "broken"));
        }
        let seen = String::from_utf8_lossy(&picture.rgb).into_owned();
        let numbers = numbers(&seen);
        lock(&self.0.looked).push(seen);
        Ok(Some(numbers))
    }

    fn slow(&self) -> bool {
        false
    }
}

impl Mind for FakeMind {
    fn read(&mut self, words: &str) -> Result<Vec<f32>, UiError> {
        match self.0.stopped.load(Ordering::Relaxed) {
            true => Err(UiError::new("other", "stopped")),
            false => Ok(numbers(words)),
        }
    }
}

fn setup() -> Setup {
    setup_in(tempfile::tempdir().unwrap())
}

/// An app with its settings and what it keeps in `dir`.
fn setup_in(dir: tempfile::TempDir) -> Setup {
    let events = Arc::new(Events::default());
    let sink = events.clone();
    let net = Arc::new(FakeNet::default());
    let hub = Arc::new(FakeHub::default());
    let eyes = Arc::new(FakeEyes::default());
    let bin = dir.path().join("bin");
    let engine = Engine::with(
        dir.path().join("data"),
        dir.path().join("cache"),
        Arc::new(move |event| {
            lock(&sink.list).push(event);
            sink.added.notify_all();
        }),
        net.clone(),
        hub.clone(),
        Arc::new(eyes.clone()),
        Arc::new(move |path| match bin.is_dir() {
            true => Ok(fs::rename(path, bin.join(path.file_name().unwrap()))?),
            false => Err(UiError::new("noBin", "")),
        }),
    );
    Setup { dir, engine, events, net, hub, eyes }
}

fn phone() -> Arc<MockSource> {
    Arc::new(
        MockSource::new("mock:phone", "Mock phone")
            .with_file(&format!("{CAMERA}/IMG_20261129_135259.jpg"), b"camera photo".to_vec(), None)
            .with_file(&format!("{CAMERA}/VID_20261130_101010.mp4"), b"camera video".to_vec(), None)
            .with_file(&format!("{WHATSAPP}/IMG-20261201-WA0001.jpg"), b"received".to_vec(), None)
            .with_file(&format!("{WHATSAPP}/Sent/IMG-20261202-WA0002.jpg"), b"sent".to_vec(), None),
    )
}

fn open_mock(s: &Setup, source: Arc<MockSource>) -> u64 {
    let info = s.engine.open(Handle::Other(source), PhoneOptions::default());
    let done = s.events.wait(|e| matches!(e, Event::ListingDone { .. } | Event::ListingFailed { .. }));
    assert!(matches!(done, Event::ListingDone { session, .. } if session == info.session), "{done:?}");
    info.session
}

#[test]
fn tells_each_step_of_the_listing() {
    let s = setup();
    let archive = s.dir.path().join("Foto");
    s.engine.set_archive(&archive).unwrap();
    fs::write(archive.join("by-hand.jpg"), b"by hand").unwrap();
    let source = phone();
    for i in 0..60 {
        source.add_file(&format!("{WHATSAPP}/Private/IMG-20261203-WA{i:04}.jpg"), b"x".to_vec(), None);
    }
    s.engine.open(Handle::Other(source), PhoneOptions::default());

    let mut steps = Vec::new();
    let mut archive_steps = Vec::new();
    let mut listed = None;
    loop {
        match s.events.wait(|_| true) {
            Event::ListingProgress { step: Some(step), listed: false, .. } => {
                if steps.last() != Some(&step) {
                    steps.push(step);
                }
            }
            Event::ListingProgress { step: None, listed: true, found, by_origin, .. } => {
                listed = Some((found, by_origin));
            }
            Event::ListingArchive { checked, total, .. } => archive_steps.push((checked, total)),
            Event::ListingDone { warning, .. } => {
                assert_eq!(warning, None);
                break;
            }
            _ => {}
        }
    }
    let steps: Vec<_> = steps.iter().map(|s| (s.place, s.folder, s.done, s.total)).collect();
    assert_eq!(
        steps,
        [
            (0, 0, 0, 0),
            (0, 1, 0, 2),
            (0, 1, 2, 2),
            // The three children of "WhatsApp Images": a photo, "Private" and "Sent", left out.
            (2, 0, 0, 0),
            (2, 1, 0, 3),
            (2, 1, 3, 3),
            (2, 1, 0, 0),
            (2, 2, 0, 60),
            (2, 2, 50, 60),
            (2, 2, 60, 60),
        ]
    );
    assert_eq!(listed, Some((63, [2, 0, 61, 0])));
    assert_eq!(archive_steps.first(), Some(&(0, None)));
    assert_eq!(archive_steps.last(), Some(&(1, Some(1))));
}

#[test]
fn a_listing_left_behind_stops() {
    let s = setup();
    let source = phone();
    for i in 0..1000 {
        source.add_file(&format!("{CAMERA}/IMG_{i:04}.jpg"), b"x".to_vec(), None);
    }
    source.slow_lists(Duration::from_millis(100));
    let first = s.engine.open(Handle::Other(source.clone()), PhoneOptions::default()).session;
    s.events.wait(|e| matches!(e, Event::ListingProgress { step: Some(step), .. } if step.done > 0));
    s.engine.close_session();
    // Once it ended, only this test holds the phone.
    let deadline = Instant::now() + Duration::from_secs(1);
    while Arc::strong_count(&source) > 1 {
        assert!(Instant::now() < deadline, "the first listing goes on");
        std::thread::sleep(Duration::from_millis(10));
    }
    lock(&s.events.list).clear();
    source.slow_lists(Duration::ZERO);
    let second = open_mock(&s, source);
    assert_ne!(first, second);
    assert_eq!(s.engine.items().unwrap().len(), 1003);
}

fn names(items: &[Item]) -> Vec<&str> {
    items.iter().map(|i| i.name.as_str()).collect()
}

fn copy(s: &Setup, ids: Vec<u32>, dest: DestRequest) -> CopySummary {
    s.engine.start_copy(ids, dest).unwrap();
    match s.events.wait(|e| matches!(e, Event::CopyDone { .. } | Event::CopyFailed { .. })) {
        Event::CopyDone { summary } => summary,
        other => panic!("{other:?}"),
    }
}

#[test]
fn lists_newest_first_and_marks_what_the_archive_has() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone();
    open_mock(&s, source.clone());

    let items = s.engine.items().unwrap();
    assert_eq!(
        names(&items),
        ["IMG-20261201-WA0001.jpg", "VID_20261130_101010.mp4", "IMG_20261129_135259.jpg"]
    );
    assert_eq!(
        items.iter().map(|i| (i.id, i.kind, i.origin)).collect::<Vec<_>>(),
        [(0, "photo", "whatsapp"), (1, "video", "camera"), (2, "photo", "camera")]
    );
    assert_eq!(items[2].folder, CAMERA);
    assert_eq!(items[2].date_source, Some("filename"));
    assert!(items.iter().all(|i| i.archived.is_none()));

    let archive = DestRequest::Archive { split_by_date: true, folder: None };
    let plan = s.engine.plan_copy(&[0, 1, 2], &archive).unwrap();
    assert_eq!((plan.files, plan.already, plan.bytes, plan.fits), (3, 0, 32, true));

    let summary = copy(&s, vec![0, 2], archive.clone());
    assert_eq!((summary.copied, summary.already, summary.stopped), (2, 0, None));
    let items = s.engine.items().unwrap();
    assert_eq!(items[0].archived.as_deref(), Some("2026/12/IMG-20261201-WA0001.jpg"));
    assert_eq!(items[1].archived, None);
    assert_eq!(items[2].archived.as_deref(), Some("2026/11/IMG_20261129_135259.jpg"));
    assert!(!s.engine.settings().whatsapp || s.engine.settings().split_by_date);

    // A new listing finds them in the index.
    open_mock(&s, source);
    let items = s.engine.items().unwrap();
    assert_eq!(items.iter().filter(|i| i.archived.is_some()).count(), 2);
    let plan = s.engine.plan_copy(&[0, 1, 2], &archive).unwrap();
    assert_eq!((plan.files, plan.already), (1, 2));
}

#[test]
fn a_photo_removed_from_the_archive_by_hand_is_no_longer_marked() {
    let s = setup();
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    let source = phone();
    open_mock(&s, source.clone());
    copy(&s, vec![0, 1, 2], DestRequest::Archive { split_by_date: false, folder: None });
    fs::remove_file(root.join("IMG_20261129_135259.jpg")).unwrap();

    open_mock(&s, source);
    let items = s.engine.items().unwrap();
    assert_eq!(items.iter().map(|i| i.archived.is_some()).collect::<Vec<_>>(), [true, true, false]);
}

#[test]
fn another_folder_gets_copies_but_not_inside_the_source() {
    let s = setup();
    let src = s.dir.path().join("Scheda SD");
    fs::create_dir_all(src.join("viaggio")).unwrap();
    fs::write(src.join("viaggio/IMG_20250801_101010.jpg"), b"a").unwrap();
    fs::write(src.join("IMG_20250802_101010.jpg"), b"b").unwrap();
    let info = s.engine.open_folder(&src).unwrap();
    assert_eq!(info.kind, "folder");
    s.events.wait(|e| matches!(e, Event::ListingDone { .. }));
    assert_eq!(s.engine.items().unwrap().len(), 2);

    let inside = DestRequest::Folder { path: src.join("copia") };
    assert_eq!(s.engine.plan_copy(&[0, 1], &inside).unwrap_err().code, "insideSource");
    assert_eq!(
        s.engine
            .plan_copy(&[0], &DestRequest::Archive { split_by_date: true, folder: None })
            .unwrap_err()
            .code,
        "noArchive"
    );

    let usb = s.dir.path().join("usb");
    let summary = copy(&s, vec![0, 1], DestRequest::Folder { path: usb.clone() });
    assert_eq!(summary.copied, 2);
    assert!(usb.join("IMG_20250801_101010.jpg").is_file() && usb.join("IMG_20250802_101010.jpg").is_file());
    assert!(s.engine.items().unwrap().iter().all(|i| i.archived.is_none()));
}

#[test]
fn thumbnails_of_a_folder() {
    let s = setup();
    let src = s.dir.path().join("src");
    fs::create_dir_all(&src).unwrap();
    let png = b"\x89PNG\r\n\x1a\n not really a png".to_vec();
    fs::write(src.join("Screenshot_20260101-101010.png"), &png).unwrap();
    fs::write(src.join("VID_20260102_101010.mp4"), b"video").unwrap();
    fs::write(src.join("IMG_20260103_101010.heic"), b"heic").unwrap();
    let info = s.engine.open_folder(&src).unwrap();
    s.events.wait(|e| matches!(e, Event::ListingDone { .. }));
    let items = s.engine.items().unwrap();
    let id = |name: &str| items.iter().find(|i| i.name == name).unwrap().id;

    let thumb = |generation, id| {
        let (tx, rx) = mpsc::channel();
        s.engine.thumbnail(generation, id, Box::new(move |image| tx.send(image).unwrap()));
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    };
    let image = thumb(info.session, id("Screenshot_20260101-101010.png")).unwrap();
    assert_eq!((image.mime, image.bytes.as_ref()), ("image/png", &png));
    assert_eq!(thumb(info.session, id("VID_20260102_101010.mp4")), None);
    assert_eq!(thumb(info.session, id("IMG_20260103_101010.heic")), None);
    assert_eq!(thumb(info.session + 1, id("Screenshot_20260101-101010.png")), None);

    let preview = s.engine.preview(info.session, id("Screenshot_20260101-101010.png")).unwrap();
    assert_eq!(preview.bytes.as_ref(), &png);
    assert_eq!(
        s.engine.preview(info.session, id("IMG_20260103_101010.heic")).unwrap_err().code,
        "unsupported"
    );
    let details = s.engine.details(info.session, id("Screenshot_20260101-101010.png")).unwrap();
    assert_eq!(details.date_source, Some("filename"));
}

fn thumb(s: &Setup, generation: u64, id: u32) -> Option<Image> {
    let (tx, rx) = mpsc::channel();
    s.engine.thumbnail(generation, id, Box::new(move |image| tx.send(image).unwrap()));
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

#[test]
fn thumbnails_of_the_archive_are_kept_on_disk() {
    let s = setup();
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    fs::write(root.join("IMG_20260103_101010.jpg"), b"not a real photo").unwrap();
    let (gallery, _) = open_gallery(&s);
    let id = s.engine.items_of(gallery).unwrap()[0].id;

    // A thumbnail kept from an earlier run, under the content hash: the file is not read.
    let hash = blake3::hash(b"not a real photo").to_hex().to_string();
    let kept = s.dir.path().join("cache/thumbs").join(&hash[..2]).join(format!("{hash}.jpg"));
    fs::create_dir_all(kept.parent().unwrap()).unwrap();
    fs::write(&kept, b"kept thumbnail").unwrap();
    let image = thumb(&s, gallery, id).unwrap();
    assert_eq!((image.mime, image.bytes.as_slice()), ("image/jpeg", b"kept thumbnail".as_slice()));
}

/// A real image: the thumbnail comes from the system and is kept on disk.
#[cfg(windows)]
#[test]
fn thumbnails_from_the_system() {
    let s = setup();
    let src = s.dir.path().join("src");
    fs::create_dir_all(&src).unwrap();
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/icons/128x128.png");
    fs::copy(icon, src.join("Screenshot_20260101-101010.png")).unwrap();
    let info = s.engine.open_folder(&src).unwrap();
    s.events.wait(|e| matches!(e, Event::ListingDone { .. }));

    let image = thumb(&s, info.session, 0).unwrap();
    assert_eq!(image.mime, "image/jpeg");
    assert_eq!(image.bytes[..2], [0xFF, 0xD8]);
    let kept: Vec<_> = walk_files(&s.dir.path().join("cache/thumbs"));
    assert_eq!(kept.len(), 1);
    assert_eq!(fs::read(&kept[0]).unwrap(), *image.bytes);
}

/// The pixels the search looks at: upright, red first, no larger than asked.
#[cfg(windows)]
#[test]
fn pixels_from_the_system() {
    let dir = tempfile::tempdir().unwrap();
    // A bitmap of 40 x 20: its upper half red, its lower half blue. Its lines go from the bottom
    // up, blue first.
    let mut bmp = b"BM".to_vec();
    for field in [54 + 40 * 20 * 3, 0, 54, 40, 40, 20, 1 | 24 << 16, 0, 0, 0, 0, 0, 0u32] {
        bmp.extend(field.to_le_bytes());
    }
    bmp.extend([255, 0, 0].repeat(40 * 10));
    bmp.extend([0, 0, 255].repeat(40 * 10));
    let path = dir.path().join("flag.bmp");
    fs::write(&path, bmp).unwrap();
    let pixels = crate::shell::pixels(&path, 768).unwrap();
    assert_eq!((pixels.width, pixels.height, pixels.rgb.len()), (40, 20, 40 * 20 * 3));
    assert_eq!((&pixels.rgb[..3], &pixels.rgb[40 * 20 * 3 - 3..]), (&[255, 0, 0][..], &[0, 0, 255][..]));

    let small = crate::shell::pixels(&path, 20).unwrap();
    assert_eq!((small.width, small.height), (20, 10));
    fs::write(&path, b"not a bitmap").unwrap();
    assert!(crate::shell::pixels(&path, 20).is_none());
}

fn walk_files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk_files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// Two seconds of H.264, 96x64 turned a quarter, the left half of the frame blue and the other
/// red, with a place in Tuscany.
const VIDEO: &[u8] = include_bytes!("../testdata/turned.mov");
const VIDEO_PATH: &str = "DCIM/Camera/VID_20261127_201003.mp4";

/// A phone with [`VIDEO`], id 0, then a file that is a video only by name, and a photo.
fn phone_with_videos() -> Arc<MockSource> {
    Arc::new(
        MockSource::new("mock:phone", "Mock phone")
            .with_file(VIDEO_PATH, VIDEO, Some(1_795_810_205))
            .with_file(&format!("{CAMERA}/VID_20261126_101010.mp4"), vec![7; 100_000], None)
            .with_file(&format!("{CAMERA}/IMG_20261125_101010.jpg"), b"photo".to_vec(), None),
    )
}

/// The image the system makes of [`VIDEO`] on disk. `None` where it makes none: Linux, macOS,
/// Windows without its media features.
fn system_image(s: &Setup, size: u32) -> Option<Vec<u8>> {
    let path = s.dir.path().join("whole.mp4");
    fs::write(&path, VIDEO).unwrap();
    shell::image(&path, size)
}

#[test]
fn videos_of_a_phone_show_their_first_frame_without_being_read_whole() {
    let s = setup();
    let source = phone_with_videos();
    let session = open_mock(&s, source.clone());
    let expected = system_image(&s, 320);

    let image = thumb(&s, session, 0);
    assert_eq!(image.as_ref().map(|i| i.bytes.as_ref()), expected.as_ref());
    let preview = s.engine.preview(session, 0).ok().map(|i| i.bytes.as_ref().clone());
    assert_eq!(preview, system_image(&s, 2048));
    let details = s.engine.details(session, 0).unwrap();
    assert_eq!((details.duration_ms, details.date_source), (Some(2000), Some("filename")));
    assert_eq!((details.latitude, details.longitude), (Some(43.3188), Some(11.3308)));
    assert!(source.opened().is_empty(), "never read from the start to the end");
    // Once for the thumbnail, once for the preview and the details together.
    let reads = source.pieces().len();
    assert_eq!(reads % 2, 0);
    s.engine.details(session, 0).unwrap();
    assert_eq!(source.pieces().len(), reads);

    // Not a video inside: no picture, and it is not read a second time for it.
    assert_eq!(thumb(&s, session, 1), None);
    let reads = source.pieces().len();
    assert_eq!(thumb(&s, session, 1), None);
    assert_eq!(source.pieces().len(), reads);
    assert_eq!(s.engine.preview(session, 1).unwrap_err().code, "unsupported");
    assert_eq!(s.engine.details(session, 1).unwrap().duration_ms, None);

    // The next time the phone is connected, the picture is on this computer.
    if expected.is_some() {
        let source = phone_with_videos();
        let session = open_mock(&s, source.clone());
        assert_eq!(thumb(&s, session, 0), image);
        assert!(source.pieces().is_empty());
    }
}

#[test]
fn a_phone_that_does_not_read_in_pieces_is_asked_once() {
    for kind in [ErrorKind::Unsupported, ErrorKind::Timeout] {
        let s = setup();
        let source = phone_with_videos();
        let session = open_mock(&s, source.clone());
        // The timeout comes again after the phone is opened again.
        for _ in 0..2 {
            source.add_fault(Fault::Open { path: VIDEO_PATH.into(), kind });
        }
        assert_eq!(thumb(&s, session, 0), None);
        let reads = source.pieces().len();
        assert_eq!(reads, if kind == ErrorKind::Timeout { 2 } else { 1 });
        assert_eq!(thumb(&s, session, 1), None);
        assert!(s.engine.preview(session, 0).is_err());
        assert_eq!(s.engine.details(session, 0).unwrap().duration_ms, None);
        assert_eq!(source.pieces().len(), reads, "{kind:?}");
    }
}

#[test]
fn a_video_is_read_again_after_the_phone_comes_back() {
    let s = setup();
    let source = phone_with_videos();
    let session = open_mock(&s, source.clone());
    source.add_fault(Fault::Unplug { path: VIDEO_PATH.into(), after: 0 });
    assert_eq!(s.engine.details(session, 0).unwrap().duration_ms, Some(2000));
    assert_eq!(source.reconnects(), 1);
}

#[test]
fn videos_are_not_read_in_pieces_during_a_copy() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone_with_videos();
    let session = open_mock(&s, source.clone());
    // The copy stops at the photo, waiting for the phone.
    source.add_fault(Fault::Unplug { path: format!("{CAMERA}/IMG_20261125_101010.jpg"), after: 3 });
    source.fail_reconnects(u32::MAX);
    s.engine.start_copy(vec![2], DestRequest::Archive { split_by_date: true, folder: None }).unwrap();
    s.events.wait(|e| matches!(e, Event::CopyWaiting { .. }));
    assert_eq!(thumb(&s, session, 0), None);
    assert!(source.pieces().is_empty());
    s.engine.cancel_copy();
    s.events.wait(|e| matches!(e, Event::CopyDone { .. }));

    // Then they are again.
    source.fail_reconnects(0);
    source.reconnect(Duration::ZERO).unwrap();
    assert_eq!(s.engine.details(session, 0).unwrap().duration_ms, Some(2000));
}

#[test]
fn a_copy_waits_for_the_phone_and_can_be_cancelled() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone();
    open_mock(&s, source.clone());
    source.add_fault(Fault::Unplug { path: format!("{CAMERA}/IMG_20261129_135259.jpg"), after: 3 });
    source.fail_reconnects(u32::MAX);

    s.engine.start_copy(vec![2], DestRequest::Archive { split_by_date: true, folder: None }).unwrap();
    let file = s.events.wait(|e| matches!(e, Event::CopyFile { .. }));
    assert!(matches!(file, Event::CopyFile { index: 0, total: 1, id: Some(2), .. }));
    let waiting = s.events.wait(|e| matches!(e, Event::CopyWaiting { .. }));
    assert!(matches!(waiting, Event::CopyWaiting { error } if error.code == "phoneGone"));
    assert_eq!(
        s.engine
            .start_copy(vec![0], DestRequest::Archive { split_by_date: true, folder: None })
            .unwrap_err()
            .code,
        "copyRunning"
    );
    s.engine.cancel_copy();
    let Event::CopyDone { summary } = s.events.wait(|e| matches!(e, Event::CopyDone { .. })) else {
        unreachable!()
    };
    assert_eq!(summary.copied, 0);
    assert_eq!(summary.stopped.map(|e| e.code), Some("cancelled"));

    // The next copy starts normally.
    source.fail_reconnects(0);
    source.reconnect(Duration::ZERO).unwrap();
    let summary = copy(&s, vec![2], DestRequest::Archive { split_by_date: true, folder: None });
    assert_eq!(summary.copied, 1);
}

fn open_gallery(s: &Setup) -> (u64, Event) {
    let info = s.engine.open_archive().unwrap();
    assert_eq!(info.kind, "archive");
    let checked =
        s.events.wait(|e| matches!(e, Event::ArchiveChecked { session, .. } if *session == info.session));
    // Opened again, as after a reload of the window: the same gallery, already checked.
    let again = s.engine.open_archive().unwrap();
    assert_eq!((again.session, again.checking), (info.session, false));
    (info.session, checked)
}

#[test]
fn the_gallery_shows_the_archive_and_follows_the_copies() {
    let s = setup();
    assert_eq!(s.engine.open_archive().unwrap_err().code, "noArchive");
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    let (gallery, checked) = open_gallery(&s);
    assert!(matches!(checked, Event::ArchiveChecked { changed: false, warning: None, .. }), "{checked:?}");
    assert!(s.engine.items_of(gallery).unwrap().is_empty());

    let source = phone();
    open_mock(&s, source);
    copy(&s, vec![0, 2], DestRequest::Archive { split_by_date: true, folder: None });
    // The gallery stays open meanwhile and is read again after the copy, before it ends.
    assert_eq!(s.engine.open_archive().unwrap().session, gallery);
    let items = s.engine.items_of(gallery).unwrap();
    assert_eq!(names(&items), ["IMG-20261201-WA0001.jpg", "IMG_20261129_135259.jpg"]);
    assert_eq!(items[1].folder, "2026/11");
    assert_eq!(items[1].archived.as_deref(), Some("2026/11/IMG_20261129_135259.jpg"));
    assert_eq!(items[0].origin, "whatsapp");

    let id = items[1].id;
    let details = s.engine.details(gallery, id).unwrap();
    assert_eq!((details.taken, details.date_source), (items[1].taken, Some("filename")));
    assert_eq!(s.engine.preview(gallery, id).unwrap().bytes.as_slice(), b"camera photo");
    assert_eq!(
        s.engine.file_path(gallery, id).unwrap(),
        root.join("2026").join("11").join("IMG_20261129_135259.jpg")
    );

    // Another archive folder closes the gallery.
    s.engine.set_archive(&s.dir.path().join("Altro")).unwrap();
    assert_eq!(s.engine.items_of(gallery).unwrap_err().code, "noSession");
    let (other, _) = open_gallery(&s);
    assert_ne!(other, gallery);
}

#[test]
fn the_gallery_finds_files_changed_by_hand_and_their_places() {
    let s = setup();
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    // Recorded with a place, as a copy would.
    fs::create_dir_all(root.join("2026/11")).unwrap();
    let kept = root.join("2026/11/IMG_20261127_201003.jpg");
    fs::write(&kept, b"kept").unwrap();
    let (hash, size) = photocoop_core::verified_copy::hash_file(&kept).unwrap();
    let meta = photocoop_core::metadata::Metadata {
        location: Some((43.77, 11.25)),
        width: Some(4000),
        height: Some(3000),
        orientation: Some(6),
        ..Default::default()
    };
    let index = Index::open(&s.dir.path().join("data/index.sqlite")).unwrap();
    let archive_id = index.archive_id(&Archive::open(&root).unwrap().unwrap()).unwrap();
    let photo = photocoop_core::index::NewPhoto {
        rel_path: "2026/11/IMG_20261127_201003.jpg",
        hash,
        size,
        kind: photocoop_core::scan::MediaKind::Photo,
        origin: photocoop_core::scan::Origin::Camera,
        taken: None,
        meta: Some(&meta),
    };
    index.add_photo(archive_id, &photo, None).unwrap();
    drop(index);
    // Added by hand.
    fs::write(root.join("Screenshot_20260101-101010.png"), b"png").unwrap();

    let info = s.engine.open_archive().unwrap();
    // At first, what the index knew.
    assert_eq!(names(&s.engine.items_of(info.session).unwrap()), ["IMG_20261127_201003.jpg"]);
    // The check tells how far it is, with the files of the subfolders in the total.
    let first = s.events.wait(|e| matches!(e, Event::ArchiveChecking { .. }));
    assert!(matches!(first, Event::ArchiveChecking { checked: 0, total: 2, .. }), "{first:?}");
    s.events.wait(|e| matches!(e, Event::ArchiveChecking { checked: 2, total: 2, .. }));
    let checked = s.events.wait(|e| matches!(e, Event::ArchiveChecked { .. }));
    assert!(matches!(checked, Event::ArchiveChecked { changed: true, warning: None, .. }), "{checked:?}");
    let items = s.engine.items_of(info.session).unwrap();
    assert_eq!(names(&items), ["Screenshot_20260101-101010.png", "IMG_20261127_201003.jpg"]);

    assert_eq!(items.iter().map(|i| i.place).collect::<Vec<_>>(), [false, true]);
    let kept_id = items[1].id;
    let places = s.engine.places(info.session).unwrap();
    let town = Some(Town { name: "Firenze", province: Some("FI"), country: "IT" });
    let expected = vec![Place { id: kept_id, lat: 43.77, lon: 11.25, town }];
    assert_eq!(places, Places { places: expected, unread: vec![] });
    let details = s.engine.details(info.session, kept_id).unwrap();
    assert_eq!(details.town, town);
    // Turned a quarter: shown upright.
    assert_eq!((details.width, details.height), (Some(3000), Some(4000)));
}

/// A JPEG that says only where it was taken, followed by `rest`.
fn photo_taken_at(lat: f64, lon: f64, rest: usize) -> Vec<u8> {
    let entry = |tag: u16, kind: u16, count: u32, value: [u8; 4]| {
        [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &count.to_le_bytes(), &value].concat()
    };
    let angle = |degrees: f64| {
        [(degrees * 1e6) as u32, 1_000_000, 0, 1, 0, 1]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect::<Vec<_>>()
    };
    let end = [0u8; 4];
    let tiff = [
        b"II\x2A\x00\x08\x00\x00\x00".as_slice(),
        // The main directory, at 8, holds only the address of the one with the place, at 26.
        &1u16.to_le_bytes(),
        &entry(0x8825, 4, 1, 26u32.to_le_bytes()),
        &end,
        &4u16.to_le_bytes(),
        &entry(1, 2, 2, *b"N\0\0\0"),
        &entry(2, 5, 3, 80u32.to_le_bytes()),
        &entry(3, 2, 2, *b"E\0\0\0"),
        &entry(4, 5, 3, 104u32.to_le_bytes()),
        &end,
        &angle(lat),
        &angle(lon),
    ]
    .concat();
    let len = ((2 + 6 + tiff.len()) as u16).to_be_bytes();
    [&[0xFF, 0xD8, 0xFF, 0xE1], &len[..], b"Exif\0\0", &tiff, &vec![0; rest], &[0xFF, 0xD9]].concat()
}

/// Newest first: 0 a screenshot, 1 a video in Siena, 2 a photo in Pisa, 3 one without a place,
/// 4 one in Arezzo.
fn phone_with_places() -> Arc<MockSource> {
    let path = |name: &str| format!("{CAMERA}/{name}");
    Arc::new(
        MockSource::new("mock:phone", "Mock phone")
            .with_file("DCIM/Screenshots/Screenshot_20261128-101010.jpg", b"screenshot".to_vec(), None)
            .with_file(VIDEO_PATH, VIDEO, None)
            .with_file(&path("IMG_20261126_101010.jpg"), photo_taken_at(43.7230, 10.3966, 200_000), None)
            .with_file(&path("IMG_20261125_101010.jpg"), b"no place".to_vec(), None)
            .with_file(&path("IMG_20261124_101010.jpg"), photo_taken_at(43.4633, 11.8796, 0), None),
    )
}

/// Reads the places to the end: the error it ended with, if any.
fn read_places(s: &Setup, session: u64) -> Option<&'static str> {
    s.engine.read_places(session).unwrap();
    match s.events.wait(|e| matches!(e, Event::PlacesDone { session: of, .. } if *of == session)) {
        Event::PlacesDone { error, .. } => error.map(|e| e.code),
        other => panic!("{other:?}"),
    }
}

fn towns(places: &Places) -> Vec<(u32, &str)> {
    places.places.iter().map(|p| (p.id, p.town.map_or("", |t| t.name))).collect()
}

#[test]
fn the_places_of_a_phone_are_read_once_from_the_start_of_its_files() {
    let s = setup();
    let source = phone_with_places();
    let session = open_mock(&s, source.clone());
    assert_eq!(s.engine.places(session).unwrap(), Places { places: vec![], unread: vec![1, 2, 3, 4] });
    assert!(source.pieces().is_empty(), "nothing is read until asked");

    assert_eq!(read_places(&s, session), None);
    let places = s.engine.places(session).unwrap();
    assert_eq!(towns(&places), [(1, "Siena"), (2, "Pisa"), (4, "Arezzo")]);
    assert!(places.unread.is_empty());
    assert!(source.opened().is_empty(), "never read from the start to the end");
    let pieces = source.pieces();
    assert!(pieces.iter().all(|p| !p.contains("Screenshot")));
    assert_eq!(pieces.iter().filter(|p| p.contains("IMG_20261126")).count(), 1);

    // The next time, the places are on this computer; only the new photo is read.
    let source = phone_with_places();
    let new = format!("{CAMERA}/IMG_20261201_101010.jpg");
    source.add_file(&new, photo_taken_at(43.8430, 10.5050, 0), None);
    let session = open_mock(&s, source.clone());
    assert_eq!(read_places(&s, session), None);
    let places = s.engine.places(session).unwrap();
    assert_eq!(towns(&places), [(0, "Lucca"), (2, "Siena"), (3, "Pisa"), (5, "Arezzo")]);
    assert_eq!(source.pieces(), [new]);

    // Nothing in the cache tells which files were read.
    let kept = fs::read_to_string(s.dir.path().join("cache/places/places.txt")).unwrap();
    assert_eq!(kept.lines().count(), 5);
    assert!(!kept.contains("IMG_") && !kept.contains("mock"));
    assert!(s.engine.clear_cache() >= kept.len() as u64);
    assert!(!s.dir.path().join("cache/places/places.txt").exists());
}

#[test]
fn the_places_of_files_already_in_the_archive_come_from_its_index() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone_with_places();
    let session = open_mock(&s, source.clone());
    copy(&s, vec![1, 2, 3], DestRequest::Archive { split_by_date: true, folder: None });
    assert_eq!(read_places(&s, session), None);
    assert_eq!(towns(&s.engine.places(session).unwrap()), [(1, "Siena"), (2, "Pisa"), (4, "Arezzo")]);
    assert_eq!(source.pieces(), [format!("{CAMERA}/IMG_20261124_101010.jpg")]);
}

#[test]
fn the_places_of_a_folder_are_read_too() {
    let s = setup();
    let src = s.dir.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("IMG_20260103_101010.jpg"), photo_taken_at(43.7731, 11.2558, 0)).unwrap();
    let info = s.engine.open_folder(&src).unwrap();
    s.events.wait(|e| matches!(e, Event::ListingDone { .. }));
    assert_eq!(read_places(&s, info.session), None);
    assert_eq!(towns(&s.engine.places(info.session).unwrap()), [(0, "Firenze")]);
}

#[test]
fn reading_the_places_stops_when_the_phone_goes_away_and_starts_again() {
    let s = setup();
    let source = phone_with_places();
    let session = open_mock(&s, source.clone());
    source.add_fault(Fault::Unplug { path: format!("{CAMERA}/IMG_20261126_101010.jpg"), after: 0 });
    source.fail_reconnects(u32::MAX);
    assert_eq!(read_places(&s, session), Some("phoneGone"));
    let places = s.engine.places(session).unwrap();
    assert_eq!((towns(&places), &places.unread), (vec![(1, "Siena")], &vec![2, 3, 4]));

    // Still away, then back.
    assert_eq!(read_places(&s, session), Some("phoneGone"));
    source.fail_reconnects(0);
    assert_eq!(read_places(&s, session), None);
    assert_eq!(towns(&s.engine.places(session).unwrap()).len(), 3);

    // A phone that does not read in pieces is asked once.
    let s = setup();
    let source = phone_with_places();
    let session = open_mock(&s, source.clone());
    source.add_fault(Fault::Open { path: VIDEO_PATH.into(), kind: ErrorKind::Unsupported });
    for _ in 0..2 {
        assert_eq!(read_places(&s, session), Some("noPlaces"));
        assert_eq!(source.pieces().len(), 1);
    }
}

#[test]
fn the_places_wait_for_a_copy_to_end() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone_with_places();
    let session = open_mock(&s, source.clone());
    // The copy stops at the screenshot, waiting for the phone.
    source.add_fault(Fault::Unplug {
        path: "DCIM/Screenshots/Screenshot_20261128-101010.jpg".into(),
        after: 3,
    });
    source.fail_reconnects(u32::MAX);
    s.engine.start_copy(vec![0], DestRequest::Archive { split_by_date: true, folder: None }).unwrap();
    s.events.wait(|e| matches!(e, Event::CopyWaiting { .. }));
    s.engine.read_places(session).unwrap();
    s.events.wait(|e| matches!(e, Event::PlacesProgress { done: 0, total: 4, .. }));
    std::thread::sleep(Duration::from_millis(300));
    assert!(source.pieces().is_empty());

    source.fail_reconnects(0);
    s.engine.cancel_copy();
    s.events.wait(|e| matches!(e, Event::CopyDone { .. }));
    // The reading opens the phone again by itself, if the copy did not.
    let done = s.events.wait(|e| matches!(e, Event::PlacesDone { .. }));
    assert_eq!(done, Event::PlacesDone { session, error: None });
    assert_eq!(towns(&s.engine.places(session).unwrap()).len(), 3);
}

#[test]
fn folders_of_the_archive() {
    let s = setup();
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    let source = phone();
    open_mock(&s, source.clone());
    let into = |f: &str| DestRequest::Archive { split_by_date: true, folder: Some(f.into()) };
    assert_eq!(s.engine.plan_copy(&[0], &into("Natale: 2026")).unwrap_err().code, "folderCharacter");
    assert_eq!(s.engine.plan_copy(&[0], &into("2026")).unwrap_err().code, "folderYear");
    let plan = s.engine.plan_copy(&[0, 1], &into(" Natale ")).unwrap();
    assert_eq!((plan.files, plan.destination), (2, root.join("Natale").display().to_string()));

    // Straight into a folder from the phone; another by date.
    let summary = copy(&s, vec![0, 1], into("Natale"));
    assert_eq!((summary.copied, summary.moved), (2, 0));
    copy(&s, vec![2], DestRequest::Archive { split_by_date: true, folder: None });
    // The one by date, into the folder later: moved, without reading the phone.
    let read = source.opened().len();
    let summary = copy(&s, vec![2], into("Natale"));
    assert_eq!((summary.copied, summary.moved, summary.already), (0, 1, 0));
    assert_eq!(source.opened().len(), read);
    assert!(!root.join("2026").exists());
    // Into a second folder: a copy.
    assert_eq!(copy(&s, vec![0], into("Mare")).copied, 1);
    assert_eq!(s.engine.settings().recent_folders, ["Mare", "Natale"]);

    let folders = s.engine.folders().unwrap();
    let shown =
        |folders: &[FolderInfo]| folders.iter().map(|f| (f.path.clone(), f.ids.len())).collect::<Vec<_>>();
    assert_eq!(shown(&folders), [("Mare".to_string(), 1), ("Natale".to_string(), 3)]);

    // The gallery shows the photo in two folders once: the first copy.
    let (gallery, _) = open_gallery(&s);
    let items = s.engine.items_of(gallery).unwrap();
    assert_eq!(items.len(), 4);
    let twice: Vec<(&str, bool)> = items
        .iter()
        .filter(|i| i.name == "IMG-20261201-WA0001.jpg")
        .map(|i| (i.folder.as_str(), i.duplicate))
        .collect();
    assert_eq!(twice.len(), 2);
    assert!(twice.contains(&("Natale", false)) && twice.contains(&("Mare", true)));

    // Moved in the gallery: to another folder, then back by date.
    let moved = s.engine.move_to_folder(gallery, &folders[0].ids, Some("Viaggi\\Siena")).unwrap();
    assert_eq!(moved, Moved { moved: 1, already: 0, failed: 0 });
    s.events.wait(|e| matches!(e, Event::ItemsChanged { session } if *session == gallery));
    let back = s.engine.move_to_folder(gallery, &folders[1].ids, None).unwrap();
    assert_eq!(back.moved, 3);
    assert_eq!(shown(&s.engine.folders().unwrap()), [("Viaggi/Siena".to_string(), 1)]);
    let mut by_date: Vec<String> =
        s.engine.items_of(gallery).unwrap().into_iter().filter_map(|i| i.archived).collect();
    by_date.sort();
    assert_eq!(
        by_date,
        [
            "2026/11/IMG_20261129_135259.jpg",
            "2026/11/VID_20261130_101010.mp4",
            "2026/12/IMG-20261201-WA0001.jpg",
            "Viaggi/Siena/IMG-20261201-WA0001.jpg",
        ]
    );
    assert_eq!(s.engine.settings().recent_folders, ["Viaggi/Siena", "Mare", "Natale"]);
    assert_eq!(
        s.engine.move_to_folder(gallery, &folders[1].ids, Some("2026")).unwrap_err().code,
        "folderYear"
    );

    // The folders the user made stay, even empty.
    assert_eq!(s.engine.folder_path("Viaggi/Siena").unwrap(), root.join("Viaggi").join("Siena"));
    assert_eq!(s.engine.folder_path("Natale").unwrap(), root.join("Natale"));
    assert_eq!(s.engine.folder_path("Montagna").unwrap_err().code, "notFound");
}

#[test]
fn a_photo_deleted_from_the_archive_is_not_offered_again() {
    let s = setup();
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    let phone_session = open_mock(&s, phone());
    let by_date = || DestRequest::Archive { split_by_date: true, folder: None };
    copy(&s, vec![0, 1, 2], by_date());
    copy(&s, vec![0], DestRequest::Archive { split_by_date: true, folder: Some("Mare".into()) });
    copy(&s, vec![0], DestRequest::Archive { split_by_date: true, folder: Some("Natale".into()) });
    let (gallery, _) = open_gallery(&s);
    let marks = || {
        let items = s.engine.items().unwrap();
        items.into_iter().map(|i| (i.archived, i.discarded)).take(3).collect::<Vec<_>>()
    };
    let id = |folder: &str, name: &str| {
        let items = s.engine.items_of(gallery).unwrap();
        items.iter().find(|i| i.folder == folder && i.name == name).unwrap().id
    };
    let (received, photo) = ("IMG-20261201-WA0001.jpg", "IMG_20261129_135259.jpg");
    let copies = |id| {
        let details = s.engine.details(gallery, id).unwrap();
        (details.copies, details.freed)
    };
    assert_eq!((copies(id("Mare", received)), copies(id("2026/11", photo))), ((1, false), (0, false)));

    // No bin on this disk: the file stays.
    assert_eq!(s.engine.delete_photo(gallery, id("Mare", received)).unwrap_err().code, "noBin");
    assert!(root.join("Mare").join(received).is_file());
    assert_eq!(s.engine.items_of(gallery).unwrap().len(), 4);

    // One of two: the archive still has it.
    let bin = s.dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    s.engine.delete_photo(gallery, id("Mare", received)).unwrap();
    s.events.wait(|e| matches!(e, Event::ItemsChanged { session } if *session == gallery));
    s.events.wait(|e| matches!(e, Event::ItemsChanged { session } if *session == phone_session));
    assert_eq!(fs::read(bin.join(received)).unwrap(), b"received");
    assert_eq!(marks()[0], (Some(format!("Natale/{received}")), false));

    // The only one: the phone keeps its own, which is neither in the archive nor new.
    s.engine.delete_photo(gallery, id("2026/11", photo)).unwrap();
    assert_eq!(s.engine.items_of(gallery).unwrap().len(), 2);
    let at = s.engine.items().unwrap().iter().position(|i| i.name == photo).unwrap();
    assert_eq!(marks()[at], (None, true));
    let plan = s.engine.plan_free(FreeRequest { keep_days: 0, whatsapp: true }).unwrap();
    assert_eq!((plan.files, plan.not_archived.files, plan.discarded.files), (2, 0, 1));

    // Copied again by hand, it is in the archive as before.
    assert_eq!(copy(&s, vec![at as u32], by_date()).copied, 1);
    let there = (Some(format!("2026/11/{photo}")), false);
    assert_eq!(marks()[at], there);

    // Taken back from the bin: seen when the user comes back to the window.
    s.engine.take_back().unwrap();
    s.engine.delete_photo(gallery, id("2026/11", photo)).unwrap();
    s.engine.take_back().unwrap();
    assert_eq!(s.engine.items_of(gallery).unwrap().len(), 2);
    fs::create_dir_all(root.join("2026/11")).unwrap();
    fs::rename(bin.join(photo), root.join("2026/11").join(photo)).unwrap();
    s.engine.take_back().unwrap();
    assert_eq!(s.engine.items_of(gallery).unwrap().len(), 3);

    // Remembered when the phone is connected again, until it is taken back from the bin.
    s.engine.delete_photo(gallery, id("2026/11", photo)).unwrap();
    open_mock(&s, phone());
    assert_eq!(marks()[at], (None, true));
    fs::create_dir_all(root.join("2026/11")).unwrap();
    fs::rename(bin.join(photo), root.join("2026/11").join(photo)).unwrap();
    open_mock(&s, phone());
    assert_eq!(marks()[at], there);
}

#[test]
fn the_cache_is_measured_and_emptied() {
    let s = setup();
    let cache = s.dir.path().join("cache");
    assert_eq!((s.engine.cache_size(), s.engine.clear_cache()), (0, 0));
    let thumb = cache.join("thumbs/ab/abcd.jpg");
    let tile = cache.join("tiles/osm/3/4/2.tile");
    for (path, len) in [(&thumb, 300), (&tile, 200)] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; len]).unwrap();
    }
    // The settings and the index are not in the cache.
    s.engine.set_theme("dark").unwrap();
    assert_eq!(s.engine.cache_size(), 500);

    assert_eq!(s.engine.clear_cache(), 500);
    assert_eq!(s.engine.cache_size(), 0);
    assert!(!thumb.exists() && !cache.join("thumbs/ab").exists() && !cache.join("tiles/osm").exists());
    assert_eq!(Settings::load(&s.dir.path().join("data")).theme, "dark");
}

#[test]
fn emptying_the_cache_forgets_the_thumbnails_in_memory() {
    let s = setup();
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    fs::write(root.join("IMG_20260103_101010.jpg"), b"not a real photo").unwrap();
    let (gallery, _) = open_gallery(&s);
    let id = s.engine.items_of(gallery).unwrap()[0].id;
    let hash = blake3::hash(b"not a real photo").to_hex().to_string();
    let kept = s.dir.path().join("cache/thumbs").join(&hash[..2]).join(format!("{hash}.jpg"));
    let keep = |bytes: &[u8]| {
        fs::create_dir_all(kept.parent().unwrap()).unwrap();
        fs::write(&kept, bytes).unwrap();
    };

    keep(b"old thumbnail");
    assert_eq!(thumb(&s, gallery, id).unwrap().bytes.as_slice(), b"old thumbnail");
    assert_eq!(s.engine.clear_cache(), 13);
    // Kept again, as if made from the photo: the one in memory is not used any more.
    keep(b"new thumbnail");
    assert_eq!(thumb(&s, gallery, id).unwrap().bytes.as_slice(), b"new thumbnail");
}

#[test]
fn no_map_tile_until_the_map_is_on() {
    let s = setup();
    let tile = |z, x, y| {
        let (tx, rx) = mpsc::channel();
        s.engine.tile(z, x, y, Box::new(move |image| tx.send(image).unwrap()));
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    };
    assert_eq!(s.engine.settings().map, None);
    assert!(tile(3, 4, 2).is_none());
    s.engine.set_map(false).unwrap();
    assert!(tile(3, 4, 2).is_none());
    assert!(lock(&s.net.asked).is_empty());

    assert_eq!(s.engine.set_map(true).unwrap().map, Some(true));
    assert_eq!(tile(3, 4, 2).unwrap().bytes.as_slice(), PNG);
    assert_eq!(*lock(&s.net.asked), ["https://tile.openstreetmap.org/3/4/2.png"]);
    assert!(s.dir.path().join("cache/tiles/osm/3/4/2.tile").is_file());
}

#[test]
fn language_and_theme_are_saved() {
    let s = setup();
    let data = s.dir.path().join("data");
    assert_eq!(s.engine.set_language("fr").unwrap().language, "fr");
    assert_eq!(s.engine.set_theme("dark").unwrap().theme, "dark");
    assert_eq!(s.engine.set_theme("purple").unwrap_err().code, "other");
    let saved = Settings::load(&data);
    assert_eq!((saved.language.as_str(), saved.theme.as_str()), ("fr", "dark"));
}

#[test]
fn archive_folder_rules() {
    let s = setup();
    assert_eq!(s.engine.archive_status().state, "unset");
    let root = if cfg!(windows) { PathBuf::from("C:\\") } else { PathBuf::from("/") };
    assert_eq!(s.engine.set_archive(&root).unwrap_err().code, "driveRoot");
    let folder = s.dir.path().join("Foto");
    let status = s.engine.set_archive(&folder).unwrap();
    assert_eq!((status.state, status.files), ("ready", Some(0)));
    assert!(status.free.is_some());
    assert!(folder.join(photocoop_core::archive::MARKER).is_file());
    assert_eq!(Settings::load(&s.dir.path().join("data")).archive, Some(folder.clone()));
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(s.engine.archive_status().state, "missing");
}

#[test]
fn the_archive_is_found_again_when_its_disk_is_back() {
    let s = setup();
    assert_eq!(s.engine.find_archive().unwrap().state, "unset");
    let (root, away) = (s.dir.path().join("Foto"), s.dir.path().join("Away"));
    s.engine.set_archive(&root).unwrap();
    let source = phone();
    open_mock(&s, source.clone());
    copy(&s, vec![0, 2], DestRequest::Archive { split_by_date: true, folder: None });

    // Without the disk nothing tells what was copied. A folder of the same name on another disk
    // is not the archive, and nothing is written there.
    fs::rename(&root, &away).unwrap();
    assert_eq!(s.engine.find_archive().unwrap().state, "missing");
    open_mock(&s, source);
    assert!(s.engine.items().unwrap().iter().all(|i| i.archived.is_none()));
    fs::create_dir(&root).unwrap();
    assert_eq!(s.engine.find_archive().unwrap().state, "missing");
    assert_eq!(s.engine.open_archive().unwrap_err().code, "archiveMissing");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

    // The disk is back: the photos of the phone already copied are marked by themselves.
    fs::remove_dir(&root).unwrap();
    fs::rename(&away, &root).unwrap();
    let status = s.engine.find_archive().unwrap();
    assert_eq!((status.state, status.files), ("ready", Some(2)));
    s.events.wait(|e| matches!(e, Event::ItemsChanged { .. }));
    assert_eq!(s.engine.items().unwrap().iter().filter(|i| i.archived.is_some()).count(), 2);
}

#[test]
fn events_are_camel_case_json() {
    let event = Event::ListingProgress {
        session: 1,
        found: 2,
        by_origin: [1, 0, 1, 0],
        step: Some(ListingStep { place: 2, folder: 1, done: 3, total: 4 }),
        listed: false,
    };
    assert_eq!(
        serde_json::to_string(&event).unwrap(),
        r#"{"type":"listingProgress","session":1,"found":2,"byOrigin":[1,0,1,0],"step":{"place":2,"folder":1,"done":3,"total":4},"listed":false}"#
    );
    let dest: DestRequest = serde_json::from_str(r#"{"kind":"archive","splitByDate":false}"#).unwrap();
    assert_eq!(dest, DestRequest::Archive { split_by_date: false, folder: None });
}

#[test]
fn frees_space_on_the_phone_only_for_what_the_archive_has() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone();
    let session = open_mock(&s, source.clone());
    let keep_none = FreeRequest { keep_days: 0, whatsapp: false };
    // Nothing is in the archive yet.
    let plan = s.engine.plan_free(keep_none).unwrap();
    assert_eq!((plan.files, plan.not_archived.files), (0, 3));

    let summary = copy(&s, vec![0, 1, 2], DestRequest::Archive { split_by_date: true, folder: None });
    assert_eq!(summary.copied, 3);
    let plan = s.engine.plan_free(keep_none).unwrap();
    assert_eq!((plan.files, plan.bytes), (2, 24));
    assert_eq!(plan.whatsapp, Count { files: 1, bytes: 8 });
    assert_eq!(plan.months, [FreeMonth { month: Some("2026-11".into()), files: 2, bytes: 24 }]);
    // Keeping a hundred years keeps everything.
    let plan = s.engine.plan_free(FreeRequest { keep_days: 36_500, whatsapp: true }).unwrap();
    assert_eq!((plan.files, plan.recent.files), (0, 3));

    let (gallery, _) = open_gallery(&s);
    let freed = || {
        let id = s.engine.items_of(gallery).unwrap()[0].id;
        s.engine.details(gallery, id).unwrap().freed
    };
    assert!(!freed());
    s.engine.start_free(FreeRequest { keep_days: 0, whatsapp: true }, "it").unwrap();
    // The phone's list loses them first.
    s.events.wait(|e| matches!(e, Event::ItemsChanged { session: id } if *id == session));
    let done = match s.events.wait(|e| matches!(e, Event::FreeDone { .. } | Event::FreeFailed { .. })) {
        Event::FreeDone { summary } => summary,
        other => panic!("{other:?}"),
    };
    assert_eq!((done.deleted, done.bytes, done.left, done.stopped.clone()), (3, 32, 0, None));
    assert!(done.kept.is_empty());
    assert_eq!(source.deleted().len(), 3);
    assert_eq!(source.writers(), (false, 1));
    // The log, in the language of the window.
    let log = std::path::PathBuf::from(&done.log);
    assert!(log.starts_with(s.dir.path().join("data").join("logs")));
    assert!(log.file_name().unwrap().to_string_lossy().ends_with(" spazio liberato.txt"));
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(text.matches("CANCELLATO\t").count(), 3, "{text}");
    assert!(text.contains("Cancellati dal telefono: 3 (0,0 MB)"), "{text}");
    assert_eq!(s.engine.free_log(), Some(log));
    // The phone's list no longer has them; the archive still does.
    assert!(s.engine.items().unwrap().is_empty());
    assert_eq!(fs::read(s.dir.path().join("Foto/2026/11/IMG_20261129_135259.jpg")).unwrap(), b"camera photo");
    // The gallery knows that they may be the only ones left.
    assert!(freed());
}

/// Deletes files from the phone and waits for the end.
fn delete_from_phone(s: &Setup, session: u64, ids: &[u32], lost: &[u32]) -> FreeReport {
    s.engine.start_delete(session, ids, lost, "it").unwrap();
    match s.events.wait(|e| matches!(e, Event::FreeDone { .. } | Event::FreeFailed { .. })) {
        Event::FreeDone { summary } => summary,
        other => panic!("{other:?}"),
    }
}

/// The id of the photo of the camera that `copy` puts in `2026/11`.
fn camera_photo(s: &Setup) -> u32 {
    s.engine.items().unwrap().iter().find(|i| i.name == "IMG_20261129_135259.jpg").unwrap().id
}

#[test]
fn deletes_from_the_phone_the_files_chosen_even_if_not_copied() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone();
    let session = open_mock(&s, source.clone());
    let (copied, items) = (camera_photo(&s), s.engine.items().unwrap());
    let other = items.iter().map(|i| i.id).find(|&id| id != copied).unwrap();
    copy(&s, vec![copied], DestRequest::Archive { split_by_date: true, folder: None });
    let info = s.engine.plan_delete(session, &[copied, other]).unwrap();
    let size = |id| items.iter().find(|i| i.id == id).unwrap().size;
    assert_eq!((info.files, info.bytes), (2, size(copied) + size(other)));
    assert_eq!(info.lost, [other]);
    // Without saying which ones are lost, nothing goes.
    let err = s.engine.start_delete(session, &[copied, other], &[], "it").unwrap_err();
    assert_eq!(err.code, "copyGone");
    assert!(source.deleted().is_empty() && !s.engine.is_busy());

    let done = delete_from_phone(&s, session, &[other], &[other]);
    assert_eq!((done.deleted, done.left, done.kept.len(), done.stopped.clone()), (1, 0, 0, None));
    // The space freed is that of the file that went.
    assert_eq!(done.bytes, size(other));
    // The others keep their ids, and nothing else went.
    let left: Vec<u32> = items.iter().map(|i| i.id).filter(|&id| id != other).collect();
    assert_eq!(s.engine.items().unwrap().iter().map(|i| i.id).collect::<Vec<_>>(), left);
    assert_eq!(source.deleted().len(), 1);
    let again = delete_from_phone(&s, session, &[copied], &[]);
    assert_eq!(again.deleted, 1);
    assert_eq!(source.writers(), (false, 2));
    // The copy in the archive stays.
    assert_eq!(fs::read(s.dir.path().join("Foto/2026/11/IMG_20261129_135259.jpg")).unwrap(), b"camera photo");
    // One log for the day, that tells which one had no copy.
    assert_eq!(done.log, again.log);
    assert!(done.log.ends_with(" eliminate dal telefono.txt"), "{}", done.log);
    let text = fs::read_to_string(&done.log).unwrap();
    assert_eq!(text.matches("CANCELLATO\t").count(), 2, "{text}");
    assert_eq!(text.matches("PhotoCoop: ").count(), 1, "{text}");
    assert_eq!(text.matches("non era nell'archivio").count(), 1, "{text}");
    assert_eq!(text.matches("la copia è nell'archivio in 2026\\11\\").count(), 1, "{text}");
    // Already gone, or of another source.
    assert_eq!(s.engine.plan_delete(session, &[copied]).unwrap_err().code, "notFound");
    assert_eq!(s.engine.plan_delete(session + 1, &left).unwrap_err().code, "noSession");
}

/// Someone may want to clean the phone before choosing an archive, or without ever having one.
#[test]
fn deletes_from_the_phone_with_no_archive_chosen() {
    let s = setup();
    let source = phone();
    let session = open_mock(&s, source.clone());
    let items = s.engine.items().unwrap();
    let ids: Vec<u32> = items.iter().take(2).map(|i| i.id).collect();
    let info = s.engine.plan_delete(session, &ids).unwrap();
    assert_eq!((info.files, info.archive), (2, "unset"));
    assert_eq!(info.lost, ids);
    // Not without having been told that they are lost.
    assert_eq!(s.engine.start_delete(session, &ids, &ids[..1], "it").unwrap_err().code, "copyGone");
    assert!(source.deleted().is_empty() && !s.engine.is_busy());

    let done = delete_from_phone(&s, session, &ids, &ids);
    assert_eq!((done.deleted, done.left, done.kept.len(), done.stopped.clone()), (2, 0, 0, None));
    assert_eq!(done.archive, "");
    assert_eq!(source.deleted().len(), 2);
    let left: Vec<u32> = items.iter().map(|i| i.id).filter(|id| !ids.contains(id)).collect();
    assert_eq!(s.engine.items().unwrap().iter().map(|i| i.id).collect::<Vec<_>>(), left);
    let text = fs::read_to_string(&done.log).unwrap();
    assert_eq!(text.matches("non era nell'archivio").count(), 2, "{text}");
    // Still none chosen, and freeing space still needs one.
    assert_eq!(s.engine.archive_status().state, "unset");
    let err = s.engine.start_free(FreeRequest { keep_days: 0, whatsapp: true }, "it").unwrap_err();
    assert_eq!(err.code, "noArchive");
}

#[test]
fn deletes_from_the_phone_while_the_disk_of_the_archive_is_away() {
    let s = setup();
    let (root, away) = (s.dir.path().join("Foto"), s.dir.path().join("Away"));
    s.engine.set_archive(&root).unwrap();
    let source = phone();
    let session = open_mock(&s, source.clone());
    let copied = camera_photo(&s);
    copy(&s, vec![copied], DestRequest::Archive { split_by_date: true, folder: None });
    let info = s.engine.plan_delete(session, &[copied]).unwrap();
    assert_eq!((info.archive, info.lost.len()), ("ready", 0));
    // The disk goes away after the question: its copy cannot be checked, so it is asked again.
    fs::rename(&root, &away).unwrap();
    assert_eq!(s.engine.start_delete(session, &[copied], &[], "it").unwrap_err().code, "copyGone");
    assert!(source.deleted().is_empty());
    let info = s.engine.plan_delete(session, &[copied]).unwrap();
    assert_eq!((info.archive, info.lost), ("missing", vec![copied]));

    let done = delete_from_phone(&s, session, &[copied], &[copied]);
    assert_eq!((done.deleted, done.kept.len(), done.stopped.clone()), (1, 0, None));
    // The log does not say that there was no copy: nobody could look.
    let text = fs::read_to_string(&done.log).unwrap();
    assert_eq!(text.matches("l'archivio non era collegato").count(), 1, "{text}");
    assert!(!text.contains("non era nell'archivio"), "{text}");
    assert!(!root.exists());
    fs::rename(&away, &root).unwrap();
    assert_eq!(fs::read(root.join("2026/11/IMG_20261129_135259.jpg")).unwrap(), b"camera photo");
}

/// A phone asked for a file just deleted may stop answering.
#[test]
fn a_file_being_deleted_is_not_asked_for() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone();
    let session = open_mock(&s, source.clone());
    let id = camera_photo(&s);
    let path = "DCIM/Camera/IMG_20261129_135259.jpg";
    // The phone goes away for a while: the deletion lasts.
    source.add_fault(Fault::Delete { path: path.into(), kind: ErrorKind::Disconnected });
    source.fail_reconnects(2);
    source.slow_reconnects(Duration::from_millis(150));
    s.engine.start_delete(session, &[id], &[id], "it").unwrap();
    s.events.wait(|e| matches!(e, Event::FreeWaiting { .. }));
    let (tx, rx) = mpsc::channel();
    s.engine.thumbnail(session, id, Box::new(move |image| tx.send(image.is_none()).unwrap()));
    let code = |e: Option<UiError>| e.map(|e| e.code.to_string());
    thread::scope(|scope| {
        let preview = scope.spawn(|| code(s.engine.preview(session, id).err()));
        let details = scope.spawn(|| code(s.engine.details(session, id).err()));
        match s.events.wait(|e| matches!(e, Event::FreeDone { .. })) {
            Event::FreeDone { summary } => assert_eq!(summary.deleted, 1),
            other => panic!("{other:?}"),
        }
        assert_eq!(preview.join().unwrap().as_deref(), Some("notFound"));
        assert_eq!(details.join().unwrap().as_deref(), Some("notFound"));
    });
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    assert!(!source.opened().iter().any(|p| p == path), "{:?}", source.opened());
}

#[test]
fn a_copy_gone_after_the_question_stops_the_deletion() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone();
    let session = open_mock(&s, source.clone());
    let copied = camera_photo(&s);
    copy(&s, vec![copied], DestRequest::Archive { split_by_date: true, folder: None });
    assert!(s.engine.plan_delete(session, &[copied]).unwrap().lost.is_empty());
    fs::remove_file(s.dir.path().join("Foto/2026/11/IMG_20261129_135259.jpg")).unwrap();
    assert_eq!(s.engine.start_delete(session, &[copied], &[], "it").unwrap_err().code, "copyGone");
    assert!(source.deleted().is_empty());
    assert_eq!(s.engine.plan_delete(session, &[copied]).unwrap().lost, [copied]);
}

#[test]
fn freeing_space_needs_a_phone() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let folder = s.dir.path().join("photos");
    fs::create_dir_all(&folder).unwrap();
    s.engine.open_folder(&folder).unwrap();
    s.events.wait(|e| matches!(e, Event::ListingDone { .. }));
    let err = s.engine.plan_free(FreeRequest { keep_days: 0, whatsapp: true }).unwrap_err();
    assert_eq!(err.code, "noPhone");
    let err = s.engine.start_free(FreeRequest { keep_days: 0, whatsapp: true }, "en").unwrap_err();
    assert_eq!(err.code, "noPhone");
    let session = s.engine.session().unwrap().generation();
    assert_eq!(s.engine.plan_delete(session, &[0]).unwrap_err().code, "noPhone");
    assert_eq!(s.engine.start_delete(session, &[0], &[0], "en").unwrap_err().code, "noPhone");
}

/// An archive with `files`, open in the gallery and checked, and the model of the search.
fn archive_to_search(s: &Setup, files: &[(&str, &str)]) -> PathBuf {
    fs::create_dir_all(s.dir.path().join("cache/search/model")).unwrap();
    fs::write(s.dir.path().join("cache/search/model/weights"), WEIGHTS).unwrap();
    archive_with(s, files)
}

/// An archive with these files, open. The model is not there.
fn archive_with(s: &Setup, files: &[(&str, &str)]) -> PathBuf {
    let root = s.dir.path().join("Foto");
    s.engine.set_archive(&root).unwrap();
    for (path, content) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    open_gallery(s);
    root
}

/// Waits for the reading to be in this state, as the window hears it.
fn search_is(s: &Setup, state: &str) -> SearchStatus {
    let event = s.events.wait(|e| matches!(e, Event::SearchProgress { status } if status.state == state));
    let Event::SearchProgress { status } = event else { unreachable!() };
    status
}

fn looked(s: &Setup) -> Vec<String> {
    lock(&s.eyes.looked).clone()
}

#[test]
fn the_search_looks_at_each_photo_once_the_newest_first() {
    let s = setup();
    let root = archive_to_search(
        &s,
        &[
            ("2026/01/IMG_20260110_101010.jpg", "january"),
            ("2026/03/IMG_20260310_101010.jpg", "march"),
            ("Mare/IMG_20260310_101010.jpg", "march"),
            ("2026/02/VID_20260210_101010.mp4", "february"),
            ("2026/02/IMG_20260211_101010.jpg", "damaged"),
        ],
    );
    assert_eq!(s.engine.search_status().state, "off");
    assert!(looked(&s).is_empty());
    assert!(s.engine.set_search(true).unwrap().search);
    let done = search_is(&s, "done");
    assert_eq!(looked(&s), ["march", "february", "january"]);
    assert_eq!((done.seen, done.total, done.without), (3, 4, 1));
    assert!(done.bytes > 7, "{done:?}");
    assert_eq!(s.engine.search_status(), done);

    // Moved: known by its content. Copied from the phone: looked at after the copy.
    let gallery = s.engine.open_archive().unwrap().session;
    let id = |name: &str| s.engine.items_of(gallery).unwrap().iter().find(|i| i.name == name).unwrap().id;
    s.engine.move_to_folder(gallery, &[id("IMG_20260110_101010.jpg")], Some("Neve")).unwrap();
    assert!(root.join("Neve/IMG_20260110_101010.jpg").is_file());
    open_mock(&s, phone());
    copy(&s, vec![0], DestRequest::Archive { split_by_date: true, folder: None });
    // It may be looked at before the copy tells that it is over: its event is gone by then.
    let deadline = Instant::now() + Duration::from_secs(10);
    while (s.engine.search_status().state, s.engine.search_status().seen) != ("done", 4) {
        assert!(Instant::now() < deadline, "{:?}", s.engine.search_status());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(looked(&s)[3..], ["received"]);

    // Started again: only the damaged file is tried, and the model is not loaded for it.
    let Setup { dir, engine, .. } = s;
    drop(engine);
    let s = setup_in(dir);
    // Without waiting for the check of the archive: the reading may be done before it.
    s.engine.open_archive().unwrap();
    let done = search_is(&s, "done");
    assert_eq!((done.seen, done.total, done.without), (4, 5, 1));
    assert_eq!((looked(&s).len(), s.eyes.loaded.load(Ordering::Relaxed)), (0, 0));
}

#[test]
fn the_search_waits_when_asked_during_a_copy_and_on_battery() {
    let s = setup();
    let files: Vec<(String, String)> = (10..40)
        .map(|i| (format!("IMG_202601{:02}_1010{i}.jpg", i % 28 + 1), format!("photo {i}")))
        .collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    archive_to_search(&s, &files);
    let source = phone();
    open_mock(&s, source);

    // The photo being looked at is finished, the next ones wait.
    s.eyes.held.store(true, Ordering::Relaxed);
    s.engine.set_search(true).unwrap();
    assert_eq!(search_is(&s, "reading").total, 30);
    assert!(s.engine.pause_search(true).unwrap().search_paused);
    s.eyes.held.store(false, Ordering::Relaxed);
    let paused = search_is(&s, "paused");
    assert_eq!((paused.seen, paused.total), (looked(&s).len(), 30));
    assert!(paused.seen <= 1, "{paused:?}");

    // Paused also the next time the app starts.
    let Setup { dir, engine, .. } = s;
    drop(engine);
    let s = setup_in(dir);
    s.eyes.battery.store(true, Ordering::Relaxed);
    open_gallery(&s);
    assert_eq!(search_is(&s, "paused").seen, paused.seen);
    s.engine.pause_search(false).unwrap();
    search_is(&s, "battery");
    assert!(looked(&s).is_empty());

    // Plugged in again.
    s.eyes.battery.store(false, Ordering::Relaxed);
    s.eyes.held.store(true, Ordering::Relaxed);
    s.engine.inner.search.wake();
    search_is(&s, "reading");
    let source = phone();
    open_mock(&s, source.clone());
    source.add_fault(Fault::Unplug { path: format!("{CAMERA}/IMG_20261129_135259.jpg"), after: 3 });
    source.fail_reconnects(u32::MAX);
    s.engine.start_copy(vec![2], DestRequest::Archive { split_by_date: true, folder: None }).unwrap();
    s.eyes.held.store(false, Ordering::Relaxed);
    let busy = search_is(&s, "busy");
    assert!(busy.seen < 30);
    let before = looked(&s).len();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(looked(&s).len(), before);
    s.engine.cancel_copy();
    assert_eq!(search_is(&s, "done").seen, 30);
}

#[test]
fn the_search_is_removed_without_touching_the_photos() {
    let s = setup();
    let root = archive_to_search(&s, &[("IMG_20260110_101010.jpg", "january")]);
    s.engine.set_search(true).unwrap();
    search_is(&s, "done");
    // Emptying the cache does not lose what was seen, nor does turning the search off.
    s.engine.clear_cache();
    s.engine.set_search(false).unwrap();
    assert!(search_is(&s, "off").bytes > 0);
    s.engine.set_search(true).unwrap();
    assert_eq!(search_is(&s, "done").seen, 1);
    assert_eq!(looked(&s).len(), 1);

    assert!(!s.engine.remove_search().unwrap().search);
    let status = s.engine.search_status();
    assert_eq!((status.state, status.bytes), ("off", 0));
    assert_eq!(walk_files(&s.dir.path().join("cache/search")), Vec::<PathBuf>::new());
    assert!(root.join("IMG_20260110_101010.jpg").is_file());
    // On again: the model is downloaded again, and the photo looked at again.
    assert!(s.hub.asked().is_empty());
    s.engine.set_search(true).unwrap();
    assert_eq!(search_is(&s, "done").seen, 1);
    assert_eq!((s.hub.asked().len(), looked(&s).len()), (1, 2));
}

#[test]
fn the_model_is_downloaded_once_and_only_when_the_search_is_on() {
    let s = setup();
    archive_with(&s, &[("IMG_20260110_101010.jpg", "january")]);
    let status = s.engine.search_status();
    assert_eq!((status.state, status.missing, status.model), ("off", 7, 7));
    assert!(s.hub.asked().is_empty());

    // The network goes away: it says so, and goes on from there when it is asked to.
    *lock(&s.hub.next) = [Does::Send(3)].into_iter().chain([Does::Refuse; 5]).collect();
    s.engine.set_search(true).unwrap();
    assert_eq!(search_is(&s, "downloading").missing, 7);
    let stopped = search_is(&s, "noModel");
    assert_eq!((stopped.missing, stopped.error.unwrap().code), (4, "network"));
    s.engine.set_search(true).unwrap();
    let done = search_is(&s, "done");
    assert_eq!((done.missing, done.seen), (0, 1));
    assert_eq!(s.hub.asked()[5..], [3, 3]);

    // The next time the app starts it is there.
    let Setup { dir, engine, .. } = s;
    drop(engine);
    let s = setup_in(dir);
    open_gallery(&s);
    search_is(&s, "done");
    assert!(s.hub.asked().is_empty());
}

#[test]
fn a_download_the_network_keeps_waiting_stops_at_once() {
    let s = setup();
    archive_with(&s, &[("IMG_20260110_101010.jpg", "january")]);
    let (asked, asks) = mpsc::channel();
    let (answer, answers) = mpsc::channel::<()>();
    *lock(&s.hub.at) = Some(Box::new(move || {
        asked.send(()).unwrap();
        let _ = answers.recv_timeout(Duration::from_secs(10));
    }));
    s.engine.set_search(true).unwrap();
    asks.recv_timeout(Duration::from_secs(10)).unwrap();
    s.engine.set_search(false).unwrap();
    search_is(&s, "off");
    s.engine.remove_search().unwrap();
    // The network answers now: nobody wants it any more.
    answer.send(()).unwrap();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(walk_files(&s.dir.path().join("cache/search")), Vec::<PathBuf>::new());
}

#[test]
fn a_description_finds_the_photos_that_show_it() {
    let s = setup();
    let others: Vec<(String, String)> =
        (10..30).map(|i| (format!("IMG_202601{i}_101010.jpg"), format!("house {i}"))).collect();
    let mut files: Vec<(&str, &str)> = others.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    files.extend([
        ("IMG_20260301_101010.jpg", "a dog by the sea"),
        ("Mare/IMG_20260301_101010.jpg", "a dog by the sea"),
        ("IMG_20260302_101010.jpg", "the sea"),
        ("IMG_20260303_101010.jpg", "damaged"),
    ]);
    archive_to_search(&s, &files);
    s.engine.set_search(true).unwrap();
    assert_eq!(search_is(&s, "done").seen, 22);
    let gallery = s.engine.open_archive().unwrap().session;
    let find = |text: &str| {
        let found = s.engine.find(gallery, text).unwrap();
        let items = s.engine.items_of(gallery).unwrap();
        // All those looked at are told, copies too.
        assert_eq!(found.ids.len(), if text.trim().is_empty() { 0 } else { 23 });
        let clear: Vec<&str> = found.ids[..found.clear]
            .iter()
            .map(|id| items.iter().find(|i| i.id == *id).unwrap().name.as_str())
            .collect();
        clear.join(" ").replace("IMG_202603", "").replace("_101010.jpg", "")
    };
    assert_eq!(find(" sea "), "02 01 01");
    assert_eq!(find("a dog in the sea"), "01 01");
    assert_eq!(find("snow"), "");
    assert_eq!(find("  "), "");
    assert_eq!(s.eyes.minds.load(Ordering::Relaxed), 1);
    // Its program was ended: another one is started.
    s.eyes.stopped.store(true, Ordering::Relaxed);
    assert_eq!(find("dog"), "01 01");
    assert_eq!(s.eyes.minds.load(Ordering::Relaxed), 2);

    // Off, it does not open the files of the model.
    s.engine.set_search(false).unwrap();
    assert!(s.engine.find(gallery, "sea").is_err());
    assert_eq!(s.eyes.minds.load(Ordering::Relaxed), 2);
    assert_eq!(s.engine.find(gallery + 7, "sea").unwrap_err().code, "noSession");
}

#[test]
fn the_search_tells_what_went_wrong_and_tries_again_when_asked() {
    let s = setup();
    let root = archive_to_search(&s, &[("IMG_20260110_101010.jpg", "january")]);
    s.eyes.broken.store(true, Ordering::Relaxed);
    s.engine.set_search(true).unwrap();
    let failed = search_is(&s, "failed");
    assert_eq!((failed.seen, failed.error.unwrap().detail.as_str()), (0, "broken"));
    s.eyes.broken.store(false, Ordering::Relaxed);
    // The disk of the archive is away: the photo is not taken for a damaged one.
    let away = s.dir.path().join("away");
    fs::rename(&root, &away).unwrap();
    s.engine.set_search(true).unwrap();
    search_is(&s, "waiting");
    fs::rename(&away, &root).unwrap();
    s.engine.set_search(true).unwrap();
    let done = search_is(&s, "done");
    assert_eq!((done.seen, done.without), (1, 0));
}
