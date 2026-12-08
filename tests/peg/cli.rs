// Tests for the `peg` binary entry point in `src/main.rs`.

use std::process::Command;

#[test]
fn binary_prints_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_peg")).output().unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("peg v{}\n", env!("CARGO_PKG_VERSION"))
    );
}
