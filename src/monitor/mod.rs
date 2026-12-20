//! Live activity and accounting for the shared TUI and `tokensave monitor --json`.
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
//! - `activity` (`tui` feature): adapts the live feed to the shared Ratatui app.

#[cfg(feature = "tui")]
mod activity;
mod constants;
mod cost;
#[cfg(feature = "tui")]
mod dashboard;
mod history;
#[cfg(feature = "tui")]
mod input;
mod report;
mod ring;
mod state;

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
    run_app(tokensave_tui::View::Monitor)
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
    use std::io::IsTerminal;

    // Direct entry reports a busy monitor before taking over the terminal.
    let mut initial_activity = None;
    if view == tokensave_tui::View::Monitor
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
    {
        let Some(feed) = activity::LiveActivity::open()? else {
            eprintln!("Monitor already running.");
            return Ok(());
        };
        initial_activity = Some(feed);
    }
    tokensave_tui::run_app(
        view,
        || match initial_activity.take() {
            Some(feed) => Ok(Some(feed)),
            None => activity::LiveActivity::open(),
        },
        crate::cancel::is_requested,
    )
}
