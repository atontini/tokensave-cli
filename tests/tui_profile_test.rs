use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tokensave::profile::recorder::Sample;
use tokensave::profile::storage::Store;
use tokensave::profile::{IndexPhase, McpPhase, Recorder};

#[test]
fn profile_snapshot_matches_the_existing_report_and_adds_evidence() {
    let home = tempfile::tempdir().unwrap();
    let settings = home.path().join("settings");
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_tokensave"))
            .args(args)
            .current_dir(home.path())
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("TOKENSAVE_USER_CONFIG_DIR", &settings)
            .env("TOKENSAVE_TELEMETRY", "off")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let args = ["tui", "profile", "report", "--json", "--mcp"];
    assert_eq!(run(&args)["engines"], serde_json::json!({}));
    assert!(!settings.exists());

    let recorder = Recorder::new();
    for phase in [McpPhase::GraphTraversal.into(), IndexPhase::Total.into()] {
        recorder.record(
            phase,
            Sample {
                inclusive_us: 2_000,
                ..Sample::default()
            },
        );
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    Store::new(settings.join("profile"), 7, 64 * 1024)
        .flush(&recorder.drain(), now)
        .unwrap();
    let snapshot = run(&args);
    let ordinary = run(&["profile", "report", "--json", "--mcp"]);
    assert_eq!(snapshot["window"], "24h");
    assert_eq!(snapshot["scope"], "global");
    assert_eq!(snapshot["engines"], ordinary["engines"]);
    assert_eq!(snapshot["engines"]["libsql"]["rows"][0]["total_ms"], 2.0);
    assert_eq!(
        snapshot["engines"]["libsql"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(snapshot["bottlenecks"]["libsql"].is_array());
}
