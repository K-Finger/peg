// `main.rs` is the `peg` binary. It passes the parsed command line to `cli::run` and prints
// any error to stderr with a failure exit code.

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
