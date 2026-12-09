// `peg board`: launches the TUI. The TUI itself will live in its own module.

use super::{CliError, GlobalArgs};

pub fn run(_global: &GlobalArgs) -> Result<(), CliError> {
    Err(CliError::NotImplemented("board"))
}
