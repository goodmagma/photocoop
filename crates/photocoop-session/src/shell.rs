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
    use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ, HPALETTE};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR, IWICBitmapSource,
        IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapIgnoreAlpha,
        WICBitmapPaletteTypeCustom,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, STREAM_SEEK_END, STREAM_SEEK_SET,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SHCreateMemStream, SIIGBF_RESIZETOFIT,
        SIIGBF_THUMBNAILONLY,
    };
    use windows::core::{Interface, PCWSTR, Result};

    struct Request {
        path: PathBuf,
        size: u32,
        reply: Sender<Option<Vec<u8>>>,
    }

    /// The shell wants a single-threaded apartment: the images are made on a thread of their
    /// own, started the first time one is asked for.
    static WORKER: OnceLock<Sender<Request>> = OnceLock::new();

    pub fn image(path: &Path, size: u32) -> Option<Vec<u8>> {
        let (reply, answer) = mpsc::channel();
        let worker = WORKER.get_or_init(start);
        worker.send(Request { path: path.to_path_buf(), size, reply }).ok()?;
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
                    let image = factory.as_ref().and_then(|f| render(f, &request.path, request.size).ok());
                    let _ = request.reply.send(image);
                }
            })
            .expect("cannot start the shell image thread");
        requests
    }

    fn render(factory: &IWICImagingFactory, path: &Path, size: u32) -> Result<Vec<u8>> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(once(0)).collect();
        unsafe {
            let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
            let side = size as i32;
            // Only a real thumbnail: no icon of the file type in its place.
            let bitmap =
                item.GetImage(SIZE { cx: side, cy: side }, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)?;
            // The alpha channel of these bitmaps is often empty: it is not used.
            let copy = factory.CreateBitmapFromHBITMAP(bitmap, HPALETTE::default(), WICBitmapIgnoreAlpha);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            jpeg(factory, &copy?.cast()?)
        }
    }

    fn jpeg(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> Result<Vec<u8>> {
        unsafe {
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(
                source,
                &GUID_WICPixelFormat24bppBGR,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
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
            let mut format = GUID_WICPixelFormat24bppBGR;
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

    pub fn image(_path: &Path, _size: u32) -> Option<Vec<u8>> {
        None
    }
}
