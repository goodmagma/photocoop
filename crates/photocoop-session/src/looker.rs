//! The model of the search, which runs in a program of its own next to the app
//! (`photocoop-search`): the app opens on a computer without the libraries the model needs, and
//! goes on when a driver of the graphics card crashes. That program lives only while there are
//! photos to look at, and never longer than the app.

use std::io::{BufWriter, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::{env, thread};

use photocoop_core::platform;
use photocoop_core::wire::{self, Answer};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

use crate::error::UiError;
use crate::search::{Eye, Eyes};
use crate::session::lock;
use crate::shell::{self, Pixels};

/// The program, from the folder of the app.
const PROGRAM: &str = "helper\\photocoop-search.exe";
/// The folder of the model, in the one of the search.
const FOLDER: &str = "model";
const FILES: [&str; 5] = [
    "model_quantized.onnx",
    "model_quantized.onnx_data",
    "vision_encoder_quantized.onnx",
    "vision_encoder_quantized.onnx_data",
    "tokenizer.json",
];
/// Pixels on the longer side of the pictures: more than the model looks at.
const SIDE: u32 = 768;

/// EmbeddingGemma 2, on the graphics card or on the processor.
pub(crate) struct ModelEyes {
    program: PathBuf,
    running: Arc<Mutex<Running>>,
}

/// The program of the model, while it runs.
#[derive(Default)]
struct Running {
    child: Option<Child>,
    /// The app is closing: no other is started.
    over: bool,
}

impl Running {
    /// Stops the program, if it did not stop by itself, and returns how it ended. It only reads,
    /// so there is nothing to lose. Once it is gone its files can be deleted or replaced.
    fn end(&mut self) -> Option<ExitStatus> {
        let mut child = self.child.take()?;
        let _ = child.kill();
        child.wait().ok()
    }
}

impl ModelEyes {
    pub fn new() -> ModelEyes {
        let app = env::current_exe().unwrap_or_default();
        ModelEyes { program: app.with_file_name(PROGRAM), running: Arc::default() }
    }

    /// Starts the program and waits for the model to be loaded.
    fn start(&self, folder: &Path, slow: bool) -> Result<Link, UiError> {
        let mut command = Command::new(&self.program);
        command.arg(folder);
        match slow {
            false => command.arg("card"),
            // Half of the processor, so that the computer stays usable.
            true => command
                .arg("processor")
                .arg(thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)).to_string()),
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // What the user is doing comes first.
            .creation_flags(CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0);
        // Without this, Windows shows a window about a library that is missing and waits for it to
        // be closed. A program inherits it from the one that starts it.
        // SAFETY: only sets a mode of this process.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };

        let mut link = {
            let mut running = lock(&self.running);
            if running.over {
                return Err(failed("PhotoCoop is closing"));
            }
            running.end();
            let mut child =
                command.spawn().map_err(|e| failed(format!("{}: {e}", self.program.display())))?;
            let (input, output) = (child.stdin.take(), child.stdout.take());
            running.child = Some(child);
            let (Some(input), Some(output)) = (input, output) else {
                return Err(failed("no way to talk to the program of the model"));
            };
            Link {
                input: Box::new(BufWriter::new(input)),
                output: Box::new(output),
                running: self.running.clone(),
            }
        };
        match link.answer()? {
            Answer::Ready => Ok(link),
            Answer::Failed(why) => Err(failed(why)),
            _ => Err(failed("the program of the model gave an unexpected answer")),
        }
    }
}

impl Eyes for ModelEyes {
    fn supported(&self) -> bool {
        true
    }

    fn made_by(&self) -> &'static str {
        // To be changed with anything that changes the numbers.
        "EmbeddingGemma 2, 8 bit, medium detail, 1"
    }

    fn installed(&self, folder: &Path) -> bool {
        FILES.iter().all(|file| folder.join(FOLDER).join(file).is_file())
    }

    fn picture(&self, path: &Path) -> Option<Pixels> {
        shell::pixels(path, SIDE)
    }

    fn open(&self, folder: &Path) -> Result<Box<dyn Eye>, UiError> {
        let folder = folder.join(FOLDER);
        let eyes = ModelEyes { program: self.program.clone(), running: self.running.clone() };
        Ok(Box::new(ModelEye::open(move |slow| eyes.start(&folder, slow))?))
    }

    fn on_battery(&self) -> bool {
        platform::on_battery()
    }

    fn stop(&self) {
        let mut running = lock(&self.running);
        running.over = true;
        running.end();
    }
}

fn failed(why: impl Into<String>) -> UiError {
    UiError::new("other", why)
}

/// The two ends of a running program.
struct Link {
    input: Box<dyn Write>,
    output: Box<dyn Read>,
    running: Arc<Mutex<Running>>,
}

