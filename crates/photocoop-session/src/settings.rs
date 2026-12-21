//! The user's choices, kept in `settings.json` next to the index.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = "settings.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// The archive folder.
    pub archive: Option<PathBuf>,
    /// `auto` for the system language, or a language code.
    pub language: String,
    /// The last choice of the "one folder per year and month" box.
    pub split_by_date: bool,
    /// The last choice of the WhatsApp box for a phone.
    pub whatsapp: bool,
    /// Whether the map may be downloaded: `None` until the user is asked.
    pub map: Option<bool>,
    /// The address of the map tiles, with `{z}`, `{x}` and `{y}`; OpenStreetMap's when not set.
    pub map_tiles: Option<String>,
    /// Whether to look for a new version on GitHub at start and every few hours.
    pub updates: bool,
    /// Whether the photos of the archive are read for the search by description.
    pub search: bool,
    /// The user stopped that reading for now.
    pub search_paused: bool,
    /// The look of the window: one of [`THEMES`].
    pub theme: String,
    /// The folders of the user that files were last copied or moved into, the last first.
    pub recent_folders: Vec<String>,
}

/// `auto` follows the system.
pub const THEMES: [&str; 3] = ["auto", "light", "dark"];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            archive: None,
            language: "auto".into(),
            split_by_date: true,
            whatsapp: true,
            map: None,
            map_tiles: None,
            updates: true,
            search: false,
            search_paused: false,
            theme: "auto".into(),
            recent_folders: Vec::new(),
        }
    }
}

impl Settings {
    /// The settings saved in `dir`; the defaults when there are none or they cannot be read.
    pub fn load(dir: &Path) -> Settings {
        fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Saves to `dir` through a temporary file, so a crash cannot leave half a file.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{FILE}.tmp"));
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(&tmp, dir.join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        let settings =
            Settings { archive: Some("D:\\Foto".into()), split_by_date: false, ..Settings::default() };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
        fs::write(dir.path().join(FILE), "{ broken").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        fs::write(dir.path().join(FILE), r#"{"whatsapp": false}"#).unwrap();
        assert_eq!(Settings::load(dir.path()), Settings { whatsapp: false, ..Settings::default() });
        // Settings saved before updates were checked: the check is on.
        assert!(Settings::load(dir.path()).updates);
        // Settings saved before there was a search: nothing is read until the user asks.
        assert!(!Settings::load(dir.path()).search);
        // Settings saved before there was a theme: the system's.
        assert_eq!(Settings::load(dir.path()).theme, "auto");
    }
}
