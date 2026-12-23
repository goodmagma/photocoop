//! The PhotoCoop window: Tauri commands over `photocoop-session`, its events forwarded to the
//! page, and the schemes that serve it images (`thumb:`, `preview:`), videos (`video:`) and
//! map tiles (`tile:`). The About dialog and the updates are in `about` and `updater`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use photocoop_session::{
    ArchiveStatus, DeleteInfo, DestRequest, Details, Engine, FolderInfo, Found, FreeInfo, FreeRequest, Image,
    Item, Moved, PhoneOptions, PhoneState, Places, PlanInfo, SearchStatus, SessionInfo, Settings, UiError,
};
use tauri::http::header::{ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE};
use tauri::http::{Request, Response};
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, Runtime, State, Theme, UriSchemeContext, UriSchemeResponder,
    WebviewWindow,
};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

mod about;
mod updater;

/// A phone in memory, made from a folder, for trying the app in development without a real
/// one: `PHOTOCOOP_DEMO_PHONE=<folder>`, whose subfolders play the phone's (`DCIM/Camera`…).
/// `PHOTOCOOP_DEMO_UNPLUG=<path in it>` pulls its cable while that file is being deleted, for
/// a few seconds. `PHOTOCOOP_DEMO_SLOW=<milliseconds>` makes it as slow as a real one to read a
/// piece of a file, `PHOTOCOOP_DEMO_SLOW_LIST=<milliseconds>` to list its folders. Debug builds
/// only.
#[cfg(debug_assertions)]
mod demo {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use photocoop_core::mock::{Fault, MockSource};
    use photocoop_core::{ErrorKind, platform};
    use photocoop_session::Engine;

    pub fn setup(engine: &Engine) {
        let Some(dir) = std::env::var_os("PHOTOCOOP_DEMO_PHONE") else { return };
        let phone = MockSource::new("demo:phone", "Telefono di prova");
        add(&phone, Path::new(&dir), "");
        if let Ok(path) = std::env::var("PHOTOCOOP_DEMO_UNPLUG") {
            phone.add_fault(Fault::Delete { path, kind: ErrorKind::Disconnected });
            phone.fail_reconnects(4);
            phone.slow_reconnects(Duration::from_secs(1));
        }
        if let Some(ms) = std::env::var("PHOTOCOOP_DEMO_SLOW").ok().and_then(|ms| ms.parse().ok()) {
            phone.slow_pieces(Duration::from_millis(ms));
        }
        if let Some(ms) = std::env::var("PHOTOCOOP_DEMO_SLOW_LIST").ok().and_then(|ms| ms.parse().ok()) {
            phone.slow_lists(Duration::from_millis(ms));
        }
        engine.use_demo_phone(Arc::new(phone));
    }

    fn add(phone: &MockSource, dir: &Path, prefix: &str) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                add(phone, &entry.path(), &path);
            } else if let Ok(data) = std::fs::read(entry.path()) {
                // Phones give their own wall-clock time.
                let utc = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok());
                let modified =
                    utc.map(|d| d.as_secs() as i64).map(|s| s + i64::from(platform::local_offset_at(s)));
                phone.add_file(&path, data, modified);
            }
        }
    }
}

/// The window event that carries every [`photocoop_session::Event`].
const EVENT: &str = "engine";

type Result<T> = std::result::Result<T, UiError>;

/// The languages of the interface. Keep in sync with `Lang` in src/i18n.ts, and with the words
/// of the log in crates/photocoop-session/src/free.rs.
const LANGUAGES: [&str; 6] = ["de", "en", "es", "fr", "it", "pt"];

/// The language of the interface: the one in the settings, else the system's when the app
/// has it, else English.
#[tauri::command]
async fn get_language(engine: State<'_, Engine>) -> Result<&'static str> {
    Ok(language(&engine))
}

fn language(engine: &Engine) -> &'static str {
    let picked = engine.settings().language;
    let supported = |code: &str| {
        let code = code.get(..2)?.to_ascii_lowercase();
        LANGUAGES.into_iter().find(|l| *l == code)
    };
    supported(&picked).or_else(|| sys_locale::get_locale().and_then(|l| supported(&l))).unwrap_or("en")
}

