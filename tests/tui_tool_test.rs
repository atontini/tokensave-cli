use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use tokensave::tokensave::TokenSave;

fn run(project: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .args(["tui", "tool", "--json"])
        .args(args)
        .current_dir(project)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("TOKENSAVE_TOOLS")
        .env("TOKENSAVE_USER_CONFIG_DIR", home.join(".tokensave"))
        .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
        .env("TOKENSAVE_TELEMETRY", "off")
        .output()
        .expect("run tool catalog")
}

fn decode(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("structured tool catalog response")
}

#[tokio::test]
async fn catalog_visibility_schema_and_confirmed_tool_calls() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| run(project.path(), home.path(), args);
    let core = decode(run(&[]));
    assert!(core["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "tokensave_status"));
    let full = decode(run(&["--all"]));
    assert!(full["tools"].as_array().unwrap().len() > core["tools"].as_array().unwrap().len());
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);

    let write = "tokensave_str_replace";
    let schema = decode(run(&["--name", write]));
    assert_eq!(schema["read_only"], false);
    assert!(schema["definition"]["inputSchema"]["properties"]["path"].is_object());
    let missing = run(&["--name", "tokensave_status", "--args", "{}"]);
    assert!(!missing.status.success());
    assert!(!tokensave::config::get_tokensave_dir(project.path()).exists());

    let source = project.path().join("demo.rs");
    let original = "pub fn original() {}\n";
    std::fs::write(&source, original).unwrap();
    let graph = TokenSave::init(project.path()).await.unwrap();
    graph.index_all().await.unwrap();
    drop(graph);

    let output = decode(run(&["--name", "tokensave_status", "--args", "{}"]));
    assert!(output["content"][0]["text"].is_string());
    let wrong_selection = run(&[
        "--name",
        "tokensave_status",
        "--args",
        r#"{"graph_branch":"other"}"#,
    ]);
    assert!(!wrong_selection.status.success());
    assert!(String::from_utf8_lossy(&wrong_selection.stderr).contains("Use --project"));

    let params = json!({"path":"demo.rs", "old_str":"original", "new_str":"changed"}).to_string();
    let unconfirmed = run(&["--name", write, "--args", &params]);
    assert!(!unconfirmed.status.success());
    assert!(String::from_utf8_lossy(&unconfirmed.stderr).contains("--yes"));
    assert_eq!(std::fs::read_to_string(&source).unwrap(), original);

    decode(run(&["--name", write, "--args", &params, "--yes"]));
    assert_eq!(
        std::fs::read_to_string(&source).unwrap(),
        "pub fn changed() {}\n"
    );

    let deferred_edit = "tokensave_rename";
    assert_eq!(
        decode(run(&["--all", "--name", deferred_edit]))["definition"]["name"],
        deferred_edit
    );
    let settings = home.path().join(".tokensave");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        settings.join("config.toml"),
        "disabled_tool_areas = [\"edit\"]\n",
    )
    .unwrap();
    let blocked = run(&["--all", "--name", deferred_edit, "--args", "{}", "--yes"]);
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("not visible"));
    let full = decode(run(&["--all"]));
    assert!(!full["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == deferred_edit));
}
