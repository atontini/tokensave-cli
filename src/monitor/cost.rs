//! Accounting data collection and cost-panel text formatting for `tokensave monitor`.

use std::path::Path;
use std::time::Instant;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::accounting::parser::{CoverageState, SourceCoverage};

use super::constants::{COST_REFRESH_INTERVAL, INITIAL_STALE_OFFSET, MIN_VISIBLE_COST_USD};
use super::constants::{DAYS_PER_WEEK, SECONDS_PER_DAY};

/// Cached cost data for the monitor panel, refreshed periodically.
pub struct CostCache {
    pub today_cost: f64,
    pub week_cost: f64,
    pub tokens_saved: u64,
    pub efficiency_pct: f64,
    pub top_model: String,
    pub top_model_cost: f64,
    /// Droid Factory credits spent today (`None` when the window query returned no credit data).
    pub today_credits: Option<u64>,
    /// Droid Factory credits spent in the past 7 days (`None` when the window query returned no credit data).
    pub week_credits: Option<u64>,
    /// Sum of all Droid raw tokens (input + output + `cache_write` + `cache_read`) for the week.
    pub week_droid_tokens: u64,
    /// Coverage quality of the Droid accounting source.
    pub droid_state: CoverageState,
    /// Copilot cumulative nano-AIU spent today (`None` when the window query returned no data).
    pub today_aiu: Option<u64>,
    /// Copilot cumulative nano-AIU spent in the past 7 days (`None` when the window query returned no data).
    pub week_aiu: Option<u64>,
    /// Coverage quality of the Copilot accounting source.
    pub copilot_state: CoverageState,
    /// Augment subagent-only USD observed today and in the past 7 days.
    pub today_augment_cost: f64,
    pub week_augment_cost: f64,
    /// Coverage quality of the Augment accounting source.
    pub augment_state: CoverageState,
    pub last_refresh: Instant,
    #[doc(hidden)]
    pub coverage: Vec<SourceCoverage>,
    #[doc(hidden)]
    pub refreshed_at: Option<u64>,
    #[doc(hidden)]
    pub estimated_costs: [Option<f64>; 2],
    #[doc(hidden)]
    pub savings_present: bool,
    #[doc(hidden)]
    pub reported_pi_costs: [Option<f64>; 2],
}

impl Default for CostCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CostCache {
    /// Construct an empty cost cache marked stale so its first tick triggers a refresh.
    pub fn new() -> Self {
        Self {
            today_cost: 0.0,
            week_cost: 0.0,
            tokens_saved: 0,
            efficiency_pct: 0.0,
            top_model: String::new(),
            top_model_cost: 0.0,
            today_credits: None,
            week_credits: None,
            week_droid_tokens: 0,
            droid_state: CoverageState::Absent,
            today_aiu: None,
            week_aiu: None,
            copilot_state: CoverageState::Absent,
            today_augment_cost: 0.0,
            week_augment_cost: 0.0,
            augment_state: CoverageState::Absent,
            coverage: Vec::new(),
            refreshed_at: None,
            estimated_costs: [None; 2],
            savings_present: false,
            reported_pi_costs: [None; 2],
            last_refresh: Instant::now()
                .checked_sub(INITIAL_STALE_OFFSET)
                .unwrap_or_else(Instant::now),
        }
    }

    /// Whether the cached accounting snapshot has aged past [`COST_REFRESH_INTERVAL`].
    pub fn is_stale(&self) -> bool {
        self.last_refresh.elapsed() > COST_REFRESH_INTERVAL
    }

    /// Returns `true` if there is any meaningful activity to display:
    /// USD today/week, Droid usage, Copilot AIU/coverage, or Augment spend/coverage.
    pub fn has_activity(&self) -> bool {
        self.today_cost >= MIN_VISIBLE_COST_USD
            || self.week_cost >= MIN_VISIBLE_COST_USD
            || self.week_credits.is_some_and(|credits| credits > 0)
            || self.week_droid_tokens > 0
            || self.copilot_state != CoverageState::Absent
            || self.augment_state != CoverageState::Absent
    }
}

