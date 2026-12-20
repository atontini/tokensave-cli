//! Ratatui frontend for TokenSave. The host owns the activity feed
//! and accounting, and supplies their current values through [Activity].

mod app;
mod display;
mod monitor;
mod terminal;
mod theme;

pub use app::{View, run_app};
pub use monitor::run;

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
}

pub struct ActivityRow<'a> {
    pub name: &'a str,
    pub estimated_tokens_saved: u64,
}

#[derive(Default)]
pub struct AccountingReport {
    /// Unix timestamp in seconds when the host collected this snapshot.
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
