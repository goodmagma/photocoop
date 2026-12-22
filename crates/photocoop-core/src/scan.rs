//! Which folders and files to look at.
//!
//! Android keeps photos in a few well-known folders (the camera, screenshots, WhatsApp). It
//! also keeps files that must not be imported: hidden folders and files (thumbnail caches,
//! photos in the trash, files still being written), folders marked with `.nomedia`, and
//! WhatsApp statuses.
//!
//! WhatsApp needs two exceptions. Its `Private` folders hold the photos received while
//! "media visibility" is off, most of them on many phones: they are imported despite their
//! `.nomedia`. Its `Sent` folders hold recompressed copies of photos the user sent: they are
//! left out unless asked for.

/// Where a file comes from, for filtering in the gallery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    Camera,
    WhatsApp,
    Screenshot,
    Other,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Camera => "camera",
            Origin::WhatsApp => "whatsapp",
            Origin::Screenshot => "screenshot",
            Origin::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Origin> {
        [Origin::Camera, Origin::WhatsApp, Origin::Screenshot, Origin::Other]
            .into_iter()
            .find(|o| o.as_str() == s)
    }

    /// The origin of a file from its path on a phone: the preset folder it is in, or a guess
    /// from its name.
    pub fn of_path(path: &str) -> Origin {
        ANDROID_FOLDERS
            .iter()
            .find(|p| path.strip_prefix(p.path).is_some_and(|rest| rest.starts_with('/')))
            .map(|p| p.origin)
            .unwrap_or_else(|| Origin::guess(path.rsplit('/').next().unwrap_or(path)))
    }

    /// The origin of the files of a folder of a phone, one of the preset folders or inside one.
    pub fn of_folder(path: &str) -> Origin {
        Origin::of_path(&format!("{path}/"))
    }

    /// A guess from the file name alone, for files whose folder is not known.
    pub fn guess(file_name: &str) -> Origin {
        let lower = file_name.to_ascii_lowercase();
        if lower.contains("-wa") || lower.starts_with("whatsapp ") {
            Origin::WhatsApp
        } else if lower.starts_with("screenshot") {
            Origin::Screenshot
        } else if is_camera_name(&lower) {
            Origin::Camera
        } else {
            Origin::Other
        }
    }
}

/// How phones and cameras name what they take: the start of the name, in lowercase, and at
/// least how many digits come next.
const CAMERA_NAMES: &[(&str, usize)] = &[
    ("img", 4),
    ("img_", 4),
    ("img_e", 4),
    ("mvimg_", 8),
    ("pxl_", 8),
    ("pano_", 8),
    ("vid", 8),
    ("vid_", 4),
    ("p_", 8),
    ("wp_", 8),
    ("dsc", 4),
    ("dsc_", 4),
    ("dscn", 4),
    ("dscf", 4),
    ("_dsc", 4),
    ("_mg_", 4),
    ("p", 7),
    ("mvi_", 4),
    ("mov_", 4),
    ("mah", 5),
    ("gopr", 4),
    ("gx", 6),
    ("gh", 6),
    ("dji_", 4),
];

/// Whether a file name in lowercase is one that a camera gives: `img_20261127_201003.jpg`,
/// `20261127_201003.jpg`, `dsc01234.jpg`. Cameras do not make PNG or GIF files: an iPhone calls
/// its screenshots `IMG_1234.PNG`.
fn is_camera_name(lower: &str) -> bool {
    if [".png", ".gif", ".webp"].iter().any(|ext| lower.ends_with(ext)) {
        return false;
    }
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let dated = lower.split_once('_').is_some_and(|(day, time)| {
        day.len() == 8
            && digits(day) == 8
            && (day.starts_with("19") || day.starts_with("20"))
            && digits(time) >= 6
    });
    dated
        || CAMERA_NAMES
            .iter()
            .any(|(start, n)| lower.strip_prefix(start).is_some_and(|rest| digits(rest) >= *n))
}

/// A folder to scan on an Android phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderPreset {
    /// Path from the root of the phone's storage.
    pub path: &'static str,
    pub origin: Origin,
}

