//! #1338: `TOKENSAVE_DISABLE_GREP_HOOK=1` only affects search commands. On a
//! command the guardrail never intercepts, the Claude hook says so without
//! blocking it; on a real search the prefix keeps working silently.

use std::path::Path;

use serde_json::{json, Value};
use tokensave::hooks::{
    evaluate_claude_pre_tool_use_with_env, evaluate_hook_decision_with_env, HookEnv,
};
use tokensave::tokensave::TokenSave;

const SOURCE: &str = "src/example.js";
const NOTE: &str = "has no effect here";

fn env_for(root: &Path) -> HookEnv {
    HookEnv {
        in_tokensave_project: true,
        disable_grep_hook: false,
        project_root: Some(root.to_path_buf()),
        cwd: Some(root.to_path_buf()),
        session_id: None,
    }
}

async fn indexed_project() -> (tempfile::TempDir, TokenSave) {
    let project = tempfile::tempdir().expect("create project");
    std::fs::create_dir_all(project.path().join("src")).expect("create src");
    std::fs::write(
        project.path().join(SOURCE),
        "function readValue() { return 1; }\n",
    )
    .expect("write fixture");
    let index = TokenSave::init(project.path())
        .await
        .expect("initialize index");
    index.sync().await.expect("index fixture");
    (project, index)
}

fn claude(root: &Path, command: &str) -> Value {
    let event = json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": command },
    });
    let output = evaluate_claude_pre_tool_use_with_env(&event.to_string(), &env_for(root));
    serde_json::from_str(&output).unwrap_or(Value::Null)
}

fn advice(output: &Value) -> &str {
    output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
}

fn denied(output: &Value) -> bool {
    output["hookSpecificOutput"]["permissionDecision"].as_str() == Some("deny")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prefix_on_a_command_that_runs_no_search_is_flagged_not_blocked() {
    let (project, _index) = indexed_project().await;
    for command in [
        "TOKENSAVE_DISABLE_GREP_HOOK=1 ls",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 ls -la src",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 git log --oneline -5",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 git log --grep=fix",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 cargo test",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 pnpm test",
        "cd src && TOKENSAVE_DISABLE_GREP_HOOK=1 cat example.js",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 cargo build && TOKENSAVE_DISABLE_GREP_HOOK=1 cargo test",
        "TOKENSAVE_DISABLE_GREP_HOOK=true git status; ls",
    ] {
        let output = claude(project.path(), command);
        assert!(advice(&output).contains(NOTE), "{command}: {output}");
        assert!(!denied(&output), "{command} must not be blocked");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prefix_on_a_search_is_not_flagged() {
    let (project, _index) = indexed_project().await;
    for command in [
        "TOKENSAVE_DISABLE_GREP_HOOK=1 grep -rn readValue src",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 rg readValue src",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 git grep readValue",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 find src -name '*.js'",
        "TOKENSAVE_DISABLE_GREP_HOOK=1 /usr/bin/grep -rn readValue src",
        "cargo build && TOKENSAVE_DISABLE_GREP_HOOK=1 grep -rn readValue src",
        "git log -p | TOKENSAVE_DISABLE_GREP_HOOK=1 grep readValue",
    ] {
        let output = claude(project.path(), command);
        assert!(!advice(&output).contains(NOTE), "{command}: {output}");
        assert!(!denied(&output), "{command}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_note_without_a_truthy_inline_prefix() {
    let (project, _index) = indexed_project().await;
    for command in [
        "ls",
        "git log --oneline",
        "pnpm test",
        "TOKENSAVE_DISABLE_GREP_HOOK=0 ls",
        "TOKENSAVE_DISABLE_GREP_HOOK= ls",
        "echo TOKENSAVE_DISABLE_GREP_HOOK=1",
    ] {
        let output = claude(project.path(), command);
        assert!(!advice(&output).contains(NOTE), "{command}: {output}");
    }
    // Outside an indexed project the hook stays silent.
    let elsewhere = tempfile::tempdir().expect("tempdir");
    let mut env = env_for(elsewhere.path());
    env.in_tokensave_project = false;
    let event = json!({ "tool_name": "Bash", "tool_input": { "command": "TOKENSAVE_DISABLE_GREP_HOOK=1 ls" } });
    assert!(evaluate_claude_pre_tool_use_with_env(&event.to_string(), &env).is_empty());
}

/// The redirect text now offers the file-type form first; it must really pass.
#[tokio::test(flavor = "multi_thread")]
async fn redirect_advice_is_scoped_and_its_file_type_form_passes() {
    let (project, _index) = indexed_project().await;
    let env = env_for(project.path());
    let search = json!({ "command": "grep -rn readValue src" }).to_string();
    let reason = evaluate_hook_decision_with_env(&search, &env);
    assert!(!reason.is_empty(), "the symbol search is redirected");
    assert!(reason.contains("--include='*.md'"), "{reason}");
    assert!(reason.contains("never add it to them"), "{reason}");

    let by_type = json!({ "command": "grep -rn --include='*.md' readValue ." }).to_string();
    assert!(
        evaluate_hook_decision_with_env(&by_type, &env).is_empty(),
        "a search that names a non-code file type passes"
    );
}
