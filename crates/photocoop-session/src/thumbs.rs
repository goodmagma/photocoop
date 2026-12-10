//! Thumbnails for the grid, made on one thread: the newest request first, since it is what
//! the user is looking at, and old requests dropped when the user scrolls fast.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;

use crate::session::Session;

/// Requests waiting beyond this are answered "no thumbnail": the user scrolled past them.
const MAX_WAITING: usize = 300;
/// Thumbnails kept in memory. The browser keeps its own copies too.
const CACHE_BYTES: usize = 32 << 20;

/// An image to send to the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub bytes: Arc<Vec<u8>>,
    pub mime: &'static str,
}

pub type Respond = Box<dyn FnOnce(Option<Image>) + Send>;

struct Job {
    session: Arc<Session>,
    id: u32,
    respond: Respond,
}

#[derive(Default)]
struct Cache {
    images: HashMap<(u64, u32), Image>,
    order: VecDeque<(u64, u32)>,
    bytes: usize,
}

impl Cache {
    fn get(&self, key: (u64, u32)) -> Option<Image> {
        self.images.get(&key).cloned()
    }

    fn put(&mut self, key: (u64, u32), image: Image) {
        self.bytes += image.bytes.len();
        if let Some(old) = self.images.insert(key, image) {
            self.bytes -= old.bytes.len();
        } else {
            self.order.push_back(key);
        }
        while self.bytes > CACHE_BYTES {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some(old) = self.images.remove(&oldest) {
                self.bytes -= old.bytes.len();
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    cache: Cache,
    /// No phone thumbnails while a copy uses the phone.
    paused: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

pub(crate) struct Thumbs {
    shared: Arc<Shared>,
}

impl Thumbs {
    pub fn start() -> Thumbs {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        thread::Builder::new()
            .name("photocoop-thumbs".into())
            .spawn(move || work(&worker))
            .expect("cannot start the thumbnail thread");
        Thumbs { shared }
    }

    pub fn request(&self, session: Arc<Session>, id: u32, respond: Respond) {
        let dropped = {
            let mut queue = lock(&self.shared.queue);
            if let Some(image) = queue.cache.get((session.generation(), id)) {
                drop(queue);
                return respond(Some(image));
            }
            queue.jobs.push_back(Job { session, id, respond });
            let excess = queue.jobs.len().saturating_sub(MAX_WAITING);
            queue.jobs.drain(..excess).collect::<Vec<_>>()
        };
        self.shared.wake.notify_one();
        for job in dropped {
            (job.respond)(None);
        }
    }

    pub fn set_paused(&self, paused: bool) {
        lock(&self.shared.queue).paused = paused;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn work(shared: &Shared) {
    loop {
        let (job, paused) = {
            let mut queue = lock(&shared.queue);
            loop {
                if let Some(job) = queue.jobs.pop_back() {
                    break (job, queue.paused);
                }
                queue = shared.wake.wait(queue).unwrap_or_else(|p| p.into_inner());
            }
        };
        let key = (job.session.generation(), job.id);
        let image = if job.session.is_closed() || (paused && job.session.is_phone()) {
            None
        } else {
            job.session.thumbnail(job.id)
        };
        if let Some(image) = &image {
            lock(&shared.queue).cache.put(key, image.clone());
        }
        (job.respond)(image);
    }
}