const fn preset(path: &'static str, origin: Origin) -> FolderPreset {
    FolderPreset { path, origin }
}

/// The folders scanned by default. Missing ones are skipped: each phone has only some of them.
///
/// WhatsApp media sit under `Android/media/com.whatsapp/` since Android 11, under `WhatsApp/`
/// on older phones; WhatsApp Business uses `com.whatsapp.w4b` and `WhatsApp Business`. Each
/// media folder has a `Sent` subfolder with the files the user sent.
pub const ANDROID_FOLDERS: &[FolderPreset] = &[
    preset("DCIM/Camera", Origin::Camera),
    preset("Pictures/Screenshots", Origin::Screenshot),
    preset("DCIM/Screenshots", Origin::Screenshot),
    preset("Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images", Origin::WhatsApp),
    preset("Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Video", Origin::WhatsApp),
    preset("Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Animated Gifs", Origin::WhatsApp),
    preset("WhatsApp/Media/WhatsApp Images", Origin::WhatsApp),
    preset("WhatsApp/Media/WhatsApp Video", Origin::WhatsApp),
    preset("WhatsApp/Media/WhatsApp Animated Gifs", Origin::WhatsApp),
    preset(
        "Android/media/com.whatsapp.w4b/WhatsApp Business/Media/WhatsApp Business Images",
        Origin::WhatsApp,
    ),
    preset(
        "Android/media/com.whatsapp.w4b/WhatsApp Business/Media/WhatsApp Business Video",
        Origin::WhatsApp,
    ),
    preset("WhatsApp Business/Media/WhatsApp Business Images", Origin::WhatsApp),
    preset("WhatsApp Business/Media/WhatsApp Business Video", Origin::WhatsApp),
];

/// Whether a file is a photo or a video, by its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Photo,
    Video,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::Photo => "photo",
            MediaKind::Video => "video",
        }
    }

    pub fn parse(s: &str) -> Option<MediaKind> {
        [MediaKind::Photo, MediaKind::Video].into_iter().find(|k| k.as_str() == s)
    }
}

const PHOTO_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "dng", "avif"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "3gp", "mkv", "webm", "m4v"];

/// The media kind of a file name, `None` for anything that is not a photo or a video.
pub fn media_kind(file_name: &str) -> Option<MediaKind> {
    let (_, ext) = file_name.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    if PHOTO_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Photo)
    } else if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// Why a folder was not scanned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// The folder contains a `.nomedia` file: Android galleries ignore it too.
    NoMedia,
    /// A WhatsApp `.Statuses` folder: other people's statuses, deleted after 24 hours.
    WhatsAppStatuses,
    /// A hidden folder (its name starts with a dot), e.g. `.thumbnails` or `.trashed`.
    Hidden,
    /// A WhatsApp `Sent` folder: copies of photos the user sent, recompressed by WhatsApp.
    WhatsAppSent,
}

/// The name of the marker file that hides a folder from Android galleries.
pub const NOMEDIA: &str = ".nomedia";

/// Which folders and files a scan includes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanRules {
    /// Scan folders that contain a `.nomedia` file.
    pub include_nomedia_dirs: bool,
    /// Scan WhatsApp `.Statuses` folders.
    pub include_whatsapp_statuses: bool,
    /// Scan hidden folders and list hidden files (names starting with a dot). Off by default:
    /// Android 11+ moves deleted photos to `.trashed-…` files and writes `.pending-…` ones
    /// while saving.
    pub include_hidden: bool,
    /// List only photos and videos (see [`media_kind`]).
    pub media_only: bool,
    /// Scan WhatsApp `Private` folders even though they contain a `.nomedia` file.
    pub whatsapp_private: bool,
    /// Scan WhatsApp `Sent` folders, even though they contain a `.nomedia` file.
    pub whatsapp_sent: bool,
}

