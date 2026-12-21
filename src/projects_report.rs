//! Read-only project and branch inventory for the terminal browser and JSON.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::branch::resolve_branch_db_path;
use crate::branch_meta::load_branch_meta;
use crate::config::{get_tokensave_dir, resolve_path_with_discovery, CONFIG_FILENAME};
use crate::errors::{Result, TokenSaveError};
use crate::global_db::{global_db_path, normalize_project_key, GlobalDb};
use crate::tokensave::TokenSave;

#[derive(Serialize)]
pub(crate) struct ProjectRow {
    #[serde(serialize_with = "serialize_path")]
    path: PathBuf,
    branch: Option<String>,
    index_present: bool,
}

fn serialize_path<S: serde::Serializer>(
    path: &Path,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

pub(crate) async fn collect() -> Result<Vec<ProjectRow>> {
    let mut paths = BTreeSet::new();
    if let Some(registry) = global_db_path() {
        if registry.try_exists()? {
            let registered = GlobalDb::read_project_paths(&registry)
                .await
                .ok_or_else(|| TokenSaveError::Config {
                    message: "Could not read the global project registry.".into(),
                })?;
            paths.extend(registered.into_iter().map(PathBuf::from));
        }
    }

    let current = resolve_path_with_discovery(None);
    if TokenSave::is_initialized(&current)
        && !paths.contains(Path::new(&normalize_project_key(&current)))
    {
        paths.insert(current);
    }

    let mut rows = Vec::new();
    for path in paths {
        let state = get_tokensave_dir(&path);
        let has_config = path.is_dir() && state.join(CONFIG_FILENAME).is_file();
        let meta = has_config.then(|| load_branch_meta(&state)).flatten();
        if let Some(meta) = meta.filter(|meta| !meta.branches.is_empty()) {
            let mut branches: Vec<_> = meta.branches.keys().collect();
            branches.sort_unstable();
            for branch in branches {
                let index_present =
                    resolve_branch_db_path(&state, branch, &meta).is_some_and(|db| db.is_file());
                rows.push(ProjectRow {
                    path: path.clone(),
                    branch: Some(branch.clone()),
                    index_present,
                });
            }
        } else {
            let index_present = has_config && TokenSave::is_initialized(&path);
            rows.push(ProjectRow {
                path,
                branch: None,
                index_present,
            });
        }
        tokio::task::yield_now().await;
    }
    Ok(rows)
}

/// Print one local inventory without creating or migrating a registry or index.
pub async fn write_snapshot() -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&collect().await?)?);
    Ok(())
}

#[cfg(feature = "tui")]
impl From<ProjectRow> for tokensave_tui::ProjectRow {
    fn from(row: ProjectRow) -> Self {
        Self {
            target: tokensave_tui::ProjectIndex {
                path: row.path,
                branch: row.branch,
            },
            index_present: row.index_present,
        }
    }
}
