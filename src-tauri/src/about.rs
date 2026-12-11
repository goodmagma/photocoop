//! The "Informazioni" dialog: version, project page, licences.

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

/// From `repository` in the workspace Cargo.toml.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

#[derive(Serialize)]
pub struct AboutInfo {
    version: String,
    repository: &'static str,
}

#[tauri::command]
pub fn about_info(app: AppHandle) -> AboutInfo {
    AboutInfo { version: app.package_info().version.to_string(), repository: REPOSITORY }
}

/// Opens the project page in the default browser. The URL is fixed here, not taken from
/// the window.
#[tauri::command]
pub fn open_repository(app: AppHandle) -> Result<(), String> {
    app.opener().open_url(REPOSITORY, None::<&str>).map_err(|e| e.to_string())
}

/// Opens the `licenses` folder installed next to the app (bundle.resources).
#[tauri::command]
pub fn open_licenses(app: AppHandle) -> Result<(), String> {
    let dir = app.path().resource_dir().map_err(|e| e.to_string())?.join("licenses");
    if !dir.is_dir() {
        return Err(dir.display().to_string());
    }
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}