impl Default for ScanRules {
    fn default() -> Self {
        ScanRules {
            include_nomedia_dirs: false,
            include_whatsapp_statuses: false,
            include_hidden: false,
            media_only: true,
            whatsapp_private: true,
            whatsapp_sent: false,
        }
    }
}

impl ScanRules {
    /// Lists everything: used to explore a phone.
    pub fn everything() -> Self {
        ScanRules {
            include_nomedia_dirs: true,
            include_whatsapp_statuses: true,
            include_hidden: true,
            media_only: false,
            whatsapp_private: true,
            whatsapp_sent: true,
        }
    }

    /// For a folder on the computer: a folder named `Sent` is not left out.
    pub fn folder() -> Self {
        ScanRules { whatsapp_sent: true, ..ScanRules::default() }
    }

    /// Whether to skip the folder `name`, given whether it contains a `.nomedia` file.
    pub fn skip_dir(&self, name: &str, has_nomedia: bool) -> Option<SkipReason> {
        if name == ".Statuses" {
            return (!self.include_whatsapp_statuses).then_some(SkipReason::WhatsAppStatuses);
        }
        if name.starts_with('.') && !self.include_hidden {
            return Some(SkipReason::Hidden);
        }
        if name == "Sent" {
            return (!self.whatsapp_sent).then_some(SkipReason::WhatsAppSent);
        }
        if name == "Private" && self.whatsapp_private {
            return None;
        }
        if has_nomedia && !self.include_nomedia_dirs {
            return Some(SkipReason::NoMedia);
        }
        None
    }

    /// Whether to list the file `name`.
    pub fn include_file(&self, name: &str) -> bool {
        if name.starts_with('.') && !self.include_hidden {
            return false;
        }
        !self.media_only || media_kind(name).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert_eq!(Origin::guess("IMG-20261125-WA0001.jpg"), Origin::WhatsApp);
        assert_eq!(Origin::guess("WhatsApp Image 2026-11-27 at 20.10.03.jpeg"), Origin::WhatsApp);
        assert_eq!(Origin::guess("Screenshot_20261127-201003.png"), Origin::Screenshot);
        for camera in [
            "IMG_20261127_201003.jpg",
            "IMG20261127201003.jpg",
            "IMG_1234.HEIC",
            "IMG_E1234.JPG",
            "PXL_20261127_201003123.jpg",
            "MVIMG_20261127_201003.jpg",
            "VID_20261127_201003.mp4",
            "20261127_201003.jpg",
            "20261127_201003(0).mp4",
            "DSC_0123.JPG",
            "DSC01234.JPG",
            "DSCN0123.JPG",
            "_MG_0123.CR2",
            "P1010001.JPG",
        ] {
            assert_eq!(Origin::guess(camera), Origin::Camera, "{camera}");
        }
        for other in [
            "IMG_1234.PNG",
            "IMG_1.jpg",
            "FB_IMG_1732737003123.jpg",
            "img_logo.jpg",
            "photo_2026-11-27_20-10-03.jpg",
            "12345678_123456.jpg",
            "20261127.jpg",
            "pagina.jpg",
            "Natale.jpg",
        ] {
            assert_eq!(Origin::guess(other), Origin::Other, "{other}");
        }
        assert_eq!(Origin::of_path("Backup/Camera/IMG_20261127_201003.jpg"), Origin::Camera);
        assert_eq!(Origin::of_path("DCIM/Camera/IMG_1.jpg"), Origin::Camera);
        assert_eq!(Origin::of_path("DCIM/Camera2/IMG_1.jpg"), Origin::Other);
        assert_eq!(
            Origin::of_path("Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/Private/x.jpg"),
            Origin::WhatsApp
        );
        assert_eq!(Origin::of_path("Vacanze/Screenshot_1.png"), Origin::Screenshot);
        for o in [Origin::Camera, Origin::WhatsApp, Origin::Screenshot, Origin::Other] {
            assert_eq!(Origin::parse(o.as_str()), Some(o));
        }
    }

