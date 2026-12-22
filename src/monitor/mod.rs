//! Global memory-mapped ring buffer and Ratatui live dashboard for `tokensave monitor`.
//!
//! The mmap lives at `~/.tokensave/monitor.mmap` so a single TUI can show
//! activity from every project on the machine. Multiple MCP server instances
//! (one per project) write concurrently using file locking (`ring`).
//!
//! The CLI owns activity, accounting, JSON snapshots and the ANSI monitor.
//! With the `tui` feature, tokensave-tui renders the interactive dashboard.

mod constants;
mod cost;
mod history;
#[cfg(not(feature = "tui"))]
mod legacy;
mod live;
#[cfg(feature = "tui")]
mod quality_diff;
#[cfg(feature = "tui")]
mod ratatui_host;
mod report;
mod ring;
mod state;
#[cfg(feature = "tui")]
mod verify;

use std::io;

pub use cost::{cost_panel_lines, truncate_to_chars, CostCache};
pub use report::write_snapshot;
pub use ring::{write_entry, write_entry_to, MmapReader, MonitorEntry};
pub use state::{LogRow, LogRowKind, MonitorAction, MonitorState, RecencyRank};

#[cfg(feature = "tui")]
pub use ratatui_host::{
    run_app, run_app_for_project, run_app_with_bench, run_app_with_clean, run_app_with_cost,
    run_app_with_discover, run_app_with_explore, run_app_with_gain, run_app_with_install,
    run_app_with_profile, run_app_with_quality_diff, run_app_with_tools, run_app_with_verify,
    run_app_with_vuln_reachability,
};

/// Run the monitor using the frontend selected at compile time.
pub fn run() -> io::Result<()> {
    #[cfg(feature = "tui")]
    {
        run_app(tokensave_tui::View::Monitor)
    }

    #[cfg(not(feature = "tui"))]
    {
        legacy::run()
    }
}
