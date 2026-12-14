//! `busfactor-rs` command-line tool. Subcommands (`compute`, `analyze`,
//! `report`) arrive with M1–M4.

use clap::Parser;

/// Bus factor analysis of git repositories.
#[derive(Debug, Parser)]
#[command(name = "busfactor-rs", version, about)]
struct Cli {}

fn main() {
    let _cli = Cli::parse();
}
