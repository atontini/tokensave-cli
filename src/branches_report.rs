//! Read-only branch metadata for the terminal browser and its JSON snapshot.

use std::path::Path;

use serde::Serialize;

use crate::branch::{current_branch, resolve_branch_db_path};
use crate::branch_meta::load_branch_meta;
use crate::config::{get_tokensave_dir, resolve_path_with_discovery};
use crate::errors::{Result, TokenSaveError};
use crate::tokensave::sync_in_progress;

const BRANCH_META_FILENAME: &str = "branch-meta.json";

#[derive(Serialize)]
pub(crate) struct BranchReport {
    project_root: String,
    checkout_branch: Option<String>,
    default_branch: Option<String>,
    project_sync_in_progress: bool,
    branches: Vec<BranchRow>,
}

#[derive(Serialize)]
struct BranchRow {
    name: String,
    parent: Option<String>,
    index_bytes: Option<u64>,
    last_sync_unix_seconds: Option<u64>,
}

pub(crate) fn collect(path: Option<String>) -> Result<BranchReport> {
    collect_project(&resolve_path_with_discovery(path))
}

pub(crate) fn collect_project(root: &Path) -> Result<BranchReport> {
    let state = get_tokensave_dir(root);
    let sync_started = sync_in_progress(root);
    let metadata_path = state.join(BRANCH_META_FILENAME);
    // Core returns no metadata for both a missing and an unusable file. Only a
    // missing one means that the project tracks no branches.
    let metadata_present = metadata_path.try_exists()?;
    let metadata = load_branch_meta(&state);
    if metadata_present && metadata.is_none() {
        return Err(TokenSaveError::Config {
            message: format!(
                "Could not read the branch metadata at '{}'",
                metadata_path.display()
            ),
        });
    }
    let mut branches = Vec::new();
    if let Some(meta) = &metadata {
        branches.reserve(meta.branches.len());
        for (name, entry) in &meta.branches {
            let index_bytes = resolve_branch_db_path(&state, name, meta)
                .and_then(|path| path.metadata().ok())
                .filter(std::fs::Metadata::is_file)
                .map(|file| file.len());
            branches.push(BranchRow {
                name: name.clone(),
                parent: entry.parent.clone(),
                index_bytes,
                last_sync_unix_seconds: entry.last_synced_at.parse().ok().filter(|&time| time > 0),
            });
        }
        branches.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    }

    Ok(BranchReport {
        project_root: root.to_string_lossy().into_owned(),
        checkout_branch: current_branch(root),
        default_branch: metadata.map(|meta| meta.default_branch),
        project_sync_in_progress: sync_started || sync_in_progress(root),
        branches,
    })
}

/// Print a finite inventory of the project's tracked branch indexes.
pub fn write_snapshot(path: Option<String>) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&collect(path)?)?);
    Ok(())
}

#[cfg(feature = "tui")]
impl BranchReport {
    pub(crate) fn into_quality(self) -> Vec<tokensave_tui::QualityBranch> {
        self.branches
            .into_iter()
            .map(|branch| tokensave_tui::QualityBranch {
                name: branch.name,
                indexed: branch.index_bytes.is_some(),
            })
            .collect()
    }

    pub(crate) fn into_tui(self, project: std::path::PathBuf) -> tokensave_tui::BranchReport {
        tokensave_tui::BranchReport {
            project,
            checkout_branch: self.checkout_branch,
            default_branch: self.default_branch,
            project_sync_in_progress: self.project_sync_in_progress,
            branches: self
                .branches
                .into_iter()
                .map(|branch| tokensave_tui::BranchRow {
                    name: branch.name,
                    parent: branch.parent,
                    index_size: branch.index_bytes.map(crate::display::format_bytes),
                    last_sync_unix_seconds: branch.last_sync_unix_seconds,
                })
                .collect(),
        }
    }
}
