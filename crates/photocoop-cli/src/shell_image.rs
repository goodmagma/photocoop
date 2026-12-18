//! Thumbnails of files on this computer, made by Windows as for File Explorer.

use std::iter::once;
use std::path::Path;

use anyhow::{Result, bail};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW,
    HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
};
use windows::core::PCWSTR;

/// Pixels on the longer side, as the app asks for files on disk.
const SIDE: i32 = 320;

/// Prepares the current thread, which must make every image. Kept until the program ends.
pub fn init() -> Result<()> {
    Ok(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?)
}

/// Width, height and the thumbnail of the file at `path`, an absolute path, as a BMP file. An
/// error when Windows cannot make one.
pub fn thumbnail(path: &Path) -> Result<(i32, i32, Vec<u8>)> {
    let (width, height, pixels) = image(path, SIDE)?;
    Ok((width, height, to_bmp(width, height, pixels)))
}

/// Width, height and pixels (red, green, blue, from the top left) of an image of the file at
/// `path`, at most `side` pixels on its longer side. An error when Windows cannot make one.
pub fn rgb(path: &Path, side: i32) -> Result<(usize, usize, Vec<u8>)> {
    let (width, height, pixels) = image(path, side)?;
    let (width, height) = (width as usize, height as usize);
    let lines = pixels.chunks_exact(width * 4).rev();
    let rgb =
        lines.flat_map(|line| line.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]])).collect();
    Ok((width, height, rgb))
}

/// Width, height and pixels (blue, green, red and an unused byte, from the bottom left).
fn image(path: &Path, side: i32) -> Result<(i32, i32, Vec<u8>)> {
    let wide: Vec<u16> = path.display().to_string().encode_utf16().chain(once(0)).collect();
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
        let bitmap = item.GetImage(SIZE { cx: side, cy: side }, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)?;
        let image = pixels(bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        image
    }
}

fn pixels(bitmap: HBITMAP) -> Result<(i32, i32, Vec<u8>)> {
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
    Ok((width, height, pixels))
}

fn to_bmp(width: i32, height: i32, pixels: Vec<u8>) -> Vec<u8> {
    const HEADERS: u32 = 14 + size_of::<BITMAPINFOHEADER>() as u32;
    let mut out = b"BM".to_vec();
    out.extend((HEADERS + pixels.len() as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(HEADERS.to_le_bytes());
    for field in [HEADERS - 14, width as u32, height as u32, 1 | 32 << 16, 0, pixels.len() as u32, 0, 0, 0, 0]
    {
        out.extend(field.to_le_bytes());
    }
    out.extend(pixels);
    out
}
