//! A recursive walk over any tree of folders that applies the [`ScanRules`].
//!
//! Sources only know how to list the children of one folder; this module decides which
//! folders to enter and which files to report, so every source follows the same rules.

use crate::scan::{NOMEDIA, ScanRules, SkipReason};
use crate::source::{SourceEntry, SourceError};

/// A child of a folder, as a source lists it. `H` is the source's handle to the object, e.g.
/// a local path or a WPD object id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node<H> {
    File { name: String, size: u64, modified: Option<i64>, handle: H },
    Dir { name: String, handle: H },
}

impl<H> Node<H> {
    pub fn name(&self) -> &str {
        match self {
            Node::File { name, .. } | Node::Dir { name, .. } => name,
        }
    }
}

/// What a walk saw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WalkStats {
    /// Folders listed, the root included.
    pub dirs: usize,
    /// Files reported to the visitor.
    pub files: usize,
    /// Files left out by the rules (hidden, not media).
    pub skipped_files: usize,
    /// Folders left out, with their path and the reason.
    pub skipped_dirs: Vec<(String, SkipReason)>,
}

impl WalkStats {
    /// Adds the numbers of another walk, e.g. of another preset folder.
    pub fn merge(&mut self, other: WalkStats) {
        self.dirs += other.dirs;
        self.files += other.files;
        self.skipped_files += other.skipped_files;
        self.skipped_dirs.extend(other.skipped_dirs);
    }
}

/// Joins a relative source path and a child name with `/`.
pub fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() { name.to_string() } else { format!("{parent}/{name}") }
}

/// Lists the children of a folder, given its handle and its path.
pub type ListChildren<'a, H> = dyn FnMut(&H, &str) -> Result<Vec<Node<H>>, SourceError> + 'a;

