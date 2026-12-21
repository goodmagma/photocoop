//! Images of files made by the system: the same thumbnails File Explorer shows, for every
//! format it knows (JPEG, PNG, HEIC once the HEIF extension is installed, videos), encoded as
//! JPEG. Windows only for now; elsewhere there are none and the callers fall back to the
//! thumbnail inside the file (milestone M5).

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{env, fs, process};

/// A JPEG image of the file at `path`, at most `size` pixels on its longer side. `None` when
/// the system has no image for it: no handler for the format, or a damaged file.
pub fn image(path: &Path, size: u32) -> Option<Vec<u8>> {
    imp::image(path, size)
}

/// Upright pixels from the top left: red, green and blue.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Pixels {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// The same image, as pixels to be looked at once: the system does not keep it. It keeps those
/// of [`image`], and at this size those of an archive would take gigabytes.
pub fn pixels(path: &Path, size: u32) -> Option<Pixels> {
    imp::pixels(path, size)
}

/// Like [`image`], for an MP4 video in memory. The system reads only files: the video goes to
/// a temporary one for that moment.
pub fn video_image(video: &[u8], size: u32) -> Option<Vec<u8>> {
    // A name of its own: the system remembers the images of the files it saw.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!("photocoop-video-{}-{n}.mp4", process::id()));
    let made = fs::write(&path, video).ok().and_then(|()| image(&path, size));
    let _ = fs::remove_file(&path);
    made
}

#[cfg(windows)]
mod imp {
    use std::iter::once;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::sync::mpsc::{self, Sender};
    use std::thread;

    use windows::Win32::Foundation::{E_FAIL, SIZE};
    use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HGDIOBJ, HPALETTE};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR,
        GUID_WICPixelFormat24bppRGB, IWICBitmapSource, IWICFormatConverter, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapIgnoreAlpha, WICBitmapPaletteTypeCustom,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, STREAM_SEEK_END, STREAM_SEEK_SET,
    };
    use windows::Win32::UI::Shell::{
        ISharedBitmap, IShellItem, IShellItemImageFactory, IThumbnailCache, LocalThumbnailCache,
        SHCreateItemFromParsingName, SHCreateMemStream, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
        WTS_EXTRACTDONOTCACHE, WTS_SCALETOREQUESTEDSIZE,
    };
    use windows::core::{GUID, Interface, PCWSTR, Result};

    use super::Pixels;

    /// Something to do with the tools of the thread.
    type Request = Box<dyn FnOnce(Option<&IWICImagingFactory>) + Send>;

    /// The shell wants a single-threaded apartment: the images are made on a thread of their
    /// own, started the first time one is asked for.
    static WORKER: OnceLock<Sender<Request>> = OnceLock::new();

    pub fn image(path: &Path, size: u32) -> Option<Vec<u8>> {
        ask(path, size, render)
    }

    pub fn pixels(path: &Path, size: u32) -> Option<Pixels> {
        ask(path, size, look)
    }

    fn ask<T: Send + 'static>(
        path: &Path,
        size: u32,
        make: fn(&IWICImagingFactory, &Path, u32) -> Result<T>,
    ) -> Option<T> {
        let (reply, answer) = mpsc::channel();
        let path: PathBuf = path.to_path_buf();
        let request: Request = Box::new(move |factory| {
            let _ = reply.send(factory.and_then(|f| make(f, &path, size).ok()));
        });
        WORKER.get_or_init(start).send(request).ok()?;
        answer.recv().ok()?
    }

    fn start() -> Sender<Request> {
        let (requests, queue) = mpsc::channel::<Request>();
        thread::Builder::new()
            .name("photocoop-shell".into())
            .spawn(move || {
                // Kept for the life of the thread, which is the life of the app.
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
                let factory: Option<IWICImagingFactory> =
                    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
                for request in queue {
                    request(factory.as_ref());
                }
            })
            .expect("cannot start the shell image thread");
        requests
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(once(0)).collect()
    }

    fn render(factory: &IWICImagingFactory, path: &Path, size: u32) -> Result<Vec<u8>> {
        let name = wide(path);
        unsafe {
            let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
            let side = size as i32;
            // Only a real thumbnail: no icon of the file type in its place.
            let bitmap =
                item.GetImage(SIZE { cx: side, cy: side }, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)?;
            let copy = source(factory, bitmap);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            jpeg(factory, &copy?)
        }
    }

    fn look(factory: &IWICImagingFactory, path: &Path, size: u32) -> Result<Pixels> {
        let name = wide(path);
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
            let cache: IThumbnailCache = CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER)?;
            let mut image: Option<ISharedBitmap> = None;
            let flags = WTS_EXTRACTDONOTCACHE | WTS_SCALETOREQUESTEDSIZE;
            cache.GetThumbnail(&item, size, flags, Some(&mut image), None, None)?;
            let image = image.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            // The bitmap belongs to `image`, which frees it.
            let source = converted(factory, &source(factory, image.GetSharedBitmap()?)?, &RGB)?;
            let (mut width, mut height) = (0, 0);
            source.GetSize(&mut width, &mut height)?;
            let mut rgb = vec![0u8; width as usize * height as usize * 3];
            source.CopyPixels(std::ptr::null(), width * 3, &mut rgb)?;
            Ok(Pixels { width: width as usize, height: height as usize, rgb })
        }
    }

    const RGB: GUID = GUID_WICPixelFormat24bppRGB;
    const BGR: GUID = GUID_WICPixelFormat24bppBGR;

    /// A copy of a bitmap of the system. The alpha channel of these is often empty: not used.
    fn source(factory: &IWICImagingFactory, bitmap: HBITMAP) -> Result<IWICBitmapSource> {
        unsafe { factory.CreateBitmapFromHBITMAP(bitmap, HPALETTE::default(), WICBitmapIgnoreAlpha) }?.cast()
    }

    fn converted(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        format: &GUID,
    ) -> Result<IWICFormatConverter> {
        unsafe {
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(
                source,
                format,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            Ok(converter)
        }
    }

    fn jpeg(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> Result<Vec<u8>> {
        unsafe {
            let converter = converted(factory, source, &BGR)?;
            let (mut width, mut height) = (0, 0);
            converter.GetSize(&mut width, &mut height)?;

            let stream = SHCreateMemStream(None).ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            let encoder = factory.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut options) = (None, None);
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            frame.Initialize(options.as_ref())?;
            frame.SetSize(width, height)?;
            let mut format = BGR;
            frame.SetPixelFormat(&mut format)?;
            frame.WriteSource(&converter, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;

            let mut len = 0u64;
            stream.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut bytes = vec![0u8; len as usize];
            let mut read = 0u32;
            stream.Read(bytes.as_mut_ptr().cast(), len as u32, Some(&mut read)).ok()?;
            bytes.truncate(read as usize);
            Ok(bytes)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    use super::Pixels;

    pub fn image(_path: &Path, _size: u32) -> Option<Vec<u8>> {
        None
    }

    pub fn pixels(_path: &Path, _size: u32) -> Option<Pixels> {
        None
    }
}
