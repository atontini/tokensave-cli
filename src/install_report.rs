//! Read-only inventory of agent integrations, and the runner that applies a
//! reviewed selection through the existing `install` and `uninstall` commands.

use std::path::Path;

use serde::Serialize;

use crate::agents::uninstall::{Finding, UninstallPlan};
use crate::agents::{self, AgentIntegration, InstallContext, InstallScope};
use crate::errors::{Result, TokenSaveError};

/// Whether `TokenSave` is set up for an agent in the reported scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Installed,
    /// Some `TokenSave` content exists without an MCP registration.
    Partial,
    /// A managed file could not be inspected.
    Unknown,
    NotInstalled,
    /// The agent has no project-scoped configuration.
    Unsupported,
}

/// A file that an integration manages.
#[derive(Debug, Serialize)]
pub struct ManagedFile {
    pub label: String,
    pub path: String,
    /// Whether the file holds content that a removal would delete, or `None`
    /// when the notes explain why that is not known or not up to `TokenSave`.
    pub has_tokensave_content: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct AgentEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub detected: bool,
    pub installed: bool,
    pub state: State,
    pub supports_local: bool,
    pub files: Vec<ManagedFile>,
    /// Content that a removal keeps, and files that could not be inspected.
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub scope: &'static str,
    /// The project a project-scoped change applies to.
    pub project: Option<String>,
    /// The executable that an install registers.
    pub executable: Option<String>,
    pub agents: Vec<AgentEntry>,
}

/// Inspect every supported agent without writing anything.
pub fn collect(home: &Path, scope: &InstallScope) -> Inventory {
    let context = InstallContext {
        home: home.to_path_buf(),
        tokensave_bin: String::new(),
        tool_permissions: Vec::new(),
        scope: scope.clone(),
        force_permission_style: false,
    };
    let registered = agents::uninstall::registered_agents(home);
    Inventory {
        scope: if context.is_local() {
            "project"
        } else {
            "global"
        },
        project: match scope {
            InstallScope::Local { project_path } => Some(project_path.display().to_string()),
            InstallScope::Global => None,
        },
        executable: agents::which_tokensave(),
        agents: agents::all_integrations()
            .iter()
            .map(|agent| entry(agent.as_ref(), &context, &registered))
            .collect(),
    }
}

fn entry(
    agent: &dyn AgentIntegration,
    context: &InstallContext,
    registered: &[String],
) -> AgentEntry {
    let local = context.is_local();
    let id = agent.id();
    let mut files = Vec::new();
    let mut notes = Vec::new();
    let mut owned = false;
    let mut unreadable = false;
    let mut mcp = false;
    let supported = !local || agent.supports_local();
    if supported {
        let mut plan = UninstallPlan::for_scope(&context.scope);
        plan.plan_agent(agent, context);
        let prefix = format!("{} / ", agent.name());
        for (label, path, finding) in plan.findings() {
            let label = label.strip_prefix(&prefix).unwrap_or(label);
            let has_content = matches!(finding, Finding::Owned);
            owned |= has_content;
            unreadable |= matches!(finding, Finding::Failed(_));
            // A kept entry without a path is a registration the user has
            // customized, so the integration is present.
            mcp |= label.contains("MCP")
                && (has_content || (path.is_none() && matches!(finding, Finding::Kept(_))));
            if let Finding::Kept(reason) | Finding::Failed(reason) = finding {
                let place = path.map_or_else(String::new, |path| format!(" ({})", path.display()));
                notes.push(format!("{label}{place}: {reason}"));
            }
            if let Some(path) = path {
                files.push(ManagedFile {
                    label: label.to_owned(),
                    path: path.display().to_string(),
                    has_tokensave_content: match finding {
                        Finding::Owned => Some(true),
                        Finding::Clear => Some(false),
                        Finding::Kept(_) | Finding::Failed(_) => None,
                    },
                });
            }
        }
    }
    let state = if !supported {
        State::Unsupported
    } else if mcp || (!local && registered.iter().any(|known| known == id)) {
        State::Installed
    } else if unreadable {
        State::Unknown
    } else if owned {
        State::Partial
    } else {
        State::NotInstalled
    };
    AgentEntry {
        id,
        name: agent.name(),
        // OMP's full detection starts its executable. Reading must not.
        detected: if id == "omp" {
            agents::omp::is_detected_without_probe(&context.home)
        } else {
            agent.is_detected(&context.home)
        },
        installed: state == State::Installed,
        state,
        supports_local: agent.supports_local(),
        files,
        notes,
    }
}

