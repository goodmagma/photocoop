//! Turning paths from a source into safe local paths.
//!
//! Phone file names may contain characters Windows does not allow (`:` `?` `*` …), end with a
//! dot or a space, or be a reserved device name such as `CON`. Source paths could also try to
//! climb out of the destination with `..`. Every path written to disk goes through
//! [`local_relative_path`].

use std::path::PathBuf;

pub(crate) const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Makes one path component safe on Windows, Linux and macOS. Returns `None` for components
/// that must not be used at all (empty, `.`, `..`).
pub fn sanitize_component(name: &str) -> Option<String> {
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // Windows silently drops trailing dots and spaces, which would merge different names.
    let kept = out.trim_end_matches(['.', ' ']).len();
    if kept < out.len() {
        out.truncate(kept);
        out.push('_');
    }
    let stem = out.split('.').next().unwrap_or("");
    if RESERVED_NAMES.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        out.insert(0, '_');
    }
    Some(out)
}

/// Turns a `/`-separated source path into a relative local path made of safe components.
/// Empty, `.` and `..` components are dropped, so the result never leaves its base folder.
pub fn local_relative_path(source_path: &str) -> PathBuf {
    source_path.split(['/', '\\']).filter_map(sanitize_component).collect()
}

/// Inserts ` (n)` before the extension: `IMG_1.jpg` -> `IMG_1 (2).jpg`. Used to resolve name
/// collisions in the archive.
pub fn numbered_name(file_name: &str, n: u32) -> String {
    match file_name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{file_name} ({n})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn keeps_ordinary_names() {
        assert_eq!(sanitize_component("IMG_20260806_143012.jpg").as_deref(), Some("IMG_20260806_143012.jpg"));
        assert_eq!(sanitize_component("WhatsApp Images").as_deref(), Some("WhatsApp Images"));
        assert_eq!(sanitize_component("Vacanze è montagna").as_deref(), Some("Vacanze è montagna"));
    }

    #[test]
    fn replaces_forbidden_characters() {
        assert_eq!(sanitize_component("a:b?c*d.jpg").as_deref(), Some("a_b_c_d.jpg"));
        assert_eq!(sanitize_component("x\u{1}y").as_deref(), Some("x_y"));
        assert_eq!(sanitize_component("<\">|").as_deref(), Some("____"));
    }

    #[test]
    fn trailing_dot_or_space_is_replaced() {
        assert_eq!(sanitize_component("name.").as_deref(), Some("name_"));
        assert_eq!(sanitize_component("name ").as_deref(), Some("name_"));
        assert_eq!(sanitize_component("name. .").as_deref(), Some("name_"));
        assert_eq!(sanitize_component("...").as_deref(), Some("_"));
    }

    #[test]
    fn reserved_names_get_a_prefix() {
        assert_eq!(sanitize_component("CON").as_deref(), Some("_CON"));
        assert_eq!(sanitize_component("nul.jpg").as_deref(), Some("_nul.jpg"));
        assert_eq!(sanitize_component("CONSOLE.jpg").as_deref(), Some("CONSOLE.jpg"));
    }

    #[test]
    fn dot_components_are_dropped() {
        assert_eq!(sanitize_component(".."), None);
        assert_eq!(sanitize_component("."), None);
        assert_eq!(sanitize_component(""), None);
        assert_eq!(sanitize_component(".nomedia").as_deref(), Some(".nomedia"));
    }

    #[test]
    fn relative_path_cannot_escape() {
        assert_eq!(local_relative_path("../../etc/passwd"), Path::new("etc").join("passwd"));
        assert_eq!(
            local_relative_path("/DCIM//Camera/./a.jpg"),
            Path::new("DCIM").join("Camera").join("a.jpg")
        );
        assert_eq!(local_relative_path(r"a\..\b.jpg"), Path::new("a").join("b.jpg"));
        assert!(local_relative_path("C:/x").is_relative());
    }

    #[test]
    fn numbered_names() {
        assert_eq!(numbered_name("IMG_1.jpg", 2), "IMG_1 (2).jpg");
        assert_eq!(numbered_name("archive.tar.gz", 1), "archive.tar (1).gz");
        assert_eq!(numbered_name("README", 3), "README (3)");
        assert_eq!(numbered_name(".nomedia", 1), ".nomedia (1)");
    }
}
