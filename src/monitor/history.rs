//! Shared history collection for the interactive Monitor and its finite JSON snapshot.

use std::{
    io,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::global_db::{GlobalDb, UsageHistory, UsageRange};

const SECONDS_PER_HOUR: u64 = 3_600;

#[derive(serde::Serialize)]
pub(super) struct HistorySnapshot {
    #[serde(flatten)]
    usage: UsageHistory,
    performance: Vec<Performance>,
}

#[derive(serde::Serialize)]
struct Performance {
    engine: String,
    operation: String,
    samples: u64,
    mean_ms: Option<f64>,
    p95_ms: Option<f64>,
}

pub(super) async fn load_history(range: UsageRange, limit: usize) -> io::Result<HistorySnapshot> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let db = GlobalDb::open()
        .await
        .ok_or_else(|| io::Error::other("cannot open the local accounting ledger"))?;
    let usage = db
        .usage_history(range, now, limit)
        .await
        .map_err(|error| io::Error::other(format!("cannot read Monitor history: {error}")))?;
    let since = if range == UsageRange::Lifetime {
        0
    } else {
        usage.start_unix_seconds
    };
    let performance = tokio::task::spawn_blocking(move || performance(since))
        .await
        .map_err(io::Error::other)?;
    Ok(HistorySnapshot { usage, performance })
}

fn performance(since: u64) -> Vec<Performance> {
    use crate::profile::{
        local::Scope,
        ops::{IndexPhase, McpPhase, Op, SyncPhase},
        report, storage,
    };

    let Ok(dir) = Scope::Global.profile_dir() else {
        return Vec::new();
    };
    let series = [
        Op::from(McpPhase::GraphTraversal).name(),
        Op::from(IndexPhase::Total).name(),
        Op::from(SyncPhase::Total).name(),
    ];
    let mut performance = Vec::new();
    for (engine, snapshot) in storage::load(&dir, since / SECONDS_PER_HOUR) {
        for row in report::rows(&snapshot, report::Section::All) {
            if row.count > 0 && series.contains(&row.name.as_str()) {
                performance.push(Performance {
                    engine: engine.clone(),
                    operation: row.name,
                    samples: row.count,
                    mean_ms: row.mean_ms,
                    p95_ms: row.p95_ms.filter(|_| row.tail_reliable),
                });
            }
        }
    }
    performance
}

#[cfg(feature = "tui")]
pub(super) mod live {
    use super::HistorySnapshot;
    use crate::global_db::{UsageRange, UsageTotals};
    use tokensave_tui::{
        HistoricalBucket, HistoricalModel, HistoricalPerformance, HistoricalProvider,
        HistoricalTool, HistoricalUsage, HistoryRange, HistoryReport,
    };
    use tokio::sync::{mpsc, watch};

    const DETAIL_LIMIT: usize = 20;

    pub(in crate::monitor) async fn serve(
        mut requests: watch::Receiver<Option<HistoryRange>>,
        results: mpsc::Sender<(HistoryRange, Option<HistoryReport>)>,
    ) {
        while requests.changed().await.is_ok() {
            let Some(range) = *requests.borrow_and_update() else {
                continue;
            };
            let query = match range {
                HistoryRange::Today => UsageRange::Today,
                HistoryRange::Week => UsageRange::Week,
                HistoryRange::Month => UsageRange::Month,
                HistoryRange::Lifetime => UsageRange::Lifetime,
            };
            let history = super::load_history(query, DETAIL_LIMIT)
                .await
                .ok()
                .map(to_view);
            if results.send((range, history)).await.is_err() {
                break;
            }
        }
    }

    fn usage(totals: UsageTotals) -> HistoricalUsage {
        HistoricalUsage {
            recorded_tokens: totals.recorded_tokens,
            estimated_cost_usd: totals.estimated_cost_usd,
            reported_cost_usd: totals.reported_cost_usd,
        }
    }

    fn to_view(snapshot: HistorySnapshot) -> HistoryReport {
        let history = snapshot.usage;
        HistoryReport {
            start_unix_seconds: history.start_unix_seconds,
            end_unix_seconds_exclusive: history.end_unix_seconds_exclusive,
            bucket_seconds: history.bucket_seconds,
            buckets: history
                .buckets
                .into_iter()
                .map(|bucket| HistoricalBucket {
                    start_unix_seconds: bucket.start_unix_seconds,
                    end_unix_seconds_exclusive: bucket.end_unix_seconds_exclusive,
                    usage: usage(bucket.usage),
                })
                .collect(),
            providers: history
                .providers
                .into_iter()
                .map(|row| HistoricalProvider {
                    name: row.provider,
                    usage: usage(row.usage),
                    cache_read_input_percent: row.cache_read_input_percent,
                })
                .collect(),
            models: history
                .models
                .into_iter()
                .map(|row| HistoricalModel {
                    provider: row.provider,
                    model: row.model,
                    usage: usage(row.usage),
                })
                .collect(),
            model_count: history.model_count,
            tools: history
                .tools
                .into_iter()
                .map(|row| HistoricalTool {
                    name: row.tool,
                    calls: row.calls,
                    estimated_tokens_saved: row.saved_tokens,
                })
                .collect(),
            tool_count: history.tool_count,
            performance: snapshot
                .performance
                .into_iter()
                .map(|row| HistoricalPerformance {
                    engine: row.engine,
                    operation: row.operation,
                    samples: row.samples,
                    mean_ms: row.mean_ms,
                    p95_ms: row.p95_ms,
                })
                .collect(),
        }
    }
}
