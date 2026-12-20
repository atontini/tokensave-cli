//! Shared reporting for the dashboard and one-shot monitor command.

use std::collections::BTreeMap;
use std::io::{self, Write};

use serde::Serialize;

use super::constants::{DAYS_PER_WEEK, SECONDS_PER_DAY};
use super::cost::{collect_cost, CostCache};
use super::history::{load_history, HistorySnapshot};
use super::{MmapReader, MonitorEntry, MonitorState};
use crate::accounting::parser::{CoverageState, SourceCoverage};

#[derive(Serialize)]
pub(super) struct ActivityRow<'a> {
    pub name: &'a str,
    pub estimated_tokens_saved: u64,
}

pub(super) fn activity_rows<'a>(
    totals: impl IntoIterator<Item = (&'a str, u64)>,
) -> Vec<ActivityRow<'a>> {
    let mut rows: Vec<_> = totals
        .into_iter()
        .map(|(name, estimated_tokens_saved)| ActivityRow {
            name,
            estimated_tokens_saved,
        })
        .collect();
    rows.sort_unstable_by(|a, b| {
        b.estimated_tokens_saved
            .cmp(&a.estimated_tokens_saved)
            .then_with(|| a.name.cmp(b.name))
    });
    rows
}

pub(super) fn total_tokens(rows: &[ActivityRow<'_>]) -> u64 {
    rows.iter()
        .map(|row| row.estimated_tokens_saved)
        .fold(0, u64::saturating_add)
}

impl MonitorState {
    pub(super) fn project_rows(&self) -> Vec<ActivityRow<'_>> {
        activity_rows(self.projects.iter().map(|(name, tools)| {
            (
                name.as_str(),
                tools.values().copied().fold(0, u64::saturating_add),
            )
        }))
    }

    pub(super) fn tool_rows(&self, project: Option<&str>) -> Vec<ActivityRow<'_>> {
        if let Some(project) = project {
            return activity_rows(
                self.projects
                    .get(project)
                    .into_iter()
                    .flatten()
                    .map(|(name, &total)| (name.as_str(), total)),
            );
        }
        let mut totals: BTreeMap<&str, u64> = BTreeMap::new();
        for tools in self.projects.values() {
            for (name, &delta) in tools {
                let total = totals.entry(name).or_default();
                *total = total.saturating_add(delta);
            }
        }
        activity_rows(totals)
    }
}

#[derive(Serialize)]
pub(super) struct AccountingWindow {
    pub start_unix_seconds: u64,
    pub end_unix_seconds: u64,
    pub estimated_cost_usd: Option<f64>,
    pub reported_pi_cost_usd: Option<f64>,
    pub reported_augment_subagent_cost_usd: Option<f64>,
    pub droid_credits: Option<u64>,
    pub copilot_nano_aiu: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct AccountingReport<'a> {
    pub today_utc: AccountingWindow,
    pub rolling_7_days: AccountingWindow,
    pub lifetime_estimated_tokens_saved: Option<u64>,
    pub efficiency_percent: Option<f64>,
    pub provider_coverage: &'a [SourceCoverage],
    pub droid_raw_tokens_7_days: Option<u64>,
    pub top_model_today: Option<&'a str>,
    pub top_model_today_accounted_usd: Option<f64>,
}

