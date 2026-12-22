//! Shared read-only loading for the CLI and the Profile Report view.

use std::collections::BTreeMap;

use crate::errors::{Result, TokenSaveError};
use crate::profile::{analysis, local::Scope, report, storage, Snapshot};

/// Default lookback for a profiling report.
pub const DEFAULT_WINDOW: &str = "24h";

/// Options shared by interactive and finite Profile Report entry points.
#[derive(Clone)]
pub struct Options {
    pub local: bool,
    pub since: String,
    pub engine: Option<String>,
    pub section: report::Section,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            local: false,
            since: DEFAULT_WINDOW.to_owned(),
            engine: None,
            section: report::Section::All,
        }
    }
}

/// Read the retained snapshot buckets, applying the CLI's engine selection.
pub fn collect(
    scope: &Scope,
    since: &str,
    engine: Option<&str>,
) -> Result<BTreeMap<String, Snapshot>> {
    let window = report::parse_window(since).ok_or_else(|| TokenSaveError::Config {
        message: format!("invalid window '{since}'; use e.g. 30m, 24h or 7d"),
    })?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let mut snapshots = storage::load(
        &scope.profile_dir()?,
        now.saturating_sub(window.as_secs()) / 3600,
    );
    if let Some(engine) = engine {
        retain_engine(&mut snapshots, engine)?;
    }
    Ok(snapshots)
}

fn retain_engine(snapshots: &mut BTreeMap<String, Snapshot>, engine: &str) -> Result<()> {
    if snapshots.is_empty() || snapshots.contains_key(engine) {
        snapshots.retain(|name, _| name == engine);
        return Ok(());
    }
    let available = snapshots.keys().cloned().collect::<Vec<_>>().join(", ");
    Err(TokenSaveError::Config {
        message: format!("no profile data for engine '{engine}'; available engines: {available}"),
    })
}

fn scope(local: bool) -> Result<Scope> {
    if local {
        Scope::from_cwd()
    } else {
        Ok(Scope::Global)
    }
}

fn findings(snapshot: &Snapshot, section: report::Section) -> Vec<analysis::Finding> {
    let rows = report::rows(snapshot, section);
    let names: std::collections::HashSet<_> = rows.iter().map(|row| row.name.as_str()).collect();
    if section == report::Section::All {
        return analysis::findings(snapshot);
    }
    // A repeated-query finding belongs to a tool and an operation, and its
    // subject names both. Drop the pairs outside the section before analysis,
    // where each side still has its own field.
    let mut scoped = snapshot.clone();
    for (tool, series) in &mut scoped {
        if !names.contains(tool.as_str()) {
            series
                .repeated
                .retain(|operation, _| names.contains(operation.as_str()));
        }
    }
    analysis::findings(&scoped)
        .into_iter()
        .filter(|finding| {
            finding.class == analysis::Class::ExcessiveQueryCount
                || names.contains(finding.subject.as_str())
        })
        .collect()
}

/// Emit one structured report with latency rows and evidence from the analyzer.
pub fn write_snapshot(options: &Options) -> Result<()> {
    let snapshots = collect(
        &scope(options.local)?,
        &options.since,
        options.engine.as_deref(),
    )?;
    let mut value = report::render_json(&snapshots, options.section, &options.since);
    let bottlenecks: BTreeMap<_, _> = snapshots
        .iter()
        .map(|(engine, snapshot)| (engine, findings(snapshot, options.section)))
        .collect();
    value["bottlenecks"] = serde_json::to_value(bottlenecks)?;
    value["scope"] = serde_json::json!(scope_label(options.local));
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn scope_label(local: bool) -> &'static str {
    if local {
        "project"
    } else {
        "global"
    }
}

#[cfg(feature = "tui")]
pub(crate) fn collect_tui(options: &Options) -> Result<tokensave_tui::ProfileReport> {
    use tokensave_tui::{ProfileEngine, ProfileFinding, ProfileRow};
    let snapshots = collect(
        &scope(options.local)?,
        &options.since,
        options.engine.as_deref(),
    )?;
    let engines = snapshots
        .into_iter()
        .map(|(name, snapshot)| {
            let rows = report::rows(&snapshot, options.section)
                .into_iter()
                .map(|row| ProfileRow {
                    name: row.name,
                    count: row.count,
                    errors: row.errors,
                    cancellations: row.cancellations,
                    slow: row.slow,
                    total_ms: row.total_ms,
                    exclusive_ms: row.exclusive_ms,
                    mean_ms: row.mean_ms,
                    p50_ms: row.p50_ms,
                    p95_ms: row.p95_ms,
                    p99_ms: row.p99_ms,
                    max_ms: row.max_ms,
                    tail_reliable: row.tail_reliable,
                })
                .collect();
            let findings = findings(&snapshot, options.section)
                .into_iter()
                .map(|finding| ProfileFinding {
                    subject: finding.subject,
                    impact_us: finding.impact_us,
                    estimated: finding.impact_estimated,
                    evidence: finding.evidence,
                    hypothesis: finding.hypothesis,
                })
                .collect();
            ProfileEngine {
                name,
                rows,
                findings,
            }
        })
        .collect();
    Ok(tokensave_tui::ProfileReport {
        scope: scope_label(options.local),
        since: options.since.clone(),
        engines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_query_findings_survive_sections_that_cover_them() {
        use crate::profile::recorder::{Repeat, SeriesSnapshot};
        use report::Section;

        let series = SeriesSnapshot {
            count: 40,
            sum_us: 40_000,
            exclusive_sum_us: 40_000,
            max_us: 1_000,
            ..SeriesSnapshot::default()
        };
        let snapshot = Snapshot::from([
            ("db.fixture_lookup".to_owned(), series.clone()),
            ("index.extract".to_owned(), series.clone()),
            (
                "tool.fixture_tool".to_owned(),
                SeriesSnapshot {
                    repeated: BTreeMap::from([(
                        "db.fixture_lookup".to_owned(),
                        Repeat {
                            calls: 2,
                            executions: 40,
                        },
                    )]),
                    ..series
                },
            ),
        ]);
        let subjects = |section| {
            let mut subjects: Vec<_> = findings(&snapshot, section)
                .into_iter()
                .map(|finding| finding.subject)
                .collect();
            subjects.sort();
            subjects
        };
        let repeated = "db.fixture_lookup in fixture_tool";
        assert_eq!(subjects(Section::Mcp), [repeated]);
        assert_eq!(subjects(Section::Database), ["db.fixture_lookup", repeated]);
        assert_eq!(subjects(Section::Indexing), ["index.extract"]);
        assert_eq!(subjects(Section::All).len(), 3);
    }

    #[test]
    fn engine_selection_reports_alternatives_and_keeps_only_the_requested_engine() -> Result<()> {
        let mut snapshots = BTreeMap::from([
            ("libsql".to_owned(), Snapshot::new()),
            ("sqlite".to_owned(), Snapshot::new()),
        ]);
        let Err(error) = retain_engine(&mut snapshots, "libsq1") else {
            panic!("an unknown engine should fail");
        };
        assert!(error
            .to_string()
            .contains("available engines: libsql, sqlite"));
        retain_engine(&mut snapshots, "libsql")?;
        assert_eq!(snapshots.keys().collect::<Vec<_>>(), ["libsql"]);
        Ok(())
    }
}
