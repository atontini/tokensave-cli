//! Shared Discover report for the CLI, JSON snapshot, and terminal browser.

use serde::Serialize;

use crate::accounting::discover::{self, DiscoverReport};
use crate::accounting::metrics;
use crate::errors::{Result, TokenSaveError};
use crate::global_db::{global_db_path, GlobalDb};

/// Time windows supported by the Discover browser.
pub const RANGES: &[&str] = &["today", "7d", "30d", "month", "all"];
/// Default time window for both Discover commands.
pub const DEFAULT_RANGE: &str = "30d";

#[derive(Serialize)]
struct Opportunity {
    bucket: &'static str,
    tool: &'static str,
    suggestion: &'static str,
    turns: u64,
    turns_with_measured_sizes: u64,
    addressable_input_tokens: u64,
    recoverable_input_tokens: u64,
}

#[derive(Serialize)]
struct Exclusion {
    reason: &'static str,
    description: &'static str,
    turns: u64,
}

#[derive(Serialize)]
struct Snapshot<'a> {
    since: &'a str,
    recoverable_fraction: f64,
    total_turns: u64,
    replaceable_turns: u64,
    turns_with_measured_sizes: u64,
    total_addressable_input_tokens: u64,
    total_recoverable_input_tokens: u64,
    buckets: Vec<Opportunity>,
    excluded_bash_searches: Vec<Exclusion>,
}

impl<'a> Snapshot<'a> {
    fn new(report: &DiscoverReport, since: &'a str) -> Self {
        Self {
            since,
            recoverable_fraction: discover::RECOVERABLE_FRACTION,
            total_turns: report.total_turns,
            replaceable_turns: report.total_replaceable_turns(),
            turns_with_measured_sizes: report.total_turns_with_measured_sizes(),
            total_addressable_input_tokens: report.total_addressable_input_tokens(),
            total_recoverable_input_tokens: report.total_recoverable_input_tokens(),
            buckets: report
                .buckets
                .iter()
                .map(|bucket| Opportunity {
                    bucket: bucket.bucket.as_str(),
                    tool: bucket.bucket.tool_name(),
                    suggestion: bucket.bucket.suggestion(),
                    turns: bucket.turns,
                    turns_with_measured_sizes: bucket.turns_with_measured_sizes,
                    addressable_input_tokens: bucket.addressable_input_tokens,
                    recoverable_input_tokens: bucket.recoverable_input_tokens(),
                })
                .collect(),
            excluded_bash_searches: report
                .exclusions
                .iter()
                .map(|(reason, turns)| Exclusion {
                    reason: reason.as_str(),
                    description: reason.description(),
                    turns: *turns,
                })
                .collect(),
        }
    }
}

/// Analyze previously ingested navigation turns for one time window.
pub async fn analyze(db: &GlobalDb, since: &str) -> DiscoverReport {
    let rows = db.nav_turns_since(metrics::parse_range(since)).await;
    discover::analyze(&rows)
}

fn unavailable() -> TokenSaveError {
    TokenSaveError::Config {
        message: "Could not open the TokenSave accounting database".into(),
    }
}

async fn collect(since: &str) -> Result<DiscoverReport> {
    let path = global_db_path().ok_or_else(unavailable)?;
    if !path.try_exists()? {
        return Ok(discover::analyze(&[]));
    }
    let db = GlobalDb::open_at(&path).await.ok_or_else(unavailable)?;
    Ok(analyze(&db, since).await)
}

/// Write the existing JSON report shape for a set of analyzed turns.
pub fn write_report(report: &DiscoverReport, since: &str) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&Snapshot::new(report, since))?
    );
    Ok(())
}

/// Print one report from stored turns without importing transcripts or opening the TUI.
pub async fn write_snapshot(since: &str) -> Result<()> {
    write_report(&collect(since).await?, since)
}

#[cfg(feature = "tui")]
pub(crate) async fn collect_tui(since: &'static str) -> Result<tokensave_tui::DiscoverReport> {
    use tokensave_tui::{DiscoverExclusion, DiscoverOpportunity, DiscoverReport};

    let report = collect(since).await?;
    let snapshot = Snapshot::new(&report, since);
    Ok(DiscoverReport {
        examined: snapshot.total_turns,
        replaceable: snapshot.replaceable_turns,
        measured: snapshot.turns_with_measured_sizes,
        addressable: snapshot.total_addressable_input_tokens,
        recoverable: snapshot.total_recoverable_input_tokens,
        recoverable_fraction: snapshot.recoverable_fraction,
        opportunities: snapshot
            .buckets
            .into_iter()
            .map(|bucket| DiscoverOpportunity {
                tool: bucket.tool,
                suggestion: bucket.suggestion,
                turns: bucket.turns,
                measured: bucket.turns_with_measured_sizes,
                addressable: bucket.addressable_input_tokens,
                recoverable: bucket.recoverable_input_tokens,
            })
            .collect(),
        exclusions: snapshot
            .excluded_bash_searches
            .into_iter()
            .map(|exclusion| DiscoverExclusion {
                reason: exclusion.reason,
                description: exclusion.description,
                turns: exclusion.turns,
            })
            .collect(),
    })
}