impl CostCache {
    pub(super) fn report(&self) -> Option<AccountingReport<'_>> {
        let now = self.refreshed_at?;
        let augment_present = self.augment_state != CoverageState::Absent;
        Some(AccountingReport {
            today_utc: AccountingWindow {
                start_unix_seconds: now - now % SECONDS_PER_DAY,
                end_unix_seconds: now,
                estimated_cost_usd: self.estimated_costs[0],
                reported_pi_cost_usd: self.reported_pi_costs[0],
                reported_augment_subagent_cost_usd: (augment_present
                    && self.today_augment_cost > 0.0)
                    .then_some(self.today_augment_cost),
                droid_credits: self.today_credits,
                copilot_nano_aiu: self.today_aiu,
            },
            rolling_7_days: AccountingWindow {
                start_unix_seconds: now.saturating_sub(DAYS_PER_WEEK * SECONDS_PER_DAY),
                end_unix_seconds: now,
                estimated_cost_usd: self.estimated_costs[1],
                reported_pi_cost_usd: self.reported_pi_costs[1],
                reported_augment_subagent_cost_usd: (augment_present
                    && self.week_augment_cost > 0.0)
                    .then_some(self.week_augment_cost),
                droid_credits: self.week_credits,
                copilot_nano_aiu: self.week_aiu,
            },
            lifetime_estimated_tokens_saved: self.savings_present.then_some(self.tokens_saved),
            efficiency_percent: None,
            provider_coverage: &self.coverage,
            droid_raw_tokens_7_days: (self.droid_state != CoverageState::Absent)
                .then_some(self.week_droid_tokens),
            top_model_today: (!self.top_model.is_empty()).then_some(self.top_model.as_str()),
            top_model_today_accounted_usd: (!self.top_model.is_empty())
                .then_some(self.top_model_cost),
        })
    }
}

#[derive(Serialize)]
struct MonitorSnapshot<'a> {
    schema_version: u32,
    activity_window: &'static str,
    activity_status: &'static str,
    oldest_event_unix_seconds: Option<u64>,
    newest_event_unix_seconds: Option<u64>,
    project_filter: Option<&'a str>,
    estimated_tokens_saved: u64,
    project_count: usize,
    projects: Vec<ActivityRow<'a>>,
    tool_count: usize,
    tools: Vec<ActivityRow<'a>>,
    accounting: Option<AccountingReport<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    history: Option<HistorySnapshot>,
}

fn snapshot<'a>(
    state: &'a MonitorState,
    entries: Option<&[MonitorEntry]>,
    cost: &'a CostCache,
    project: Option<&'a str>,
    limit: usize,
) -> MonitorSnapshot<'a> {
    let timestamps = entries
        .into_iter()
        .flatten()
        .map(|entry| entry.timestamp)
        .filter(|&timestamp| timestamp > 0);
    let projects: Vec<_> = state
        .project_rows()
        .into_iter()
        .filter(|row| project.is_none_or(|name| row.name == name))
        .collect();
    let mut tools = state.tool_rows(project);
    let tool_count = tools.len();
    tools.truncate(limit);
    MonitorSnapshot {
        schema_version: 1,
        activity_window: "retained_ring",
        activity_status: if entries.is_none() {
            "missing"
        } else if state.incomplete {
            "partial"
        } else if entries.is_some_and(<[MonitorEntry]>::is_empty) {
            "empty"
        } else {
            "available"
        },
        oldest_event_unix_seconds: timestamps.clone().min(),
        newest_event_unix_seconds: timestamps.max(),
        project_filter: project,
        estimated_tokens_saved: total_tokens(&projects),
        project_count: projects.len(),
        projects: projects.into_iter().take(limit).collect(),
        tool_count,
        tools,
        accounting: cost.report(),
        history: None,
    }
}

/// Write one bounded snapshot of local monitor telemetry without taking the UI lock.
pub async fn write_snapshot(
    project: Option<&str>,
    limit: u16,
    range: Option<&str>,
) -> io::Result<()> {
    let mut state = MonitorState::new();
    let entries = match MmapReader::open() {
        Ok(reader) => {
            let mut index = 0;
            let entries = reader.collect_new_entries(&mut index);
            state.incomplete = index > reader.capacity() as u64;
            state.ingest_initial(&entries);
            Some(entries)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let cost = collect_cost().await;
    let mut report = snapshot(
        &state,
        entries.as_deref(),
        &cost,
        project,
        usize::from(limit),
    );
    if let Some(range) = range {
        use crate::global_db::UsageRange;
        let range = match range {
            "today" => UsageRange::Today,
            "7d" => UsageRange::Week,
            "30d" => UsageRange::Month,
            "lifetime" => UsageRange::Lifetime,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unknown Monitor history range",
                ))
            }
        };
        report.history = Some(load_history(range, usize::from(limit)).await?);
    }
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, &report)?;
    stdout.write_all(b"\n")
}
