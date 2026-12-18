//! Named constants for `tokensave monitor` ring layout, bounds, timing, and UI.

use std::time::Duration;

use crate::purge::constants::MONITOR_MMAP_FILENAME;

// ── Ring-buffer binary layout ───────────────────────────────────────

/// Byte size of the mmap header (`write_idx` + reserved padding).
pub(super) const HEADER_SIZE: usize = 32;
/// Byte size of a single serialized ring entry.
pub(super) const ENTRY_SIZE: usize = 128;
/// Number of slots in `~/.tokensave/monitor.mmap`.
pub(super) const RING_CAPACITY: usize = 256;
/// Total byte length of `~/.tokensave/monitor.mmap`.
pub(super) const FILE_SIZE: usize = HEADER_SIZE + ENTRY_SIZE * RING_CAPACITY;
/// Fixed NUL-padded UTF-8 byte width for each string field in a ring entry.
pub(super) const FIELD_LEN: usize = 32;
/// Byte width of each little-endian `u64` scalar in the mmap.
pub(super) const U64_BYTES: usize = 8;

/// Header offset of the monotonic `write_idx` counter.
pub(super) const OFF_WRITE_IDX: usize = 0;

/// Entry-relative offset of `prefix`.
pub(super) const EOFF_PREFIX: usize = 0;
/// Entry-relative offset of `project`.
pub(super) const EOFF_PROJECT: usize = 32;
/// Entry-relative offset of `tool_name`.
pub(super) const EOFF_TOOL: usize = 64;
/// Entry-relative offset of `delta`.
pub(super) const EOFF_DELTA: usize = 96;
/// Entry-relative offset of `before`.
pub(super) const EOFF_BEFORE: usize = 104;
/// Entry-relative offset of `timestamp`.
pub(super) const EOFF_TIMESTAMP: usize = 112;

// ── Global state filenames ──────────────────────────────────────────

/// Shared global directory name under the user's home directory.
pub(super) const GLOBAL_DIRNAME: &str = ".tokensave";
/// Filename of the shared memory-mapped monitor ring.
pub(super) const MMAP_FILENAME: &str = MONITOR_MMAP_FILENAME;
/// Filename of the single-instance TUI lockfile.
#[cfg(any(feature = "tui", test))]
pub(super) const LOCK_FILENAME: &str = "monitor.lock";

// ── Refresh intervals and accounting windows ────────────────────────

/// Event-loop poll interval (10 Hz responsiveness without busy-waiting).
#[cfg(feature = "tui")]
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Minimum interval between `global.db` accounting refreshes.
pub(super) const COST_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
/// Offset subtracted on construction so a new `CostCache` refreshes immediately.
pub(super) const INITIAL_STALE_OFFSET: Duration = Duration::from_secs(999);
/// Minimum USD spend treated as visible activity in the cost panel.
pub(super) const MIN_VISIBLE_COST_USD: f64 = 0.001;
/// Seconds in one UTC day.
pub(super) const SECONDS_PER_DAY: u64 = 86_400;
/// Days in the rolling weekly cost window.
pub(super) const DAYS_PER_WEEK: u64 = 7;

// ── State bounds ────────────────────────────────────────────────────

/// Number of distinct `(project, tool_name)` pairs highlighted by recency.
pub(super) const MAX_RECENT_UPDATES: usize = 3;
/// Upper bound on distinct project buckets retained in the live TUI state.
pub(super) const MAX_TRACKED_PROJECTS: usize = 1024;
/// Upper bound on distinct tool buckets retained per project in the live TUI state.
pub(super) const MAX_TOOLS_PER_PROJECT: usize = 256;
/// Prefix of temporary directories excluded from display.
pub(super) const TEMP_DIR_PREFIX: &str = ".tmp";

// ── Layout and styling ──────────────────────────────────────────────

/// Minimum logical viewport height kept for scroll-page calculations.
pub(super) const MIN_LOG_LINES: usize = 1;
/// Default logical viewport height before the first frame is drawn.
pub(super) const INITIAL_VIEWPORT_LINES: usize = 20;
/// Notice printed when another `tokensave monitor` instance holds `monitor.lock`.
#[cfg(feature = "tui")]
pub(super) const ALREADY_RUNNING_MSG: &str = "Monitor already running.";
/// Error returned when `tokensave monitor` is invoked without an interactive TTY.
#[cfg(feature = "tui")]
pub(super) const NON_TTY_ERROR_MSG: &str =
    "tokensave monitor requires an interactive terminal (TTY); use `tokensave monitor --json` in non-interactive environments";
/// Error returned when `tokensave` was compiled without the `tui` Cargo feature.
#[cfg(not(feature = "tui"))]
pub(super) const TUI_DISABLED_ERROR_MSG: &str =
    "tokensave monitor is unavailable because this binary was built without the `tui` feature; rebuild with `--features tui` or use `tokensave monitor --json`";
