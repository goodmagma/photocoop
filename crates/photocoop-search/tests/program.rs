//! The program of the model, as the app runs it. The model itself is not needed.
#![cfg(windows)]

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use photocoop_core::wire::{self, Answer};

fn start(args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_photocoop-search"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// The exit code, or none if it is still running after ten seconds.
fn ended(child: &mut Child) -> Option<i32> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = child.kill();
    None
}

#[test]
fn without_the_model_it_says_why_and_ends() {
    for args in [&["C:\\no such folder", "processor", "1"][..], &["C:\\no such folder", "words"]] {
        let mut child = start(args);
        let mut output = child.stdout.take().unwrap();
        let Answer::Failed(why) = wire::next_answer(&mut output).unwrap() else { panic!("it has no model") };
        assert!(!why.is_empty());
        let mut rest = Vec::new();
        output.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());
        assert_eq!(ended(&mut child), Some(0));
    }
}

#[test]
fn it_does_nothing_when_it_is_asked_for_nonsense() {
    for args in [
        &[][..],
        &["folder"],
        &["folder", "elsewhere"],
        &["folder", "processor", "many"],
        &["folder", "words", "1"],
    ] {
        assert_eq!(ended(&mut start(args)), Some(2), "{args:?}");
    }
}
