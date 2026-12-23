//! Exercise both Explore entry points against disposable indexes.

use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

const SOURCE: &str = "fn leaf() {}\nfn inspect_widget() { leaf(); }\nfn wrapper() { inspect_widget(); }\nfn entry() { wrapper(); }\n";

struct Fixture {
    directory: TempDir,
    home: std::path::PathBuf,
    project: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let binary_dir = Path::new(env!("CARGO_BIN_EXE_tokensave"))
            .parent()
            .expect("binary directory");
        let directory = TempDir::new_in(binary_dir).expect("fixture directory");
        let home = directory.path().join("home");
        let project = directory.path().join("project");
        std::fs::create_dir(&home).expect("isolated home");
        std::fs::create_dir(&project).expect("isolated project");
        Self {
            directory,
            home,
            project,
        }
    }

    fn indexes(&self) -> std::path::PathBuf {
        self.directory.path().join("indexes")
    }

    fn index_dir(&self) -> std::path::PathBuf {
        let path = tokensave::state_dir::relocated_root(&self.indexes(), &self.project);
        if tokensave::host::is_beta() {
            path.join("beta")
        } else {
            path
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tokensave"))
            .args(args)
            .current_dir(&self.project)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("TOKENSAVE_USER_CONFIG_DIR", self.home.join("user"))
            .env("TOKENSAVE_STATE_DIR", self.indexes())
            .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
            .env("TOKENSAVE_TELEMETRY", "0")
            .env("TOKENSAVE_UPDATE_CHECK", "0")
            .env("TOKENSAVE_DISABLE_SUBPROCESS", "1")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", self.directory.path())
            .env_remove("CODEX_HOME")
            .env("CLAUDE_CONFIG_DIR", self.home.join("claude"))
            .stdin(Stdio::null())
            .output()
            .expect("run tokensave")
    }

    fn init(&self, source: &str) {
        std::fs::write(self.project.join("fixture.rs"), source).expect("write fixture");
        let output = self.run(&[
            "init",
            self.project.to_str().expect("UTF-8 path"),
            "--no-git-hook",
            "--cpu-usage",
            "low",
        ]);
        success(&output);
    }

    fn report(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        success(&output);
        serde_json::from_slice(&output.stdout).expect("Explore JSON")
    }
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn json_alias_and_tui_use_the_same_read_only_graph_report() {
    let fixture = Fixture::new();
    fixture.init(SOURCE);
    let database = fixture.index_dir().join("tokensave.db");
    let original_db = std::fs::read(&database).expect("fixture index");
    let args = ["tui", "explore", "--json", "inspect_widget"];
    let report = fixture.report(&args);
    let alias = fixture.report(&[
        "explore",
        "--project",
        fixture.project.to_str().expect("UTF-8 path"),
        "inspect_widget",
        "--json",
    ]);
    assert_eq!(report, alias);
    assert!(report["index"]["last_index_at"]
        .as_u64()
        .is_some_and(|ts| ts > 0));
    assert_eq!(report["matches"]["rows"][0]["kind"], "function");
    assert_eq!(report["matches"]["rows"][0]["line"], 2);

    let detail = &report["top_match"];
    assert_eq!(detail["preview"]["status"], "available");
    assert_eq!(
        detail["preview"]["lines"][0],
        "fn inspect_widget() { leaf(); }"
    );
    assert!(detail["signature"].is_string());
    assert_eq!(detail["complexity"]["branches"], 0);
    assert_eq!(
        detail["callers"]["rows"][0]["symbol"]["qualified_name"],
        "fixture.rs::wrapper"
    );
    assert_eq!(detail["callers"]["rows"][0]["kind"], "calls");
    assert_eq!(detail["callers"]["rows"][0]["line"], 3);
    assert_eq!(
        detail["callees"]["rows"][0]["symbol"]["qualified_name"],
        "fixture.rs::leaf"
    );
    assert_eq!(detail["impact_depth"], 2);
    // Each row shows the edge that reached it, not a structural edge.
    for (name, line) in [("fixture.rs::wrapper", 3), ("fixture.rs::entry", 4)] {
        let rows = detail["impact"]["rows"].as_array().expect("impact rows");
        let row = rows
            .iter()
            .find(|row| row["symbol"]["qualified_name"] == name)
            .expect("impacted symbol");
        assert_eq!(row["kind"], "calls", "{row}");
        assert_eq!(row["line"], line, "{row}");
    }

    let branch = "fixture-index";
    let metadata = tokensave::branch_meta::BranchMeta::new(branch);
    tokensave::branch_meta::save_branch_meta(&fixture.index_dir(), &metadata)
        .expect("seed tracked branch metadata");
    let tracked = fixture.report(&["explore", "--branch", branch, "--json", "inspect_widget"]);
    assert_eq!(tracked["index"]["branch"], branch);

    let source = fixture.project.join("fixture.rs");
    std::fs::write(&source, SOURCE.replace("leaf();", "other();")).expect("change source");
    let changed = fixture.report(&args);
    assert_eq!(changed["matches"], report["matches"]);
    assert_eq!(
        changed["top_match"]["preview"]["reason"],
        "Source changed since indexing"
    );
    std::fs::remove_file(source).expect("remove fixture source");
    let missing = fixture.report(&args);
    assert_eq!(missing["top_match"]["preview"]["status"], "unavailable");
    assert!(missing["top_match"]["preview"]["reason"]
        .as_str()
        .expect("missing reason")
        .contains("Cannot locate indexed source"));
    assert_eq!(
        std::fs::read(&database).expect("index after Explore"),
        original_db
    );
}

#[test]
fn report_marks_search_and_impact_limits_and_empty_matches() {
    let fixture = Fixture::new();
    let mut source = String::from(SOURCE);
    for index in 0..55 {
        writeln!(
            source,
            "mod group_{index} {{ fn repeated() {{ super::inspect_widget(); }} }}"
        )
        .expect("format fixture");
    }
    fixture.init(&source);
    let report = fixture.report(&["explore", "repeated", "--json"]);
    let matches = &report["matches"];
    assert_eq!(matches["limit"], 50);
    assert_eq!(matches["truncated"], true);
    let rows = matches["rows"].as_array().expect("matches");
    assert_eq!(rows.len(), 50);
    assert_ne!(rows[0]["id"], rows[1]["id"]);
    assert_ne!(rows[0]["line"], rows[1]["line"]);
    let report = fixture.report(&["explore", "inspect_widget", "--json"]);
    assert_eq!(report["top_match"]["impact"]["truncated"], true);
    assert_eq!(
        report["top_match"]["impact"]["rows"]
            .as_array()
            .expect("impact")
            .len(),
        50
    );

    let report = fixture.report(&["explore", "zz_no_such_symbol", "--json"]);
    assert_eq!(report["matches"]["rows"], serde_json::json!([]));
    assert_eq!(report["matches"]["truncated"], false);
    assert!(report["top_match"].is_null());
}

#[test]
fn missing_query_or_index_fails_without_creating_state() {
    let fixture = Fixture::new();
    let missing_query = fixture.run(&["tui", "explore", "--json"]);
    assert_eq!(missing_query.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing_query.stderr).contains("QUERY"));
    let missing_index = fixture.run(&[
        "explore",
        "--project",
        fixture.project.to_str().expect("UTF-8 path"),
        "--json",
        "something",
    ]);
    assert!(!missing_index.status.success());
    assert!(missing_index.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing_index.stderr).contains("not an initialized"));
    assert!(!fixture.indexes().exists());
    assert!(!fixture.project.join(".tokensave").exists());
    assert!(!fixture.home.join(".tokensave").exists());
}

