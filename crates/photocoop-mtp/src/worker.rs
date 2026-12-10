//! A thread that owns a device connection and runs calls on it with a timeout.
//!
//! WPD calls block, have no timeout of their own, and may hang for minutes when the phone goes
//! to standby or the cable is pulled. Every call therefore runs on a dedicated thread that owns
//! the COM objects (they are not `Send`), while the caller waits at most for its timeout.
//!
//! When a call times out the worker is marked as poisoned: its thread may still be stuck
//! inside the driver, so every later call fails at once and the connection must be opened
//! again with a new worker. The stuck thread is left behind; it ends when the driver returns.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use photocoop_core::{ErrorKind, SourceError};

type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

/// A thread owning a state `S` (e.g. an open device), running jobs on it one at a time.
pub struct Worker<S> {
    tx: Sender<Job<S>>,
    poisoned: Arc<AtomicBool>,
}

impl<S: 'static> Worker<S> {
    /// Starts the thread and builds the state on it with `init`, waiting at most `timeout`.
    pub fn spawn<F>(name: &str, timeout: Duration, init: F) -> Result<Self, SourceError>
    where
        F: FnOnce() -> Result<S, SourceError> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<Job<S>>();
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let mut state = match init() {
                    Ok(state) => {
                        let _ = init_tx.send(Ok(()));
                        state
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                while let Ok(job) = rx.recv() {
                    job(&mut state);
                }
            })
            .map_err(|e| {
                SourceError::new(ErrorKind::Other, format!("cannot start the {name} thread: {e}"))
            })?;

        match init_rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(Worker { tx, poisoned: Arc::new(AtomicBool::new(false)) }),
            Ok(Err(err)) => Err(err),
            Err(RecvTimeoutError::Timeout) => Err(SourceError::new(
                ErrorKind::Timeout,
                format!("opening took longer than {}s", timeout.as_secs()),
            )),
            Err(RecvTimeoutError::Disconnected) => {
                Err(SourceError::new(ErrorKind::Other, format!("the {name} thread stopped while opening")))
            }
        }
    }

    /// Runs `f` on the worker's state and waits at most `timeout` for its result.
    pub fn call<T, F>(&self, timeout: Duration, what: &str, f: F) -> Result<T, SourceError>
    where
        T: Send + 'static,
        F: FnOnce(&mut S) -> Result<T, SourceError> + Send + 'static,
    {
        if self.is_poisoned() {
            return Err(SourceError::new(
                ErrorKind::Timeout,
                "the device stopped answering earlier: the connection must be opened again",
            ));
        }
        let (result_tx, result_rx) = mpsc::sync_channel(1);
        let job: Job<S> = Box::new(move |state| {
            let _ = result_tx.send(f(state));
        });
        self.tx.send(job).map_err(|_| stopped())?;
        match result_rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                self.poisoned.store(true, Ordering::SeqCst);
                Err(SourceError::new(
                    ErrorKind::Timeout,
                    format!("{what} took longer than {:.0}s", timeout.as_secs_f64()),
                ))
            }
            // The job panicked, or the thread ended.
            Err(RecvTimeoutError::Disconnected) => {
                self.poisoned.store(true, Ordering::SeqCst);
                Err(stopped())
            }
        }
    }

    /// Queues `f` without waiting for it, e.g. to release a resource on drop.
    pub fn post<F>(&self, f: F)
    where
        F: FnOnce(&mut S) + Send + 'static,
    {
        let _ = self.tx.send(Box::new(f));
    }

    /// Whether a call timed out: the connection must be opened again.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::SeqCst)
    }
}

fn stopped() -> SourceError {
    SourceError::new(ErrorKind::Other, "the device thread stopped unexpectedly")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const SHORT: Duration = Duration::from_millis(100);
    const LONG: Duration = Duration::from_secs(5);

    #[test]
    fn state_persists_across_calls() {
        let worker = Worker::spawn("test", LONG, || Ok(0u32)).unwrap();
        for _ in 0..3 {
            worker
                .call(LONG, "inc", |n| {
                    *n += 1;
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(worker.call(LONG, "get", |n| Ok(*n)).unwrap(), 3);
    }

    #[test]
    fn errors_pass_through_without_poisoning() {
        let worker = Worker::spawn("test", LONG, || Ok(())).unwrap();
        let err = worker
            .call::<(), _>(LONG, "fail", |_| Err(SourceError::new(ErrorKind::NotFound, "nope")))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
        assert!(!worker.is_poisoned());
        worker.call(LONG, "ok", |_| Ok(())).unwrap();
    }

    #[test]
    fn timeout_poisons_the_worker() {
        let worker = Worker::spawn("test", LONG, || Ok(())).unwrap();
        let start = Instant::now();
        let err = worker
            .call(SHORT, "a hanging call", |_| {
                thread::sleep(Duration::from_millis(500));
                Ok(())
            })
            .unwrap_err();
        assert!(start.elapsed() < Duration::from_millis(400));
        assert_eq!(err.kind, ErrorKind::Timeout);
        assert!(err.message.contains("a hanging call"));
        assert!(worker.is_poisoned());
        // Later calls fail at once, even after the stuck call has ended.
        thread::sleep(Duration::from_millis(600));
        assert_eq!(worker.call(LONG, "next", |_| Ok(())).unwrap_err().kind, ErrorKind::Timeout);
    }

    #[test]
    fn panicking_job_reports_an_error() {
        let worker = Worker::spawn("test", LONG, || Ok(())).unwrap();
        let err = worker.call::<(), _>(LONG, "boom", |_| panic!("boom")).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Other);
        assert!(worker.is_poisoned());
    }

    #[test]
    fn init_error_is_returned() {
        let err =
            Worker::<()>::spawn("test", LONG, || Err(SourceError::new(ErrorKind::AccessDenied, "locked")))
                .err()
                .unwrap();
        assert_eq!(err.kind, ErrorKind::AccessDenied);
    }

    #[test]
    fn init_timeout() {
        let err = Worker::<()>::spawn("test", SHORT, || {
            thread::sleep(Duration::from_millis(500));
            Ok(())
        })
        .err()
        .unwrap();
        assert_eq!(err.kind, ErrorKind::Timeout);
    }

    #[test]
    fn posted_jobs_run_in_order() {
        let worker = Worker::spawn("test", LONG, || Ok(Vec::new())).unwrap();
        worker.post(|v| v.push(1));
        worker.post(|v| v.push(2));
        assert_eq!(worker.call(LONG, "get", |v| Ok(v.clone())).unwrap(), vec![1, 2]);
    }
}
