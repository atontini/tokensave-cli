use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use tempfile::TempDir;
use tokensave::tokensave::{current_timestamp, TokenSave};
use tokensave::vuln_reachability_report::{
    check_root, decode_report, decode_value, open_for_view, ParsedVerdict,
};

mod constants {
    pub(super) const OSV_CACHE_KEY: &str = "osv_dependency_snapshot_v1";
}

fn run_cli(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("CODEX_HOME")
        .env("CLAUDE_CONFIG_DIR", home.join("claude"))
        .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
        .env("TOKENSAVE_TELEMETRY", "0")
        .stdin(Stdio::null())
        .output()
        .expect("run tokensave")
}

#[tokio::test]
async fn tui_vuln_reachability_json_matches_command_and_preserves_preflight() {
    let home = TempDir::new().expect("create temporary home");
    let uninitialized = TempDir::new().expect("create uninitialized dir");

    // Both commands must fail the read-only preflight on an uninitialized directory
    // before opening or creating a writable project cache, even with --online.
    // Name the path: discovery could otherwise find an index above the temporary
    // directory and run the online lookup against it.
    let uninitialized_path = uninitialized.path().to_str().expect("UTF-8 temp path");
    let legacy_uninit = run_cli(
        home.path(),
        uninitialized.path(),
        &["vuln-reachability", uninitialized_path, "--online"],
    );
    let tui_uninit = run_cli(
        home.path(),
        uninitialized.path(),
        &[
            "tui",
            "vuln-reachability",
            uninitialized_path,
            "--online",
            "--json",
        ],
    );
    assert!(!legacy_uninit.status.success());
    assert_eq!(tui_uninit.status.code(), legacy_uninit.status.code());
    assert!(legacy_uninit.stdout.is_empty());
    assert!(tui_uninit.stdout.is_empty());
    assert!(
        !tokensave::config::get_tokensave_dir(uninitialized.path()).exists(),
        "online preflight must not create project state in an uninitialized directory"
    );
    assert!(
        !tokensave::config::get_global_tokensave_dir(home.path()).exists(),
        "JSON snapshot must run before startup maintenance"
    );

    // Initialize a synthetic Go project with one queryable and one local/unresolved module.
    let project_dir = TempDir::new().expect("create synthetic project");
    let root = project_dir.path();
    std::fs::write(
        root.join("go.mod"),
        "module example.invalid/app\n\ngo 1.22\n\nrequire (\n\texample.invalid/lib v1.2.3\n\texample.invalid/local v0.0.0\n)\n\nreplace example.invalid/local => ./local\n",
    )
    .expect("write go.mod");
    std::fs::write(
        root.join("main.go"),
        "package main\n\nimport alias \"example.invalid/lib\"\n\nfunc Caller() {\n\talias.Affected()\n}\n",
    )
    .expect("write main.go");

    let project = TokenSave::init(root).await.expect("initialize project");
    project.index_all().await.expect("index synthetic project");
    project
        .db()
        .checkpoint()
        .await
        .expect("checkpoint empty cache");
    drop(project);

    let root_str = root.to_str().expect("UTF-8 temp path");
    let legacy_uncached = run_cli(home.path(), home.path(), &["vuln-reachability", root_str]);
    let tui_uncached = run_cli(
        home.path(),
        home.path(),
        &["tui", "vuln-reachability", root_str, "--json"],
    );
    assert!(
        legacy_uncached.status.success(),
        "{}",
        String::from_utf8_lossy(&legacy_uncached.stderr)
    );
    assert!(
        tui_uncached.status.success(),
        "{}",
        String::from_utf8_lossy(&tui_uncached.stderr)
    );
    assert_eq!(tui_uncached.stdout, legacy_uncached.stdout);
    let uncached_json: Value =
        serde_json::from_slice(&tui_uncached.stdout).expect("parse uncached JSON");
    assert_eq!(uncached_json["advisory_data_available"], false);
    assert!(uncached_json["advisory_data_age_seconds"].is_null());
    assert_eq!(uncached_json["queried_dependencies"], 1);
    assert_eq!(uncached_json["unresolved_dependencies"], 1);

    // Seed a synthetic cached OSV snapshot exercising all four reachability verdicts.
    let project = TokenSave::open(root).await.expect("reopen project");
    let checked_at = current_timestamp().unsigned_abs();
    let dependency = json!({
        "package": {
            "ecosystem": "Go",
            "name": "example.invalid/lib",
        },
        "version": "1.2.3",
    });
    let snapshot = json!({
        "checked_at": checked_at,
        "queries": [dependency],
        "advisories": [
            {
                "id": "SYNTH-REACHABLE-1",
                "dependency": {
                    "package": { "ecosystem": "Go", "name": "example.invalid/lib" },
                    "version": "1.2.3",
                },
                "symbols": [{ "import": "example.invalid/lib", "name": "Affected" }],
            },
            {
                "id": "SYNTH-IMPORTED-2",
                "dependency": {
                    "package": { "ecosystem": "Go", "name": "example.invalid/lib" },
                    "version": "1.2.3",
                },
                "symbols": [{ "import": "example.invalid/lib", "name": "Unused" }],
            },
            {
                "id": "SYNTH-UNKNOWN-3",
                "dependency": {
                    "package": { "ecosystem": "Go", "name": "example.invalid/lib" },
                    "version": "1.2.3",
                },
                "symbols": [],
            },
            {
                "id": "SYNTH-UNREACHABLE-4",
                "dependency": {
                    "package": { "ecosystem": "Go", "name": "example.invalid/lib" },
                    "version": "1.2.3",
                },
                "symbols": [{ "import": "example.invalid/lib/subpkg", "name": "Other" }],
            },
        ],
    });
    project
        .db()
        .set_metadata(
            constants::OSV_CACHE_KEY,
            &serde_json::to_string(&snapshot).expect("serialize synthetic snapshot"),
        )
        .await
        .expect("store synthetic snapshot");
    project
        .db()
        .checkpoint()
        .await
        .expect("checkpoint cached snapshot");
    drop(project);

    let legacy_cached = run_cli(home.path(), root, &["vuln-reachability"]);
    let tui_cached = run_cli(home.path(), root, &["tui", "vuln-reachability", "--json"]);
    assert!(
        legacy_cached.status.success(),
        "{}",
        String::from_utf8_lossy(&legacy_cached.stderr)
    );
    assert!(
        tui_cached.status.success(),
        "{}",
        String::from_utf8_lossy(&tui_cached.stderr)
    );
    let mut legacy_value: Value =
        serde_json::from_slice(&legacy_cached.stdout).expect("parse legacy JSON");
    let mut tui_value: Value = serde_json::from_slice(&tui_cached.stdout).expect("parse TUI JSON");
    assert!(legacy_value["advisory_data_age_seconds"].is_u64());
    assert!(tui_value["advisory_data_age_seconds"].is_u64());
    // Age in seconds can advance by 1 second across consecutive subprocesses; normalize after checking presence.
    legacy_value["advisory_data_age_seconds"] = json!(0);
    tui_value["advisory_data_age_seconds"] = json!(0);
    assert_eq!(tui_value, legacy_value);

    let report = check_root(root, false).await.expect("shared offline check");
    let parsed = decode_report(&report).expect("decode serialized report");
    assert!(parsed.advisory_data_available);
    assert!(parsed.advisory_data_age_seconds.is_some());
    assert_eq!(parsed.queried_dependencies, 1);
    assert_eq!(parsed.unresolved_dependencies, 1);
    assert_eq!(parsed.omitted_findings, 0);
    assert_eq!(parsed.counts.reachable, 1);
    assert_eq!(parsed.counts.imported_not_called, 1);
    assert_eq!(parsed.counts.not_reachable, 1);
    assert_eq!(parsed.counts.unknown, 1);
    assert_eq!(parsed.findings.len(), 4);
    assert_eq!(parsed.findings[0].verdict, ParsedVerdict::Reachable);
    assert!(parsed.findings[0].approximate_version);
    let call_path = parsed.findings[0]
        .call_path
        .as_ref()
        .expect("reachable finding call path");
    assert!(call_path[0].ends_with("Caller"));
    assert_eq!(call_path[1], "example.invalid/lib:Affected");
}

