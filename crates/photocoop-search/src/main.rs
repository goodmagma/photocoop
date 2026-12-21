//! The program of the model. PhotoCoop starts it, with no window, while there are photos to look
//! at: ONNX Runtime needs libraries that not every computer has, and a driver of the graphics
//! card can crash, and neither must stop the app. See `photocoop_core::wire` for what they say to
//! each other.
//!
//! It never outlives the app: its standard input closes when the app ends, in any way, and it
//! ends there and then, in the middle of a photo too.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    program::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The search by description is for Windows only, for now.");
}

#[cfg(windows)]
mod program {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::sync::mpsc;
    use std::{env, io, process, thread};

    use photocoop_core::wire::{self, Answer};
    use photocoop_search::{Detail, Device, Error, Model, Picture};
    use windows::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

    /// The numbers depend on it: the app says so in `ModelEyes::made_by`.
    const DETAIL: Detail = Detail::Medium;

    pub fn run() -> ExitCode {
        let Some((folder, device)) = asked(env::args_os().skip(1)) else {
            eprintln!("PhotoCoop starts this program: <folder of the model> card | processor <threads>");
            return ExitCode::from(2);
        };
        // The app tells the user what went wrong: no window of Windows about it.
        // SAFETY: only sets a mode of this process.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };

        let (give, pictures) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut input = io::stdin().lock();
            while let Ok(picture) = wire::next_picture(&mut input) {
                if give.send(picture).is_err() {
                    break;
                }
            }
            end()
        });

        let mut output = io::stdout().lock();
        let mut say = |answer: Answer| wire::send_answer(&mut output, &answer).is_ok();
        let mut model = match Model::load(&folder, device, true) {
            Ok(model) => model,
            Err(err) => {
                say(Answer::Failed(err.to_string()));
                end()
            }
        };
        let mut heard = say(Answer::Ready);
        while heard && let Ok((width, height, rgb)) = pictures.recv() {
            let numbers = Picture::new(width, height, rgb)
                .ok_or(Error::Picture)
                .and_then(|p| model.picture(&p, DETAIL));
            heard = say(match numbers {
                Ok(numbers) => Answer::Numbers(numbers),
                Err(Error::Picture) => Answer::TooNarrow,
                Err(err) => Answer::Failed(err.to_string()),
            });
        }
        end()
    }

    fn asked(mut args: impl Iterator<Item = OsString>) -> Option<(PathBuf, Device)> {
        let folder = args.next()?.into();
        let device = match args.next()?.to_str()? {
            "card" => Device::GraphicsCard,
            "processor" => Device::Processor { threads: args.next()?.to_str()?.parse().ok()? },
            _ => return None,
        };
        args.next().is_none().then_some((folder, device))
    }

    /// Ends the program at once. An orderly exit would unload the runtime, which may be at work
    /// in another thread.
    fn end() -> ! {
        // SAFETY: nothing to leave in order: this program writes no file.
        unsafe {
            let _ = TerminateProcess(GetCurrentProcess(), 0);
        }
        process::exit(0)
    }
}
