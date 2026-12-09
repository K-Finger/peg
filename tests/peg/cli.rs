// Tests for the `peg` binary entry point in `src/main.rs`.

use std::process::Command;

#[test]
fn version_flag_prints_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_peg"))
        .arg("--version")
        .output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("peg {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unimplemented_command_fails_with_message() {
    let output = Command::new(env!("CARGO_BIN_EXE_peg"))
        .args(["task", "ready"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("not implemented")
    );
}

#[test]
fn bare_task_number_parses_and_bad_key_is_rejected() {
    let ok = Command::new(env!("CARGO_BIN_EXE_peg"))
        .args(["--project", "PEG", "task", "show", "14"])
        .output()
        .unwrap();
    assert_eq!(ok.status.code(), Some(1));
    assert!(
        String::from_utf8(ok.stderr)
            .unwrap()
            .contains("not implemented")
    );

    let bad = Command::new(env!("CARGO_BIN_EXE_peg"))
        .args(["task", "show", "PEG-x"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(
        String::from_utf8(bad.stderr)
            .unwrap()
            .contains("invalid task key")
    );
}
