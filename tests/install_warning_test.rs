#![cfg(not(windows))]

use std::fs;
use std::io::ErrorKind;
use std::process::Command;
use std::time::Duration;

const BUSY_RETRIES: usize = 20;
const BUSY_BACKOFF: Duration = Duration::from_millis(50);

#[test]
fn global_install_warns_when_binary_is_under_cargo_target() {
    let home = tempfile::tempdir().expect("temp home");
    let scratch = tempfile::tempdir().expect("temp build root");
    let binary = scratch
        .path()
        .join("target")
        .join("debug")
        .join("tokensave");
    fs::create_dir_all(binary.parent().expect("binary parent")).expect("create target/debug");
    fs::copy(env!("CARGO_BIN_EXE_tokensave"), &binary).expect("copy tokensave binary");

    let mut command = Command::new(&binary);
    command
        .args(["install", "--agent", "claude", "--git-hook", "no"])
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("CLAUDE_CONFIG_DIR");
    // A child that another test forks during the copy above can hold the new
    // executable open for writing until it calls exec.
    let mut result = command.output();
    for _ in 0..BUSY_RETRIES {
        match &result {
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(BUSY_BACKOFF);
                result = command.output();
            }
            _ => break,
        }
    }
    let output = result.expect("run tokensave install");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("agent config references Cargo build output"));
    assert!(stderr.contains("cargo clean"));

    let settings = fs::read_to_string(home.path().join(".claude").join("settings.json"))
        .expect("Claude settings");
    assert!(settings.contains("/target/debug/tokensave"));
}
