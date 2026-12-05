//! A branch switch past `max_auto_sync_files` must not leave a silently
//! partial index (#1337).
//!
//! Before the fix, `post-checkout` only tracked the branch. The MCP server's
//! automatic sync refuses more changed files than `max_auto_sync_files`
//! (#396), so after a large switch nothing completed the index, and nothing
//! reported it: `tokensave_status` sampled indexed files only, and the refusal
//! went to stderr. The reported repository showed 396 of 2,501 files.
//!
//! These tests pin both halves of the fix: the hook completes the index with
//! a hook sync, and the MCP server reports a gap it refused to fill.
//!
//! The threshold is lowered through the project configuration rather than
//! writing thousands of files: the behaviour under test is the comparison
//! with the limit, not its value. Real-scale runs (2,500 and 6,500 files) are
//! recorded in the pull request.
//!
//! Every repository lives under the system temp dir, which the hooks skip
//! (#569), so each child gets a `TMPDIR` of its own. `HOME` is a throwaway
//! too.

use std::path::Path;
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;
use tokensave::tokensave::TokenSave;

/// The automatic-sync limit the tests run with.
const LIMIT: usize = 20;

/// git's all-but-zero previous HEAD for an ordinary branch checkout. The
/// value is irrelevant to the hook, only its difference from the fresh-clone
/// sentinel matters.
const PREVIOUS_HEAD: &str = "1111111111111111111111111111111111111111";
const NEXT_HEAD: &str = "2222222222222222222222222222222222222222";

