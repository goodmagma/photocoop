//! `photocoop mtp shell-thumbs`: asks Windows for the thumbnails File Explorer shows for the
//! files of a phone, and times them. Windows makes those the phone does not have, like the ones
//! of videos, by reading the file: this measures whether that is fast enough for the grid.
//!
//! Nothing is written on the phone. The output holds no file names and no device ids.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::iter::once;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use photocoop_core::scan::{MediaKind, media_kind};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW,
    HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_Size;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, IShellItemImageFactory,
    SHCreateItemFromParsingName, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
    SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
};
use windows::core::{Interface, PCWSTR};

use crate::fmt;

/// "This PC", where the shell shows the phones.
const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
/// Pixels on the longer side, as PhotoCoop asks for files on disk.
const SIDE: i32 = 320;

pub struct Options<'a> {
    /// Storage to use, by the start of its name; the first one when `None`.
    pub storage: Option<&'a str>,
    /// Videos to try, newest first by name.
    pub limit: usize,
    /// Photos to try, to compare.
    pub photos: usize,
    /// Where to save the thumbnails, to look at them.
    pub save: Option<&'a Path>,
}

/// Tries the files of the folder `path` of the phone `pnp_id`.
pub fn phone(pnp_id: &str, path: &str, options: &Options<'_>) -> Result<()> {
    init()?;
    let start = Instant::now();
    let device = parse(&format!("{THIS_PC}\\{pnp_id}")).context("Windows does not show this phone")?;
    let storages = children(&device, &mut |_| {})?;
    let wanted = options.storage.unwrap_or_default().to_lowercase();
    let Some((_, storage)) = storages.into_iter().find(|(name, _)| name.to_lowercase().starts_with(&wanted))
    else {
        bail!("no storage: unlock the phone and choose \"File transfer\" in the USB notification");
    };
    println!("phone opened through Windows in {}", fmt::secs(start.elapsed()));
    folder(storage, path, options)
}

/// Tries the files of a folder of this computer, to check the command without a phone.
pub fn local(root: &Path, path: &str, options: &Options<'_>) -> Result<()> {
    init()?;
    let root = fs::canonicalize(root)?.display().to_string();
    folder(parse(root.trim_start_matches(r"\\?\"))?, path, options)
}

/// The shell wants a single-threaded apartment. Kept until the program ends.
fn init() -> Result<()> {
    Ok(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?)
}

fn folder(root: IShellItem, path: &str, options: &Options<'_>) -> Result<()> {
    let mut dir = root;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        dir = children(&dir, &mut |_| {})?
            .into_iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(part))
            .with_context(|| format!("\"{part}\" not found"))?
            .1;
    }
    let start = Instant::now();
    let mut items = children(&dir, &mut |n| {
        if n % 250 == 0 {
            print!("\r{n} files listed…");
            let _ = std::io::stdout().flush();
        }
    })?;
    println!("\r{} files listed in {}", items.len(), fmt::secs(start.elapsed()));
    // Cameras put the date in the name: the newest come first.
    items.sort_by(|a, b| b.0.cmp(&a.0));
    let of = |kind: MediaKind, limit: usize| -> Vec<IShellItem> {
        items
            .iter()
            .filter(|(n, _)| media_kind(n) == Some(kind))
            .take(limit)
            .map(|(_, i)| i.clone())
            .collect()
    };
    let (videos, photos) = (of(MediaKind::Video, options.limit), of(MediaKind::Photo, options.photos));
    if videos.is_empty() && photos.is_empty() {
        bail!("no photos or videos here (does File Explorer hide the file extensions?)");
    }
    if let Some(save) = options.save {
        fs::create_dir_all(save).with_context(|| format!("cannot create {}", save.display()))?;
    }

    let addresses = measure("videos", &videos, options.save)?;
    measure("photos", &photos, options.save)?;
    measure("videos, asked again", &videos, None)?;
    by_address(&addresses);
    Ok(())
}

/// Asks for the thumbnails of `items` one at a time, printing each. The full addresses.
fn measure(what: &str, items: &[IShellItem], save: Option<&Path>) -> Result<Vec<String>> {
    if items.is_empty() {
        println!("\n{what}: none");
        return Ok(Vec::new());
    }
    println!("\n{what}");
    let mut times = Vec::new();
    let mut failures: BTreeMap<String, usize> = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        let size = item.cast::<IShellItem2>().and_then(|item| unsafe { item.GetUInt64(&PKEY_Size) });
        let size = size.map_or("size unknown".into(), fmt::bytes);
        let start = Instant::now();
        let bitmap = thumbnail(item);
        let elapsed = start.elapsed();
        match bitmap {
            Ok(bitmap) => {
                let bmp = to_bmp(bitmap);
                let _ = unsafe { DeleteObject(HGDIOBJ(bitmap.0)) };
                let (width, height, bytes) = bmp?;
                println!("  {:>3}  {size:>12}  {:>6} ms  {width}x{height}", i + 1, elapsed.as_millis());
                if let Some(dir) = save {
                    fs::write(dir.join(format!("{what}-{:03}.bmp", i + 1)), bytes)?;
                }
                times.push(elapsed);
            }
            Err(err) => {
                let code = format!("0x{:08X} {}", err.code().0 as u32, err.message());
                println!("  {:>3}  {size:>12}  {:>6} ms  failed: {code}", i + 1, elapsed.as_millis());
                *failures.entry(code).or_default() += 1;
            }
        }
    }
    times.sort();
    println!(
        "  = {} of {}, median {} ms, slowest {} ms",
        times.len(),
        items.len(),
        times.get(times.len() / 2).map_or(0, Duration::as_millis),
        times.last().map_or(0, Duration::as_millis)
    );
    for (code, n) in &failures {
        println!("  = failed {n}: {code}");
    }
    Ok(items.iter().filter_map(|i| name(i, SIGDN_DESKTOPABSOLUTEPARSING).ok()).collect())
}

