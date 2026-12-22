//! Savings ledger report shared by the terminal view and its JSON snapshot.

use serde::Serialize;

use crate::errors::{Result, TokenSaveError};
use crate::global_db::{global_db_path, GlobalDb, SavingsDay, SavingsTool, SavingsTotal};

mod constants {
    pub(super) const MAX_HISTORY_DAYS: usize = 366;
    pub(super) const MAX_TOOLS: usize = 256;
}

/// Ledger ranges available for the interactive view and its snapshot.
pub const RANGES: &[&str] = &["today", "7d", "30d", "month", "all"];
/// The same default window as the ordinary gain command.
pub const DEFAULT_RANGE: &str = "30d";

#[derive(Serialize)]
pub(crate) struct GainReport {
    project: Option<String>,
    range: String,
    since: i64,
    ledger_present: bool,
    savings_basis: &'static str,
    total: SavingsTotal,
    history: Vec<SavingsDay>,
    by_tool: Vec<SavingsTool>,
    history_days_omitted: usize,
    tools_omitted: usize,
}

fn unavailable() -> TokenSaveError {
    TokenSaveError::Config {
        message: "Could not open the TokenSave savings ledger".into(),
    }
}

fn unreadable(error: impl std::fmt::Display) -> TokenSaveError {
    TokenSaveError::Config {
        message: format!("Could not read the TokenSave savings ledger: {error}"),
    }
}

pub(crate) async fn collect(project: Option<String>, all: bool, range: &str) -> Result<GainReport> {
    let project = (!all).then(|| {
        crate::config::resolve_path_with_discovery(project)
            .to_string_lossy()
            .into_owned()
    });
    let since = i64::try_from(crate::accounting::metrics::parse_range(range)).unwrap_or(i64::MAX);
    let path = global_db_path().ok_or_else(unavailable)?;
    let ledger_present = path.try_exists()?;
    let (mut history, mut by_tool) = if ledger_present {
        let ledger = GlobalDb::open_at(&path).await.ok_or_else(unavailable)?;
        let history = ledger
            .try_savings_history(project.as_deref(), since)
            .await
            .map_err(unreadable)?;
        let by_tool = ledger
            .try_savings_by_tool(project.as_deref(), since)
            .await
            .map_err(unreadable)?;
        (history, by_tool)
    } else {
        (Vec::new(), Vec::new())
    };

    // Use the full tool breakdown for the headline even when its visible rows
    // are capped. History and tool rows are separate reads of the live ledger.
    let total = by_tool.iter().fold(
        SavingsTotal {
            saved_tokens: 0,
            calls: 0,
        },
        |total, row| SavingsTotal {
            saved_tokens: total.saved_tokens.saturating_add(row.saved_tokens),
            calls: total.calls.saturating_add(row.calls),
        },
    );
    let history_days_omitted = history.len().saturating_sub(constants::MAX_HISTORY_DAYS);
    let tools_omitted = by_tool.len().saturating_sub(constants::MAX_TOOLS);
    history.truncate(constants::MAX_HISTORY_DAYS);
    by_tool.truncate(constants::MAX_TOOLS);

    Ok(GainReport {
        project,
        range: range.into(),
        since,
        ledger_present,
        savings_basis: "estimated_input_tokens",
        total,
        history,
        by_tool,
        history_days_omitted,
        tools_omitted,
    })
}

/// Print a finite savings snapshot.
pub async fn write_snapshot(project: Option<String>, all: bool, range: &str) -> Result<()> {
    let report = collect(project, all, range).await?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(feature = "tui")]
impl From<GainReport> for tokensave_tui::GainReport {
    fn from(report: GainReport) -> Self {
        use tokensave_tui::GainRow;

        Self {
            project: report.project,
            ledger_present: report.ledger_present,
            saved_tokens: report.total.saved_tokens,
            calls: report.total.calls,
            history: report
                .history
                .into_iter()
                .map(|row| GainRow {
                    label: crate::display::format_savings_day(row.day),
                    saved_tokens: row.saved_tokens,
                    calls: row.calls,
                })
                .collect(),
            by_tool: report
                .by_tool
                .into_iter()
                .map(|row| GainRow {
                    label: row.tool,
                    saved_tokens: row.saved_tokens,
                    calls: row.calls,
                })
                .collect(),
            history_days_omitted: report.history_days_omitted,
            tools_omitted: report.tools_omitted,
        }
    }
}
