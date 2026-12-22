//! Selective maintenance of stale entries in the global project registry.

use std::io::{self, IsTerminal, Write};
use std::path::Path;

use serde::Serialize;

use crate::errors::{Result, TokenSaveError};
use crate::global_db::{global_db_path, normalize_project_key, GlobalDb};

fn missing(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

pub(crate) fn stale_registration(root: &Path) -> bool {
    root.is_absolute() && missing(&crate::config::get_tokensave_dir(root))
}

/// Remove the paths that are still stale. A registry write failure is recorded
/// in the result with the progress made before it.
pub(crate) async fn remove_registrations(db: &GlobalDb, paths: &[String]) -> CleanResult {
    let eligible = paths
        .iter()
        .filter(|path| stale_registration(Path::new(path)))
        .cloned()
        .collect::<Vec<_>>();
    match db.try_delete_projects(&eligible).await {
        Ok(removed) => CleanResult {
            removed,
            skipped: paths.len().saturating_sub(removed),
            failure: None,
        },
        Err(error) => CleanResult {
            removed: error.deleted,
            skipped: paths.len().saturating_sub(eligible.len()),
            failure: Some(CleanFailure {
                failed: eligible.len().saturating_sub(error.deleted),
                error: error.source.to_string(),
            }),
        },
    }
}

fn fail(message: impl Into<String>) -> TokenSaveError {
    TokenSaveError::Config {
        message: message.into(),
    }
}

fn selection(paths: &[String], input: &mut impl io::BufRead) -> io::Result<Vec<String>> {
    let mut selected = vec![true; paths.len()];
    loop {
        for (index, (path, marked)) in paths.iter().zip(&selected).enumerate() {
            eprintln!(
                "[{}] {}. Stale project registration (state missing) — {path}",
                if *marked { 'x' } else { ' ' },
                index + 1
            );
        }
        eprint!("Toggle by number, [a]ll, [n]one, [q]uit, or Enter to review: ");
        io::stderr().flush()?;
        let mut answer = String::new();
        if input.read_line(&mut answer)? == 0 {
            return Ok(Vec::new());
        }
        match answer.trim() {
            "a" => selected.fill(true),
            "n" => selected.fill(false),
            "q" => return Ok(Vec::new()),
            "" => break,
            value => {
                if let Some(marked) = value.parse::<usize>().ok().and_then(|index| {
                    index
                        .checked_sub(1)
                        .and_then(|index| selected.get_mut(index))
                }) {
                    *marked = !*marked;
                } else {
                    eprintln!("Enter a displayed item number or one of the available actions.");
                }
            }
        }
    }
    let chosen: Vec<_> = paths
        .iter()
        .zip(selected)
        .filter(|(_, marked)| *marked)
        .map(|(path, _)| path.clone())
        .collect();
    if chosen.is_empty() {
        return Ok(chosen);
    }
    eprint!("Remove {} selected registration(s)? [y/N] ", chosen.len());
    io::stderr().flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(if answer.trim().eq_ignore_ascii_case("y") {
        chosen
    } else {
        Vec::new()
    })
}

fn scope(global: bool, project: Option<&Path>) -> Result<Option<String>> {
    if let Some(project) = project {
        return Ok(Some(normalize_project_key(project)));
    }
    if global {
        return Ok(None);
    }
    let cwd = std::env::current_dir()?;
    use crate::config::{discover_project, ProjectDiscovery};
    let root = match discover_project(&cwd) {
        ProjectDiscovery::Initialized(root) | ProjectDiscovery::Incomplete(root) => root,
        ProjectDiscovery::Uninitialized {
            git_root: Some(root),
            ..
        } => root,
        ProjectDiscovery::Uninitialized { .. } => {
            return Err(fail("Run clean from a repository, or pass --global."));
        }
    };
    Ok(Some(normalize_project_key(root)))
}

#[derive(Serialize)]
pub(crate) struct CleanPreview {
    pub(crate) project: Option<String>,
    pub(crate) eligible: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct CleanResult {
    pub(crate) removed: usize,
    /// Registrations that were no longer eligible.
    pub(crate) skipped: usize,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    failure: Option<CleanFailure>,
}

/// Eligible registrations left in place by a failed registry write.
#[derive(Serialize)]
struct CleanFailure {
    failed: usize,
    error: String,
}

impl CleanResult {
    pub(crate) fn into_result(self) -> Result<Self> {
        match &self.failure {
            None => Ok(self),
            Some(CleanFailure { failed, error }) => Err(fail(format!(
                "Could not remove {failed} registration(s): {error}. Removed {}, skipped {}.",
                self.removed, self.skipped
            ))),
        }
    }
}

fn registry_path() -> Result<std::path::PathBuf> {
    global_db_path().ok_or_else(|| fail("Could not resolve the global database."))
}

async fn eligible_paths(db_path: &Path, project: Option<&str>) -> Result<Vec<String>> {
    if missing(db_path) {
        return Ok(Vec::new());
    }
    let registered = GlobalDb::read_project_paths(db_path)
        .await
        .ok_or_else(|| fail("Could not read the global project registry."))?;
    let mut paths: Vec<_> = registered
        .into_iter()
        .filter(|path| project.is_none_or(|root| root == path))
        .filter(|path| stale_registration(Path::new(path)))
        .collect();
    paths.sort();
    Ok(paths)
}

#[cfg(feature = "tui")]
pub(crate) async fn preview(global: bool, project: Option<&Path>) -> Result<CleanPreview> {
    let project = scope(global, project)?;
    let eligible = eligible_paths(&registry_path()?, project.as_deref()).await?;
    Ok(CleanPreview { project, eligible })
}

async fn apply_at(db_path: &Path, selected: &[String]) -> Result<CleanResult> {
    if selected.is_empty() || missing(db_path) {
        return Ok(CleanResult {
            removed: 0,
            skipped: selected.len(),
            failure: None,
        });
    }
    let db = GlobalDb::open_at(db_path)
        .await
        .ok_or_else(|| fail("Could not open the global project registry for cleanup."))?;
    Ok(remove_registrations(&db, selected).await)
}

#[cfg(feature = "tui")]
pub(crate) async fn apply_selection(selected: &[String]) -> Result<CleanResult> {
    apply_at(&registry_path()?, selected).await
}

/// Print a read-only preview or apply an explicitly confirmed list from that scope.
pub async fn write_snapshot(
    global: bool,
    project: Option<&Path>,
    selected: &[String],
    apply: bool,
) -> Result<()> {
    if apply && selected.is_empty() {
        return Err(fail(
            "Pass at least one --select path and --yes to remove registrations.",
        ));
    }
    let project = scope(global, project)?;
    let db_path = registry_path()?;
    let eligible = eligible_paths(&db_path, project.as_deref()).await?;
    let mut selected = selected.to_vec();
    selected.sort();
    selected.dedup();
    for path in &selected {
        if eligible.binary_search(path).is_err() {
            return Err(fail(format!(
                "Registration is not eligible in this scope: {path}"
            )));
        }
    }
    if apply {
        let result = apply_at(&db_path, &selected).await?;
        println!("{}", serde_json::to_string_pretty(&result)?);
        result.into_result()?;
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&CleanPreview { project, eligible })?
        );
    }
    Ok(())
}

