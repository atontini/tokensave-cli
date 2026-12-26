//! Tool-name tokens stored in the `turns.tool_names` column.
//!
//! `tool_names` is a comma-joined list of the tools a turn used. A `Bash` use
//! that is a code search is stored with a suffix so `tokensave discover` can
//! count it without keeping the command text (#1118).

/// Claude Code's shell tool name.
pub const BASH_TOOL: &str = "Bash";

/// A `Bash` use whose command a graph query could have answered.
pub const BASH_SEARCH_TOOL: &str = "Bash:grep";

/// Prefix of a `Bash` search that `discover` excludes; the exclusion code
/// ([`crate::hooks::BashSearchExclusion::as_str`]) follows it.
pub const BASH_SEARCH_EXCLUDED_PREFIX: &str = "Bash:grep-skip:";

/// Number of seconds in a UTC calendar day for Unix timestamp arithmetic.
pub(super) const SECONDS_PER_DAY: u64 = 86_400;

/// Wall-clock budget for a single `tokensave hook-stop` Claude session scan.
///
/// The Claude plugin terminates Stop hooks after 30 seconds, so a bounded
/// budget keeps hook latency predictable on slow disks and large backlogs;
/// the newest files run first and older files catch up on subsequent calls.
pub(crate) const CLAUDE_HOOK_STOP_BUDGET: std::time::Duration =
    std::time::Duration::from_millis(2_000);

/// Number of JSONL lines read between wall-clock deadline checks within a file.
pub(super) const CLAUDE_BUDGET_CHECK_LINES: usize = 256;

/// Target number of parsed turns buffered before committing a SQLite batch.
pub(super) const CLAUDE_TX_BATCH_TURNS: usize = 2_000;

/// Read buffer capacity for Claude JSONL session transcripts.
pub(super) const CLAUDE_READ_BUFFER_BYTES: usize = 64 * 1024;

/// Busy timeout matching `tokensave-mcp`'s `GlobalDb` connection timeout.
pub(super) const GLOBAL_DB_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
