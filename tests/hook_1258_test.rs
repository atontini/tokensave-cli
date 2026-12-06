//! #1258: a failed, unsupported or empty tokensave query lets one native
//! search for that query through the grep hook, and the next query goes back
//! to tokensave without manual intervention.

use std::path::Path;
use std::time::SystemTime;

use serde_json::{json, Value};
use tokensave::hooks::{evaluate_hook_decision_with_env, HookEnv};
use tokensave::mcp::handle_tool_call;
use tokensave::search_fallback::{BreakerState, SearchFallback, SearchOutcome};
use tokensave::tokensave::TokenSave;

const SOURCE: &str = "example.js";

fn env_for(root: &Path, session: Option<&str>) -> HookEnv {
    HookEnv {
        in_tokensave_project: true,
        disable_grep_hook: false,
        project_root: Some(root.to_path_buf()),
        cwd: None,
        session_id: session.map(str::to_owned),
    }
}

fn grep(env: &HookEnv, symbol: &str) -> bool {
    let input = json!({ "pattern": symbol, "path": SOURCE, "output_mode": "content" });
    let result = evaluate_hook_decision_with_env(&input.to_string(), env);
    let decision: Value = serde_json::from_str(&result).unwrap_or(Value::Null);
    decision["hookSpecificOutput"]["permissionDecision"].as_str() != Some("deny")
}

async fn indexed_project() -> (tempfile::TempDir, TokenSave) {
    let project = tempfile::tempdir().expect("create project");
    std::fs::write(
        project.path().join(SOURCE),
        "function readValue() { return 1; }\nfunction writeValue() { return 2; }\n",
    )
    .expect("write fixture");
    let index = TokenSave::init(project.path())
        .await
        .expect("initialize index");
    index.sync().await.expect("index fixture");
    (project, index)
}

fn fallback(root: &Path) -> SearchFallback {
    SearchFallback::new(tokensave::config::get_tokensave_dir(root))
}