    #[test]
    fn media_kind_by_extension() {
        assert_eq!(media_kind("IMG_20260806_143012.jpg"), Some(MediaKind::Photo));
        assert_eq!(media_kind("PXL_20260806_143012345.JPG"), Some(MediaKind::Photo));
        assert_eq!(media_kind("photo.HEIC"), Some(MediaKind::Photo));
        assert_eq!(media_kind("VID-20260806-WA0003.mp4"), Some(MediaKind::Video));
        assert_eq!(media_kind("clip.MOV"), Some(MediaKind::Video));
        assert_eq!(media_kind("voice.opus"), None);
        assert_eq!(media_kind("no_extension"), None);
        assert_eq!(media_kind(".nomedia"), None);
    }

    #[test]
    fn default_rules_skip_statuses_hidden_and_nomedia() {
        let rules = ScanRules::default();
        assert_eq!(rules.skip_dir(".Statuses", false), Some(SkipReason::WhatsAppStatuses));
        assert_eq!(rules.skip_dir(".thumbnails", false), Some(SkipReason::Hidden));
        assert_eq!(rules.skip_dir("Stickers", true), Some(SkipReason::NoMedia));
        assert_eq!(rules.skip_dir("Camera", false), None);
    }

    #[test]
    fn statuses_follow_their_own_flag() {
        let rules = ScanRules { include_whatsapp_statuses: true, ..ScanRules::default() };
        assert_eq!(rules.skip_dir(".Statuses", false), None);
        assert_eq!(rules.skip_dir(".thumbnails", false), Some(SkipReason::Hidden));
        let hidden = ScanRules { include_hidden: true, ..ScanRules::default() };
        assert_eq!(hidden.skip_dir(".Statuses", false), Some(SkipReason::WhatsAppStatuses));
        assert_eq!(hidden.skip_dir(".thumbnails", false), None);
    }

    #[test]
    fn whatsapp_private_is_in_and_sent_is_out() {
        let rules = ScanRules::default();
        assert_eq!(rules.skip_dir("Private", true), None);
        assert_eq!(rules.skip_dir("Sent", true), Some(SkipReason::WhatsAppSent));
        assert_eq!(rules.skip_dir("Sent", false), Some(SkipReason::WhatsAppSent));
        let with_sent = ScanRules { whatsapp_sent: true, ..ScanRules::default() };
        assert_eq!(with_sent.skip_dir("Sent", true), None);
        let without_private = ScanRules { whatsapp_private: false, ..ScanRules::default() };
        assert_eq!(without_private.skip_dir("Private", true), Some(SkipReason::NoMedia));
        assert_eq!(ScanRules::folder().skip_dir("Sent", false), None);
    }

    #[test]
    fn default_rules_list_only_visible_media() {
        let rules = ScanRules::default();
        assert!(rules.include_file("IMG-20260806-WA0012.jpg"));
        assert!(!rules.include_file(".trashed-1786000000-IMG_1.jpg"));
        assert!(!rules.include_file(".pending-1786000000-IMG_2.jpg"));
        assert!(!rules.include_file(".nomedia"));
        assert!(!rules.include_file("notes.txt"));
    }

    #[test]
    fn everything_lists_everything() {
        let rules = ScanRules::everything();
        assert!(rules.include_file(".nomedia"));
        assert!(rules.include_file("notes.txt"));
        assert_eq!(rules.skip_dir(".Statuses", true), None);
    }

    #[test]
    fn folders_have_the_origin_of_their_preset() {
        for p in ANDROID_FOLDERS {
            assert_eq!(Origin::of_folder(p.path), p.origin);
            assert_eq!(Origin::of_folder(&format!("{}/Private", p.path)), p.origin);
        }
        assert_eq!(Origin::of_folder("Download"), Origin::Other);
    }

    #[test]
    fn presets_are_relative_and_unique() {
        for (i, p) in ANDROID_FOLDERS.iter().enumerate() {
            assert!(!p.path.starts_with('/') && !p.path.ends_with('/'), "{}", p.path);
            assert!(!ANDROID_FOLDERS[..i].iter().any(|q| q.path == p.path), "duplicate {}", p.path);
        }
    }
}