/// Sets the language of the interface: `auto` for the system's, or one of [`LANGUAGES`]. The
/// page reloads to show it.
#[tauri::command]
async fn set_language(engine: State<'_, Engine>, language: String) -> Result<Settings> {
    if language != "auto" && !LANGUAGES.contains(&language.as_str()) {
        return Err(UiError::new("other", format!("unknown language: {language}")));
    }
    engine.set_language(&language)
}

/// Sets the look of the window: `auto` (the system's), `light` or `dark`. The page changes its
/// own colours; this does the title bar and the background behind the page.
#[tauri::command]
async fn set_theme<R: Runtime>(
    window: WebviewWindow<R>,
    engine: State<'_, Engine>,
    theme: String,
) -> Result<Settings> {
    let settings = engine.set_theme(&theme)?;
    apply_theme(&window, &settings.theme);
    Ok(settings)
}

/// The title bar in the chosen theme, and the background behind the page in its colour, so that
/// a dark window does not flash white while the page loads. Keep the colours in step with
/// `--bg` in src/styles.css.
fn apply_theme<R: Runtime>(window: &WebviewWindow<R>, theme: &str) {
    let forced = match theme {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    };
    let _ = window.set_theme(forced);
    let dark = forced.or_else(|| window.theme().ok()) == Some(Theme::Dark);
    let bg = if dark { Color(0x1a, 0x18, 0x16, 0xff) } else { Color(0xf6, 0xf4, 0xef, 0xff) };
    let _ = window.set_background_color(Some(bg));
}

#[tauri::command]
async fn get_settings(engine: State<'_, Engine>) -> Result<photocoop_session::Settings> {
    Ok(engine.settings())
}

#[tauri::command]
async fn archive_status(engine: State<'_, Engine>) -> Result<ArchiveStatus> {
    Ok(engine.archive_status())
}

/// Asked now and then while the disk of the archive is not connected.
#[tauri::command]
async fn find_archive(engine: State<'_, Engine>) -> Result<ArchiveStatus> {
    engine.find_archive()
}

#[tauri::command]
async fn set_archive(engine: State<'_, Engine>, path: PathBuf) -> Result<ArchiveStatus> {
    engine.set_archive(&path)
}

/// The standard folder dialog, which can also create folders. `None` when cancelled.
#[tauri::command]
async fn pick_folder(app: AppHandle, title: String, start: Option<PathBuf>) -> Result<Option<String>> {
    let mut dialog = app.dialog().file().set_title(title);
    if let Some(start) = start.filter(|p| p.is_dir()) {
        dialog = dialog.set_directory(start);
    }
    Ok(dialog.blocking_pick_folder().and_then(|p| p.into_path().ok()).map(|p| p.display().to_string()))
}

#[tauri::command]
async fn phone_status(engine: State<'_, Engine>) -> Result<PhoneState> {
    Ok(engine.phone_status())
}

#[tauri::command]
async fn open_phone(engine: State<'_, Engine>, whatsapp: bool, whatsapp_sent: bool) -> Result<SessionInfo> {
    engine.open_phone(PhoneOptions { whatsapp, whatsapp_sent: whatsapp && whatsapp_sent })
}

#[tauri::command]
async fn open_folder(engine: State<'_, Engine>, path: PathBuf) -> Result<SessionInfo> {
    engine.open_folder(&path)
}

#[tauri::command]
async fn close_session(engine: State<'_, Engine>) -> Result<()> {
    engine.close_session();
    Ok(())
}

#[tauri::command]
async fn open_archive(engine: State<'_, Engine>) -> Result<SessionInfo> {
    engine.open_archive()
}

#[tauri::command]
async fn items(engine: State<'_, Engine>, session: u64) -> Result<Vec<Item>> {
    engine.items_of(session)
}

#[tauri::command]
async fn places(engine: State<'_, Engine>, session: u64) -> Result<Places> {
    engine.places(session)
}

#[tauri::command]
async fn read_places(engine: State<'_, Engine>, session: u64) -> Result<()> {
    engine.read_places(session)
}

/// The bytes of the cache: thumbnails, places and map tiles.
#[tauri::command]
async fn cache_size(engine: State<'_, Engine>) -> Result<u64> {
    Ok(engine.cache_size())
}

