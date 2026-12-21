//! The files of a source as the grid shows them.

use photocoop_core::index::ArchivedPhoto;
use photocoop_core::listing::Listed;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// Position in the list, newest first; in the archive, the file's id in the index.
    pub id: u32,
    pub name: String,
    /// The folder on the source, e.g. `DCIM/Camera`.
    pub folder: String,
    /// `photo` or `video`.
    pub kind: &'static str,
    /// `camera`, `whatsapp`, `screenshot` or `other`.
    pub origin: &'static str,
    /// A WhatsApp photo the user sent, not received.
    pub sent: bool,
    /// When it was taken: local wall-clock time, in seconds since 1970 as if it were UTC.
    pub taken: Option<i64>,
    /// Whether `taken` has a time of day, not only the day.
    pub has_time: bool,
    /// Where `taken` comes from: `exif`, `filename`, `video` or `modified`.
    pub date_source: Option<&'static str>,
    pub size: u64,
    /// Its path in the archive, when it is there already.
    pub archived: Option<String>,
    /// It was there, and the user deleted it: it is not offered as new. In the archive always false.
    pub discarded: bool,
    /// In the archive: whether the index knows where it was taken. Elsewhere always false.
    pub place: bool,
    /// In the archive: another file has the same content, in another folder; the photos are
    /// shown once, as that file. Elsewhere always false.
    pub duplicate: bool,
}

/// Sorts newest first; files without a date go last.
pub(crate) fn sort(listed: &mut [Listed]) {
    listed.sort_by(|a, b| {
        let key = |l: &Listed| l.taken.as_ref().map(|t| t.local.seconds());
        match (key(a), key(b)) {
            (Some(x), Some(y)) => y.cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
        .then_with(|| a.entry.path.cmp(&b.entry.path))
    });
}

/// What the archive knows of a file of a source: its path there, or that the user deleted it.
#[derive(Clone, Default)]
pub(crate) struct Mark {
    pub archived: Option<String>,
    pub discarded: bool,
}

pub(crate) fn item(id: u32, listed: &Listed, mark: Mark) -> Item {
    let path = &listed.entry.path;
    let folder = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    Item {
        id,
        name: listed.entry.name().to_string(),
        folder: folder.to_string(),
        kind: listed.kind.as_str(),
        origin: listed.origin.as_str(),
        sent: folder.split('/').any(|part| part == "Sent"),
        taken: listed.taken.as_ref().map(|t| t.local.seconds()),
        has_time: listed.taken.as_ref().is_some_and(|t| t.has_time),
        date_source: listed.taken.as_ref().map(|t| t.source.as_str()),
        size: listed.entry.size,
        archived: mark.archived,
        discarded: mark.discarded,
        place: false,
        duplicate: false,
    }
}

/// A file of the archive, as the index knows it.
pub(crate) fn archived(p: &ArchivedPhoto) -> Item {
    let path = &p.photo.rel_path;
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let taken = p.photo.taken.as_ref();
    Item {
        id: p.photo.id as u32,
        name: name.to_string(),
        folder: folder.to_string(),
        kind: p.photo.kind.as_str(),
        origin: p.photo.origin.as_str(),
        sent: p.sent,
        taken: taken.map(|t| t.local.seconds()),
        has_time: taken.is_some_and(|t| t.has_time),
        date_source: taken.map(|t| t.source.as_str()),
        size: p.photo.size,
        archived: Some(path.clone()),
        discarded: false,
        place: p.meta.location.is_some(),
        duplicate: false,
    }
}
