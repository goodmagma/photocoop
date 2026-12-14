//! Listing the photos of a source, with what the gallery needs to group them by period
//! before any file is read: where each comes from and a first date.

use crate::dating::{self, Taken};
use crate::scan::{ANDROID_FOLDERS, MediaKind, Origin, ScanRules, media_kind};
use crate::source::{ErrorKind, ListProgress, Source, SourceEntry, SourceError};
use crate::walk::WalkStats;

/// What to list on a phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhoneOptions {
    /// Include the WhatsApp folders.
    pub whatsapp: bool,
    /// Include the WhatsApp `Sent` folders (recompressed copies of the photos sent).
    pub whatsapp_sent: bool,
}

impl Default for PhoneOptions {
    fn default() -> Self {
        PhoneOptions { whatsapp: true, whatsapp_sent: false }
    }
}

/// A photo or video found on a source.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub entry: SourceEntry,
    pub origin: Origin,
    pub kind: MediaKind,
    /// A first date, from the file name or the modification time. The import reads the
    /// metadata and may find a better one.
    pub taken: Option<Taken>,
}

fn listed(source: &dyn Source, entry: SourceEntry, origin: Origin) -> Listed {
    let name = entry.name();
    Listed {
        kind: media_kind(name).unwrap_or(MediaKind::Photo),
        taken: dating::taken(name, None, entry.modified, source.clock()),
        origin,
        entry,
    }
}

/// Lists the photos and videos of a phone, from the usual Android folders. Folders the phone
/// does not have are skipped. `progress` is told how far the phone is, and can stop it.
pub fn list_phone(
    source: &dyn Source,
    options: &PhoneOptions,
    progress: &ListProgress<'_>,
    visit: &mut dyn FnMut(Listed),
) -> Result<WalkStats, SourceError> {
    let rules = ScanRules { whatsapp_sent: options.whatsapp_sent, ..ScanRules::default() };
    let mut stats = WalkStats::default();
    for preset in ANDROID_FOLDERS {
        if preset.origin == Origin::WhatsApp && !options.whatsapp {
            continue;
        }
        match source
            .walk_slowly(preset.path, &rules, progress, &mut |e| visit(listed(source, e, preset.origin)))
        {
            Ok(found) => stats.merge(found),
            Err(err) if err.kind == ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(stats)
}

/// Lists the photos and videos of a folder, subfolders included.
pub fn list_folder(source: &dyn Source, visit: &mut dyn FnMut(Listed)) -> Result<WalkStats, SourceError> {
    source.walk("", &ScanRules::folder(), &mut |e| {
        let origin = Origin::of_path(&e.path);
        visit(listed(source, e, origin))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::DateTime;
    use crate::dating::DateSource;
    use crate::mock::MockSource;

    const WA: &str = "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images";

    fn phone() -> MockSource {
        MockSource::new("mock:phone", "Mock phone")
            .with_file("DCIM/Camera/IMG_20261127_201003.jpg", "a", None)
            .with_file(
                "DCIM/Camera/clip.mp4",
                "b",
                Some(DateTime::new(2026, 5, 1, 8, 0, 0).unwrap().seconds()),
            )
            .with_file(&format!("{WA}/IMG-20261125-WA0001.jpg"), "c", None)
            .with_file(&format!("{WA}/Private/.nomedia"), "", None)
            .with_file(&format!("{WA}/Private/IMG-20261126-WA0002.jpg"), "d", None)
            .with_file(&format!("{WA}/Sent/.nomedia"), "", None)
            .with_file(&format!("{WA}/Sent/IMG-20261126-WA0003.jpg"), "e", None)
            .with_file("Download/other.jpg", "f", None)
    }

    fn names(source: &MockSource, options: PhoneOptions) -> Vec<String> {
        let mut out = Vec::new();
        list_phone(source, &options, &|_, _, _| true, &mut |l| out.push(l.entry.name().to_string())).unwrap();
        out
    }

    #[test]
    fn lists_camera_and_received_whatsapp_photos() {
        let source = phone();
        let mut found = Vec::new();
        list_phone(&source, &PhoneOptions::default(), &|_, _, _| true, &mut |l| found.push(l)).unwrap();
        let summary: Vec<_> = found.iter().map(|l| (l.entry.name(), l.origin, l.kind)).collect();
        assert_eq!(
            summary,
            [
                ("IMG_20261127_201003.jpg", Origin::Camera, MediaKind::Photo),
                ("clip.mp4", Origin::Camera, MediaKind::Video),
                ("IMG-20261125-WA0001.jpg", Origin::WhatsApp, MediaKind::Photo),
                ("IMG-20261126-WA0002.jpg", Origin::WhatsApp, MediaKind::Photo),
            ]
        );
        assert_eq!(found[0].taken.unwrap().source, DateSource::FileName);
        assert_eq!(found[1].taken.unwrap().local, DateTime::new(2026, 5, 1, 8, 0, 0).unwrap());
    }

    #[test]
    fn the_progress_can_stop_the_listing() {
        let source = phone();
        let mut found = 0;
        let progress = |path: &str, _: usize, _: usize| path == "DCIM/Camera";
        let err = list_phone(&source, &PhoneOptions::default(), &progress, &mut |_| found += 1).unwrap_err();
        assert_eq!((err.kind, found), (ErrorKind::Cancelled, 2));
    }

    #[test]
    fn whatsapp_options() {
        let source = phone();
        let none = names(&source, PhoneOptions { whatsapp: false, whatsapp_sent: true });
        assert_eq!(none, ["IMG_20261127_201003.jpg", "clip.mp4"]);
        let sent = names(&source, PhoneOptions { whatsapp: true, whatsapp_sent: true });
        assert!(sent.contains(&"IMG-20261126-WA0003.jpg".to_string()));
    }

    #[test]
    fn lists_a_folder_with_origins_from_paths() {
        let source = phone();
        let mut found = Vec::new();
        list_folder(&source, &mut |l| found.push((l.entry.name().to_string(), l.origin))).unwrap();
        assert!(found.contains(&("other.jpg".to_string(), Origin::Other)));
        assert!(found.contains(&("IMG-20261125-WA0001.jpg".to_string(), Origin::WhatsApp)));
    }
}
