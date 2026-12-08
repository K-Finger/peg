// Peg entry point. Will host the CLI parser (clap) once commands are implemented.
// Currently prints the version.

fn main() {
    println!("peg v{}", env!("CARGO_PKG_VERSION"));
}
