// Peg entry point: parses the command line and hands off to the `cli` module.

use std::process::ExitCode;

use clap::Parser;
use peg::cli::{self, Cli};

fn main() -> ExitCode {
    match cli::run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