/// Empties the cache; answers the bytes freed.
#[tauri::command]
async fn clear_cache(engine: State<'_, Engine>) -> Result<u64> {
    Ok(engine.clear_cache())
}

/// Turns the automatic check for a new version on or off.
#[tauri::command]
async fn set_updates(engine: State<'_, Engine>, on: bool) -> Result<Settings> {
    engine.set_updates(on)
}

/// How far the reading of the photos for the search by description is.
#[tauri::command]
async fn search_status(engine: State<'_, Engine>) -> Result<SearchStatus> {
    Ok(engine.search_status())
}

#[tauri::command]
async fn set_search(engine: State<'_, Engine>, on: bool) -> Result<Settings> {
    engine.set_search(on)
}

#[tauri::command]
async fn pause_search(engine: State<'_, Engine>, paused: bool) -> Result<Settings> {
    engine.pause_search(paused)
}

/// The files of the gallery that show what `text` describes, the closest first.
#[tauri::command]
async fn find_photos(engine: State<'_, Engine>, session: u64, text: String) -> Result<Found> {
    engine.find(session, &text)
}

/// Turns the search off and deletes its model and what it saw. The photos stay.
#[tauri::command]
async fn remove_search(engine: State<'_, Engine>) -> Result<Settings> {
    engine.remove_search()
}

#[tauri::command]
async fn set_map(engine: State<'_, Engine>, on: bool) -> Result<Settings> {
    engine.set_map(on)
}

#[tauri::command]
async fn details(engine: State<'_, Engine>, session: u64, id: u32) -> Result<Details> {
    engine.details(session, id)
}

#[tauri::command]
async fn plan_copy(engine: State<'_, Engine>, ids: Vec<u32>, dest: DestRequest) -> Result<PlanInfo> {
    engine.plan_copy(&ids, &dest)
}

#[tauri::command]
async fn start_copy(engine: State<'_, Engine>, ids: Vec<u32>, dest: DestRequest) -> Result<()> {
    engine.start_copy(ids, dest)
}

#[tauri::command]
async fn cancel_copy(engine: State<'_, Engine>) -> Result<()> {
    engine.cancel_copy();
    Ok(())
}

/// Opens a folder in the file manager.
#[tauri::command]
async fn open_path(app: AppHandle, path: PathBuf) -> Result<()> {
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| UiError::new("other", e.to_string()))
}

/// Opens a file of the gallery with the app the system uses for it, e.g. a video the window
/// cannot play.
#[tauri::command]
async fn open_file(app: AppHandle, engine: State<'_, Engine>, session: u64, id: u32) -> Result<()> {
    let path = engine.file_path(session, id)?;
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| UiError::new("other", e.to_string()))
}

/// Shows a file of the gallery in its folder, selected.
#[tauri::command]
async fn reveal_file(app: AppHandle, engine: State<'_, Engine>, session: u64, id: u32) -> Result<()> {
    let path = engine.file_path(session, id)?;
    app.opener().reveal_item_in_dir(path).map_err(|e| UiError::new("other", e.to_string()))
}

/// The folders of the user in the archive.
#[tauri::command]
async fn folders(engine: State<'_, Engine>) -> Result<Vec<FolderInfo>> {
    engine.folders()
}

/// Moves files of the gallery into a folder of the user, or back by date when `folder` is
/// missing.
#[tauri::command]
async fn move_to_folder(
    engine: State<'_, Engine>,
    session: u64,
    ids: Vec<u32>,
    folder: Option<String>,
) -> Result<Moved> {
    engine.move_to_folder(session, &ids, folder.as_deref())
}

/// Puts a file of the gallery in the Recycle Bin.
#[tauri::command]
async fn delete_photo(engine: State<'_, Engine>, session: u64, id: u32) -> Result<()> {
    engine.delete_photo(session, id)
}

/// Shows again the files deleted that the user took back from the Recycle Bin.
#[tauri::command]
async fn take_back(engine: State<'_, Engine>) -> Result<()> {
    engine.take_back()
}

/// What freeing space on the phone open now would delete.
#[tauri::command]
async fn plan_free(engine: State<'_, Engine>, request: FreeRequest) -> Result<FreeInfo> {
    engine.plan_free(request)
}