struct Sandbox {
    home: TempDir,
    temp: TempDir,
    repo: TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            home: TempDir::new().expect("home dir"),
            temp: TempDir::new().expect("temp dir"),
            repo: TempDir::new().expect("repository dir"),
        }
    }

    fn root(&self) -> &Path {
        self.repo.path()
    }

    fn apply<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        let home = self.home.path();
        let temp = self.temp.path();
        command
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("APPDATA", home)
            .env("LOCALAPPDATA", home)
            .env("TMPDIR", temp)
            .env("TMP", temp)
            .env("TEMP", temp)
            .env("TOKENSAVE_CPU_USAGE", "low")
            .env("TOKENSAVE_AUTO_INIT", "0")
            .env_remove("TOKENSAVE_AUTO_TRACK")
            .env_remove("TOKENSAVE_GIT_HOOK")
            .env_remove("TOKENSAVE_HOOK_DEBUG")
            .env_remove("TOKENSAVE_DISABLE_SERVER")
            .env_remove("DISABLE_TOKENSAVE")
            .stdin(Stdio::null())
    }

    fn tokensave(&self, args: &[&str], hook_env: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tokensave"));
        command.args(args).current_dir(self.root());
        self.apply(&mut command);
        if hook_env {
            command.env("TOKENSAVE_GIT_HOOK", "1");
        }
        command.output().expect("run tokensave")
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(self.root())
            .env("GIT_AUTHOR_NAME", "TokenSave Test")
            .env("GIT_AUTHOR_EMAIL", "tokensave@example.com")
            .env("GIT_COMMITTER_NAME", "TokenSave Test")
            .env("GIT_COMMITTER_EMAIL", "tokensave@example.com")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Switches branch the way git does, then runs the hook git would run.
    fn checkout(&self, branch: &str) {
        self.git(&["switch", "-q", branch]);
        let out = self.tokensave(
            &["hook", "post-checkout", PREVIOUS_HEAD, NEXT_HEAD, "1"],
            false,
        );
        assert!(
            out.status.success(),
            "post-checkout hook failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.root().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(path, contents).expect("write file");
    }

    /// The paths the served index records, sorted.
    async fn indexed_paths(&self) -> Vec<String> {
        let cg = TokenSave::open(self.root()).await.expect("open index");
        let mut paths: Vec<String> = cg
            .get_all_files()
            .await
            .expect("files")
            .into_iter()
            .map(|f| f.path)
            .collect();
        paths.sort();
        paths
    }

    async fn has_symbol(&self, name: &str) -> bool {
        let cg = TokenSave::open(self.root()).await.expect("open index");
        cg.search(name, 5)
            .await
            .expect("search")
            .iter()
            .any(|hit| hit.node.name == name)
    }
}

/// A repository on `main` with `keep.py`, `edit.py`, `gone.py` and
/// `old_name.py`, indexed, and the automatic-sync limit lowered to [`LIMIT`].
async fn indexed_repository(auto_track: bool) -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.git(&["init", "-q", "-b", "main"]);
    sandbox.write("keep.py", "def keep():\n    return 1\n");
    sandbox.write("edit.py", "def before_edit():\n    return 1\n");
    sandbox.write("gone.py", "def gone():\n    return 1\n");
    sandbox.write("old_name.py", "def renamed():\n    return 1\n");
    sandbox.git(&["add", "-A"]);
    sandbox.git(&["commit", "-qm", "main"]);

    let out = sandbox.tokensave(&["init"], false);
    assert!(
        out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut config = tokensave::config::load_config(sandbox.root()).expect("config");
    config.max_auto_sync_files = LIMIT;
    config.auto_track = auto_track;
    tokensave::config::save_config(sandbox.root(), &config).expect("save config");
    sandbox
}

/// Commits a `big` branch with `added` new files plus one edit, one deletion
/// and one rename relative to `main`, then returns to `main`.
///
/// The branch is checked out, and so tracked when `auto_track` is on, before
/// its commits land, and the commits run no `post-commit` hook. Its index
/// therefore lags the branch by every change, as for a tracked branch that
/// moved on elsewhere (pulled, rebased, or committed with hooks off). That
/// is the state #1337 reported: the next checkout found the branch "already
/// tracked" and left its index partial.
fn commit_big_branch(sandbox: &Sandbox, added: usize) {
    sandbox.git(&["branch", "big"]);
    sandbox.checkout("big");
    for i in 0..added {
        sandbox.write(
            &format!("pkg/m{i}.py"),
            &format!("def added_{i}():\n    return {i}\n"),
        );
    }
    sandbox.write("edit.py", "def after_edit():\n    return 2\n");
    sandbox.git(&["rm", "-q", "gone.py"]);
    sandbox.git(&["mv", "old_name.py", "new_name.py"]);
    sandbox.git(&["add", "-A"]);
    sandbox.git(&["commit", "-qm", "big"]);
    sandbox.checkout("main");
}

/// The files `big` holds after [`commit_big_branch`].
fn big_branch_paths(added: usize) -> Vec<String> {
    let mut expected: Vec<String> = (0..added).map(|i| format!("pkg/m{i}.py")).collect();
    expected.extend(["edit.py", "keep.py", "new_name.py"].map(String::from));
    expected.sort();
    expected
}

async fn assert_switch_completes_the_index(added: usize) {
    for auto_track in [true, false] {
        assert_switch_completes_the_index_with(added, auto_track).await;
    }
}

async fn assert_switch_completes_the_index_with(added: usize, auto_track: bool) {
    let sandbox = indexed_repository(auto_track).await;
    commit_big_branch(&sandbox, added);

    sandbox.checkout("big");
    assert_eq!(
        sandbox.indexed_paths().await,
        big_branch_paths(added),
        "after switching to a branch with {added} new files (auto_track = {auto_track}) \
         the index must match the tree"
    );
    assert!(sandbox.has_symbol(&format!("added_{}", added - 1)).await);
    assert!(sandbox.has_symbol("after_edit").await);
    assert!(
        !sandbox.has_symbol("before_edit").await,
        "edited symbol is stale"
    );
    assert!(
        !sandbox.has_symbol("gone").await,
        "deleted file still indexed"
    );
}

/// Changed paths besides the additions: one edit, one deletion and a rename
/// (two paths).
const OTHER_CHANGES: usize = 4;

#[tokio::test]
async fn a_switch_below_the_limit_completes_the_index() {
    assert_switch_completes_the_index(LIMIT - 1 - OTHER_CHANGES).await;
}

#[tokio::test]
async fn a_switch_at_the_limit_completes_the_index() {
    assert_switch_completes_the_index(LIMIT - OTHER_CHANGES).await;
}

#[tokio::test]
async fn a_switch_one_past_the_limit_completes_the_index() {
    assert_switch_completes_the_index(LIMIT + 1 - OTHER_CHANGES).await;
}

#[tokio::test]
async fn a_switch_far_past_the_limit_completes_the_index() {
    assert_switch_completes_the_index(LIMIT * 3).await;
}

/// Switching back and forth reconciles both directions: the files and
/// symbols of the branch left behind disappear.
#[tokio::test]
async fn repeated_switches_reconcile_both_branches() {
    let added = LIMIT * 2;
    for auto_track in [true, false] {
        repeated_switches_with(added, auto_track).await;
    }
}

async fn repeated_switches_with(added: usize, auto_track: bool) {
    let sandbox = indexed_repository(auto_track).await;
    commit_big_branch(&sandbox, added);

    for _ in 0..2 {
        sandbox.checkout("big");
        assert_eq!(sandbox.indexed_paths().await, big_branch_paths(added));

        sandbox.checkout("main");
        assert_eq!(
            sandbox.indexed_paths().await,
            vec!["edit.py", "gone.py", "keep.py", "old_name.py"],
            "switching back must drop the other branch's files"
        );
        assert!(sandbox.has_symbol("before_edit").await);
        assert!(!sandbox.has_symbol("added_0").await);
    }
}

/// A hook sync that finds another one running leaves a rerun request instead
/// of dropping the change, and the next hook sync runs it.
#[tokio::test]
async fn a_hook_sync_blocked_by_a_running_one_is_not_lost() {
    let added = LIMIT * 2;
    let sandbox = indexed_repository(true).await;
    commit_big_branch(&sandbox, added);
    sandbox.git(&["switch", "-q", "big"]);

    let marker = tokensave::config::get_tokensave_dir(sandbox.root())
        .join(tokensave::hook_sync::constants::RERUN_MARKER_FILENAME);

    // Another hook sync holds the slot for the whole call.
    let held = tokensave::tokensave::try_acquire_auto_sync_lock(sandbox.root())
        .unwrap_or_else(|e| panic!("hold the hook sync slot: {e}"));
    let out = sandbox.tokensave(&["sync"], true);
    assert!(out.status.success(), "a losing hook sync exits cleanly");
    assert!(
        marker.exists(),
        "the losing hook sync must leave a rerun request"
    );
    assert_eq!(sandbox.indexed_paths().await.len(), 4, "nothing synced yet");
    drop(held);

    // The next hook sync wins, and consumes the request.
    let out = sandbox.tokensave(&["sync"], true);
    assert!(
        out.status.success(),
        "hook sync failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !marker.exists(),
        "the winning hook sync must take the request"
    );
    assert_eq!(sandbox.indexed_paths().await, big_branch_paths(added));
}

/// A branch switch in a repository with no index creates none: only a fresh
/// clone or worktree initializes.
#[tokio::test]
async fn a_switch_without_an_index_does_not_create_one() {
    let sandbox = Sandbox::new();
    sandbox.git(&["init", "-q", "-b", "main"]);
    sandbox.write("a.py", "def a():\n    return 1\n");
    sandbox.git(&["add", "-A"]);
    sandbox.git(&["commit", "-qm", "main"]);
    sandbox.git(&["switch", "-qc", "other"]);
    sandbox.checkout("main");
    assert!(!TokenSave::is_initialized(sandbox.root()));
}

#[cfg(feature = "test-transport")]
mod mcp {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::{json, Value};
    use tempfile::TempDir;
    use tokensave::mcp::transport::ChannelTransport;
    use tokensave::mcp::McpServer;
    use tokensave::tokensave::TokenSave;

    async fn call(server: &Arc<McpServer>, id: i64, name: &str, arguments: Value) -> Value {
        let (mut transport, _sender, mut receiver) = ChannelTransport::new();
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        })
        .to_string();
        server.handle_and_write(&request, &mut transport).await;
        let response = receiver.recv().await.expect("tool response");
        serde_json::from_str(response.trim()).expect("JSON response")
    }

    fn text(response: &Value) -> String {
        response["result"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The status payload, whatever warnings precede it.
    fn status_payload(response: &Value) -> Value {
        response["result"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["text"].as_str())
            .find_map(|t| serde_json::from_str::<Value>(t).ok())
            .expect("status JSON")
    }

    fn write_files(root: &std::path::Path, prefix: &str, n: usize) {
        for i in 0..n {
            std::fs::write(
                root.join(format!("{prefix}{i}.rs")),
                format!("fn {prefix}{i}() {{}}\n"),
            )
            .expect("write file");
        }
    }

    async fn backdate_last_sync(server: &McpServer) {
        let long_ago = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs()
            - 3_600;
        server
            .cg()
            .expect("default project")
            .db()
            .set_metadata("last_sync_at", &long_ago.to_string())
            .await
            .expect("backdate");
    }

    /// Records the running version as the one that built the index, as
    /// `tokensave init` does. Without it the server's first tool call starts a
    /// full version reindex, which takes the sync lock and indexes every file
    /// regardless of the automatic-sync limit.
    fn record_index_version(root: &std::path::Path) {
        let mut config = tokensave::config::load_config(root).expect("config");
        config.last_indexed_version = env!("CARGO_PKG_VERSION").to_string();
        tokensave::config::save_config(root, &config).expect("save config");
    }

    fn git(root: &std::path::Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "TokenSave Test")
            .env("GIT_AUTHOR_EMAIL", "tokensave@example.com")
            .env("GIT_COMMITTER_NAME", "TokenSave Test")
            .env("GIT_COMMITTER_EMAIL", "tokensave@example.com")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// The gap is measured on the startup handle. Once the checkout moves to
    /// another branch, the server serves that branch's index, which the
    /// branch runtime refreshes itself, so the startup handle's gap must not
    /// be reported against it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_gap_is_not_reported_against_another_branch() {
        let dir = TempDir::new().expect("project dir");
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), ".tokensave/\n").expect("gitignore");
        write_files(root, "seed", 1);
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "main"]);
        let cg = TokenSave::init(root).await.expect("init");
        cg.sync().await.expect("sync");
        drop(cg);
        record_index_version(root);
        let mut config = tokensave::config::load_config(root).expect("config");
        config.auto_track = true;
        config.max_auto_sync_files = 4;
        tokensave::config::save_config(root, &config).expect("save config");

        // Ten untracked files on `main`: the startup catch-up refuses them.
        write_files(root, "added", 10);
        let cg = TokenSave::open(root).await.expect("open");
        let server = McpServer::new(cg, None).await;
        assert!(
            server
                .wait_for_startup_catch_up(Duration::from_secs(30))
                .await
        );
        let search = call(&server, 1, "tokensave_search", json!({"query": "seed0"})).await;
        assert!(
            text(&search).contains("index is incomplete"),
            "{}",
            text(&search)
        );

        // Move to a new branch with one committed change and no stray files.
        for i in 0..10 {
            std::fs::remove_file(root.join(format!("added{i}.rs"))).expect("remove");
        }
        git(root, &["switch", "-qc", "feature"]);
        write_files(root, "feature", 1);
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "feature"]);

        let search = call(&server, 2, "tokensave_search", json!({"query": "feature0"})).await;
        assert!(
            !text(&search).contains("index is incomplete"),
            "main's gap reported on 'feature': {}",
            text(&search)
        );
        assert!(search["result"]["_meta"].get("completeness").is_none());
        let status = call(&server, 3, "tokensave_status", json!({})).await;
        let payload = status_payload(&status);
        assert_eq!(payload["active_branch"], json!("feature"), "{payload}");
        assert!(payload.get("index_complete").is_none(), "{payload}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_automatic_sync_is_reported_until_the_index_is_complete() {
        let dir = TempDir::new().expect("project dir");
        let root = dir.path();
        write_files(root, "seed", 1);
        let cg = TokenSave::init(root).await.expect("init");
        cg.sync().await.expect("sync");
        drop(cg);
        record_index_version(root);

        let mut cg = TokenSave::open(root).await.expect("open");
        cg.set_max_auto_sync_files(4);
        write_files(root, "added", 10);
        let server = McpServer::new(cg, None).await;
        assert!(
            server
                .wait_for_startup_catch_up(Duration::from_secs(30))
                .await
        );

        let status = call(&server, 1, "tokensave_status", json!({})).await;
        let payload = status_payload(&status);
        assert_eq!(payload["index_complete"], json!(false), "{payload}");
        assert_eq!(payload["unindexed_changes"], json!(10), "{payload}");
        assert!(
            payload["index_warning"]
                .as_str()
                .is_some_and(|w| w.contains("`tokensave sync`")),
            "{payload}"
        );
        assert!(
            payload["server"].get("index_completeness").is_none(),
            "the gap belongs at the top level"
        );

        let search = call(&server, 2, "tokensave_search", json!({"query": "added9"})).await;
        assert!(
            text(&search).starts_with("WARNING: the tokensave index is incomplete"),
            "{}",
            text(&search)
        );
        assert_eq!(
            search["result"]["_meta"]["completeness"]["complete"],
            json!(false)
        );

        // An explicit sync completes the index. The next automatic check
        // finds nothing over the limit and clears the warning.
        let explicit = TokenSave::open(root).await.expect("open");
        explicit.sync().await.expect("explicit sync");
        drop(explicit);
        backdate_last_sync(&server).await;
        server.reset_staleness_cooldown();
        server.maybe_sync_if_stale().await;
        assert!(server.wait_for_lazy_sync(Duration::from_secs(60)).await);

        let status = call(&server, 3, "tokensave_status", json!({})).await;
        let payload = status_payload(&status);
        assert!(payload.get("index_complete").is_none(), "{payload}");
        let search = call(&server, 4, "tokensave_search", json!({"query": "added9"})).await;
        assert!(
            !text(&search).contains("index is incomplete"),
            "{}",
            text(&search)
        );
        assert!(search["result"]["_meta"].get("completeness").is_none());
    }
}
