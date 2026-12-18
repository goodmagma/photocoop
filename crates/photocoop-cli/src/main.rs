//! `photocoop`: command-line tool for prototypes and debugging.
//!
//! - `photocoop mtp …` (M0): explore a phone over USB, measure how fast and reliable MTP is.
//! - `photocoop import` (M1): the app's import, from the phone or a folder into the archive
//!   or another folder. `photocoop rescan` rebuilds the index of an archive.
//! - `photocoop free --plan` (M4): what freeing space on the phone would delete.
//! - `photocoop search` (trial, Windows only): find the photos of a folder by a description.
//!
//! The phone is opened read-only: no command writes to it or deletes from it. Freeing space
//! is done only from the app, after the user confirms.

mod fmt;
mod free;
mod import;
mod mtp;
#[cfg(windows)]
mod pieces;
#[cfg(windows)]
mod search;
#[cfg(windows)]
mod shell_image;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "photocoop", version, about = "PhotoCoop command-line tool")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Phones connected over USB (MTP). Read-only.
    Mtp(mtp::MtpArgs),
    /// Copy photos from the phone (or a folder) into the archive or another folder.
    Import(import::ImportArgs),
    /// Bring the index in line with an archive folder.
    Rescan(import::RescanArgs),
    /// What freeing space on the phone would delete. Lists only: nothing is deleted.
    Free(free::FreeArgs),
    /// Trial: find photos and videos of a folder by a description. Nothing in the folder changes.
    #[cfg(windows)]
    Search(search::SearchArgs),
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Mtp(args) => mtp::run(args),
        Command::Import(args) => import::run(args),
        Command::Rescan(args) => import::rescan(args),
        Command::Free(args) => free::run(args),
        #[cfg(windows)]
        Command::Search(args) => search::run(args),
    }
}
