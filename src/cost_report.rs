//! Local session cost report shared by the terminal view and its JSON snapshot.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::accounting::parser::{CoverageState, SourceCoverage};
use crate::errors::{Result, TokenSaveError};
use crate::global_db::{
    global_db_path, AgentCostSummary, GlobalDb, UsageBucket, UsageRange, UsageTotals,
};

mod constants {
    pub(super) const MAX_MODELS: usize = 256;
    pub(super) const MAX_QUERY_MODELS: usize = 4_096;
    pub(super) const MAX_TASKS: usize = 64;
    pub(super) const SECONDS_PER_HOUR: u64 = 3_600;
    pub(super) const SECONDS_PER_DAY: u64 = 86_400;
    pub(super) const WEEK_DAYS: u64 = 7;
    pub(super) const MONTH_DAYS: u64 = 30;
    pub(super) const COST_BASIS: &str = "api_equivalent_estimates_and_partial_reported_usd";
    pub(super) const TASK_SCOPE: &str = "claude_turns";
    pub(super) const ALL_AGENTS: [&str; 7] = [
        "claude",
        "codex",
        "pi",
        "antigravity",
        "augment",
        "droid",
        "copilot",
    ];
}

/// Canonical UTC windows available in the interactive Cost view.
pub const RANGES: &[&str] = &["today", "7d", "30d", "lifetime"];
/// Accepted CLI range arguments (`all` normalizes to `lifetime`).
pub const CLI_RANGES: &[&str] = &["today", "7d", "30d", "lifetime", "all"];
/// Same 7-day default window as `tokensave cost`.
pub const DEFAULT_RANGE: &str = "7d";

/// Normalize a CLI or TUI range string to one of [`RANGES`].
pub fn normalize_range(range: &str) -> &'static str {
    match range {
        "today" => "today",
        "7d" => "7d",
        "30d" => "30d",
        "lifetime" | "all" => "lifetime",
        _ => DEFAULT_RANGE,
    }
}

fn to_usage_range(range: &str) -> UsageRange {
    match normalize_range(range) {
        "today" => UsageRange::Today,
        "7d" => UsageRange::Week,
        "30d" => UsageRange::Month,
        _ => UsageRange::Lifetime,
    }
}