/// Opens files by their full address, without listing the folder: what the app would do.
fn by_address(addresses: &[String]) {
    let start = Instant::now();
    let opened = addresses.iter().filter(|a| parse(a).is_ok()).count();
    println!("\nopened by address: {opened} of {} in {}", addresses.len(), fmt::secs(start.elapsed()));
    // The form of an address, with every letter and digit hidden: it holds ids of the phone.
    if let Some(address) = addresses.first() {
        let tail: Vec<&str> = address.rsplit('\\').take(4).collect();
        let hide = |c: char| if c.is_alphanumeric() { 'x' } else { c };
        let form: Vec<String> = tail.iter().rev().map(|p| p.chars().map(hide).collect()).collect();
        println!("form of an address: …\\{}", form.join("\\"));
    }
}

fn parse(address: &str) -> windows::core::Result<IShellItem> {
    let wide: Vec<u16> = address.encode_utf16().chain(once(0)).collect();
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
}

fn name(item: &IShellItem, form: SIGDN) -> windows::core::Result<String> {
    unsafe {
        let text = item.GetDisplayName(form)?;
        let name = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const _));
        Ok(name)
    }
}

/// What a folder holds, with the names File Explorer shows. `progress` gets the count so far.
fn children(
    folder: &IShellItem,
    progress: &mut dyn FnMut(usize),
) -> windows::core::Result<Vec<(String, IShellItem)>> {
    let list: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems) }?;
    let mut out = Vec::new();
    loop {
        let mut next = [None];
        let mut fetched = 0;
        // At the end this succeeds (S_FALSE) with nothing fetched.
        unsafe { list.Next(&mut next, Some(&mut fetched)) }?;
        let [Some(item)] = next else { return Ok(out) };
        out.push((name(&item, SIGDN_NORMALDISPLAY)?, item));
        progress(out.len());
    }
}

/// The thumbnail of a file; an error when there is none, never the icon of its type.
fn thumbnail(item: &IShellItem) -> windows::core::Result<HBITMAP> {
    let images: IShellItemImageFactory = item.cast()?;
    unsafe { images.GetImage(SIZE { cx: SIDE, cy: SIDE }, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY) }
}

/// Width, height and the bitmap as a BMP file.
fn to_bmp(bitmap: HBITMAP) -> Result<(i32, i32, Vec<u8>)> {
    const HEADERS: u32 = 14 + size_of::<BITMAPINFOHEADER>() as u32;
    let mut info = BITMAP::default();
    let size = size_of::<BITMAP>() as i32;
    if unsafe { GetObjectW(HGDIOBJ(bitmap.0), size, Some((&raw mut info).cast())) } == 0 {
        bail!("Windows returned an image that cannot be read");
    }
    let (width, height) = (info.bmWidth, info.bmHeight.abs());
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let lines = unsafe {
        let screen = GetDC(None);
        let buffer = Some(pixels.as_mut_ptr().cast());
        let lines = GetDIBits(screen, bitmap, 0, height as u32, buffer, &mut header, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        lines
    };
    if lines != height {
        bail!("Windows returned an image that cannot be read");
    }
    let mut out = b"BM".to_vec();
    out.extend((HEADERS + pixels.len() as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(HEADERS.to_le_bytes());
    for field in [HEADERS - 14, width as u32, height as u32, 1 | 32 << 16, 0, pixels.len() as u32, 0, 0, 0, 0]
    {
        out.extend(field.to_le_bytes());
    }
    out.extend(pixels);
    Ok((width, height, out))
}