/// Deletes from the phone what is safe in the archive; the events tell how it goes.
#[tauri::command]
async fn start_free(engine: State<'_, Engine>, request: FreeRequest) -> Result<()> {
    engine.start_free(request, language(&engine))
}

/// Which of the files chosen on the phone would be lost for good.
#[tauri::command]
async fn plan_delete(engine: State<'_, Engine>, session: u64, ids: Vec<u32>) -> Result<DeleteInfo> {
    engine.plan_delete(session, &ids)
}

/// Deletes the files chosen from the phone, copied or not: `lost` are those the user was told
/// are lost. The events tell how it goes, as when freeing space.
#[tauri::command]
async fn start_delete(engine: State<'_, Engine>, session: u64, ids: Vec<u32>, lost: Vec<u32>) -> Result<()> {
    engine.start_delete(session, &ids, &lost, language(&engine))
}

#[tauri::command]
async fn cancel_free(engine: State<'_, Engine>) -> Result<()> {
    engine.cancel_free();
    Ok(())
}

/// Opens the list of what was deleted last time, in the text editor.
#[tauri::command]
async fn open_free_log(app: AppHandle, engine: State<'_, Engine>) -> Result<()> {
    let path = engine.free_log().ok_or_else(|| UiError::new("notFound", "nothing was deleted yet"))?;
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| UiError::new("other", e.to_string()))
}

/// Opens a folder of the archive in the file manager.
#[tauri::command]
async fn open_archive_folder(app: AppHandle, engine: State<'_, Engine>, folder: String) -> Result<()> {
    let path = engine.folder_path(&folder)?;
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| UiError::new("other", e.to_string()))
}

/// The page of the map's licence, in the browser.
#[tauri::command]
async fn open_map_copyright(app: AppHandle) -> Result<()> {
    app.opener()
        .open_url("https://www.openstreetmap.org/copyright", None::<&str>)
        .map_err(|e| UiError::new("other", e.to_string()))
}

/// `<session>-<id>` from the path of a `thumb:` or `preview:` address.
fn image_key(request: &Request<Vec<u8>>) -> Option<(u64, u32)> {
    let (session, id) = request.uri().path().trim_start_matches('/').split_once('-')?;
    Some((session.parse().ok()?, id.parse().ok()?))
}

fn image_response(image: Option<Image>) -> Response<Vec<u8>> {
    let response = match image {
        // The address changes with every source opened: the browser may keep it.
        Some(image) => Response::builder()
            .header(CONTENT_TYPE, image.mime)
            .header(CACHE_CONTROL, "max-age=31536000, immutable")
            .body(image.bytes.as_ref().clone()),
        None => Response::builder().status(404).header(CACHE_CONTROL, "no-store").body(Vec::new()),
    };
    response.expect("valid image response")
}

/// `thumb://localhost/<session>-<id>` (`http://thumb.localhost/…` on Windows): the
/// thumbnail of a file, made on the thumbnail thread.
fn thumb_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let Some((session, id)) = image_key(&request) else {
        return responder.respond(image_response(None));
    };
    ctx.app_handle().state::<Engine>().thumbnail(
        session,
        id,
        Box::new(move |image| responder.respond(image_response(image))),
    );
}

/// `preview://localhost/<session>-<id>`: the whole photo, read on its own thread.
fn preview_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    std::thread::spawn(move || {
        let image = image_key(&request).and_then(|(s, id)| app.state::<Engine>().preview(s, id).ok());
        responder.respond(image_response(image));
    });
}

/// `tile://localhost/<z>/<x>/<y>`: a tile of the map, from the disk or the provider.
fn tile_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let numbers: Vec<u32> =
        request.uri().path().trim_start_matches('/').split('/').filter_map(|n| n.parse().ok()).collect();
    let &[z, x, y] = numbers.as_slice() else {
        return responder.respond(image_response(None));
    };
    ctx.app_handle().state::<Engine>().tile(
        z,
        x,
        y,
        Box::new(move |image| responder.respond(image_response(image))),
    );
}

/// Most of a video sent at once: the window asks for the rest as it plays.
const VIDEO_CHUNK: u64 = 4 << 20;