fn scope(local: bool) -> Result<InstallScope> {
    Ok(if local {
        InstallScope::Local {
            project_path: std::env::current_dir()?,
        }
    } else {
        InstallScope::Global
    })
}

fn collect_current(local: bool) -> Result<Inventory> {
    let home = agents::home_dir().ok_or_else(|| TokenSaveError::Config {
        message: "could not determine home directory".to_owned(),
    })?;
    Ok(collect(&home, &scope(local)?))
}

/// Print the inventory. This never changes an integration.
pub fn write_snapshot(local: bool) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&collect_current(local)?)?
    );
    Ok(())
}

#[cfg(feature = "tui")]
pub(crate) mod presentation {
    use std::path::Path;
    use std::process::Stdio;
    use std::time::Duration;

    use tokensave_tui::{
        InstallAction, InstallAgent, InstallChange, InstallFile, InstallInventory, InstallOutcome,
        InstallResult, InstallState,
    };
    use tokio::process::Command;

    use super::{collect_current, State};
    use crate::errors::Result;

    mod constants {
        use std::time::Duration;

        pub(super) const AGENT_TIMEOUT: Duration = Duration::from_secs(120);
        pub(super) const MAX_OUTPUT_LINES: usize = 40;
    }

    pub(crate) fn inventory(local: bool) -> Result<InstallInventory> {
        let report = collect_current(local)?;
        Ok(InstallInventory {
            project: report.project,
            executable: report.executable,
            agents: report
                .agents
                .into_iter()
                .map(|agent| InstallAgent {
                    id: agent.id.to_owned(),
                    name: agent.name.to_owned(),
                    detected: agent.detected,
                    state: match agent.state {
                        State::Installed => InstallState::Installed,
                        State::Partial => InstallState::Partial,
                        State::Unknown => InstallState::Unknown,
                        State::NotInstalled => InstallState::NotInstalled,
                        State::Unsupported => InstallState::Unsupported,
                    },
                    files: agent
                        .files
                        .into_iter()
                        .map(|file| InstallFile {
                            label: file.label,
                            path: file.path,
                            has_tokensave_content: file.has_tokensave_content,
                        })
                        .collect(),
                    notes: agent.notes,
                })
                .collect(),
        })
    }

    /// Apply the reviewed changes in order, one agent at a time. `project`
    /// selects the project scope; `None` is the global scope.
    ///
    /// Each change runs the existing command in a child process with captured
    /// output, so installers cannot draw over the terminal view and a failure
    /// stays with its agent.
    pub(crate) async fn apply(
        executable: &Path,
        project: Option<&str>,
        changes: Vec<InstallChange>,
    ) -> Vec<InstallResult> {
        apply_with_timeout(executable, project, changes, constants::AGENT_TIMEOUT).await
    }

    async fn apply_with_timeout(
        executable: &Path,
        project: Option<&str>,
        changes: Vec<InstallChange>,
        timeout: Duration,
    ) -> Vec<InstallResult> {
        let mut results = Vec::with_capacity(changes.len());
        let mut blocked = false;
        for change in changes {
            let (outcome, output) = if blocked {
                (InstallOutcome::NotStarted, Vec::new())
            } else {
                run(executable, project, &change, timeout).await
            };
            // A command that is still running may hold or rewrite shared
            // configuration, so nothing else may start next to it.
            blocked |= matches!(outcome, InstallOutcome::StillRunning);
            results.push(InstallResult {
                change,
                outcome,
                output,
            });
        }
        results
    }