#[test]
fn report_decoder_rejects_missing_fields_and_unknown_verdicts() {
    let baseline = json!({
        "advisory_data_available": true,
        "advisory_data_age_seconds": null,
        "note": null,
        "queried_dependencies": 2,
        "unresolved_dependencies": 0,
        "counts": {
            "reachable": 1,
        },
        "omitted_findings": 0,
        "findings": [
            {
                "advisory": "SYNTH-001",
                "dependency": {
                    "package": {
                        "ecosystem": "crates.io",
                        "name": "demo-crate",
                    },
                    "version": "1.0.0",
                },
                "approximate_version": false,
                "verdict": "reachable",
                "call_path": null,
            }
        ],
    });
    assert!(decode_value(baseline.clone()).is_ok());

    for field in [
        "advisory_data_available",
        "advisory_data_age_seconds",
        "note",
        "queried_dependencies",
        "unresolved_dependencies",
        "counts",
        "omitted_findings",
        "findings",
    ] {
        let mut missing = baseline.clone();
        missing
            .as_object_mut()
            .expect("report object")
            .remove(field);
        assert!(
            decode_value(missing).is_err(),
            "missing top-level field `{field}` must return an error instead of defaulting"
        );
    }

    for field in [
        "advisory",
        "dependency",
        "approximate_version",
        "verdict",
        "call_path",
    ] {
        let mut missing = baseline.clone();
        missing["findings"][0]
            .as_object_mut()
            .expect("finding object")
            .remove(field);
        assert!(
            decode_value(missing).is_err(),
            "missing finding field `{field}` must return an error instead of defaulting"
        );
    }

    for field in ["package", "version"] {
        let mut missing = baseline.clone();
        missing["findings"][0]["dependency"]
            .as_object_mut()
            .expect("dependency object")
            .remove(field);
        assert!(
            decode_value(missing).is_err(),
            "missing dependency field `{field}` must return an error"
        );
    }

    for field in ["ecosystem", "name"] {
        let mut missing = baseline.clone();
        missing["findings"][0]["dependency"]["package"]
            .as_object_mut()
            .expect("package object")
            .remove(field);
        assert!(
            decode_value(missing).is_err(),
            "missing package field `{field}` must return an error"
        );
    }

    let mut unknown_finding_verdict = baseline.clone();
    unknown_finding_verdict["findings"][0]["verdict"] = json!("safe");
    assert!(decode_value(unknown_finding_verdict).is_err());

    let mut unknown_count_verdict = baseline;
    unknown_count_verdict["counts"] = json!({ "maybe_reachable": 1 });
    assert!(decode_value(unknown_count_verdict).is_err());
}

