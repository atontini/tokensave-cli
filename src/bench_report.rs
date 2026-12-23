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
    // Standard output stays identical to `tokensave bench --json`.
    if let Some(warning) = graph.fallback_warning() {
        eprintln!("warning: {warning}");
    }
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

    /// Held while queries run. A cancelled run finishes its current query first,
    /// and a new run waits for it, so that they do not distort each other's times.
    static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
            let branches = (plan.branch.clone(), plan.checkout.clone());
            let queries: Vec<_> = plan
                .tasks
                .iter()
                .map(|task| Query { task: task.clone() })
                .collect();
            Self::spawn(|updates| async move {
                let progress = updates.clone();
                let update = match run(selection, &branches, &queries, progress).await {
                    Ok(None) => BenchUpdate::Finished,
                    Ok(Some(reason)) => BenchUpdate::Outdated(reason.to_owned()),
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
        let checkout = crate::branch::current_branch(&selection.root);
        Ok(BenchPlan {
            project: selection.root.display().to_string(),
            branch: graph.serving_branch().map(str::to_owned),
            warning: graph
                .fallback_warning()
                .map(str::to_owned)
                .or_else(|| checkout_warning(selection.branch.as_deref(), checkout.as_deref())),
            checkout,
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

    /// Run the queries, or say why the plan no longer holds.
    async fn run(
        selection: Selection,
        (planned_index, planned_checkout): &(Option<String>, Option<String>),
        queries: &[Query],
        updates: Sender<BenchUpdate>,
    ) -> Result<Option<&'static str>> {
        let _running = RUNNING.lock().await;
        let graph = TokenSave::open_read_only(&selection.root, selection.branch.as_deref()).await?;
        let checkout_changed =
            || crate::branch::current_branch(&selection.root) != *planned_checkout;
        if graph.serving_branch() != planned_index.as_deref() || checkout_changed() {
            return Ok(Some("The branch changed. Press R to reload."));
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
        if checkout_changed() {
            return Ok(Some(
                "The checkout changed during the run, so the results mix two branches. \
                 Press R to reload.",
            ));
        }
        Ok(None)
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

        async fn fixture() -> (tempfile::TempDir, Selection) {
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
            (directory, selection)
        }

        #[tokio::test]
        async fn a_dropped_run_starts_no_further_query() {
            let (_directory, selection) = fixture().await;
            let mut shown = plan(selection.clone()).await.unwrap();
            shown.tasks = vec!["find hello".to_owned(); 50];
            let mut load = Load::run(selection.clone(), &shown);
            while load.poll().is_none() {
                tokio::task::yield_now().await;
            }
            let (_, unused) = std::sync::mpsc::channel();
            let updates = std::mem::replace(&mut load.updates, unused);
            drop(load);
            // The next run waits until the dropped one has ended.
            shown.tasks.truncate(1);
            let next = Load::run(selection, &shown);
            let finished = loop {
                match next.poll() {
                    Some(BenchUpdate::Completed { .. }) => {}
                    Some(update) => break matches!(update, BenchUpdate::Finished),
                    None => tokio::task::yield_now().await,
                }
            };
            assert!(finished);
            assert!(updates.try_iter().count() <= 1);
            assert!(matches!(
                updates.try_recv(),
                Err(TryRecvError::Disconnected)
            ));
        }

        #[tokio::test]
        async fn a_checkout_during_a_run_fails_it() {
            let (directory, selection) = fixture().await;
            let git = directory.path().join(".git");
            std::fs::create_dir_all(git.join("objects")).unwrap();
            std::fs::create_dir_all(git.join("refs")).unwrap();
            let checkout = |name| {
                std::fs::write(git.join("HEAD"), format!("ref: refs/heads/{name}\n")).unwrap();
            };
            checkout("main");
            let shown = plan(selection.clone()).await.unwrap();
            assert_eq!(shown.checkout.as_deref(), Some("main"));
            let planned = (shown.branch, shown.checkout);
            let queries = vec![
                Query {
                    task: "find hello".to_owned(),
                };
                50
            ];
            let (sender, updates) = std::sync::mpsc::channel();
            let switch = async {
                while updates.try_recv().is_err() {
                    tokio::task::yield_now().await;
                }
                checkout("other");
            };
            let (result, ()) = tokio::join!(run(selection, &planned, &queries, sender), switch);
            let error = result.unwrap().unwrap();
            assert!(error.contains("checkout changed during the run"), "{error}");
        }

        #[tokio::test]
        async fn a_run_refuses_branches_other_than_the_planned_ones() {
            let (_directory, selection) = fixture().await;
            let shown = plan(selection.clone()).await.unwrap();
            let (sender, updates) = std::sync::mpsc::channel();
            let planned = (shown.branch, shown.checkout);
            let other = Some("elsewhere".to_owned());
            for changed in [
                (other.clone(), planned.1.clone()),
                (planned.0.clone(), other),
            ] {
                let error = run(selection.clone(), &changed, &[], sender.clone())
                    .await
                    .unwrap()
                    .unwrap();
                assert!(error.contains("Press R to reload"));
            }
            let queries = [Query {
                task: "find hello".to_owned(),
            }];
            run(selection, &planned, &queries, sender).await.unwrap();
            assert!(matches!(
                updates.try_recv(),
                Ok(BenchUpdate::Completed { .. })
            ));
        }
    }
}
