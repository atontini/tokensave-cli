//! `tokensave hook-prompt-submit` returns within its deadline while another
//! connection holds the project's write lock (#1389).
//!
//! Claude Code kills a `UserPromptSubmit` hook after 30 seconds and discards
//! its output. Before tokensave-mcp 0.2.4, the hook waited on SQLite's
//! two-minute busy timeout whenever a sync or another process held the
//! project database's write lock. The hook now gives the counter reset
//! `PROMPT_SUBMIT_DEADLINE` (2 s) and fails open.

use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use libsql::Builder;
use tempfile::TempDir;
use tokensave::config::get_tokensave_dir;
use tokensave::tokensave::TokenSave;

mod constants {
    use std::time::Duration;

    pub(super) const TEST_HOME_ENV: &str = "HOME";
    pub(super) const WINDOWS_HOME_ENV: &str = "USERPROFILE";
    pub(super) const USER_CONFIG_DIR_ENV: &str = "TOKENSAVE_USER_CONFIG_DIR";
    pub(super) const PROJECT_DB_FILENAME: &str = "tokensave.db";
    pub(super) const HOOK_SUBCOMMAND: &str = "hook-prompt-submit";
    /// Claude Code's default timeout for a command hook.
    pub(super) const AGENT_HOOK_TIMEOUT: Duration = Duration::from_secs(30);
    /// The hook's own 2 s deadline plus process start-up and project
    /// discovery on a loaded CI runner, well under `AGENT_HOOK_TIMEOUT` and
    /// far under SQLite's two-minute busy timeout.
    pub(super) const HOOK_UNDER_LOCK_BUDGET: Duration = Duration::from_secs(15);
    pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(50);
}

/// An indexed project in a temporary directory, with a private home.
async fn indexed_project() -> (TempDir, TempDir) {
    let project = TempDir::new().expect("project dir");
    std::fs::write(
        project.path().join("lib.rs"),
        "pub fn prompt_hook_marker() -> u32 { 1 }\n",
    )
    .expect("write source");
    let cg = TokenSave::init(project.path()).await.expect("init");
    cg.index_all().await.expect("index");
    drop(cg);
    let home = TempDir::new().expect("home dir");
    (project, home)
}

fn spawn_hook(project: &Path, home: &Path) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .arg(constants::HOOK_SUBCOMMAND)
        .current_dir(project)
        .env(constants::TEST_HOME_ENV, home)
        .env(constants::WINDOWS_HOME_ENV, home)
        .env(constants::USER_CONFIG_DIR_ENV, home)
        .env(tokensave::state_dir::STATE_DIR_ENV, "")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn tokensave hook-prompt-submit");
    let payload = serde_json::json!({
        "session_id": "prompt-submit-deadline-test",
        "hook_event_name": "UserPromptSubmit",
        "cwd": project,
        "prompt": "hello",
    });
    let mut stdin = child.stdin.take().expect("hook stdin");
    // The hook may finish without reading stdin; a closed pipe is fine.
    let _ = stdin.write_all(payload.to_string().as_bytes());
    drop(stdin);
    child
}

/// Waits for `child` up to `limit`, killing it on overrun. Returns the exit
/// status (or `None` after a kill) and the time it took.
fn wait_bounded(child: &mut Child, limit: Duration) -> (Option<ExitStatus>, Duration) {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("poll hook") {
            return (Some(status), started.elapsed());
        }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return (None, started.elapsed());
        }
        std::thread::sleep(constants::POLL_INTERVAL);
    }
}

#[tokio::test]
async fn hook_prompt_submit_returns_within_its_deadline_while_the_database_is_locked() {
    let (project, home) = indexed_project().await;
    let db_path = get_tokensave_dir(project.path()).join(constants::PROJECT_DB_FILENAME);

    // Another connection holds the write lock, as a running sync would.
    let holder_db = Builder::new_local(&db_path).build().await.expect("db");
    let holder = holder_db.connect().expect("conn");
    holder
        .execute("BEGIN IMMEDIATE", ())
        .await
        .expect("hold the write lock");

    let mut child = spawn_hook(project.path(), home.path());
    let (status, elapsed) = wait_bounded(&mut child, constants::AGENT_HOOK_TIMEOUT);
    holder.execute("ROLLBACK", ()).await.expect("release");

    let status = status.unwrap_or_else(|| {
        panic!(
            "hook-prompt-submit outlived the agent's {:?} timeout under a held lock",
            constants::AGENT_HOOK_TIMEOUT
        )
    });
    assert!(status.success(), "the hook must fail open: {status}");
    assert!(
        elapsed < constants::HOOK_UNDER_LOCK_BUDGET,
        "hook-prompt-submit took {elapsed:?} under a held lock"
    );
}

#[tokio::test]
async fn hook_prompt_submit_succeeds_on_a_free_database() {
    let (project, home) = indexed_project().await;

    let mut child = spawn_hook(project.path(), home.path());
    let (status, elapsed) = wait_bounded(&mut child, constants::AGENT_HOOK_TIMEOUT);

    let status = status.expect("hook-prompt-submit finished");
    assert!(status.success(), "{status}");
    assert!(
        elapsed < constants::HOOK_UNDER_LOCK_BUDGET,
        "hook-prompt-submit took {elapsed:?} on a free database"
    );
}