/// Walks the tree below `root` (whose path is `root_path`), depth first, files before
/// subfolders, each level sorted by name.
///
/// `list` returns the children of a folder. `locator` turns a handle into the
/// [`SourceEntry::locator`] of a file. The root folder itself is always walked, even if the
/// rules would skip it: asking for it explicitly wins.
pub fn walk_tree<H>(
    root_path: &str,
    root: H,
    rules: &ScanRules,
    list: &mut ListChildren<'_, H>,
    locator: &dyn Fn(&H) -> Option<String>,
    visit: &mut dyn FnMut(SourceEntry),
) -> Result<WalkStats, SourceError> {
    let mut stats = WalkStats::default();
    walk_dir(root_path, &root, true, rules, list, locator, visit, &mut stats)?;
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
fn walk_dir<H>(
    path: &str,
    handle: &H,
    is_root: bool,
    rules: &ScanRules,
    list: &mut ListChildren<'_, H>,
    locator: &dyn Fn(&H) -> Option<String>,
    visit: &mut dyn FnMut(SourceEntry),
    stats: &mut WalkStats,
) -> Result<(), SourceError> {
    let mut children = list(handle, path)?;
    stats.dirs += 1;

    if !is_root {
        let name = path.rsplit('/').next().unwrap_or(path);
        let has_nomedia = children.iter().any(|c| matches!(c, Node::File { name, .. } if name == NOMEDIA));
        if let Some(reason) = rules.skip_dir(name, has_nomedia) {
            stats.skipped_dirs.push((path.to_string(), reason));
            return Ok(());
        }
    }

    children.sort_by(|a, b| a.name().cmp(b.name()));
    for child in &children {
        if let Node::File { name, size, modified, handle } = child {
            if rules.include_file(name) {
                stats.files += 1;
                visit(SourceEntry {
                    path: join(path, name),
                    size: *size,
                    modified: *modified,
                    locator: locator(handle),
                });
            } else {
                stats.skipped_files += 1;
            }
        }
    }
    for child in &children {
        if let Node::Dir { name, handle } = child {
            // Rules that depend only on the name skip the folder without listing it (on a
            // phone every listing is a slow round trip); `.nomedia` needs the listing.
            if let Some(reason) = rules.skip_dir(name, false) {
                stats.skipped_dirs.push((join(path, name), reason));
                continue;
            }
            walk_dir(&join(path, name), handle, false, rules, list, locator, visit, stats)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::ErrorKind;
    use std::collections::HashMap;

    /// An in-memory tree: folder path -> children.
    struct Tree(HashMap<String, Vec<Node<String>>>);

    impl Tree {
        fn new(entries: &[&str]) -> Tree {
            // Each entry is a file path; folders are created from the parents.
            let mut map: HashMap<String, Vec<Node<String>>> = HashMap::new();
            map.entry(String::new()).or_default();
            for entry in entries {
                let parts: Vec<&str> = entry.split('/').collect();
                for depth in 0..parts.len() {
                    let parent = parts[..depth].join("/");
                    let path = parts[..=depth].join("/");
                    let siblings = map.entry(parent).or_default();
                    if siblings.iter().any(|n| n.name() == parts[depth]) {
                        continue;
                    }
                    if depth + 1 == parts.len() {
                        siblings.push(Node::File {
                            name: parts[depth].into(),
                            size: 10,
                            modified: Some(1),
                            handle: path,
                        });
                    } else {
                        siblings.push(Node::Dir { name: parts[depth].into(), handle: path.clone() });
                        map.entry(path).or_default();
                    }
                }
            }
            Tree(map)
        }

        fn walk(&self, root: &str, rules: &ScanRules) -> (Vec<String>, WalkStats) {
            let mut seen = Vec::new();
            let stats = walk_tree(
                root,
                root.to_string(),
                rules,
                &mut |h: &String, _| {
                    self.0.get(h).cloned().ok_or_else(|| SourceError::new(ErrorKind::NotFound, h.clone()))
                },
                &|h| Some(format!("id:{h}")),
                &mut |e| seen.push(e.path),
            )
            .unwrap();
            (seen, stats)
        }
    }

    #[test]
    fn walks_files_before_subfolders_sorted() {
        let tree =
            Tree::new(&["DCIM/Camera/b.jpg", "DCIM/Camera/a.jpg", "DCIM/Camera/Sub/c.jpg", "DCIM/z.jpg"]);
        let (seen, stats) = tree.walk("DCIM", &ScanRules::default());
        assert_eq!(seen, ["DCIM/z.jpg", "DCIM/Camera/a.jpg", "DCIM/Camera/b.jpg", "DCIM/Camera/Sub/c.jpg"]);
        assert_eq!(stats.dirs, 3);
        assert_eq!(stats.files, 4);
    }

    #[test]
    fn skips_nomedia_statuses_and_hidden() {
        let tree = Tree::new(&[
            "Media/WhatsApp Images/IMG-20260806-WA0012.jpg",
            "Media/WhatsApp Images/Sent/.nomedia",
            "Media/WhatsApp Images/Sent/IMG-20260806-WA0013.jpg",
            "Media/WhatsApp Images/Private/.nomedia",
            "Media/WhatsApp Images/Private/IMG-20260806-WA0014.jpg",
            "Media/Stickers/.nomedia",
            "Media/Stickers/s.webp",
            "Media/.Statuses/abc.jpg",
            "Media/.trash/old.jpg",
            "Media/WhatsApp Images/.trashed-1-IMG.jpg",
            "Media/WhatsApp Images/notes.txt",
        ]);
        let (seen, stats) = tree.walk("Media", &ScanRules::default());
        assert_eq!(
            seen,
            [
                "Media/WhatsApp Images/IMG-20260806-WA0012.jpg",
                "Media/WhatsApp Images/Private/IMG-20260806-WA0014.jpg"
            ]
        );
        // `Private/.nomedia`, the file in the trash and `notes.txt`.
        assert_eq!(stats.skipped_files, 3);
        let skipped: Vec<_> = stats.skipped_dirs.iter().map(|(p, r)| (p.as_str(), *r)).collect();
        assert!(skipped.contains(&("Media/.Statuses", SkipReason::WhatsAppStatuses)));
        assert!(skipped.contains(&("Media/.trash", SkipReason::Hidden)));
        assert!(skipped.contains(&("Media/WhatsApp Images/Sent", SkipReason::WhatsAppSent)));
        assert!(skipped.contains(&("Media/Stickers", SkipReason::NoMedia)));
    }

    #[test]
    fn explicit_root_is_walked_even_if_rules_would_skip_it() {
        let tree = Tree::new(&["Sent/.nomedia", "Sent/a.jpg"]);
        let (seen, _) = tree.walk("Sent", &ScanRules::default());
        assert_eq!(seen, ["Sent/a.jpg"]);
    }

    #[test]
    fn everything_rules_list_all() {
        let tree = Tree::new(&["A/.nomedia", "A/x.txt", "A/.Statuses/s.jpg"]);
        let (seen, stats) = tree.walk("A", &ScanRules::everything());
        assert_eq!(seen, ["A/.nomedia", "A/x.txt", "A/.Statuses/s.jpg"]);
        assert!(stats.skipped_dirs.is_empty());
    }

    #[test]
    fn locator_comes_from_handle() {
        let tree = Tree::new(&["a.jpg"]);
        let mut entries = Vec::new();
        walk_tree(
            "",
            String::new(),
            &ScanRules::default(),
            &mut |h: &String, _| Ok(tree.0[h].clone()),
            &|h| Some(format!("id:{h}")),
            &mut |e| entries.push(e),
        )
        .unwrap();
        assert_eq!(entries[0].path, "a.jpg");
        assert_eq!(entries[0].locator.as_deref(), Some("id:a.jpg"));
        assert_eq!(entries[0].size, 10);
    }

    #[test]
    fn list_errors_stop_the_walk() {
        let result = walk_tree(
            "X",
            (),
            &ScanRules::default(),
            &mut |_, _| Err(SourceError::new(ErrorKind::Disconnected, "gone")),
            &|_| None,
            &mut |_| {},
        );
        assert_eq!(result.unwrap_err().kind, ErrorKind::Disconnected);
    }
}
