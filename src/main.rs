//! `main.rs` is the `peg` binary. It passes the parsed command line to `cli::run` and prints
//! any error to stderr, as JSON with `--json`, exiting with the error's code.

use std::process::ExitCode;

use clap::Parser;
use peg::cli::{self, Cli};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.global.json;
    match cli::run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if json {
                let error = serde_json::json!({
                    "error": { "kind": err.kind(), "message": err.to_string() }
                });
                eprintln!("{error}");
            } else {
                eprintln!("error: {err}");
            }
            ExitCode::from(err.exit_code())
        }
    }
}