async fn search(index: &TokenSave, args: Value) -> String {
    let result = handle_tool_call(index, "tokensave_search", args, None, None)
        .await
        .expect("search");
    result.value["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// failure → native fallback → successful tokensave search, including a
/// native fallback that itself fails (nothing is reported back for it).
#[tokio::test(flavor = "multi_thread")]
async fn empty_search_allows_one_native_search_then_recovers() {
    let (project, index) = indexed_project().await;
    let root = project.path();
    let env = env_for(root, Some("session-a"));

    // Supported query: tokensave is preferred, and a hit leaves no grant.
    assert!(!grep(&env, "readValue"), "an indexed symbol is redirected");
    let hit = search(&index, json!({ "query": "readValue" })).await;
    assert!(!hit.contains("fallback:"), "{hit}");
    assert!(!grep(&env, "readValue"));

    // The query finds nothing in its scope: the next native search for it is
    // allowed exactly once, and the response says so.
    let empty = search(
        &index,
        json!({ "query": "readValue", "path_include": ["no/such/dir"] }),
    )
    .await;
    assert!(empty.contains("fallback:"), "{empty}");
    assert!(!grep(&env, "writeValue"), "another query keeps tokensave");
    assert!(
        grep(&env, "readValue"),
        "the failed query may use native search"
    );

    // Whatever the native search returned, the next search for the same
    // symbol goes back to tokensave.
    assert!(!grep(&env, "readValue"), "the grant is one-shot");
    let snapshot = fallback(root)
        .snapshot(SystemTime::now())
        .expect("snapshot");
    assert!(snapshot.grants.is_empty());
    assert_eq!(snapshot.breaker.state, BreakerState::Closed);
}

#[tokio::test(flavor = "multi_thread")]
async fn json_format_is_not_altered_by_the_fallback_note() {
    let (_project, index) = indexed_project().await;
    let text = search(
        &index,
        json!({ "query": "readValue", "path_include": ["nowhere"], "format": "json" }),
    )
    .await;
    assert!(
        serde_json::from_str::<Value>(&text).is_ok(),
        "json output must stay parseable: {text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn grants_do_not_leak_across_sessions_or_repositories() {
    let (project_a, _index_a) = indexed_project().await;
    let (project_b, _index_b) = indexed_project().await;
    let now = SystemTime::now();

    fallback(project_a.path())
        .record(Some("s1"), "readValue", SearchOutcome::Empty, now)
        .expect("record");
    assert!(!grep(&env_for(project_b.path(), Some("s1")), "readValue"));
    assert!(!grep(&env_for(project_a.path(), Some("s2")), "readValue"));
    assert!(grep(&env_for(project_a.path(), Some("s1")), "readValue"));
    assert!(!grep(&env_for(project_a.path(), Some("s1")), "readValue"));
}

/// An index the hook cannot query no longer denies every search: each
/// failure lets its own search through, and repeated failures open the
/// cooldown so searches are not blocked or retried indefinitely.
#[test]
fn unreadable_index_falls_back_and_opens_the_cooldown() {
    let project = tempfile::tempdir().expect("create project");
    let root = project.path();
    let state = tokensave::config::get_tokensave_dir(root);
    std::fs::create_dir_all(&state).expect("create state dir");
    std::fs::write(state.join("tokensave.db"), b"not a database").expect("write db");
    let env = env_for(root, Some("session-a"));

    for symbol in ["readValue", "writeValue", "otherValue"] {
        assert!(grep(&env, symbol), "{symbol}: a failed probe must not deny");
    }
    let snapshot = fallback(root)
        .snapshot(SystemTime::now())
        .expect("snapshot");
    assert_eq!(snapshot.breaker.state, BreakerState::Open);
    assert!(snapshot.grants.is_empty(), "every grant was consumed");
    assert!(
        grep(&env, "yetAnotherValue"),
        "native search during cooldown"
    );
}

/// The hook takes the session from the event, so a grant recorded for one
/// Claude session is not used by another.
#[tokio::test(flavor = "multi_thread")]
async fn claude_event_session_scopes_the_grant() {
    use tokensave::hooks::evaluate_claude_pre_tool_use_with_env;

    let (project, _index) = indexed_project().await;
    let root = project.path();
    fallback(root)
        .record(
            Some("s1"),
            "readValue",
            SearchOutcome::Empty,
            SystemTime::now(),
        )
        .expect("record");
    let allowed = |session: &str| {
        let event = json!({
            "session_id": session,
            "cwd": root,
            "hook_event_name": "PreToolUse",
            "tool_name": "Grep",
            "tool_input": { "pattern": "readValue", "path": SOURCE, "output_mode": "content" },
        });
        let result = evaluate_claude_pre_tool_use_with_env(&event.to_string(), &HookEnv::default());
        // Claude's Grep path advises rather than denies; a grant means the
        // native search is the fallback, so no advice is attached.
        result.is_empty()
    };
    assert!(!allowed("s2"));
    assert!(allowed("s1"));
    assert!(!allowed("s1"));
}

async fn search_batch(index: &TokenSave, args: Value) -> Value {
    handle_tool_call(index, "tokensave_search_batch", args, None, None)
        .await
        .expect("search batch")
        .value
}

/// #1336: each query of a batch follows the single-search policy. Only the
/// queries tokensave could not answer get a grant and a note; a hit gets
/// neither, and the batch's JSON document is unchanged.
#[tokio::test(flavor = "multi_thread")]
async fn batch_grants_only_the_queries_tokensave_could_not_answer() {
    let (project, index) = indexed_project().await;
    let root = project.path();
    let env = env_for(root, Some("session-a"));

    let value = search_batch(
        &index,
        json!({ "queries": ["readValue", "missingValue", "missingValue", "readValue"], "literal": true }),
    )
    .await;
    let content = value["content"].as_array().expect("content");
    let document: Value = serde_json::from_str(content[0]["text"].as_str().expect("text"))
        .expect("the first item stays a JSON document");
    assert_eq!(document["results"].as_array().map(Vec::len), Some(4));
    assert!(
        document["results"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|r| r.get("fallback").is_none()),
        "no field is added to the JSON results: {document}"
    );

    let notes = content
        .get(1)
        .and_then(|item| item["text"].as_str())
        .expect("notes item");
    assert!(
        notes.contains("fallback: for query \"missingValue\""),
        "{notes}"
    );
    assert_eq!(
        notes.matches("fallback:").count(),
        1,
        "duplicates get one note: {notes}"
    );
    assert!(!notes.contains("readValue"), "a hit gets no note: {notes}");

    // Only the unanswered query holds a grant. (The hook lets a search for a
    // symbol the index lacks through without consulting grants, so the
    // one-shot consumption is covered by the single-search test above.)
    let grants = fallback(root)
        .snapshot(SystemTime::now())
        .expect("snapshot")
        .grants;
    assert_eq!(grants.len(), 1, "{grants:?}");
    assert_eq!(grants[0].query, "missingvalue");
    assert!(!grep(&env, "readValue"), "a hit leaves no grant");
    assert!(
        grep(&env, "missingValue"),
        "the unanswered query may use native search"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answered_batch_has_no_notes_and_no_grants() {
    let (project, index) = indexed_project().await;
    let value = search_batch(
        &index,
        json!({ "queries": ["readValue", "writeValue"], "literal": true }),
    )
    .await;
    assert_eq!(
        value["content"].as_array().map(Vec::len),
        Some(1),
        "{value}"
    );
    let snapshot = fallback(project.path())
        .snapshot(SystemTime::now())
        .expect("snapshot");
    assert!(snapshot.grants.is_empty());
}

/// A later hit for a query clears the grant an earlier batch left for it,
/// and a batch grant in one project does not leak into another.
#[tokio::test(flavor = "multi_thread")]
async fn batch_grants_are_cleared_by_a_hit_and_stay_in_their_project() {
    let (project_a, index_a) = indexed_project().await;
    let (project_b, _index_b) = indexed_project().await;

    search_batch(
        &index_a,
        json!({ "queries": ["readValue"], "literal": true, "path_include": ["nowhere"] }),
    )
    .await;
    assert!(!grep(&env_for(project_b.path(), Some("s")), "readValue"));
    assert_eq!(
        fallback(project_a.path())
            .snapshot(SystemTime::now())
            .expect("snapshot")
            .grants
            .len(),
        1
    );

    search_batch(
        &index_a,
        json!({ "queries": ["readValue"], "literal": true }),
    )
    .await;
    assert!(fallback(project_a.path())
        .snapshot(SystemTime::now())
        .expect("snapshot")
        .grants
        .is_empty());
    assert!(!grep(&env_for(project_a.path(), Some("s")), "readValue"));
}