#[tokio::test]
async fn an_online_view_writes_its_cache_without_branch_maintenance() {
    let project = TempDir::new().expect("create synthetic project");
    let root = project.path();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(root.join("lib.rs"), "pub fn answer() -> u32 { 42 }\n").expect("write source");
    git(&["add", "lib.rs"]);
    git(&["commit", "-q", "-m", "init"]);
    let index = TokenSave::init(root).await.expect("init project");
    index.index_all().await.expect("index project");
    drop(index);
    git(&["switch", "-q", "-c", "untracked"]);

    let tracked = TokenSave::list_tracked_branches(root).expect("branch tracking");
    let cache = async |online, value: Option<&str>| {
        let (view, borrowed) = open_for_view(root, online).await.expect("open the view");
        if let Some(value) = value {
            let written = view
                .db()
                .set_metadata(constants::OSV_CACHE_KEY, value)
                .await;
            return (written.is_ok(), borrowed, None);
        }
        let stored = view.db().get_metadata(constants::OSV_CACHE_KEY).await;
        (true, borrowed, stored.expect("read the cache"))
    };
    let main = Some("main".to_owned());
    // The index belongs to main, so its cache must not change.
    assert_eq!(
        cache(true, Some("other")).await,
        (false, main.clone(), None)
    );
    assert_eq!(cache(false, None).await, (true, main, None));
    assert_eq!(TokenSave::list_tracked_branches(root), Some(tracked));

    // A detached commit is served from the default branch's index.
    git(&["switch", "-q", "--detach"]);
    let main = Some("main".to_owned());
    assert_eq!(cache(true, Some("other")).await, (false, main, None));

    git(&["switch", "-q", "main"]);
    // An interrupted index run must not be repaired by an advisory lookup.
    let state = tokensave::config::get_tokensave_dir(root);
    std::fs::write(state.join("dirty"), "").expect("mark an interrupted run");
    assert_eq!(cache(true, Some("fresh")).await, (true, None, None));
    let stored = Some("fresh".to_owned());
    assert_eq!(cache(false, None).await, (true, None, stored.clone()));
    assert!(state.join("dirty").exists());

    // Without branch tracking the view stays read-only.
    std::fs::remove_file(state.join("branch-meta.json")).expect("remove branch tracking");
    assert_eq!(cache(true, Some("other")).await, (false, None, None));
    assert_eq!(cache(false, None).await, (true, None, stored));
    assert!(state.join("dirty").exists());
}
