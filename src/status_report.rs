//! Read-only project status shared by the terminal view and its JSON snapshot.

use serde::Serialize;

use crate::errors::Result;
use crate::tokensave::{sync_in_progress, TokenSave};
use crate::types::GraphStats;

#[derive(Serialize)]
pub(crate) struct StatusReport {
    project_root: String,
    checkout_branch: Option<String>,
    index_branch: Option<String>,
    branch_warning: Option<String>,
    index_sync_in_progress: bool,
    commits_since_index_update: Option<usize>,
    #[serde(flatten)]
    stats: GraphStats,
}

pub(crate) async fn collect(path: Option<String>) -> Result<StatusReport> {
    let root = crate::config::resolve_path_with_discovery(path);
    collect_index(&root, None).await
}

pub(crate) async fn collect_index(
    root: &std::path::Path,
    branch: Option<&str>,
) -> Result<StatusReport> {
    let graph = TokenSave::open_read_only(root, branch).await?;
    let sync_started = sync_in_progress(root);
    let stats = graph.get_stats().await?;
    let index_sync_in_progress = sync_started || sync_in_progress(root);
    let checkout_branch = if branch.is_some() {
        crate::branch::current_branch(root)
    } else {
        graph.active_branch().map(str::to_owned)
    };
    let cutoff = stats.last_sync_at.max(stats.last_updated);
    let commits_since_index_update = (!index_sync_in_progress
        && !graph.is_fallback()
        && checkout_branch.is_some()
        && (branch.is_none() || checkout_branch.as_deref() == branch)
        && cutoff > 0)
        .then(|| graph.git_commits_since(i64::try_from(cutoff).unwrap_or(i64::MAX)));
    Ok(StatusReport {
        project_root: root.to_string_lossy().into_owned(),
        checkout_branch,
        index_branch: graph.serving_branch().map(str::to_owned),
        branch_warning: graph.fallback_warning().map(str::to_owned),
        index_sync_in_progress,
        commits_since_index_update,
        stats,
    })
}

/// Print one snapshot of an existing project index to stdout. A `branch` selects
/// that tracked index, whichever branch is checked out.
pub async fn write_snapshot(path: Option<String>, branch: Option<&str>) -> Result<()> {
    let report = match branch {
        Some(_) => {
            let root = crate::config::resolve_path_with_discovery(path);
            collect_index(&root, branch).await?
        }
        None => collect(path).await?,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(feature = "tui")]
impl From<StatusReport> for tokensave_tui::StatusReport {
    fn from(report: StatusReport) -> Self {
        Self {
            project_root: report.project_root,
            checkout_branch: report.checkout_branch,
            index_branch: report.index_branch,
            branch_warning: report.branch_warning,
            index_sync_in_progress: report.index_sync_in_progress,
            commits_since_index_update: report.commits_since_index_update,
            file_count: report.stats.file_count,
            node_count: report.stats.node_count,
            edge_count: report.stats.edge_count,
            last_sync_at: report.stats.last_sync_at,
            files_by_language: report.stats.files_by_language.into_iter().collect(),
            nodes_by_kind: report.stats.nodes_by_kind.into_iter().collect(),
        }
    }
}
