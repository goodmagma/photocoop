//! PhotoCoop core: the logic shared by the CLI and the app, with no UI dependency.
//!
//! - [`source`]: the [`Source`] trait every origin of photos implements.
//! - [`local`]: a folder on the computer as a source; [`mock`]: an in-memory phone for tests.
//! - [`scan`]: which folders and files to look at, with the Android defaults.
//! - [`walk`]: a recursive walker that applies the scan rules to any tree of folders.
//! - [`datetime`], [`name_date`], [`metadata`], [`dating`]: when a photo was taken.
//! - [`thumbnail`], [`video_start`]: a small picture of a photo or a video, reading little of it.
//! - [`places`]: the name of the town a photo was taken in, with no network.
//! - [`archive`]: the archive folder; [`index`]: the SQLite index of what it holds;
//!   [`folders`]: its folders, by year and month or chosen by the user.
//! - [`vectors`]: what the search by description keeps of each photo; [`wire`]: how the app talks
//!   to the program of its model.
//! - [`listing`]: listing the photos of a phone or a folder; [`import`]: copying them;
//!   [`free`]: deleting from the phone what is safe in the archive.
//! - [`paths`]: turning a source path into a safe local path.
//! - [`verified_copy`]: copying a file through a temporary name, verified by BLAKE3.
//! - [`platform`]: time zone, free space, hidden files and the battery.

pub mod archive;
pub mod datetime;
pub mod dating;
pub mod folders;
pub mod free;
pub mod import;
pub mod index;
pub mod listing;
pub mod local;
pub mod metadata;
pub mod mock;
pub mod name_date;
pub mod paths;
pub mod places;
pub mod platform;
pub mod scan;
pub mod source;
pub mod thumbnail;
pub mod vectors;
pub mod verified_copy;
pub mod video_start;
pub mod walk;
pub mod wire;

pub use source::{Clock, Deleted, Deleter, ErrorKind, ListProgress, Source, SourceEntry, SourceError};
