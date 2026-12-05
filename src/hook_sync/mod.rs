//! Git hook-triggered syncs (#1337).
//!
//! Hooks start a pathless `sync` in the background. Only one runs per project
//! at a time ([`tokensave::try_acquire_auto_sync_lock`]): a second one exits
//! before loading the database. Before #1337 that second sync was simply
//! dropped, so changes made while the first one ran (a second commit, a
//! further branch checkout) stayed unindexed until the next hook. The loser
//! now leaves a rerun request, and the running sync starts one more pass when
//! it finishes. Every pass answers a request left by a real git event, so the
//! chain is bounded by the events that caused it.
//!
//! [`tokensave::try_acquire_auto_sync_lock`]: crate::tokensave::try_acquire_auto_sync_lock

pub mod constants;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};

use crate::config::get_tokensave_dir;

fn rerun_marker(project_root: &Path) -> PathBuf {
    get_tokensave_dir(project_root).join(constants::RERUN_MARKER_FILENAME)
}

/// Asks the hook sync running for `project_root` to make one more pass.
/// Best-effort: a failure to write leaves the next hook to catch up.
pub fn request_rerun(project_root: &Path) {
    let _ = std::fs::write(rerun_marker(project_root), b"");
}

/// Consumes a pending rerun request. Returns `true` when one was pending.
///
/// Removing the marker is the claim, so two processes cannot both take the
/// same request.
pub fn take_rerun_request(project_root: &Path) -> bool {
    std::fs::remove_file(rerun_marker(project_root)).is_ok()
}

/// Starts a hook-triggered `sync` of `project_root` as a child of this
/// process, with its output discarded.
///
/// The child is the same executable, so a hook always runs the sync path of
/// the binary that installed it.
///
/// # Errors
///
/// Returns the error from locating the executable or spawning it.
pub fn spawn_hook_sync(project_root: &Path) -> std::io::Result<Child> {
    let exe = std::env::current_exe()?;
    Command::new(exe)
        .arg(constants::SYNC_SUBCOMMAND)
        .env(constants::GIT_HOOK_ENV, constants::GIT_HOOK_ENV_ENABLED)
        .current_dir(project_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Runs a hook-triggered `sync` of `project_root` and waits for it.
///
/// Callers run in a process git already started in the background, so the
/// wait blocks no git command; waiting keeps every sync attached to a parent
/// instead of leaving detached processes behind.
///
/// # Errors
///
/// Returns the error from spawning the child or waiting for it.
pub fn run_hook_sync(project_root: &Path) -> std::io::Result<ExitStatus> {
    spawn_hook_sync(project_root)?.wait()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rerun_request_is_taken_once() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let state = get_tokensave_dir(dir.path());
        std::fs::create_dir_all(&state).unwrap_or_else(|e| panic!("state dir: {e}"));

        assert!(!take_rerun_request(dir.path()));
        request_rerun(dir.path());
        request_rerun(dir.path());
        assert!(take_rerun_request(dir.path()));
        assert!(!take_rerun_request(dir.path()));
    }
}
