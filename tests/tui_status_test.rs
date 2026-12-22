use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::tempdir;
use tokensave::branch_meta::{save_branch_meta, BranchMeta};
use tokensave::global_db::{normalize_project_key, GlobalDb};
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

#[tokio::test]
async fn status_json_reads_the_requested_branch_instead_of_the_checkout() {
    let project = tempdir().unwrap();
    let home = tempdir().unwrap();
    let root = project.path();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .expect("run git");
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-b", "main"]);
    std::fs::write(root.join("lib.rs"), "pub fn on_main() {}\n").unwrap();
    let graph = TokenSave::init(root).await.unwrap();
    graph.index_all().await.unwrap();
    let main_db = graph.db_path();
    drop(graph);

    // Track a copy of the index, then grow only the default branch's index.
    let state = tokensave::config::get_tokensave_dir(root);
    std::fs::copy(&main_db, state.join("feature.db")).unwrap();
    std::fs::write(root.join("extra.rs"), "pub fn extra() {}\n").unwrap();
    let graph = TokenSave::open(root).await.unwrap();
    graph.index_all().await.unwrap();
    drop(graph);
    let mut meta = BranchMeta::new("main");
    meta.add_branch("feature", "feature.db", "main");
    save_branch_meta(&state, &meta).unwrap();

    let status = |args: &[&str]| {
        let mut command = vec!["tui", "status", "--json"];
        command.extend(args);
        run(root, home.path(), &command)
    };
    let snapshot = |args: &[&str]| -> Value {
        let output = status(args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let checkout = snapshot(&[]);
    assert_eq!(checkout["index_branch"], "main");
    assert_eq!(checkout["file_count"], 2);
    let feature = snapshot(&["--branch", "feature"]);
    assert_eq!(feature["checkout_branch"], "main");
    assert_eq!(feature["index_branch"], "feature");
    assert_eq!(feature["file_count"], 1);

    let untracked = status(&["--branch", "absent"]);
    assert!(!untracked.status.success());
    assert!(untracked.stdout.is_empty());
    assert!(String::from_utf8_lossy(&untracked.stderr).contains("'absent' is not tracked"));
}

#[test]
fn branch_list_reports_unusable_metadata() {
    let project = tempdir().unwrap();
    let home = tempdir().unwrap();
    let state = tokensave::config::get_tokensave_dir(project.path());
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("branch-meta.json"), "{ not json").unwrap();
    let path = project.path().to_str().unwrap();
    let output = run(
        project.path(),
        home.path(),
        &["tui", "branch", "list", "--path", path, "--json"],
    );
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Could not read the branch metadata"));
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

#[test]
fn tui_list_returns_empty_inventory_without_creating_a_registry() {
    let project = tempdir().unwrap();
    let home = tempdir().unwrap();
    // Keep an index in a parent directory outside the fixture's discovery scope.
    std::fs::create_dir(project.path().join(".git")).unwrap();
    let output = run(project.path(), home.path(), &["tui", "list", "--json"]);
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        serde_json::json!([])
    );
    let branches = run(
        project.path(),
        home.path(),
        &["tui", "branch", "list", "--json"],
    );
    assert!(branches.status.success(), "{:?}", branches.stderr);
    let snapshot: Value = serde_json::from_slice(&branches.stdout).unwrap();
    assert_eq!(snapshot["default_branch"], Value::Null);
    assert_eq!(snapshot["branches"], serde_json::json!([]));
    let interactive = run(project.path(), home.path(), &["tui", "list"]);
    assert!(!interactive.status.success());
    assert!(String::from_utf8_lossy(&interactive.stderr).contains("tokensave tui list --json"));
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(project.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn tui_list_inventories_each_tracked_branch_and_keeps_stale_entries() {
    let project = tempdir().unwrap();
    let home = tempdir().unwrap();
    let graph = TokenSave::init(project.path()).await.unwrap();
    let state = tokensave::config::get_tokensave_dir(project.path());
    drop(graph);
    let mut meta = BranchMeta::new("main");
    meta.add_branch("feature/missing", "missing.db", "main");
    meta.branches
        .get_mut("feature/missing")
        .unwrap()
        .last_synced_at = String::new();
    meta.branches.get_mut("main").unwrap().last_synced_at = "123".into();
    save_branch_meta(&state, &meta).unwrap();

    let registry = tokensave::config::get_global_tokensave_dir(home.path()).join("global.db");
    let stale = project.path().join("deleted-project");
    let db = GlobalDb::open_at(&registry).await.unwrap();
    db.upsert(project.path(), 0).await;
    db.upsert(&stale, 0).await;
    drop(db);
    let registry_before = std::fs::read(&registry).unwrap();
    let output = run(project.path(), home.path(), &["tui", "list", "--json"]);
    assert!(output.status.success(), "{:?}", output.stderr);
    let Value::Array(mut rows) = serde_json::from_slice(&output.stdout).unwrap() else {
        panic!("expected an array of project indexes");
    };
    let path = normalize_project_key(project.path());
    // On Windows an existing project can be canonicalized to its long path,
    // while a deleted path may keep the short spelling and sort differently.
    let stale_row = serde_json::json!({
        "path": normalize_project_key(stale),
        "branch": null,
        "index_present": false,
    });
    let stale_index = rows
        .iter()
        .position(|row| row == &stale_row)
        .expect("stale registration appears in the inventory");
    rows.remove(stale_index);
    assert_eq!(
        Value::Array(rows),
        serde_json::json!([
            {"path": path, "branch": "feature/missing", "index_present": false},
            {"path": path, "branch": "main", "index_present": true}
        ])
    );
    let overview = run(project.path(), home.path(), &["dashboard", "--json"]);
    assert!(overview.status.success(), "{:?}", overview.stderr);
    let overview: Value = serde_json::from_slice(&overview.stdout).unwrap();
    assert_eq!(overview["projects"], 2);
    assert_eq!(overview["indexes"], 3);
    assert_eq!(overview["indexes_on_disk"], 1);
    assert_eq!(overview["destinations"].as_array().unwrap().len(), 6);
    assert_eq!(
        overview["destinations"][1]["command"],
        "tokensave tui list --json"
    );
    assert_eq!(std::fs::read(&registry).unwrap(), registry_before);

    let project_arg = project.path().to_str().unwrap();
    let branches = run(
        home.path(),
        home.path(),
        &["tui", "branch", "list", "--path", project_arg, "--json"],
    );
    assert!(branches.status.success(), "{:?}", branches.stderr);
    let snapshot: Value = serde_json::from_slice(&branches.stdout).unwrap();
    assert_eq!(snapshot["default_branch"], "main");
    assert_eq!(snapshot["project_sync_in_progress"], false);
    assert_eq!(
        snapshot["branches"],
        serde_json::json!([
            {"name": "feature/missing", "parent": "main", "index_bytes": null, "last_sync_unix_seconds": null},
            {"name": "main", "parent": null, "index_bytes": std::fs::metadata(state.join("tokensave.db")).unwrap().len(), "last_sync_unix_seconds": 123}
        ])
    );

    let interactive = run(project.path(), home.path(), &["tui", "branch", "list"]);
    assert_eq!(interactive.status.code(), Some(1));
    assert!(interactive.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&interactive.stderr).contains("tokensave tui branch list --json")
    );
}