/// `video://localhost/<session>-<id>`: a video of the gallery, in the pieces the window asks
/// for, so that it can be played and moved through without being read whole.
fn video_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    std::thread::spawn(move || {
        let response = image_key(&request)
            .and_then(|(session, id)| app.state::<Engine>().file_path(session, id).ok())
            .and_then(|path| video_part(&path, request.headers().get(RANGE).and_then(|r| r.to_str().ok())));
        responder.respond(response.unwrap_or_else(|| {
            Response::builder().status(404).body(Vec::new()).expect("valid empty response")
        }));
    });
}

fn video_part(path: &Path, range: Option<&str>) -> Option<Response<Vec<u8>>> {
    let mut file = File::open(path).ok()?;
    let total = file.metadata().ok()?.len();
    // `bytes=<start>-[<end>]`; without one, from the start.
    let (start, end) = match range.and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split_once('-')) {
        _ if total == 0 => return None,
        Some((start, end)) => {
            let start: u64 = start.trim().parse().ok()?;
            let end = end.trim().parse().unwrap_or(u64::MAX);
            (start, end.min(start + VIDEO_CHUNK - 1).min(total - 1))
        }
        None => (0, (VIDEO_CHUNK - 1).min(total - 1)),
    };
    if start > end {
        return Response::builder()
            .status(416)
            .header(CONTENT_RANGE, format!("bytes */{total}"))
            .body(Vec::new())
            .ok();
    }
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::with_capacity((end - start + 1) as usize);
    file.take(end - start + 1).read_to_end(&mut bytes).ok()?;
    Response::builder()
        .status(206)
        .header(CONTENT_TYPE, video_mime(path))
        .header(ACCEPT_RANGES, "bytes")
        .header(CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
        .header(CONTENT_LENGTH, bytes.len())
        .body(bytes)
        .ok()
}

fn video_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("3gp") => "video/3gpp",
        Some("mkv") => "video/x-matroska",
        Some("avi") => "video/x-msvideo",
        _ => "video/mp4",
    }
}

/// Where thumbnails and map tiles are kept: `%LOCALAPPDATA%\PhotoCoop` on Windows.
fn cache_dir(app: &AppHandle) -> PathBuf {
    photocoop_core::platform::default_cache_dir()
        .or_else(|| app.path().app_cache_dir().ok())
        .unwrap_or_else(|| data_dir(app).join("cache"))
}

/// Where the settings and the index live: `%APPDATA%\PhotoCoop` on Windows.
fn data_dir(app: &AppHandle) -> PathBuf {
    photocoop_core::platform::default_index_path()
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| app.path().app_data_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn run() {
    tauri::Builder::default()
        // Must be registered first: a second launch only brings the window forward.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("thumb", thumb_protocol)
        .register_asynchronous_uri_scheme_protocol("preview", preview_protocol)
        .register_asynchronous_uri_scheme_protocol("tile", tile_protocol)
        .register_asynchronous_uri_scheme_protocol("video", video_protocol)
        .setup(|app| {
            let handle = app.handle().clone();
            let emit = Arc::new(move |event| {
                let _ = handle.emit(EVENT, event);
            });
            let engine = Engine::new(data_dir(app.handle()), cache_dir(app.handle()), emit);
            #[cfg(debug_assertions)]
            demo::setup(&engine);
            if let Some(window) = app.get_webview_window("main") {
                apply_theme(&window, &engine.settings().theme);
            }
            app.manage(engine);
            updater::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_language,
            get_settings,
            archive_status,
            find_archive,
            set_archive,
            pick_folder,
            phone_status,
            open_phone,
            open_folder,
            close_session,
            open_archive,
            items,
            places,
            read_places,
            set_map,
            search_status,
            set_search,
            pause_search,
            remove_search,
            find_photos,
            details,
            plan_copy,
            start_copy,
            cancel_copy,
            open_path,
            open_file,
            reveal_file,
            folders,
            move_to_folder,
            delete_photo,
            take_back,
            open_archive_folder,
            plan_free,
            start_free,
            plan_delete,
            start_delete,
            cancel_free,
            open_free_log,
            open_map_copyright,
            set_updates,
            set_language,
            set_theme,
            cache_size,
            clear_cache,
            about::about_info,
            about::open_repository,
            about::open_licenses,
            updater::check_update,
            updater::install_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while running PhotoCoop")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<Engine>().shut_down();
            }
        });
}
