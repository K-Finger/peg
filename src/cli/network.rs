// `network.rs` defines `peg serve` (central server) and `peg connect` (remote client).
// Both return `CliError::NotImplemented` for now.

use clap::Args;

use super::{CliError, GlobalArgs};

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Address to listen on. Defaults to loopback; pass 0.0.0.0:PORT to expose it.
    #[arg(long, default_value = "127.0.0.1:8080")]
    pub addr: String,
}

#[derive(Debug, Args)]
pub struct ConnectArgs {
    /// Server address, e.g. 192.168.1.100:8080.
    pub addr: String,
}

pub fn serve(_global: &GlobalArgs, _args: ServeArgs) -> Result<(), CliError> {
    Err(CliError::NotImplemented("serve"))
}

pub fn connect(_global: &GlobalArgs, _args: ConnectArgs) -> Result<(), CliError> {
    Err(CliError::NotImplemented("connect"))
}