    async fn run(
        executable: &Path,
        project: Option<&str>,
        change: &InstallChange,
        timeout: Duration,
    ) -> (InstallOutcome, Vec<String>) {
        let mut command = Command::new(executable);
        match change.action {
            InstallAction::Install | InstallAction::Reinstall => {
                command.args(["install", "--agent", &change.id, "--git-hook", "no"]);
            }
            InstallAction::Remove => {
                command.args(["uninstall", "--agent", &change.id, "--keep-git-hooks"]);
            }
        }
        if let Some(project) = project {
            command.arg("--local").current_dir(project);
        }
        // Not killed on timeout: stopping an installer halfway through a write
        // could leave the agent's configuration incomplete.
        command.stdin(Stdio::null()).kill_on_drop(false);
        match tokio::time::timeout(timeout, command.output()).await {
            Err(_) => (InstallOutcome::StillRunning, Vec::new()),
            Ok(Err(error)) => (
                InstallOutcome::Failed,
                vec![format!("could not start the command: {error}")],
            ),
            Ok(Ok(output)) => {
                let outcome = if output.status.success() {
                    InstallOutcome::Applied
                } else {
                    InstallOutcome::Failed
                };
                let mut lines = plain_lines(&output.stderr);
                lines.extend(plain_lines(&output.stdout));
                if outcome == InstallOutcome::Failed && lines.is_empty() {
                    lines.push(format!("the command ended with {}", output.status));
                }
                (outcome, last_lines(lines))
            }
        }
    }

    fn last_lines(mut lines: Vec<String>) -> Vec<String> {
        let omitted = lines.len().saturating_sub(constants::MAX_OUTPUT_LINES);
        if omitted > 0 {
            lines.drain(..omitted);
            lines.insert(0, format!("({omitted} earlier lines not shown)"));
        }
        lines
    }

    /// Text lines without terminal control sequences or blank lines.
    fn plain_lines(bytes: &[u8]) -> Vec<String> {
        let mut text = String::with_capacity(bytes.len());
        let decoded = String::from_utf8_lossy(bytes);
        let mut characters = decoded.chars().peekable();
        while let Some(character) = characters.next() {
            if character == '\u{1b}' {
                if characters.next_if_eq(&'[').is_some() {
                    // A CSI sequence ends at its first byte in `@`..=`~`.
                    while characters
                        .next()
                        .is_some_and(|next| !('@'..='~').contains(&next))
                    {}
                }
            } else if character == '\n' || !character.is_control() {
                text.push(character);
            }
        }
        text.lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use super::*;

        #[test]
        fn captured_output_is_plain_and_bounded() {
            assert_eq!(
                plain_lines(b"\x1b[32m\xe2\x9c\x94\x1b[0m Added\r\n\n  next\x07\n"),
                ["\u{2714} Added", "  next"]
            );
            let lines = last_lines((0..50).map(|line| line.to_string()).collect());
            assert_eq!(lines.len(), constants::MAX_OUTPUT_LINES + 1);
            assert_eq!(lines[0], "(10 earlier lines not shown)");
            assert_eq!(lines.last().map(String::as_str), Some("49"));
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn each_agent_reports_its_own_outcome_and_a_stuck_one_stops_the_rest() {
            use std::os::unix::fs::PermissionsExt as _;

            let directory = tempfile::tempdir().unwrap();
            let project = directory.path().join("project");
            std::fs::create_dir(&project).unwrap();
            let program = directory.path().join("fake-tokensave");
            std::fs::write(
                &program,
                "#!/bin/sh\necho \"$PWD: $*\" >&2\ncase \"$3\" in\n\
                 broken) echo 'cannot write' >&2; exit 1;;\nstuck) exec sleep 5;;\nesac\n",
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let change = |id: &str, action| InstallChange {
                id: id.to_owned(),
                name: id.to_owned(),
                action,
            };
            let results = apply_with_timeout(
                &program,
                project.to_str(),
                vec![
                    change("broken", InstallAction::Install),
                    change("fine", InstallAction::Remove),
                    change("stuck", InstallAction::Reinstall),
                    change("later", InstallAction::Install),
                ],
                Duration::from_secs(1),
            )
            .await;

            let outcomes: Vec<_> = results.iter().map(|result| result.outcome).collect();
            assert_eq!(
                outcomes,
                [
                    InstallOutcome::Failed,
                    InstallOutcome::Applied,
                    InstallOutcome::StillRunning,
                    InstallOutcome::NotStarted,
                ]
            );
            assert!(results[0].output[0]
                .ends_with("project: install --agent broken --git-hook no --local"));
            assert_eq!(results[0].output[1], "cannot write");
            assert!(results[1].output[0]
                .ends_with("project: uninstall --agent fine --keep-git-hooks --local"));
        }
    }
}
