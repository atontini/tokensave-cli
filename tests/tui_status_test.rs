use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::tempdir;
use tokensave::tokensave::TokenSave;

fn run(project: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .args(args)
        .current_dir(project)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
        .stdin(Stdio::null())
        .output()
        .expect("run tokensave")
}

#[tokio::test]
async fn status_json_matches_existing_index_statistics() {
    let project = tempdir().unwrap();
    let home = tempdir().unwrap();
    let src = project.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("lib.rs"), "pub fn example() {}\n").unwrap();
    let graph = TokenSave::init(project.path()).await.unwrap();
    graph.index_all().await.unwrap();
    let expected = serde_json::to_value(graph.get_stats().await.unwrap()).unwrap();
    let database = graph.db_path();
    drop(graph);
    let database_before = std::fs::read(&database).unwrap();
    #[cfg(unix)]
    {
        let mut permissions = std::fs::metadata(&database).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&database, permissions).unwrap();
    }

    let output = run(&src, home.path(), &["tui", "status", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: Value = serde_json::from_slice(&output.stdout).unwrap();
    for key in [
        "file_count",
        "node_count",
        "edge_count",
        "files_by_language",
        "nodes_by_kind",
        "last_sync_at",
    ] {
        assert_eq!(snapshot[key], expected[key], "{key}");
    }
    assert_eq!(snapshot["files_by_language"]["Rust"], 1);
    assert_eq!(
        Path::new(snapshot["project_root"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        project.path().canonicalize().unwrap(),
    );
    assert_eq!(snapshot["index_sync_in_progress"], false);
    assert_eq!(snapshot["commits_since_index_update"], Value::Null);
    assert!(
        std::fs::read(database).unwrap() == database_before,
        "reading Status should leave the existing database unchanged"
    );
}

#[test]
fn missing_index_and_noninteractive_entry_leave_the_project_untouched() {
    let project = tempdir().unwrap();
    let home = tempdir().unwrap();
    // Explicit paths keep this fixture isolated from any index above the temp directory.
    let path = project.path().to_str().unwrap();
    let snapshot = run(
        project.path(),
        home.path(),
        &["tui", "status", path, "--json"],
    );
    assert!(!snapshot.status.success());
    assert!(snapshot.stdout.is_empty());
    assert!(String::from_utf8_lossy(&snapshot.stderr).contains("tokensave init"));

    let interactive = run(project.path(), home.path(), &["tui", "status", path]);
    assert_eq!(interactive.status.code(), Some(1));
    assert!(interactive.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&interactive.stderr);
    assert!(stderr.contains("tokensave tui status --json"), "{stderr}");
    assert!(!project.path().join(".tokensave").exists());
    assert!(!home.path().join(".tokensave").join("monitor.mmap").exists());
}
