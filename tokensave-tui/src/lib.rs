//! Ratatui frontend for TokenSave. The host owns the activity feed
//! and accounting, and supplies their current values through [Activity].

mod app;
mod bench;
mod branches;
mod clean;
mod cost;
mod dashboard;
mod discover;
mod display;
mod doctor;
mod explore;
mod gain;
mod install;
mod memory;
mod monitor;
mod profile_report;
mod projects;
mod quality_diff;
mod servers;
mod status;
mod terminal;
mod theme;
mod tools;
mod verify;
mod vuln_reachability;

pub use app::{AppHost, AppOptions, IndexChange, View, run_app};
pub use bench::{BenchPlan, BenchRequest, BenchRow, BenchTotals, BenchUpdate};
pub use branches::{BranchReport, BranchRow};
pub use clean::{CleanOutcome, CleanPreview, CleanRequest, CleanUpdate};
pub use cost::{
    CostAgentRow, CostBucket, CostCoverageState, CostModelRow, CostOptions, CostReport, CostTaskRow,
};
pub use dashboard::overview_destinations;
pub use discover::{DiscoverExclusion, DiscoverOpportunity, DiscoverReport};
pub use doctor::{CheckStatus, DoctorCheck, DoctorSection};
pub use explore::{
    ExploreDetail, ExploreFailure, ExploreIndex, ExplorePoll, ExploreRelation, ExploreRequest,
    ExploreRow, ExploreRows, ExploreUpdate,
};
pub use gain::{GainFilter, GainOptions, GainReport, GainRow};
pub use install::{
    InstallAction, InstallAgent, InstallChange, InstallFile, InstallInventory, InstallOutcome,
    InstallRequest, InstallResult, InstallState, InstallUpdate,
};
pub use memory::{MemoryReport, MemoryRow};
pub use monitor::history::{
    HistoricalBucket, HistoricalModel, HistoricalPerformance, HistoricalProvider, HistoricalTool,
    HistoricalUsage, HistoryRange, HistoryReport,
};
pub use monitor::run;
pub use profile_report::{ProfileEngine, ProfileFinding, ProfileReport, ProfileRow};
pub use projects::{ProjectIndex, ProjectRow};
pub use quality_diff::{
    QualityBranch, QualityFinding, QualityOptions, QualityReport, QualityRequest, QualityStatus,
    QualityUpdate,
};
pub use servers::ServerRow;
pub use status::StatusReport;
pub use tools::{ToolCatalog, ToolEntry, ToolField, ToolOutput, ToolRequest, ToolUpdate};
pub use verify::{VerifyFinding, VerifyReport};
pub use vuln_reachability::{
    VulnCounts, VulnFinding, VulnReachabilityReport, VulnRequest, VulnVerdict,
};

/// Live activity and accounting supplied by the monitor host.
pub trait Activity {
    /// Refresh the feed. Return whether the visible data changed.
    fn refresh(&mut self) -> std::io::Result<bool>;
    /// Whether some activity was lost or exceeded the host's aggregation bounds.
    fn incomplete(&self) -> bool;
    /// Return projects in descending token order, breaking ties by name.
    fn project_rows(&self) -> Vec<ActivityRow<'_>>;
    /// Return tools in descending token order, optionally scoped to a project.
    fn tool_rows(&self, project: Option<&str>) -> Vec<ActivityRow<'_>>;
    /// Clear totals collected in the current monitor session.
    fn reset(&mut self);
    /// Return a completed accounting refresh, if any. An empty refresh means
    /// that accounting was unavailable.
    fn accounting_update(&mut self) -> Option<Option<AccountingReport>>;
    /// Ask the host for historical accounting without blocking the terminal.
    fn request_history(&mut self, _range: HistoryRange) -> bool {
        false
    }
    /// Return a completed history request. An empty report means the request failed.
    fn history_update(&mut self) -> Option<(HistoryRange, Option<HistoryReport>)> {
        None
    }
}

pub struct ActivityRow<'a> {
    pub name: &'a str,
    pub estimated_tokens_saved: u64,
}

#[derive(Default)]
pub struct AccountingReport {
    pub updated_at: u64,
    pub today_utc: AccountingWindow,
    pub rolling_7_days: AccountingWindow,
    pub lifetime_estimated_tokens_saved: Option<u64>,
    pub provider_coverage: Vec<SourceCoverage>,
    pub droid_raw_tokens_7_days: Option<u64>,
    pub top_model_today: Option<String>,
    pub top_model_today_accounted_usd: Option<f64>,
}

#[derive(Default)]
pub struct AccountingWindow {
    pub estimated_cost_usd: Option<f64>,
    pub reported_pi_cost_usd: Option<f64>,
    pub reported_augment_subagent_cost_usd: Option<f64>,
    pub droid_credits: Option<u64>,
    pub copilot_nano_aiu: Option<u64>,
}

pub struct SourceCoverage {
    pub agent: String,
    pub state: CoverageState,
}

pub enum CoverageState {
    Complete,
    Partial,
    Absent,
}
