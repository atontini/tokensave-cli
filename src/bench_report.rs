//! Read-only access to the retrieval benchmark for `tui bench`.

use std::path::Path;

use crate::bench::{self, BenchOptions, BenchReport, Query};
use crate::errors::{Result, TokenSaveError};
use crate::tokensave::TokenSave;

fn load_queries(path: Option<&str>) -> Result<Vec<Query>> {
    let Some(path) = path else {
        return bench::parse_queries(bench::DEFAULT_QUERIES_TOML);
    };
    let text = std::fs::read_to_string(path).map_err(|error| TokenSaveError::Config {
        message: format!("failed to read query file {path}: {error}"),
    })?;
    bench::parse_queries(&text)
}

async fn run(root: &Path, queries: &[Query], max_nodes: usize) -> Result<BenchReport> {
    let graph = TokenSave::open_read_only(root, None).await?;
    let options = BenchOptions {
        max_nodes,
        ..BenchOptions::default()
    };
    bench::run_queries(&graph, queries, &options, |_| {}).await
}

/// Print the same JSON as `tokensave bench --json`, without creating or
/// updating an index.
pub async fn write_snapshot(
    path: Option<String>,
    queries: Option<&str>,
    max_nodes: usize,
) -> Result<()> {
    let root = crate::config::resolve_path_with_discovery(path);
    let report = run(&root, &load_queries(queries)?, max_nodes).await?;
    println!("{}", bench::format_report_json(&report));
    Ok(())
}

