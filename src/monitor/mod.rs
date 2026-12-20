//! Global memory-mapped ring buffer and Ratatui live dashboard for `tokensave monitor`.
//!
//! The mmap lives at `~/.tokensave/monitor.mmap` so a single TUI can show
//! activity from every project on the machine. Multiple MCP server instances
//! (one per project) write concurrently using file locking (`ring`).
//!
//! Responsibilities are split across focused submodules:
//! - `constants`: binary layout offsets, refresh intervals, bounds, and UI copy;
//! - `ring`: `MonitorEntry`, `MmapReader`, and concurrent mmap writers;
//! - `cost`: `CostCache` accounting ingestion and cost-panel line formatting;
//! - `state`: backend-independent `MonitorState`, recency ranking, and scrolling;
//! - `input` (`tui` feature): Crossterm keyboard/resize event classification;
//! - `tui` (`tui` feature): Ratatui frame rendering and RAII terminal restoration.

#[cfg(feature = "tui")]
mod activity;
mod constants;
mod cost;
#[cfg(feature = "tui")]
mod dashboard;
#[cfg(feature = "tui")]
mod input;
mod report;
mod ring;
mod state;
#[cfg(feature = "tui")]
mod tui;

use std::io;

pub use cost::{cost_panel_lines, truncate_to_chars, CostCache};
#[cfg(feature = "tui")]
pub use dashboard::Dashboard;
#[cfg(feature = "tui")]
pub use input::classify_event;
pub use report::write_snapshot;
pub use ring::{write_entry, write_entry_to, MmapReader, MonitorEntry};
pub use state::{LogRow, LogRowKind, MonitorAction, MonitorState, RecencyRank};

/// Run the `tokensave monitor` TUI. Blocks until `Ctrl+C`, `q`, or a
/// cancellation signal when compiled with the `tui` feature.
#[cfg(feature = "tui")]
pub fn run() -> io::Result<()> {
    tui::run_interactive()
}

/// Return a descriptive `Unsupported` error when `tokensave` was built without
/// the `tui` Cargo feature.
#[cfg(not(feature = "tui"))]
pub fn run() -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        constants::TUI_DISABLED_ERROR_MSG,
    ))
}

/// Run the shared Ratatui application using the CLI's live monitor feed.
#[cfg(feature = "tui")]
pub fn run_app(view: tokensave_tui::View) -> io::Result<()> {
    tokensave_tui::run_app(
        view,
        activity::LiveActivity::open,
        crate::cancel::is_requested,
    )
}
