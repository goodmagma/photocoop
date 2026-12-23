//! [`MtpSource`]: one storage of a phone, as a [`Source`].

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use photocoop_core::scan::ScanRules;
use photocoop_core::source::tell_progress;
use photocoop_core::walk::{Node, WalkStats, walk_tree};
use photocoop_core::{Clock, Deleted, Deleter, ErrorKind, ListProgress, Source, SourceEntry, SourceError};

use crate::worker::Worker;
use crate::wpd::{self, Com, Device};
use crate::{DeviceDetails, DeviceInfo, ListedObject, MtpOptions, StorageInfo};

/// Object ids per properties request. Each request has its own timeout, so a folder with
/// thousands of files does not need one huge timeout.
const PER_OBJECT_BATCH: usize = 100;
const BULK_BATCH: usize = 250;
/// How often [`MtpSource::reconnect`] looks for the phone.
const RECONNECT_POLL: Duration = Duration::from_secs(2);

/// Lists the portable devices connected now (phones, cameras, some music players).
pub fn list_devices(timeout: Duration) -> Result<Vec<DeviceInfo>, SourceError> {
    let worker = Worker::spawn("photocoop-wpd-list", timeout, Com::init)?;
    worker.call(timeout, "listing devices", |_| wpd::list_devices())
}

/// The connection state that changes on reconnection.
struct Connection {
    worker: Arc<Worker<Device>>,
    pnp_id: String,
    storage: StorageInfo,
}

/// One storage of a phone connected over USB, opened read-only. Freeing space opens a second
/// connection for writing, which lasts only as long as its [`Deleter`].
pub struct MtpSource {
    id: String,
    label: String,
    details: DeviceDetails,
    options: MtpOptions,
    connection: Mutex<Connection>,
}

fn spawn_device(pnp_id: &str, options: &MtpOptions) -> Result<Arc<Worker<Device>>, SourceError> {
    let id = pnp_id.to_string();
    Ok(Arc::new(Worker::spawn("photocoop-wpd", options.timeouts.connect, move || Device::open(&id))?))
}

fn choose_storage(storages: &[StorageInfo], wanted: Option<&str>) -> Result<StorageInfo, SourceError> {
    if storages.is_empty() {
        return Err(SourceError::new(
            ErrorKind::AccessDenied,
            "the phone shows no storage: unlock it and choose \"File transfer\" in the USB notification \
             (or tap \"Allow\" on the access prompt)",
        ));
    }
    let Some(wanted) = wanted else { return Ok(storages[0].clone()) };
    let wanted = wanted.to_lowercase();
    storages.iter().find(|s| s.description.to_lowercase().starts_with(&wanted)).cloned().ok_or_else(|| {
        let names: Vec<_> = storages.iter().map(|s| s.description.as_str()).collect();
        SourceError::new(
            ErrorKind::NotFound,
            format!("no storage matches \"{wanted}\"; the phone has: {}", names.join(", ")),
        )
    })
}