/// Truncate a string to at most `width` Unicode scalar values.
pub fn truncate_to_chars(s: &str, width: usize) -> String {
    s.chars().take(width).collect()
}

/// Build the cost-panel display lines from cached data.
///
/// Each line starts with two spaces of indent. Does **not** pad or truncate —
/// callers truncate or clip to the available terminal width.
pub fn cost_panel_lines(cache: &CostCache) -> Vec<String> {
    let (spent_label, top_model_label) = if cache.droid_state == CoverageState::Absent
        && cache.augment_state == CoverageState::Absent
    {
        ("Spent", "Top model")
    } else {
        ("USD spent", "Top priced model")
    };
    let saved_str = crate::display::format_token_count(cache.tokens_saved);
    let mut lines = vec![format!(
        "  {spent_label}: ${:.2} today | ${:.2} 7d    Saved: {}",
        cache.today_cost, cache.week_cost, saved_str
    )];

    if cache.droid_state != CoverageState::Absent || cache.copilot_state != CoverageState::Absent {
        let mut coverage_line = if cache.droid_state == CoverageState::Absent {
            "  Coverage: Claude local; Droid absent".to_string()
        } else {
            let week_t = crate::display::format_token_count(cache.week_droid_tokens);
            match cache.week_credits {
                Some(wc) => {
                    let today_c =
                        crate::display::format_token_count(cache.today_credits.unwrap_or(0));
                    let week_c = crate::display::format_token_count(wc);
                    let note = if cache.droid_state == CoverageState::Partial {
                        "observed locally, partial source, session-start"
                    } else {
                        "session-start"
                    };
                    format!(
                        "  Droid: {today_c} credits today | {week_c} 7d    {week_t} raw tokens ({note})"
                    )
                }
                None if cache.droid_state == CoverageState::Complete
                    && cache.week_droid_tokens == 0 =>
                {
                    "  Droid: no usage in 7d (session-start)".to_string()
                }
                None => {
                    let note = if cache.droid_state == CoverageState::Partial {
                        "partial source, session-start"
                    } else {
                        "session-start"
                    };
                    format!("  Droid: credits n/a    {week_t} raw tokens ({note})")
                }
            }
        };

        // Show source coverage even when the selected range has no usage.
        let copilot_line = if cache.copilot_state == CoverageState::Absent {
            None
        } else if cache.week_aiu.is_some_and(|aiu| aiu > 0) {
            let today_a = crate::accounting::copilot_format_aiu(cache.today_aiu.unwrap_or(0));
            let week_a = crate::accounting::copilot_format_aiu(cache.week_aiu.unwrap_or(0));
            let note = if cache.copilot_state == CoverageState::Partial {
                "partial source, checkpoint timestamp"
            } else {
                "checkpoint timestamp"
            };
            Some(format!(
                "Copilot: {today_a} AIU today | {week_a} 7d ({note})"
            ))
        } else if cache.copilot_state == CoverageState::Partial {
            Some("Copilot partial; no usage in range".to_string())
        } else {
            Some("Copilot complete; no usage in range".to_string())
        };

        if cache.droid_state == CoverageState::Absent {
            if let Some(copilot_line) = copilot_line {
                coverage_line.push_str(" | ");
                coverage_line.push_str(&copilot_line);
            }
            lines.push(coverage_line);
        } else {
            lines.push(coverage_line);
            if let Some(copilot_line) = copilot_line {
                lines.push(format!("  {copilot_line}"));
            }
        }
    }

    if cache.augment_state != CoverageState::Absent {
        let augment_line = if cache.week_augment_cost > 0.0 {
            format!(
                "  Augment: ${:.2} today | ${:.2} 7d (subagent USD, partial)",
                cache.today_augment_cost, cache.week_augment_cost
            )
        } else {
            "  Augment partial; no subagent spend in range".to_string()
        };
        lines.push(augment_line);
    }

    let top_model_part = if cache.top_model.is_empty() {
        "n/a".to_string()
    } else {
        format!("{} (${:.2})", cache.top_model, cache.top_model_cost)
    };
    lines.push(format!(
        "  Efficiency: {:.0}%    {top_model_label}: {}",
        cache.efficiency_pct, top_model_part
    ));

    lines
}