#[cfg(feature = "tui")]
pub(crate) mod presentation {
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, Sender, TryRecvError};

    use tokensave_tui::{BenchPlan, BenchRow, BenchTotals, BenchUpdate};

    use super::load_queries;
    use crate::bench::{self, AggregateReport, BenchOptions, Query, QueryProgress};
    use crate::errors::{Result, TokenSaveError};
    use crate::tokensave::TokenSave;

    /// The index and query set selected when the view was opened.
    #[derive(Clone)]
    pub(crate) struct Selection {
        pub root: PathBuf,
        pub branch: Option<String>,
        pub queries: Option<String>,
        pub max_nodes: usize,
    }

    /// A plan or run in the background. Dropping it cancels the work.
    pub(crate) struct Load {
        task: tokio::task::JoinHandle<()>,
        updates: Receiver<BenchUpdate>,
    }

    impl Drop for Load {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl Load {
        pub(crate) fn plan(selection: Selection) -> Self {
            Self::spawn(|updates| async move {
                let update = match plan(selection).await {
                    Ok(plan) => BenchUpdate::Plan(plan),
                    Err(error) => BenchUpdate::Failed(error.to_string()),
                };
                let _ = updates.send(update);
            })
        }

        /// Run the queries that the view showed.
        pub(crate) fn run(selection: Selection, plan: &BenchPlan) -> Self {
            let branch = plan.branch.clone();
            let queries: Vec<_> = plan
                .tasks
                .iter()
                .map(|task| Query { task: task.clone() })
                .collect();
            Self::spawn(|updates| async move {
                let progress = updates.clone();
                let update = match run(selection, branch.as_deref(), &queries, progress).await {
                    Ok(()) => BenchUpdate::Finished,
                    Err(error) => BenchUpdate::Failed(error.to_string()),
                };
                let _ = updates.send(update);
            })
        }

        fn spawn<F>(work: impl FnOnce(Sender<BenchUpdate>) -> F) -> Self
        where
            F: std::future::Future<Output = ()> + Send + 'static,
        {
            // Holds at most one small row per query of the selected set.
            let (sender, updates) = std::sync::mpsc::channel();
            Self {
                task: tokio::spawn(work(sender)),
                updates,
            }
        }

        /// The next update, if any. A worker that ended early is a failure.
        pub(crate) fn poll(&self) -> Option<BenchUpdate> {
            match self.updates.try_recv() {
                Ok(update) => Some(update),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(BenchUpdate::Failed(
                    "The benchmark task ended unexpectedly.".to_owned(),
                )),
            }
        }
    }

    async fn plan(selection: Selection) -> Result<BenchPlan> {
        let queries = load_queries(selection.queries.as_deref())?;
        let graph = TokenSave::open_read_only(&selection.root, selection.branch.as_deref()).await?;
        Ok(BenchPlan {
            project: selection.root.display().to_string(),
            branch: graph.serving_branch().map(str::to_owned),
            warning: graph.fallback_warning().map(str::to_owned).or_else(|| {
                let checkout = crate::branch::current_branch(&selection.root);
                checkout_warning(selection.branch.as_deref(), checkout.as_deref())
            }),
            query_set: selection
                .queries
                .unwrap_or_else(|| "Built-in default set".to_owned()),
            max_nodes: selection.max_nodes,
            tasks: queries.into_iter().map(|query| query.task).collect(),
        })
    }

    /// The baseline reads the checked-out files, whichever index is selected.
    fn checkout_warning(selected: Option<&str>, checkout: Option<&str>) -> Option<String> {
        let selected = selected?;
        (checkout != Some(selected)).then(|| {
            format!(
                "The index is for {selected}, but file sizes come from the checked-out files ({}). \
                 Savings mix both.",
                checkout.unwrap_or("no branch")
            )
        })
    }

    async fn run(
        selection: Selection,
        planned_branch: Option<&str>,
        queries: &[Query],
        updates: Sender<BenchUpdate>,
    ) -> Result<()> {
        let graph = TokenSave::open_read_only(&selection.root, selection.branch.as_deref()).await?;
        if graph.serving_branch() != planned_branch {
            return Err(TokenSaveError::Config {
                message: "The served branch changed. Press R to reload.".to_owned(),
            });
        }
        let options = BenchOptions {
            max_nodes: selection.max_nodes,
            ..BenchOptions::default()
        };
        bench::run_queries(&graph, queries, &options, |progress| {
            if let Some((row, totals)) = present(&progress) {
                let _ = updates.send(BenchUpdate::Completed { row, totals });
            }
        })
        .await?;
        Ok(())
    }

    fn present(progress: &QueryProgress<'_>) -> Option<(BenchRow, BenchTotals)> {
        let result = progress.completed.last()?;
        let row = BenchRow {
            task: result.task.clone(),
            baseline_tokens: result.baseline_tokens,
            context_tokens: result.context_tokens,
            savings_percent: result.savings_pct,
            files: result.files_referenced,
            nodes: result.nodes_returned,
            baseline_raised: progress.baseline.floor_applied,
            unreadable_files: progress.baseline.unreadable_files,
            elapsed: progress.elapsed,
        };
        Some((row, bench::aggregate(progress.completed).into()))
    }

    impl From<AggregateReport> for BenchTotals {
        fn from(aggregate: AggregateReport) -> Self {
            Self {
                baseline_tokens: aggregate.total_baseline_tokens,
                context_tokens: aggregate.total_context_tokens,
                mean_savings_percent: aggregate.mean_savings_pct,
            }
        }
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use super::*;

        #[test]
        fn a_selected_index_of_another_branch_is_announced() {
            assert_eq!(checkout_warning(None, Some("main")), None);
            assert_eq!(checkout_warning(Some("main"), Some("main")), None);
            let warning = checkout_warning(Some("feature"), Some("main")).unwrap();
            assert!(warning.contains("feature") && warning.contains("(main)"));
            assert!(checkout_warning(Some("feature"), None).is_some());
        }

        #[tokio::test]
        async fn a_run_refuses_an_index_other_than_the_planned_one() {
            let directory = tempfile::tempdir().unwrap();
            std::fs::write(directory.path().join("a.rs"), "pub fn hello() {}\n").unwrap();
            let graph = TokenSave::init(directory.path()).await.unwrap();
            graph.checkpoint().await.unwrap();
            drop(graph);
            let selection = Selection {
                root: directory.path().to_owned(),
                branch: None,
                queries: None,
                max_nodes: 5,
            };
            let shown = plan(selection.clone()).await.unwrap();
            let (sender, updates) = std::sync::mpsc::channel();
            let error = run(selection.clone(), Some("elsewhere"), &[], sender.clone())
                .await
                .unwrap_err();
            assert!(error.to_string().contains("Press R to reload"));
            let queries = [Query {
                task: "find hello".to_owned(),
            }];
            run(selection, shown.branch.as_deref(), &queries, sender)
                .await
                .unwrap();
            assert!(matches!(
                updates.try_recv(),
                Ok(BenchUpdate::Completed { .. })
            ));
        }
    }
}