impl MtpSource {
    /// Opens the device `pnp_id` (from [`list_devices`]) read-only and picks a storage.
    pub fn open(pnp_id: &str, options: MtpOptions) -> Result<MtpSource, SourceError> {
        let worker = spawn_device(pnp_id, &options)?;
        let details = worker.call(options.timeouts.list, "reading the device properties", |d| d.details())?;
        let storage = choose_storage(&details.storages, options.storage.as_deref())?;
        let key = if details.serial.is_empty() { pnp_id } else { details.serial.as_str() };
        let label = [details.manufacturer.as_str(), details.model.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        Ok(MtpSource {
            id: format!("mtp:{key}"),
            label: if label.is_empty() { details.friendly_name.clone() } else { label },
            connection: Mutex::new(Connection { worker, pnp_id: pnp_id.to_string(), storage }),
            details,
            options,
        })
    }

    /// What the device said about itself when it was opened.
    pub fn details(&self) -> &DeviceDetails {
        &self.details
    }

    /// The storage in use.
    pub fn storage(&self) -> StorageInfo {
        self.connection().storage.clone()
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn worker(&self) -> Arc<Worker<Device>> {
        self.connection().worker.clone()
    }

    /// Waits up to `wait` for the same phone (same serial number) to be connected and
    /// unlocked again, then uses the new connection. Object ids from before may no longer be
    /// valid: walk again to refresh them.
    pub fn reconnect(&self, wait: Duration) -> Result<(), SourceError> {
        let deadline = Instant::now() + wait;
        let old_pnp = self.connection().pnp_id.clone();
        let old_storage = self.storage();
        loop {
            let err = match self.try_reconnect(&old_pnp, &old_storage) {
                Ok(()) => return Ok(()),
                Err(err) => err,
            };
            if Instant::now() + RECONNECT_POLL > deadline {
                return Err(err);
            }
            thread::sleep(RECONNECT_POLL);
        }
    }

    fn try_reconnect(&self, old_pnp: &str, old_storage: &StorageInfo) -> Result<(), SourceError> {
        let mut devices = list_devices(self.options.timeouts.connect)?;
        // The same PnP id first: it is the same phone on the same port.
        devices.sort_by_key(|d| d.pnp_id != old_pnp);
        let mut last_err = SourceError::new(ErrorKind::Disconnected, "the phone is not connected");
        for device in devices {
            let worker = match spawn_device(&device.pnp_id, &self.options) {
                Ok(w) => w,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };
            let details =
                match worker
                    .call(self.options.timeouts.list, "reading the device properties", |d| d.details())
                {
                    Ok(d) => d,
                    Err(e) => {
                        last_err = e;
                        continue;
                    }
                };
            let same_phone = if self.details.serial.is_empty() {
                device.pnp_id == old_pnp
            } else {
                details.serial == self.details.serial
            };
            if !same_phone {
                continue;
            }
            let storage = details
                .storages
                .iter()
                .find(|s| s.id == old_storage.id)
                .or_else(|| details.storages.iter().find(|s| s.description == old_storage.description))
                .cloned();
            let Some(storage) = storage else {
                last_err = choose_storage(&details.storages, Some(&old_storage.description))
                    .err()
                    .unwrap_or(last_err);
                continue;
            };
            *self.connection() = Connection { worker, pnp_id: device.pnp_id, storage };
            return Ok(());
        }
        Err(last_err)
    }

    /// The children of the object `parent_id`, whose path is `path`: only to tell `progress`.
    fn children(
        &self,
        parent_id: &str,
        path: &str,
        progress: &ListProgress<'_>,
    ) -> Result<Vec<ListedObject>, SourceError> {
        let worker = self.worker();
        let timeouts = self.options.timeouts;
        let mode = self.options.props;
        let parent = parent_id.to_string();
        tell_progress(progress, path, 0, 0)?;
        let ids = worker.call(timeouts.list, "listing a folder", move |d| {
            let ids = d.child_ids(&parent)?;
            // The driver goes on listing the files that PhotoCoop deleted. When the phone does not
            // give its own list, that of the driver is better than none.
            match d.on_the_phone(&parent, ids.clone()) {
                Err(err) if !matches!(err.kind, ErrorKind::Disconnected | ErrorKind::Timeout) => Ok(ids),
                other => other,
            }
        })?;
        tell_progress(progress, path, 0, ids.len())?;
        let batch = if self.details.bulk_properties && mode == crate::PropsMode::Bulk {
            BULK_BATCH
        } else {
            PER_OBJECT_BATCH
        };
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(batch) {
            let chunk = chunk.to_vec();
            // The bulk request has its own timeout inside; leave it room to report it first.
            let infos =
                worker.call(timeouts.list + Duration::from_secs(5), "reading file properties", move |d| {
                    d.infos(&chunk, mode, timeouts.list)
                })?;
            out.extend(infos);
            tell_progress(progress, path, out.len(), ids.len())?;
        }
        Ok(out)
    }

    /// Finds the object id of a path relative to the storage root.
    fn resolve(&self, path: &str, want_dir: bool) -> Result<String, SourceError> {
        let mut id = self.storage().id;
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for (i, part) in parts.iter().enumerate() {
            let is_last = i + 1 == parts.len();
            let children = self.children(&id, path, &|_, _, _| true)?;
            let fits = |c: &&ListedObject| if is_last { c.is_dir == want_dir } else { c.is_dir };
            let found = children
                .iter()
                .filter(fits)
                .find(|c| c.name == *part)
                .or_else(|| children.iter().filter(fits).find(|c| c.name.eq_ignore_ascii_case(part)));
            id = match found {
                Some(c) => c.id.clone(),
                None => {
                    let so_far = parts[..=i].join("/");
                    return Err(SourceError::new(
                        ErrorKind::NotFound,
                        format!("\"{so_far}\" not found on the phone"),
                    ));
                }
            };
        }
        Ok(id)
    }

    /// Lists one folder (not recursive), with every object, hidden ones included.
    pub fn list(&self, path: &str, progress: &ListProgress<'_>) -> Result<Vec<ListedObject>, SourceError> {
        let id = self.resolve(path, true)?;
        let mut children = self.children(&id, path, progress)?;
        children.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        Ok(children)
    }

    /// The thumbnail the phone keeps for a photo or a video, usually a small JPEG.
    pub fn thumbnail(&self, entry: &SourceEntry) -> Result<Vec<u8>, SourceError> {
        let object_id = match &entry.locator {
            Some(id) => id.clone(),
            None => self.resolve(&entry.path, false)?,
        };
        self.worker()
            .call(self.options.timeouts.read, "reading a thumbnail", move |d| d.thumbnail(&object_id))
    }
}

impl Source for MtpSource {
    fn id(&self) -> &str {
        &self.id
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn walk(
        &self,
        root: &str,
        rules: &ScanRules,
        visit: &mut dyn FnMut(SourceEntry),
    ) -> Result<WalkStats, SourceError> {
        self.walk_slowly(root, rules, &|_, _, _| true, visit)
    }

    fn walk_slowly(
        &self,
        root: &str,
        rules: &ScanRules,
        progress: &ListProgress<'_>,
        visit: &mut dyn FnMut(SourceEntry),
    ) -> Result<WalkStats, SourceError> {
        let root = root.trim_matches('/');
        // Finding the folder can take a while too, on a phone just plugged in.
        tell_progress(progress, root, 0, 0)?;
        let root_id = self.resolve(root, true)?;
        walk_tree(
            root,
            root_id,
            rules,
            &mut |id: &String, path| {
                Ok(self
                    .children(id, path, progress)?
                    .into_iter()
                    .map(|o| {
                        if o.is_dir {
                            Node::Dir { name: o.name, handle: o.id }
                        } else {
                            Node::File { name: o.name, size: o.size, modified: o.modified, handle: o.id }
                        }
                    })
                    .collect())
            },
            &|id| Some(id.clone()),
            visit,
        )
    }

    fn clock(&self) -> Clock {
        Clock::WallClock
    }

    fn reconnect(&self, wait: Duration) -> Result<(), SourceError> {
        MtpSource::reconnect(self, wait)
    }

    /// Object ids may change after a reconnection: lists again the folders of `entries`, and
    /// only those.
    fn refresh(&self, entries: &mut [SourceEntry]) -> Result<(), SourceError> {
        let mut by_folder: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, entry) in entries.iter().enumerate() {
            let folder = entry.path.rsplit_once('/').map_or("", |(folder, _)| folder);
            by_folder.entry(folder.to_string()).or_default().push(i);
        }
        for (folder, indexes) in by_folder {
            let children = match self.list(&folder, &|_, _, _| true) {
                Ok(children) => children,
                Err(err) if err.kind == ErrorKind::NotFound => Vec::new(),
                Err(err) => return Err(err),
            };
            let ids: HashMap<&str, &str> =
                children.iter().filter(|c| !c.is_dir).map(|c| (c.name.as_str(), c.id.as_str())).collect();
            for i in indexes {
                entries[i].locator = ids.get(entries[i].name()).map(|id| id.to_string());
            }
        }
        Ok(())
    }

    fn deleter(&self) -> Result<Box<dyn Deleter + '_>, SourceError> {
        let pnp_id = self.connection().pnp_id.clone();
        let worker = Worker::spawn("photocoop-wpd-write", self.options.timeouts.connect, move || {
            Device::open_for_writing(&pnp_id)
        })?;
        Ok(Box::new(MtpDeleter { worker, timeout: self.options.timeouts.list }))
    }

    fn open(&self, entry: &SourceEntry) -> Result<Box<dyn Read + Send + '_>, SourceError> {
        let object_id = match &entry.locator {
            Some(id) => id.clone(),
            None => self.resolve(&entry.path, false)?,
        };
        let worker = self.worker();
        let (handle, optimal) =
            worker.call(self.options.timeouts.read, "opening a file", move |d| d.open_stream(&object_id))?;
        // Read whole multiples of the driver's buffer.
        let optimal = (optimal as usize).max(64 * 1024);
        let chunk = self.options.chunk_size.max(optimal).div_ceil(optimal) * optimal;
        Ok(Box::new(MtpReader {
            worker,
            handle,
            chunk,
            timeout: self.options.timeouts.read,
            buf: Vec::new(),
            pos: 0,
            eof: false,
        }))
    }

