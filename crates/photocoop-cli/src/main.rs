//! `photocoop`: command-line tool for prototypes and debugging.
//!
//! M0 adds `photocoop mtp …`, to explore a phone over USB and measure how fast and how
//! reliable MTP is. The phone is opened read-only: no command writes to it or deletes from it.

mod fmt;
mod mtp;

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
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Mtp(args) => mtp::run(args),
    }
}
