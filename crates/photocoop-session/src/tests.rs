use std::fs;
use std::sync::Condvar;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use photocoop_core::Source;
use photocoop_core::mock::{Fault, MockSource};

use super::*;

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
    dir: tempfile::TempDir,
    engine: Engine,
    events: Arc<Events>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::default());
    let sink = events.clone();
    let engine = Engine::new(
        dir.path().join("data"),
        Arc::new(move |event| {
            lock(&sink.list).push(event);
            sink.added.notify_all();
        }),
    );
    Setup { dir, engine, events }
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

    let archive = DestRequest::Archive { split_by_date: true };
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
    copy(&s, vec![0, 1, 2], DestRequest::Archive { split_by_date: false });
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
        s.engine.plan_copy(&[0], &DestRequest::Archive { split_by_date: true }).unwrap_err().code,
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

#[test]
fn a_copy_waits_for_the_phone_and_can_be_cancelled() {
    let s = setup();
    s.engine.set_archive(&s.dir.path().join("Foto")).unwrap();
    let source = phone();
    open_mock(&s, source.clone());
    source.add_fault(Fault::Unplug { path: format!("{CAMERA}/IMG_20261129_135259.jpg"), after: 3 });
    source.fail_reconnects(u32::MAX);

    s.engine.start_copy(vec![2], DestRequest::Archive { split_by_date: true }).unwrap();
    let file = s.events.wait(|e| matches!(e, Event::CopyFile { .. }));
    assert!(matches!(file, Event::CopyFile { index: 0, total: 1, id: Some(2), .. }));
    let waiting = s.events.wait(|e| matches!(e, Event::CopyWaiting { .. }));
    assert!(matches!(waiting, Event::CopyWaiting { error } if error.code == "phoneGone"));
    assert_eq!(
        s.engine.start_copy(vec![0], DestRequest::Archive { split_by_date: true }).unwrap_err().code,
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
    let summary = copy(&s, vec![2], DestRequest::Archive { split_by_date: true });
    assert_eq!(summary.copied, 1);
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
fn events_are_camel_case_json() {
    let event = Event::ListingProgress {
        session: 1,
        found: 2,
        by_origin: [1, 0, 1, 0],
        folder_done: 3,
        folder_total: 4,
    };
    assert_eq!(
        serde_json::to_string(&event).unwrap(),
        r#"{"type":"listingProgress","session":1,"found":2,"byOrigin":[1,0,1,0],"folderDone":3,"folderTotal":4}"#
    );
    let dest: DestRequest = serde_json::from_str(r#"{"kind":"archive","splitByDate":false}"#).unwrap();
    assert_eq!(dest, DestRequest::Archive { split_by_date: false });
}
