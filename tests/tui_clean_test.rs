use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tokensave::global_db::{normalize_project_key, GlobalDb};

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .args(["tui", "clean"])
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
        .stdin(Stdio::null())
        .output()
        .expect("run tokensave tui clean")
}

fn json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("structured clean report")
}

#[tokio::test]
async fn tui_clean_reports_registry_write_failures() {
    let home = tempfile::tempdir().unwrap();
    let registry = tokensave::config::get_global_tokensave_dir(home.path()).join("global.db");
    let stale = home.path().join("old");
    let db = GlobalDb::open_at(&registry).await.unwrap();
    db.upsert(&stale, 0).await;
    drop(db);
    let database = libsql::Builder::new_local(&registry).build().await.unwrap();
    database
        .connect()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_delete BEFORE DELETE ON projects
             BEGIN SELECT RAISE(ABORT, 'fixture rejects deletion'); END",
        )
        .await
        .unwrap();
    drop(database);

    let stale = normalize_project_key(&stale);
    let output = run(
        home.path(),
        &["--json", "--global", "--select", &stale, "--yes"],
    );
    assert!(!output.status.success());
    let outcome: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["removed"], 0);
    assert_eq!(outcome["skipped"], 0);
    assert_eq!(outcome["failed"], 1);
    assert!(outcome["error"]
        .as_str()
        .unwrap()
        .contains("fixture rejects deletion"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("fixture rejects deletion"));
    assert_eq!(
        json(&run(home.path(), &["--json", "--global"]))["eligible"],
        serde_json::json!([stale])
    );
}

#[tokio::test]
async fn tui_clean_previews_and_removes_only_the_confirmed_subset() {
    let home = tempfile::tempdir().unwrap();
    let args = ["--json", "--global"];
    assert_eq!(
        json(&run(home.path(), &args))["eligible"],
        serde_json::json!([])
    );
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);

    let first = home.path().join("old-a");
    let second = home.path().join("old-b");
    let active = home.path().join("active");
    std::fs::create_dir_all(tokensave::config::get_tokensave_dir(&active)).unwrap();
    let registry = tokensave::config::get_global_tokensave_dir(home.path()).join("global.db");
    let db = GlobalDb::open_at(&registry).await.unwrap();
    for path in [&first, &second, &active] {
        db.upsert(path, 0).await;
    }
    drop(db);

    let first = normalize_project_key(&first);
    let second = normalize_project_key(&second);
    let active = normalize_project_key(&active);
    let preview = json(&run(home.path(), &args));
    assert!(preview["project"].is_null());
    let mut expected_eligible = [&first, &second];
    expected_eligible.sort_unstable();
    assert_eq!(preview["eligible"], serde_json::json!(expected_eligible));

    let unconfirmed = run(home.path(), &["--json", "--global", "--select", &first]);
    assert!(!unconfirmed.status.success());
    let out_of_scope = run(
        home.path(),
        &["--json", "--project", &first, "--select", &second, "--yes"],
    );
    assert!(!out_of_scope.status.success());
    assert!(String::from_utf8_lossy(&out_of_scope.stderr).contains("not eligible in this scope"));
    let dry_run = run(
        home.path(),
        &[
            "--json",
            "--global",
            "--dry-run",
            "--select",
            &first,
            "--yes",
        ],
    );
    assert!(!dry_run.status.success());
    assert_eq!(json(&run(home.path(), &args)), preview);

    let outcome = json(&run(
        home.path(),
        &["--json", "--global", "--select", &first, "--yes"],
    ));
    assert_eq!(outcome, serde_json::json!({"removed": 1, "skipped": 0}));
    assert_eq!(
        json(&run(home.path(), &args))["eligible"],
        serde_json::json!([second])
    );
    let mut remaining = GlobalDb::read_project_paths(&registry).await.unwrap();
    remaining.sort_unstable();
    // On Windows an existing path can canonicalize differently from a missing path.
    let mut expected_remaining = [active, second];
    expected_remaining.sort_unstable();
    assert_eq!(remaining, expected_remaining);
}
