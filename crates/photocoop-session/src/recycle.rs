//! Files taken out of the archive go to the Recycle Bin of Windows, where the user can take them
//! back. Nothing is ever deleted for good: where a disk has no bin, as in a network folder, or the
//! file is too large for it, the file stays where it is. Windows only for now.

use std::path::Path;

use crate::error::UiError;

/// Puts a file in the bin, or a stand-in in the tests.
pub(crate) type Bin = dyn Fn(&Path) -> Result<(), UiError> + Send + Sync;

/// Whether files can be put in a bin here.
pub(crate) const SUPPORTED: bool = cfg!(windows);

/// Puts the file at `path` in the Recycle Bin.
pub(crate) fn recycle(path: &Path) -> Result<(), UiError> {
    imp::recycle(path)
}

#[cfg(windows)]
mod imp {
    use std::fs;
    use std::io;
    use std::iter::once;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use windows::Win32::Foundation::E_ABORT;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOF_NO_UI, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation,
        IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
        SHCreateItemFromParsingName, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };
    use windows::core::{HRESULT, PCWSTR, Ref, Result, implement};

    use super::UiError;

    pub fn recycle(path: &Path) -> std::result::Result<(), UiError> {
        // The shell takes no `/` between the folders.
        let path: PathBuf = path.components().collect();
        let spare = keep(&path).map_err(|err| UiError::new("notDeleted", err.to_string()))?;
        let seen = Arc::new(Seen::default());
        let (from, by) = (path.clone(), seen.clone());
        // The shell wants a single-threaded apartment, and may take a while: a thread of its own.
        let done = thread::spawn(move || unsafe {
            let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let done = started.ok().and_then(|()| delete(&from, &by));
            if started.is_ok() {
                CoUninitialize();
            }
            done.map_err(|err| err.to_string())
        })
        .join()
        .unwrap_or_else(|_| Err("the Recycle Bin thread crashed".into()));

        let no_bin = || UiError::new("noBin", format!("the Recycle Bin does not take {}", path.display()));
        if seen.in_bin.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&spare);
            Ok(())
        } else if !path.exists() {
            // Deleted for good, though told not to: a file too large for the bin, for example.
            fs::rename(&spare, &path)
                .map_err(|err| UiError::new("io", format!("{err}: the file is now {}", spare.display())))?;
            Err(no_bin())
        } else {
            let _ = fs::remove_file(&spare);
            match done {
                _ if seen.refused.load(Ordering::Relaxed) => Err(no_bin()),
                Err(err) => Err(UiError::new("notDeleted", err)),
                Ok(()) => Err(UiError::new("notDeleted", path.display().to_string())),
            }
        }
    }

    /// A second name for the file, next to it, until it is seen in the bin: whatever happens
    /// meanwhile, its content is not lost. Disks that know no second names get a copy.
    fn keep(path: &Path) -> io::Result<PathBuf> {
        // Hidden from PhotoCoop by its dot. One left by a crash is not touched.
        let spare = (0..)
            .map(|n| path.with_file_name(format!(".photocoop-spare-{n}")))
            .find(|p| fs::symlink_metadata(p).is_err())
            .expect("there is always another number");
        if fs::hard_link(path, &spare).is_err()
            && let Err(err) = fs::copy(path, &spare)
        {
            let _ = fs::remove_file(&spare);
            return Err(err);
        }
        Ok(spare)
    }

    /// What the shell told of the file.
    #[derive(Default)]
    struct Seen {
        /// It would have been deleted for good.
        refused: AtomicBool,
        in_bin: AtomicBool,
    }

    unsafe fn delete(path: &Path, seen: &Arc<Seen>) -> Result<()> {
        let name: Vec<u16> = path.as_os_str().encode_wide().chain(once(0)).collect();
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // No questions and no messages: the app has its own.
            operation.SetOperationFlags(
                FOF_NO_UI | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE,
            )?;
            let guard: IFileOperationProgressSink = Guard(seen.clone()).into();
            operation.DeleteItem(&item, &guard)?;
            operation.PerformOperations()
        }
    }

    /// Asked by the shell before it deletes the file, and told after: without a bin it would delete
    /// it for good, even when told to use one.
    #[implement(IFileOperationProgressSink)]
    struct Guard(Arc<Seen>);

    impl IFileOperationProgressSink_Impl for Guard_Impl {
        fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Result<()> {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 {
                return Ok(());
            }
            self.0.refused.store(true, Ordering::Relaxed);
            Err(E_ABORT.into())
        }

        fn PostDeleteItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            result: HRESULT,
            in_bin: Ref<IShellItem>,
        ) -> Result<()> {
            self.0.in_bin.store(result.is_ok() && in_bin.is_some(), Ordering::Relaxed);
            Ok(())
        }

        fn StartOperations(&self) -> Result<()> {
            Ok(())
        }

        fn FinishOperations(&self, _: HRESULT) -> Result<()> {
            Ok(())
        }

        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }

        fn PostRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> Result<()> {
            Ok(())
        }

        fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }

        fn PostMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> Result<()> {
            Ok(())
        }

        fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }

        fn PostCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> Result<()> {
            Ok(())
        }

        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }

        fn PostNewItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: &PCWSTR,
            _: u32,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> Result<()> {
            Ok(())
        }

        fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
            Ok(())
        }

        fn ResetTimer(&self) -> Result<()> {
            Ok(())
        }

        fn PauseTimer(&self) -> Result<()> {
            Ok(())
        }

        fn ResumeTimer(&self) -> Result<()> {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    use super::UiError;

    pub fn recycle(path: &Path) -> Result<(), UiError> {
        Err(UiError::new("noBin", format!("no bin for {}", path.display())))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs;

    /// Leaves a file in the real Recycle Bin.
    #[test]
    #[ignore = "uses the Recycle Bin of this computer"]
    fn a_file_goes_to_the_bin() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("photocoop-test-città.txt");
        fs::write(&file, b"PhotoCoop test").unwrap();
        super::recycle(&file).unwrap();
        // Nothing is left in the folder, not even the second name.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(super::recycle(&file).unwrap_err().code, "notDeleted");
    }

    /// The shell deletes it for good and tells that all went well.
    #[test]
    #[ignore = "relies on the size of the Recycle Bin of this computer"]
    fn a_file_too_large_for_the_bin_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photocoop-test.mp4");
        fs::write(&path, b"PhotoCoop test").unwrap();
        // 3 TB that take no room.
        let made = std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&path).status();
        assert!(made.unwrap().success());
        fs::File::options().write(true).open(&path).unwrap().set_len(3_000_000_000_000).unwrap();
        assert_eq!(super::recycle(&path).unwrap_err().code, "noBin");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(fs::metadata(&path).unwrap().len(), 3_000_000_000_000);
    }

    /// Without its own check the file would be deleted for good.
    #[test]
    #[ignore = "reaches this computer through its administrative share"]
    fn a_file_of_a_network_folder_stays() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("photocoop-test.txt"), b"PhotoCoop test").unwrap();
        let local = dir.path().to_str().unwrap().replacen(':', "$", 1);
        let shared = std::path::PathBuf::from(format!(r"\\localhost\{local}")).join("photocoop-test.txt");
        assert!(shared.is_file(), "{}", shared.display());
        assert_eq!(super::recycle(&shared).unwrap_err().code, "noBin");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(fs::read(&shared).unwrap(), b"PhotoCoop test");
    }
}