#[derive(Default, Serialize)]
pub(crate) struct CostWindowSummary {
    estimated_cost_usd: Option<f64>,
    reported_cost_usd: Option<f64>,
    recorded_tokens: Option<u64>,
    droid_credits: Option<u64>,
    copilot_nano_aiu: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimated_tokens_saved: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recorded_mcp_calls: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct CostModelSummary {
    provider: String,
    model: String,
    estimated_cost_usd: Option<f64>,
    reported_cost_usd: Option<f64>,
    recorded_tokens: Option<u64>,
    turns: u64,
}

#[derive(Serialize)]
pub(crate) struct CostAgentSummary {
    agent: String,
    coverage: CoverageState,
    sessions: u64,
    cost_kind: &'static str,
    estimated_cost_usd: Option<f64>,
    reported_cost_usd: Option<f64>,
    credits: Option<u64>,
    credit_unit: Option<&'static str>,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    recorded_tokens: u64,
    cache_read_input_percent: Option<f64>,
    turns: u64,
}

#[derive(Serialize)]
pub(crate) struct CostTaskSummary {
    category: String,
    estimated_cost_usd: f64,
    turns: u64,
}

#[derive(Serialize)]
pub(crate) struct CostReport {
    range: &'static str,
    start_unix_seconds: u64,
    end_unix_seconds_exclusive: u64,
    bucket_seconds: u64,
    ledger_present: bool,
    billed_spend_available: bool,
    cost_basis: &'static str,
    task_scope: &'static str,
    today_utc: CostWindowSummary,
    totals: CostWindowSummary,
    buckets: Vec<UsageBucket>,
    by_model: Vec<CostModelSummary>,
    by_agent: Vec<CostAgentSummary>,
    by_task: Vec<CostTaskSummary>,
    models_omitted: usize,
    tasks_omitted: usize,
}

fn unavailable(detail: &str) -> TokenSaveError {
    TokenSaveError::Config {
        message: format!("Could not read local session cost ledger: {detail}"),
    }
}

fn source_present(coverage: &[SourceCoverage], agent: &str) -> bool {
    coverage
        .iter()
        .any(|entry| entry.agent == agent && entry.state != CoverageState::Absent)
}

fn empty_buckets(usage_range: UsageRange, now: u64) -> (u64, u64, u64, Vec<UsageBucket>) {
    let end = now.saturating_add(1);
    let today = (now / constants::SECONDS_PER_DAY) * constants::SECONDS_PER_DAY;
    let (start, width) = match usage_range {
        UsageRange::Today => (today, constants::SECONDS_PER_HOUR),
        UsageRange::Week => (
            today.saturating_sub((constants::WEEK_DAYS - 1) * constants::SECONDS_PER_DAY),
            constants::SECONDS_PER_DAY,
        ),
        UsageRange::Month => (
            today.saturating_sub((constants::MONTH_DAYS - 1) * constants::SECONDS_PER_DAY),
            constants::SECONDS_PER_DAY,
        ),
        UsageRange::Lifetime => (today, constants::SECONDS_PER_DAY),
    };
    let count = (end - start).div_ceil(width);
    let buckets = (0..count)
        .map(|idx| {
            let bucket_start = start + idx * width;
            UsageBucket {
                start_unix_seconds: bucket_start,
                end_unix_seconds_exclusive: (bucket_start + width).min(end),
                usage: UsageTotals::default(),
            }
        })
        .collect();
    (start, end, width, buckets)
}

fn summarize_window(
    agents: &[AgentCostSummary],
    droid_present: bool,
    copilot_present: bool,
    augment_present: bool,
) -> CostWindowSummary {
    let mut estimated_sum = 0.0;
    let mut has_estimated = false;
    let mut reported_sum = 0.0;
    let mut has_reported = false;
    let mut tokens_sum: u64 = 0;
    let mut has_tokens = false;
    let mut droid_credits = None;
    let mut copilot_nano_aiu = None;

    for row in agents {
        match row.agent.as_str() {
            "droid" if !droid_present => continue,
            "copilot" if !copilot_present => continue,
            "augment" if !augment_present => continue,
            _ => {}
        }
        let raw_tokens = row
            .input_tokens
            .saturating_add(row.output_tokens)
            .saturating_add(row.cache_read_tokens)
            .saturating_add(row.cache_write_tokens);
        if raw_tokens > 0 {
            tokens_sum = tokens_sum.saturating_add(raw_tokens);
            has_tokens = true;
        }
        match row.agent.as_str() {
            "claude" | "codex" => {
                if row.turns > 0 {
                    estimated_sum += row.cost_usd;
                    has_estimated = true;
                }
            }
            "antigravity" => {
                if row.cost_usd > 0.0 {
                    estimated_sum += row.cost_usd;
                    has_estimated = true;
                }
            }
            "pi" => {
                if row.turns > 0 {
                    reported_sum += row.cost_usd;
                    has_reported = true;
                }
            }
            "augment" => {
                if row.cost_usd > 0.0 {
                    reported_sum += row.cost_usd;
                    has_reported = true;
                }
            }
            "droid" => droid_credits = row.credits,
            "copilot" => copilot_nano_aiu = row.credits,
            _ => {}
        }
    }

    CostWindowSummary {
        estimated_cost_usd: has_estimated.then_some(estimated_sum),
        reported_cost_usd: has_reported.then_some(reported_sum),
        recorded_tokens: has_tokens.then_some(tokens_sum),
        droid_credits,
        copilot_nano_aiu,
        estimated_tokens_saved: None,
        recorded_mcp_calls: None,
    }
}

fn agent_cost_metadata(agent: &str) -> (&'static str, Option<&'static str>) {
    match agent {
        "droid" => ("credits_only", Some("factory_credits")),
        "copilot" => ("credits_only", Some("nano_aiu")),
        "pi" => ("reported_usd", None),
        "augment" => ("reported_subagent_usd", None),
        _ => ("estimated_usd", None),
    }
}

pub(crate) async fn collect(range: &str) -> Result<CostReport> {
    let normalized = normalize_range(range);
    let usage_range = to_usage_range(normalized);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let home = crate::agents::home_dir().ok_or_else(|| unavailable("missing home directory"))?;
    let path = global_db_path().ok_or_else(|| unavailable("missing global database path"))?;
    let ledger_exists = path.try_exists()?;
    let sources_exist = crate::accounting::parser::has_local_sources(&home);

    if !ledger_exists && !sources_exist {
        let (start, end, width, buckets) = empty_buckets(usage_range, now);
        let by_agent = constants::ALL_AGENTS
            .into_iter()
            .map(|agent| {
                let (cost_kind, credit_unit) = agent_cost_metadata(agent);
                CostAgentSummary {
                    agent: agent.to_owned(),
                    coverage: CoverageState::Absent,
                    sessions: 0,
                    cost_kind,
                    estimated_cost_usd: None,
                    reported_cost_usd: None,
                    credits: None,
                    credit_unit,
                    input_tokens: 0,
                    output_tokens: 0,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    recorded_tokens: 0,
                    cache_read_input_percent: None,
                    turns: 0,
                }
            })
            .collect();
        return Ok(CostReport {
            range: normalized,
            start_unix_seconds: start,
            end_unix_seconds_exclusive: end,
            bucket_seconds: width,
            ledger_present: false,
            billed_spend_available: false,
            cost_basis: constants::COST_BASIS,
            task_scope: constants::TASK_SCOPE,
            today_utc: CostWindowSummary::default(),
            totals: CostWindowSummary::default(),
            buckets,
            by_model: Vec::new(),
            by_agent,
            by_task: Vec::new(),
            models_omitted: 0,
            tasks_omitted: 0,
        });
    }

    let gdb = GlobalDb::open_at(&path)
        .await
        .ok_or_else(|| unavailable("could not open global.db"))?;
    let ingest_stats = crate::accounting::parser::ingest_from_home(&gdb, &home).await;
    let droid_present = source_present(&ingest_stats.coverage, "droid");
    let copilot_present = source_present(&ingest_stats.coverage, "copilot");
    let augment_present = source_present(&ingest_stats.coverage, "augment");

    let mut history = gdb
        .usage_history(usage_range, now, constants::MAX_QUERY_MODELS)
        .await
        .map_err(|error| unavailable(&error.to_string()))?;

    // If Augment's local session directory was removed, strip cached Augment
    // reported USD from buckets when Pi has no reported spend in range.
    if !augment_present && !history.providers.iter().any(|p| p.provider == "pi") {
        for bucket in &mut history.buckets {
            bucket.usage.reported_cost_usd = None;
        }
    }

    let since = if usage_range == UsageRange::Lifetime {
        0
    } else {
        history.start_unix_seconds
    };
    let today_start = (now / constants::SECONDS_PER_DAY) * constants::SECONDS_PER_DAY;

    let today_agents = gdb.cost_by_agent_since(today_start).await;
    let range_agents = gdb.cost_by_agent_since(since).await;
    let savings = gdb
        .sum_savings(None, i64::try_from(since).unwrap_or(i64::MAX))
        .await;

    let today_utc = summarize_window(
        &today_agents,
        droid_present,
        copilot_present,
        augment_present,
    );
    let mut totals = summarize_window(
        &range_agents,
        droid_present,
        copilot_present,
        augment_present,
    );
    totals.estimated_tokens_saved = Some(savings.saved_tokens);
    totals.recorded_mcp_calls = Some(savings.calls);

    let mut by_model: Vec<CostModelSummary> = history
        .models
        .into_iter()
        .filter(|row| match row.provider.as_str() {
            "droid" => droid_present && !crate::accounting::is_credits_only("droid"),
            "copilot" => copilot_present && !crate::accounting::is_credits_only("copilot"),
            "augment" => augment_present,
            _ => true,
        })
        .map(|row| CostModelSummary {
            provider: row.provider,
            model: row.model,
            estimated_cost_usd: row.usage.estimated_cost_usd,
            reported_cost_usd: row.usage.reported_cost_usd,
            recorded_tokens: row.usage.recorded_tokens,
            turns: row.usage.recorded_turns,
        })
        .collect();
    by_model.sort_by(|a, b| {
        let a_usd = a.estimated_cost_usd.unwrap_or(0.0) + a.reported_cost_usd.unwrap_or(0.0);
        let b_usd = b.estimated_cost_usd.unwrap_or(0.0) + b.reported_cost_usd.unwrap_or(0.0);
        b_usd
            .total_cmp(&a_usd)
            .then_with(|| b.recorded_tokens.cmp(&a.recorded_tokens))
            .then_with(|| a.provider.cmp(&b.provider))
            .then_with(|| a.model.cmp(&b.model))
    });
    let total_models = history.model_count.max(by_model.len());
    by_model.truncate(constants::MAX_MODELS);
    let models_omitted = total_models.saturating_sub(by_model.len());

    let mut by_agent = Vec::new();
    for agent_name in constants::ALL_AGENTS {
        let cov = ingest_stats
            .coverage
            .iter()
            .find(|entry| entry.agent == agent_name);
        let coverage = cov.map_or(CoverageState::Absent, |entry| entry.state);
        let sessions = cov.map_or(0, |entry| entry.sessions);
        let allow_cached = match agent_name {
            "droid" => droid_present,
            "copilot" => copilot_present,
            "augment" => augment_present,
            _ => true,
        };
        let row = allow_cached
            .then(|| range_agents.iter().find(|item| item.agent == agent_name))
            .flatten();
        let cache_pct = history
            .providers
            .iter()
            .find(|item| item.provider == agent_name)
            .and_then(|item| item.cache_read_input_percent);
        let (cost_kind, credit_unit) = agent_cost_metadata(agent_name);

        let (input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, turns, credits) =
            row.map_or((0, 0, 0, 0, 0, None), |item| {
                (
                    item.input_tokens,
                    item.output_tokens,
                    item.cache_read_tokens,
                    item.cache_write_tokens,
                    item.turns,
                    item.credits,
                )
            });
        let recorded_tokens = input_tokens
            .saturating_add(output_tokens)
            .saturating_add(cache_read_tokens)
            .saturating_add(cache_write_tokens);
        let raw_usd = row.map_or(0.0, |item| item.cost_usd);
        let estimated_cost_usd = match agent_name {
            "claude" | "codex" if turns > 0 => Some(raw_usd),
            "antigravity" if raw_usd > 0.0 => Some(raw_usd),
            _ => None,
        };
        let reported_cost_usd = match agent_name {
            "pi" if turns > 0 => Some(raw_usd),
            "augment" if raw_usd > 0.0 => Some(raw_usd),
            _ => None,
        };
        let native_credits = crate::accounting::is_credits_only(agent_name)
            .then_some(credits)
            .flatten();

        by_agent.push(CostAgentSummary {
            agent: agent_name.to_owned(),
            coverage,
            sessions,
            cost_kind,
            estimated_cost_usd,
            reported_cost_usd,
            credits: native_credits,
            credit_unit,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            recorded_tokens,
            cache_read_input_percent: cache_pct,
            turns,
        });
    }

    let mut by_task: Vec<CostTaskSummary> = gdb
        .cost_by_category_since(since)
        .await
        .into_iter()
        .map(|(category, estimated_cost_usd, turns)| CostTaskSummary {
            category,
            estimated_cost_usd,
            turns,
        })
        .collect();
    by_task.sort_by(|a, b| {
        b.estimated_cost_usd
            .total_cmp(&a.estimated_cost_usd)
            .then_with(|| b.turns.cmp(&a.turns))
            .then_with(|| a.category.cmp(&b.category))
    });
    let tasks_omitted = by_task.len().saturating_sub(constants::MAX_TASKS);
    by_task.truncate(constants::MAX_TASKS);

    Ok(CostReport {
        range: normalized,
        start_unix_seconds: history.start_unix_seconds,
        end_unix_seconds_exclusive: history.end_unix_seconds_exclusive,
        bucket_seconds: history.bucket_seconds,
        ledger_present: true,
        billed_spend_available: false,
        cost_basis: constants::COST_BASIS,
        task_scope: constants::TASK_SCOPE,
        today_utc,
        totals,
        buckets: history.buckets,
        by_model,
        by_agent,
        by_task,
        models_omitted,
        tasks_omitted,
    })
}

/// Print one finite cost report as JSON.
pub async fn write_snapshot(range: &str) -> Result<()> {
    let report = collect(range).await?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(feature = "tui")]
fn format_usd_short(value: f64) -> String {
    if value > 0.0 && value < 0.01 {
        "<$0.01".to_owned()
    } else {
        format!("${value:.2}")
    }
}

#[cfg(feature = "tui")]
fn format_agent_spend(row: &CostAgentSummary) -> String {
    match row.agent.as_str() {
        "droid" => match row.credits {
            Some(credits) => format!("{} cred", crate::display::format_token_count(credits)),
            None if row.turns > 0 => "credits n/a".to_owned(),
            None => "--".to_owned(),
        },
        "copilot" => match row.credits {
            Some(nano_aiu) if nano_aiu > 0 => {
                format!("{} AIU", crate::accounting::copilot_format_aiu(nano_aiu))
            }
            _ => "--".to_owned(),
        },
        "augment" => row.reported_cost_usd.map_or_else(
            || "--".to_owned(),
            |usd| format!("{} sub", format_usd_short(usd)),
        ),
        "pi" => row.reported_cost_usd.map_or_else(
            || "--".to_owned(),
            |usd| format!("{} rep", format_usd_short(usd)),
        ),
        _ => row.estimated_cost_usd.map_or_else(
            || "--".to_owned(),
            |usd| format!("{} est", format_usd_short(usd)),
        ),
    }
}

#[cfg(feature = "tui")]
fn format_agent_usage(row: &CostAgentSummary) -> String {
    if row.recorded_tokens > 0 {
        let tok = crate::display::format_token_count(row.recorded_tokens);
        if let Some(cache_pct) = row.cache_read_input_percent {
            format!("{tok} {cache_pct:.0}%c")
        } else {
            format!("{tok} tok")
        }
    } else if row.turns > 0 {
        let noun = if row.turns == 1 { "row" } else { "rows" };
        format!("{} {noun}", row.turns)
    } else if row.sessions > 0 {
        format!("{} sess", row.sessions)
    } else {
        "--".to_owned()
    }
}

#[cfg(feature = "tui")]
impl From<CostReport> for tokensave_tui::CostReport {
    fn from(report: CostReport) -> Self {
        use tokensave_tui::{
            CostAgentRow, CostBucket, CostCoverageState, CostModelRow, CostTaskRow,
        };

        let copilot_aiu = report
            .totals
            .copilot_nano_aiu
            .filter(|&nano| nano > 0)
            .map(crate::accounting::copilot_format_aiu);

        Self {
            ledger_present: report.ledger_present,
            start_unix_seconds: report.start_unix_seconds,
            end_unix_seconds_exclusive: report.end_unix_seconds_exclusive,
            bucket_seconds: report.bucket_seconds,
            today_estimated_usd: report.today_utc.estimated_cost_usd,
            today_reported_usd: report.today_utc.reported_cost_usd,
            range_estimated_usd: report.totals.estimated_cost_usd,
            range_reported_usd: report.totals.reported_cost_usd,
            recorded_tokens: report.totals.recorded_tokens,
            droid_credits: report.totals.droid_credits,
            copilot_aiu,
            estimated_tokens_saved: report.totals.estimated_tokens_saved,
            recorded_mcp_calls: report.totals.recorded_mcp_calls,
            buckets: report
                .buckets
                .into_iter()
                .map(|bucket| CostBucket {
                    start_unix_seconds: bucket.start_unix_seconds,
                    end_unix_seconds_exclusive: bucket.end_unix_seconds_exclusive,
                    estimated_cost_usd: bucket.usage.estimated_cost_usd,
                    reported_cost_usd: bucket.usage.reported_cost_usd,
                    recorded_tokens: bucket.usage.recorded_tokens,
                })
                .collect(),
            by_model: report
                .by_model
                .into_iter()
                .map(|row| CostModelRow {
                    provider: row.provider,
                    model: row.model,
                    estimated_cost_usd: row.estimated_cost_usd,
                    reported_cost_usd: row.reported_cost_usd,
                    recorded_tokens: row.recorded_tokens,
                    turns: row.turns,
                })
                .collect(),
            by_agent: report
                .by_agent
                .iter()
                .map(|row| CostAgentRow {
                    agent: row.agent.clone(),
                    coverage: match row.coverage {
                        CoverageState::Complete => CostCoverageState::Complete,
                        CoverageState::Partial => CostCoverageState::Partial,
                        CoverageState::Absent => CostCoverageState::Absent,
                    },
                    spend_label: format_agent_spend(row),
                    usage_label: format_agent_usage(row),
                })
                .collect(),
            by_task: report
                .by_task
                .into_iter()
                .map(|row| CostTaskRow {
                    category: row.category,
                    estimated_cost_usd: row.estimated_cost_usd,
                    turns: row.turns,
                })
                .collect(),
            models_omitted: report.models_omitted,
            tasks_omitted: report.tasks_omitted,
        }
    }
}