/// Collect accounting through the same local ingestion and ledger APIs used by cost.
pub(super) async fn collect_cost() -> CostCache {
    let mut cache = CostCache::new();
    if let Some(home) = crate::agents::home_dir() {
        if let Some(db_path) = crate::global_db::global_db_path() {
            if let Some(db) = crate::global_db::GlobalDb::open_at(&db_path).await {
                let now_epoch = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                refresh_cost_cache_from_home_at(&mut cache, &db, &db_path, &home, now_epoch).await;
            }
        }
    }
    cache.last_refresh = Instant::now();
    cache
}

#[cfg(test)]
pub(super) async fn refresh_cost_cache_from_home(
    cache: &mut CostCache,
    gdb: &crate::global_db::GlobalDb,
    home: &Path,
    now_epoch: u64,
) {
    let stats = crate::accounting::parser::ingest_from_home(gdb, home).await;
    update_cost_cache(cache, gdb, stats, now_epoch).await;
}

async fn refresh_cost_cache_from_home_at(
    cache: &mut CostCache,
    gdb: &crate::global_db::GlobalDb,
    db_path: &Path,
    home: &Path,
    now_epoch: u64,
) {
    let stats = crate::accounting::parser::ingest_from_home_at(gdb, db_path, home).await;
    update_cost_cache(cache, gdb, stats, now_epoch).await;
}

