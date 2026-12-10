//! PhotoCoop core: the logic shared by the CLI and the app, with no UI dependency.
//!
//! - [`source`]: the [`Source`] trait every origin of photos implements.
//! - [`local`]: a folder on the computer as a source; [`mock`]: an in-memory phone for tests.
//! - [`scan`]: which folders and files to look at, with the Android defaults.
//! - [`walk`]: a recursive walker that applies the scan rules to any tree of folders.
//! - [`paths`]: turning a source path into a safe local path.
//! - [`verified_copy`]: copying a file through a temporary name, verified by BLAKE3.

pub mod local;
pub mod mock;
pub mod paths;
pub mod scan;
pub mod source;
pub mod verified_copy;
pub mod walk;

pub use source::{Clock, ErrorKind, Source, SourceEntry, SourceError};
