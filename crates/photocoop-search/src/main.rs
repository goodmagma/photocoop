//! The program of the model. PhotoCoop starts it, with no window, while there are photos to look
//! at, and another one while the user looks for something: ONNX Runtime needs libraries that not every computer has, and a driver of the graphics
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

    use photocoop_core::wire::{self, Answer, Question};
    use photocoop_search::{Detail, Device, Error, Model, Picture};
    use windows::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

    /// The numbers depend on it: the app says so in `ModelEyes::made_by`.
    const DETAIL: Detail = Detail::Medium;

    pub fn run() -> ExitCode {
        let Some((folder, device, pictures)) = asked(env::args_os().skip(1)) else {
            eprintln!(
                "PhotoCoop starts this program: <folder of the model> card | processor <threads> | words"
            );
            return ExitCode::from(2);
        };
        // The app tells the user what went wrong: no window of Windows about it.
        // SAFETY: only sets a mode of this process.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };

        let (give, questions) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut input = io::stdin().lock();
            while let Ok(question) = wire::next_question(&mut input) {
                if give.send(question).is_err() {
                    break;
                }
            }
            end()
        });

        let mut output = io::stdout().lock();
        let mut say = |answer: Answer| wire::send_answer(&mut output, &answer).is_ok();
        let mut model = match Model::load(&folder, device, pictures) {
            Ok(model) => model,
            Err(err) => {
                say(Answer::Failed(err.to_string()));
                end()
            }
        };
        let mut heard = say(Answer::Ready);
        while heard && let Ok(question) = questions.recv() {
            let numbers = match question {
                Question::Picture(width, height, rgb) => Picture::new(width, height, rgb)
                    .ok_or(Error::Picture)
                    .and_then(|p| model.picture(&p, DETAIL)),
                Question::Words(words) => model.description(&words),
            };
            heard = say(match numbers {
                Ok(numbers) => Answer::Numbers(numbers),
                Err(Error::Picture) => Answer::TooNarrow,
                Err(err) => Answer::Failed(err.to_string()),
            });
        }
        end()
    }

    /// The folder of the model, what it runs on, and whether it is asked about pictures too.
    fn asked(mut args: impl Iterator<Item = OsString>) -> Option<(PathBuf, Device, bool)> {
        let folder = args.next()?.into();
        let (device, pictures) = match args.next()?.to_str()? {
            "card" => (Device::GraphicsCard, true),
            "processor" => (Device::Processor { threads: args.next()?.to_str()?.parse().ok()? }, true),
            // A few words take the processor a few milliseconds.
            "words" => (Device::Processor { threads: 0 }, false),
            _ => return None,
        };
        args.next().is_none().then_some((folder, device, pictures))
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