async fn update_cost_cache(
    cache: &mut CostCache,
    gdb: &crate::global_db::GlobalDb,
    stats: crate::accounting::IngestStats,
    now_epoch: u64,
) {
    cache.droid_state = stats
        .coverage
        .iter()
        .find(|entry| entry.agent == "droid")
        .map_or(CoverageState::Absent, |entry| entry.state);

    cache.copilot_state = stats
        .coverage
        .iter()
        .find(|entry| entry.agent == "copilot")
        .map_or(CoverageState::Absent, |entry| entry.state);

    cache.augment_state = stats
        .coverage
        .iter()
        .find(|entry| entry.agent == "augment")
        .map_or(CoverageState::Absent, |entry| entry.state);

    cache.coverage = stats.coverage;
    cache.refreshed_at = Some(now_epoch);
    let today_start = now_epoch - (now_epoch % SECONDS_PER_DAY);
    let week_start = now_epoch.saturating_sub(DAYS_PER_WEEK * SECONDS_PER_DAY);

    let saved = gdb.global_tokens_saved().await;
    cache.savings_present = saved.is_some();
    cache.tokens_saved = saved.unwrap_or_default();

    let models = gdb.cost_by_model_since(today_start).await;
    if let Some((model, cost, _)) = models.first() {
        cache.top_model.clone_from(model);
        cache.top_model_cost = *cost;
    } else {
        cache.top_model.clear();
        cache.top_model_cost = 0.0;
    }

    cache.today_credits = None;
    cache.week_credits = None;
    cache.week_droid_tokens = 0;

    let today_agents = gdb.cost_by_agent_since(today_start).await;
    if let Some(droid) = today_agents.iter().find(|summary| summary.agent == "droid") {
        cache.today_credits = droid.credits;
    }

    let week_agents = gdb.cost_by_agent_since(week_start).await;
    let estimated_cost = |agents: &[crate::global_db::AgentCostSummary]| {
        let estimated = agents
            .iter()
            .filter(|summary| !matches!(summary.agent.as_str(), "augment" | "pi"));
        estimated
            .clone()
            .any(|summary| summary.cost_usd > 0.0)
            .then(|| {
                estimated
                    .map(|summary| summary.cost_usd)
                    .sum::<f64>()
                    .max(0.0)
            })
    };
    cache.estimated_costs = [estimated_cost(&today_agents), estimated_cost(&week_agents)];
    cache.today_cost = today_agents.iter().map(|summary| summary.cost_usd).sum();
    cache.week_cost = week_agents.iter().map(|summary| summary.cost_usd).sum();
    cache.reported_pi_costs = [today_agents.as_slice(), week_agents.as_slice()].map(|agents| {
        agents
            .iter()
            .find(|agent| agent.agent == "pi" && agent.cost_usd > 0.0)
            .map(|agent| agent.cost_usd)
    });
    if let Some(droid) = week_agents.iter().find(|summary| summary.agent == "droid") {
        cache.week_credits = droid.credits;
        cache.week_droid_tokens = droid
            .input_tokens
            .saturating_add(droid.output_tokens)
            .saturating_add(droid.cache_write_tokens)
            .saturating_add(droid.cache_read_tokens);
    }

    cache.today_augment_cost = today_agents
        .iter()
        .find(|summary| summary.agent == "augment")
        .map_or(0.0, |summary| summary.cost_usd);
    cache.week_augment_cost = week_agents
        .iter()
        .find(|summary| summary.agent == "augment")
        .map_or(0.0, |summary| summary.cost_usd);
    if cache.augment_state == CoverageState::Absent {
        cache.today_cost -= cache.today_augment_cost;
        cache.week_cost -= cache.week_augment_cost;
        cache.today_augment_cost = 0.0;
        cache.week_augment_cost = 0.0;
    }

    cache.today_aiu = None;
    cache.week_aiu = None;
    if cache.copilot_state != CoverageState::Absent {
        if let Some(copilot) = today_agents
            .iter()
            .find(|summary| summary.agent == "copilot")
        {
            cache.today_aiu = copilot.credits;
        }
        if let Some(copilot) = week_agents
            .iter()
            .find(|summary| summary.agent == "copilot")
        {
            cache.week_aiu = copilot.credits;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::global_db::GlobalDb;
    use std::fs;
    use tempfile::TempDir;

    #[tokio::test]
    async fn refresh_cost_cache_hides_copilot_rows_after_source_removal() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let session_dir = home
            .join(".copilot")
            .join("session-state")
            .join("session-a");
        fs::create_dir_all(&session_dir).unwrap();
        fs::write(
            session_dir.join("events.jsonl"),
            r#"{"type":"session.usage_checkpoint","data":{"totalNanoAiu":900000000000,"modelCacheState":[]},"timestamp":"2020-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        let db_path = tmp.path().join("db").join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let mut cache = CostCache::new();

        refresh_cost_cache_from_home(&mut cache, &gdb, &home, 0).await;

        assert_eq!(cache.copilot_state, CoverageState::Complete);
        assert_eq!(cache.week_aiu, Some(900_000_000_000));
        assert!(cache.has_activity());
        assert!(cost_panel_lines(&cache)[1].contains("Copilot: 900 AIU"));

        fs::remove_dir_all(home.join(".copilot")).unwrap();
        refresh_cost_cache_from_home(&mut cache, &gdb, &home, 0).await;

        assert_eq!(cache.copilot_state, CoverageState::Absent);
        assert_eq!(cache.week_aiu, None);
        assert!(!cache.has_activity());
        let lines = cost_panel_lines(&cache);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| !line.contains("Copilot")));
    }

    #[tokio::test]
    async fn refresh_cost_cache_displays_augment_partial_spend() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let session_dir = home.join(".augment").join("sessions");
        fs::create_dir_all(&session_dir).unwrap();
        fs::write(
            session_dir.join("session.json"),
            r#"{"sessionId":"augment-session","created":"2020-01-01T00:00:00Z","subAgentCostUsd":1.25,"agentState":{"modelId":"butler_a"}}"#,
        )
        .unwrap();
        let db_path = tmp.path().join("db").join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let mut cache = CostCache::new();

        refresh_cost_cache_from_home(&mut cache, &gdb, &home, 0).await;

        assert!((cache.today_cost - 1.25).abs() < 1e-12);
        assert!(
            cost_panel_lines(&cache)
                .iter()
                .any(|line| line.contains("Augment") && line.contains("$1.25")),
            "{:?}",
            cost_panel_lines(&cache)
        );
    }

    #[tokio::test]
    async fn refresh_cost_cache_hides_augment_rows_after_source_removal() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let session_dir = home.join(".augment").join("sessions");
        fs::create_dir_all(&session_dir).unwrap();
        fs::write(
            session_dir.join("session.json"),
            r#"{"sessionId":"augment-session","created":"2020-01-01T00:00:00Z","subAgentCostUsd":1.25,"agentState":{"modelId":"butler_a"}}"#,
        )
        .unwrap();
        let db_path = tmp.path().join("db").join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let mut cache = CostCache::new();

        refresh_cost_cache_from_home(&mut cache, &gdb, &home, 0).await;
        fs::remove_dir_all(home.join(".augment")).unwrap();
        refresh_cost_cache_from_home(&mut cache, &gdb, &home, 0).await;

        assert!(cache.today_cost.abs() < 1e-12);
        assert!(
            cost_panel_lines(&cache)
                .iter()
                .all(|line| !line.contains("Augment")),
            "{:?}",
            cost_panel_lines(&cache)
        );
    }

    #[test]
    fn copilot_usage_remains_visible_at_80_columns_with_droid() {
        let cache = CostCache {
            today_credits: Some(2_900),
            week_credits: Some(2_900),
            week_droid_tokens: 24_600,
            droid_state: CoverageState::Complete,
            today_aiu: Some(900_000_000_000),
            week_aiu: Some(1_500_000_000_000),
            copilot_state: CoverageState::Complete,
            ..CostCache::new()
        };
        let visible_lines = cost_panel_lines(&cache)
            .iter()
            .map(|line| truncate_to_chars(line, 80))
            .collect::<Vec<_>>();

        assert!(
            visible_lines
                .iter()
                .any(|line| line.contains("Copilot: 900 AIU today | 1.5k 7d")),
            "Copilot usage must remain visible after terminal-width truncation: {visible_lines:?}"
        );
    }

    #[tokio::test]
    async fn today_model_clears_after_midnight() {
        use crate::types::CostTurn;

        let dir = TempDir::new().unwrap();
        let db = GlobalDb::open_at(&dir.path().join("global.db"))
            .await
            .unwrap();
        let turn = CostTurn {
            message_id: "yesterday".into(),
            model: "model".into(),
            cost_usd: 1.0,
            timestamp: 1,
            project_hash: String::new(),
            session_id: String::new(),
            input_tokens: 10,
            output_tokens: 0,
            cache_write_tokens: 0,
            cache_read_tokens: 0,
            category: String::new(),
            tool_names: String::new(),
            agent: "claude".into(),
            credits: None,
        };
        assert!(db.insert_turn(&turn).await);
        let pi_turn = CostTurn {
            message_id: "pi-usage".into(),
            agent: "pi".into(),
            cost_usd: 8.0,
            ..turn
        };
        assert!(db.insert_turn(&pi_turn).await);
        let mut cache = CostCache::new();
        refresh_cost_cache_from_home(&mut cache, &db, dir.path(), 1).await;
        assert_eq!(cache.top_model, "model");
        let report = cache.report().unwrap();
        assert_eq!(report.today_utc.estimated_cost_usd, Some(1.0));
        assert_eq!(report.today_utc.reported_pi_cost_usd, Some(8.0));
        refresh_cost_cache_from_home(&mut cache, &db, dir.path(), 86_400).await;
        assert_eq!(cache.top_model, "");
        assert_eq!(cache.top_model_cost, 0.0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_cost_cache_runtime_pattern_does_not_panic() {
        let result = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async { 42 })
        });
        assert_eq!(result, 42);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[should_panic(expected = "runtime")]
    async fn nested_runtime_new_panics() {
        let _rt = tokio::runtime::Runtime::new().unwrap();
    }
}