/// Preview or remove stale project registrations in the selected scope.
pub async fn run(global: bool, project: Option<&Path>, dry_run: bool, yes: bool) -> Result<()> {
    let scope = scope(global, project)?;
    let db_path = registry_path()?;
    let paths = eligible_paths(&db_path, scope.as_deref()).await?;
    if paths.is_empty() {
        println!("No stale project registrations.");
        return Ok(());
    }
    if dry_run {
        for path in paths {
            println!("Stale project registration (state missing) — {path}");
        }
        return Ok(());
    }
    let total = paths.len();
    let selected = if yes || (project.is_some() && !io::stdin().is_terminal()) {
        paths
    } else if io::stdin().is_terminal() && io::stderr().is_terminal() {
        selection(&paths, &mut io::stdin().lock())?
    } else {
        return Err(fail(
            "Use --dry-run to preview or --yes to confirm unattended cleanup.",
        ));
    };
    let CleanResult {
        removed, skipped, ..
    } = apply_at(&db_path, &selected).await?.into_result()?;
    println!(
        "Removed {removed}, preserved {}, skipped {skipped}.",
        total - selected.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{missing, selection};

    #[test]
    fn an_existing_state_path_is_preserved() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        assert!(!missing(directory.path()));
        assert!(missing(&directory.path().join("absent")));
        Ok(())
    }

    #[test]
    fn selection_preserves_unselected_items_and_requires_confirmation() -> std::io::Result<()> {
        let paths = vec![String::from("first"), String::from("second")];
        assert_eq!(selection(&paths, &mut &b"2\n\ny\n"[..])?, paths[..1]);
        assert!(selection(&paths, &mut &b"\n\n"[..])?.is_empty());
        assert!(selection(&paths, &mut &b"q\n"[..])?.is_empty());
        Ok(())
    }
}
