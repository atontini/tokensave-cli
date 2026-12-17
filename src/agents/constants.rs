//! Named values for agent tool-approval management (#1067).
//!
//! `manage_permissions = false` in `~/.tokensave/config.toml` hands every
//! agent's tool approvals to the user; see
//! [`permissions_management_enabled`](super::permissions_management_enabled).

/// Key of the setting in `~/.tokensave/config.toml`. The serde field
/// `UserConfig::manage_permissions` carries the same name.
pub const MANAGE_PERMISSIONS_KEY: &str = "manage_permissions";

/// Environment variable that overrides [`MANAGE_PERMISSIONS_KEY`] for one run.
pub const MANAGE_PERMISSIONS_ENV: &str = "TOKENSAVE_MANAGE_PERMISSIONS";

/// Install/uninstall note printed when an integration leaves its tool
/// approvals alone.
pub const PERMISSIONS_USER_MANAGED_NOTE: &str =
    "  Tool approvals are user-managed (manage_permissions = false), leaving them alone";

/// Doctor line for an integration whose tool approvals the user manages.
pub const PERMISSIONS_USER_MANAGED_DOCTOR: &str =
    "Tool approvals are user-managed (manage_permissions = false); not checked";

/// Executable command resolved by installed hooks.
pub(super) const TOKENSAVE_COMMAND: &str = "tokensave";

/// POSIX shell sequence for a literal apostrophe inside a quoted word.
pub(super) const POSIX_QUOTED_APOSTROPHE: &str = "'\\''";

/// Flag passed to a hook binary to ask whether it implements a subcommand
/// without running it: clap prints the subcommand's help and exits 0, or
/// rejects an unknown subcommand with a usage error.
pub(super) const HOOK_PROBE_HELP_FLAG: &str = "--help";

/// Upper bound on one hook-subcommand probe. The probe only parses arguments,
/// so anything slower is treated as "could not verify", never as a failure.
pub(super) const HOOK_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Interval between exit checks while a hook-subcommand probe runs.
pub(super) const HOOK_PROBE_POLL_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(20);
