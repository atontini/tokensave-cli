//! Named values for git hook-triggered syncs (#1337).

/// Environment variable that marks a pathless `sync` as started by a git
/// hook. The installed `post-commit`/`post-merge` snippets set it inline;
/// `post-checkout` passes it to its child with `Command::env`.
pub const GIT_HOOK_ENV: &str = "TOKENSAVE_GIT_HOOK";

/// Value of [`GIT_HOOK_ENV`] that enables the hook path.
pub const GIT_HOOK_ENV_ENABLED: &str = "1";

/// The subcommand a hook-triggered sync runs.
pub const SYNC_SUBCOMMAND: &str = "sync";

/// Marker file in the project's state directory. A hook sync that finds
/// another one running leaves it, so the running sync starts one more pass
/// for the changes it may have missed.
pub const RERUN_MARKER_FILENAME: &str = "hook-sync.rerun";