#[test]
fn an_index_without_branch_tracking_reports_commits_since_indexing() {
    let fixture = Fixture::new();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(&fixture.project)
            .env("GIT_COMMITTER_DATE", "2090-01-01T00:00:00Z")
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("XDG_CONFIG_HOME", fixture.home.join("config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    fixture.init(SOURCE);
    let metadata = fixture.index_dir().join("branch-meta.json");
    if metadata.exists() {
        std::fs::remove_file(metadata).expect("remove branch tracking");
    }
    git(&["add", "fixture.rs"]);
    git(&["commit", "-q", "-m", "after indexing"]);
    let index = &fixture.report(&["explore", "leaf", "--json"])["index"];
    assert!(index["branch"].is_null());
    assert_eq!(index["checkout_branch"], "main");
    assert_eq!(index["commits_since_index"], 1);
}

#[test]
fn a_utf_16_source_has_a_preview() {
    let fixture = Fixture::new();
    let bytes: Vec<u8> = "\u{feff}fn inspect_widget() {}\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let path = fixture.project.join("wide.rs");
    std::fs::write(path, bytes).expect("write UTF-16 fixture");
    fixture.init("fn leaf() {}\n");
    let report = fixture.report(&["explore", "inspect_widget", "--json"]);
    let preview = &report["top_match"]["preview"];
    assert_eq!(preview["status"], "available", "{preview}");
    assert_eq!(preview["lines"][0], "fn inspect_widget() {}");
}
