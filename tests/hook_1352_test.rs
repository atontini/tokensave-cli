//! #1352: the MCP server keeps the project it started in, while the hooks
//! follow the session's directory. After the session moves into another
//! indexed project, a search that names that project as `graph_root` (what
//! the blocking redirect suggests since tokensave-mcp 0.1.2) answers from it
//! but records no native-search grant (#1258) there: a search must not write
//! into a project that it only reads (#1441). A search without `graph_root`
//! answers from the start project and leaves the other project's hook
//! unchanged: grants never cross projects.

#![cfg(feature = "test-transport")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tempfile::TempDir;
use tokensave::hooks::{evaluate_hook_decision_with_env, HookEnv};
use tokensave::mcp::transport::ChannelTransport;
use tokensave::mcp::McpServer;
use tokensave::tokensave::TokenSave;

const SOURCE: &str = "lib.rs";
const MOVED_SYMBOL: &str = "moved_project_symbol";
const MISSING_DIRECTORY: &str = "no/such/dir";

async fn project(dir: &Path, symbol: &str) {
    std::fs::create_dir_all(dir).expect("create project");
    std::fs::write(
        dir.join(SOURCE),
        format!("pub fn {symbol}() -> i32 {{ 1 }}\n"),
    )
    .expect("write fixture");
    TokenSave::init(dir)
        .await
        .expect("initialize index")
        .sync()
        .await
        .expect("index fixture");
}

/// A server started in `start`, and `moved`, the project the session has
/// moved into.
async fn served_and_moved() -> (TempDir, Arc<McpServer>, PathBuf) {
    let tmp = TempDir::new().expect("temp dir");
    let start = tmp.path().join("start");
    let moved = tmp.path().join("moved");
    project(&start, "start_project_symbol").await;
    project(&moved, MOVED_SYMBOL).await;
    let cg = TokenSave::open(&start).await.expect("open start project");
    let server = McpServer::new_explicit_root(cg, None).await;
    let moved = moved.canonicalize().expect("canonical moved root");
    (tmp, server, moved)
}

async fn search(server: &Arc<McpServer>, arguments: Value) -> String {
    let (mut transport, _sender, mut receiver) = ChannelTransport::new();
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "tokensave_search", "arguments": arguments }
    })
    .to_string();
    server.handle_and_write(&request, &mut transport).await;
    let raw = receiver.recv().await.expect("expected a response");
    let response: Value = serde_json::from_str(raw.trim()).expect("valid JSON-RPC");
    response["result"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// True when the blocking hook, run in `root`, lets a grep for `symbol` run.
fn grep_allowed(root: &Path, symbol: &str) -> bool {
    let env = HookEnv {
        in_tokensave_project: true,
        disable_grep_hook: false,
        project_root: Some(root.to_path_buf()),
        cwd: None,
        session_id: None,
    };
    let input = json!({ "pattern": symbol, "path": SOURCE, "output_mode": "content" });
    let result = evaluate_hook_decision_with_env(&input.to_string(), &env);
    let decision: Value = serde_json::from_str(&result).unwrap_or(Value::Null);
    decision["hookSpecificOutput"]["permissionDecision"].as_str() != Some("deny")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_naming_the_moved_project_grants_no_fallback() {
    let (_tmp, server, moved) = served_and_moved().await;
    assert!(
        !grep_allowed(&moved, MOVED_SYMBOL),
        "the hook redirects an indexed symbol to tokensave"
    );

    // The redirect's call, scoped so it finds nothing. The server cannot tell
    // that the session moved, and a search must not write into a project that
    // it only reads (#1441), so the moved project's hook keeps redirecting.
    let empty = search(
        &server,
        json!({
            "query": MOVED_SYMBOL,
            "graph_root": moved,
            "path_include": [MISSING_DIRECTORY],
        }),
    )
    .await;
    assert!(empty.contains("count: 0"), "{empty}");
    assert!(!empty.contains("fallback:"), "{empty}");
    assert!(
        !grep_allowed(&moved, MOVED_SYMBOL),
        "no grant is recorded in the moved project"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_of_the_start_project_does_not_unblock_the_moved_one() {
    let (_tmp, server, moved) = served_and_moved().await;

    let empty = search(&server, json!({ "query": MOVED_SYMBOL })).await;
    assert!(empty.contains("fallback:"), "{empty}");
    assert!(
        !grep_allowed(&moved, MOVED_SYMBOL),
        "a grant earned in the start project stays there"
    );

    // Following the note and naming the moved project answers the query.
    let hit = search(
        &server,
        json!({ "query": MOVED_SYMBOL, "graph_root": moved }),
    )
    .await;
    assert!(hit.contains(MOVED_SYMBOL), "{hit}");
    assert!(!hit.contains("fallback:"), "{hit}");
}