impl Link {
    fn look(&mut self, picture: &Pixels) -> Result<Option<Vec<f32>>, UiError> {
        // If this fails the program is gone, and so is its answer.
        let _ = wire::send_picture(&mut self.input, picture.width, picture.height, &picture.rgb);
        match self.answer()? {
            Answer::Numbers(numbers) => Ok(Some(numbers)),
            Answer::TooNarrow => Ok(None),
            Answer::Failed(why) => Err(failed(why)),
            Answer::Ready => Err(failed("the program of the model gave an unexpected answer")),
        }
    }

    fn answer(&mut self) -> Result<Answer, UiError> {
        wire::next_answer(&mut self.output).map_err(|err| {
            let how = match lock(&self.running).end() {
                Some(status) => status.to_string(),
                None => err.to_string(),
            };
            failed(format!("the program of the model stopped ({how})"))
        })
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        lock(&self.running).end();
    }
}

/// The model at work: on the graphics card, or on the processor from when that fails.
struct ModelEye<S> {
    /// Starts the program: on the processor when it is told `true`.
    start: S,
    link: Option<Link>,
    slow: bool,
}

impl<S: Fn(bool) -> Result<Link, UiError>> ModelEye<S> {
    fn open(start: S) -> Result<ModelEye<S>, UiError> {
        let (link, slow) = match start(false) {
            Ok(link) => (link, false),
            Err(_) => (start(true)?, true),
        };
        Ok(ModelEye { start, link: Some(link), slow })
    }
}

impl<S: Fn(bool) -> Result<Link, UiError>> Eye for ModelEye<S> {
    fn look(&mut self, picture: Pixels) -> Result<Option<Vec<f32>>, UiError> {
        let seen = match &mut self.link {
            Some(link) => link.look(&picture),
            None => Err(failed("the program of the model is not running")),
        };
        if seen.is_ok() || self.slow {
            return seen;
        }
        // The graphics card gave up, for example after an update of its driver.
        self.link = None;
        self.slow = true;
        self.link.insert((self.start)(true)?).look(&picture)
    }

    fn slow(&self) -> bool {
        self.slow
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io;

    use super::*;

    /// A program that gives these answers and then stops, as when it crashes.
    fn program(answers: &[Answer]) -> Link {
        let mut said = Vec::new();
        for answer in answers {
            wire::send_answer(&mut said, answer).unwrap();
        }
        Link { input: Box::new(io::sink()), output: Box::new(io::Cursor::new(said)), running: Arc::default() }
    }

    fn photo() -> Pixels {
        Pixels { width: 1, height: 1, rgb: vec![1, 2, 3] }
    }

    #[test]
    fn when_the_card_crashes_the_processor_looks_at_the_same_photo() {
        let started = RefCell::new(Vec::new());
        let mut eye = ModelEye::open(|slow| {
            started.borrow_mut().push(slow);
            Ok(match slow {
                false => program(&[Answer::Numbers(vec![1.0])]),
                true => program(&[Answer::Numbers(vec![2.0]), Answer::TooNarrow]),
            })
        })
        .unwrap();
        assert_eq!((eye.look(photo()).unwrap(), eye.slow()), (Some(vec![1.0]), false));
        assert_eq!((eye.look(photo()).unwrap(), eye.slow()), (Some(vec![2.0]), true));
        assert_eq!(eye.look(photo()).unwrap(), None);
        // The processor failed too: the user is told, and no other program is started.
        assert!(eye.look(photo()).unwrap_err().detail.contains("stopped"));
        assert_eq!(*started.borrow(), [false, true]);
    }

    #[test]
    fn without_a_card_the_processor_is_used_and_without_both_it_says_why() {
        let start = |slow: bool| match slow {
            false => Err(failed("no card")),
            true => Ok(program(&[Answer::Failed("no memory".into())])),
        };
        let mut eye = ModelEye::open(start).unwrap();
        assert!(eye.slow());
        assert_eq!(eye.look(photo()).unwrap_err().detail, "no memory");
        assert_eq!(ModelEye::open(|_| Err(failed("no program"))).err().unwrap().detail, "no program");
    }

    #[test]
    fn a_program_that_is_missing_or_that_says_nothing_is_an_error() {
        let folder = Path::new("C:\\");
        let with = |program: &str| ModelEyes { program: program.into(), running: Arc::default() };
        assert!(with("C:\\no such program.exe").start(folder, false).is_err());
        // One that ends at once: its exit code is told.
        let ends = with("C:\\Windows\\System32\\where.exe");
        let Err(err) = ends.start(folder, false) else { panic!("it is not the model") };
        assert!(err.detail.contains("exit code") || err.detail.contains("unexpected"), "{err}");
        assert!(lock(&ends.running).child.is_none());

        ends.stop();
        let Err(err) = ends.start(folder, false) else { panic!("the app is closing") };
        assert!(err.detail.contains("closing"));
    }
}