    /// Needs an Android phone.
    fn read_at(&self, entry: &SourceEntry, offset: u64, len: usize) -> Result<Vec<u8>, SourceError> {
        let object_id = match &entry.locator {
            Some(id) => id.clone(),
            None => self.resolve(&entry.path, false)?,
        };
        let len = u32::try_from(len)
            .map_err(|_| SourceError::new(ErrorKind::Unsupported, "too many bytes asked at once"))?;
        self.worker().call(self.options.timeouts.read, "reading a piece of a file", move |d| {
            d.read_at(&object_id, offset, len)
        })
    }
}

/// The connection for writing. Dropping it ends its worker, which closes the device.
struct MtpDeleter {
    worker: Worker<Device>,
    timeout: Duration,
}

impl Deleter for MtpDeleter {
    fn delete(&self, entry: &SourceEntry) -> Result<Deleted, SourceError> {
        // Only by the id found when listing: a path could resolve to another file.
        let object_id = entry.locator.clone().ok_or_else(|| {
            SourceError::new(ErrorKind::NotFound, format!("\"{}\" has no id on the phone", entry.path))
        })?;
        let (name, size, modified) = (entry.name().to_string(), entry.size, entry.modified);
        self.worker.call(self.timeout, "deleting a file", move |d| {
            if !d.unchanged(&object_id, &name, size, modified)? {
                return Ok(Deleted::Changed);
            }
            d.delete(&object_id)?;
            Ok(Deleted::Yes)
        })
    }
}

/// A file being read from the phone, one chunk per worker call.
struct MtpReader {
    worker: Arc<Worker<Device>>,
    handle: u64,
    chunk: usize,
    timeout: Duration,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl Read for MtpReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.buf.len() {
            if self.eof {
                return Ok(0);
            }
            let (handle, chunk) = (self.handle, self.chunk);
            let data =
                self.worker.call(self.timeout, "reading from the phone", move |d| d.read(handle, chunk))?;
            // `Device::read` returns less than asked only at the end of the file.
            self.eof = data.len() < chunk;
            self.buf = data;
            self.pos = 0;
            if self.buf.is_empty() {
                return Ok(0);
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Drop for MtpReader {
    fn drop(&mut self) {
        let handle = self.handle;
        self.worker.post(move |d| d.close_stream(handle));
    }
}
