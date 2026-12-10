//! The `network` module carries worker requests between `peg connect` and `peg serve`.
//! The listener binds to loopback so remote workers can use SSH port forwarding.

use super::{
    CliError, GlobalArgs,
    agent::{self, AgentCommand},
    session::{Session, machine_name},
};
use crate::error::Error;
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    time::Duration,
};

/// `ServeArgs` selects the local listener address.
#[derive(Debug, Args)]
pub struct ServeArgs {
    #[arg(long, default_value = "127.0.0.1:8080")]
    /// Loopback address and port on the planning machine.
    pub addr: SocketAddr,
}

/// `ConnectArgs` sends one agent command to a Peg listener.
#[derive(Debug, Args)]
pub struct ConnectArgs {
    /// Worker listener address or the local endpoint of an SSH tunnel.
    pub addr: String,
    #[command(subcommand)]
    command: RemoteCommand,
}

/// [`RemoteCommand`] limits the client interface to operations accepted by the worker listener.
#[derive(Debug, Subcommand)]
enum RemoteCommand {
    /// Runs a worker command against the server's database.
    #[command(subcommand)]
    Agent(AgentCommand),
}

/// [`Request`] identifies the worker and the command to run against the host database.
#[derive(Serialize, Deserialize)]
struct Request {
    project: Option<String>,
    agent: String,
    machine: String,
    command: AgentCommand,
}

/// [`Reply`] carries the worker result or the error kind and message returned by the host.
#[derive(Serialize, Deserialize)]
enum Reply {
    Ok(Value),
    Error { kind: String, message: String },
}

/// Serves one worker operation per connection against the database selected at startup.
pub fn serve(global: &GlobalArgs, args: ServeArgs) -> Result<(), CliError> {
    if !args.addr.ip().is_loopback() {
        return Err(Error::InvalidInput(
            "use a loopback address and forward it over SSH for remote access".into(),
        )
        .into());
    }
    Session::open(global)?;
    let listener = TcpListener::bind(args.addr)?;
    eprintln!("Listening on {}", listener.local_addr()?);
    for stream in listener.incoming() {
        let mut stream = stream?;
        if let Err(err) = handle(global, &mut stream) {
            eprintln!("worker connection: {err}");
        }
    }
    Ok(())
}

/// Returns the same result and error kind as a local worker command.
pub fn connect(global: &GlobalArgs, args: ConnectArgs) -> Result<(), CliError> {
    let RemoteCommand::Agent(command) = args.command;
    let value = request(global, &args.addr, command)?;
    println!("{value}");
    Ok(())
}

/// Executes a worker command against the database selected by the listener.
pub(super) fn request(
    global: &GlobalArgs,
    addr: &str,
    command: AgentCommand,
) -> Result<Value, CliError> {
    let req = Request {
        project: global.project.as_ref().map(ToString::to_string),
        agent: global
            .agent
            .clone()
            .ok_or(CliError::MissingOption("--agent"))?,
        machine: machine_name(),
        command,
    };
    let mut stream = TcpStream::connect(addr)?;
    timeout(&stream)?;
    send(&mut stream, &req)?;
    match receive(&stream, 32 * 1024 * 1024)? {
        Reply::Ok(value) => Ok(value),
        Reply::Error { kind, message } => Err(CliError::Remote { kind, message }),
    }
}

/// Reads one worker request, applies it to the host database, and sends the result.
fn handle(global: &GlobalArgs, stream: &mut TcpStream) -> Result<(), CliError> {
    timeout(stream)?;
    let result = receive(stream, 1024 * 1024).and_then(|req: Request| {
        let project = req
            .project
            .map(|s| s.parse())
            .transpose()
            .map_err(|e: String| Error::InvalidInput(e.into()))?;
        let options = GlobalArgs {
            db: global.db.clone(),
            agent: Some(req.agent),
            project,
            json: true,
        };
        agent::execute(&options, req.command, &req.machine)
    });
    let reply = match result {
        Ok(value) => Reply::Ok(value),
        Err(err) => Reply::Error {
            kind: err.kind().to_owned(),
            message: err.to_string(),
        },
    };
    send(stream, &reply)
}

/// Limits socket reads and writes to ten seconds.
fn timeout(stream: &TcpStream) -> io::Result<()> {
    let timeout = Some(Duration::from_secs(10));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)
}

/// Writes one JSON message followed by its newline delimiter.
fn send(stream: &mut TcpStream, value: &impl Serialize) -> Result<(), CliError> {
    let mut frame = serde_json::to_vec(value)?;
    frame.push(b'\n');
    stream.write_all(&frame)?;
    Ok(())
}

/// Reads a newline-delimited JSON message within the receiver's byte limit.
fn receive<T: DeserializeOwned>(stream: &TcpStream, limit: u64) -> Result<T, CliError> {
    use std::io::Read;
    let mut frame = Vec::new();
    BufReader::new(stream.take(limit + 1)).read_until(b'\n', &mut frame)?;
    if frame.len() as u64 > limit || frame.last() != Some(&b'\n') {
        return Err(Error::InvalidInput("incomplete or oversized worker message".into()).into());
    }
    Ok(serde_json::from_slice(&frame)?)
}
