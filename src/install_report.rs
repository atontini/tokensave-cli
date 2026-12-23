//! Read-only inventory of agent integrations, and the runner that applies a
//! reviewed selection through the existing `install` and `uninstall` commands.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::agents::uninstall::{
    Finding, UninstallPlan, OUTSIDE_PROJECT, USER_APPROVALS, USER_TRUST,
};
use crate::agents::{self, AgentIntegration, InstallContext, InstallScope};
use crate::errors::{Result, TokenSaveError};

/// The plan label of an entry that holds only the server registration.
const MCP_LABEL: &str = "MCP server";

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
    /// What an install changes besides `files`.
    pub install_notes: Vec<String>,
    /// Changes when these files or notes, or the content of a file, change.
    #[cfg(feature = "tui")]
    #[serde(skip)]
    pub(crate) fingerprint: [u8; 32],
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub scope: &'static str,
    /// The project a project-scoped change applies to.
    pub project: Option<String>,
    /// The same project as a path, which may not be valid text.
    #[serde(skip)]
    pub project_path: Option<PathBuf>,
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
    // Only the global scope is tracked, so a project does not need the search.
    let registered = if context.is_local() {
        Vec::new()
    } else {
        agents::uninstall::registered_agents(home)
    };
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
        project_path: match scope {
            InstallScope::Local { project_path } => Some(project_path.clone()),
            InstallScope::Global => None,
        },
        executable: agents::which_tokensave(),
        agents: agents::all_integrations()
            .iter()
            .map(|agent| entry(agent.as_ref(), &context, &registered))
            .collect(),
    }
}

/// Marks a file that an install writes and a removal leaves alone.
const INSTALL_ONLY_LABEL: &str = "written by an install only";

fn entry(
    agent: &dyn AgentIntegration,
    context: &InstallContext,
    registered: &[String],
) -> AgentEntry {
    let local = context.is_local();
    let id = agent.id();
    let mut files = Vec::new();
    let mut notes = Vec::new();
    let mut install_notes = Vec::new();
    let mut owned = false;
    let mut unreadable = false;
    let mut mcp = false;
    let supported = !local || agent.supports_local();
    #[cfg(feature = "tui")]
    let mut places = Vec::new();
    if supported {
        install_notes.extend(agent.install_note(context));
        let base = match &context.scope {
            InstallScope::Local { project_path } => project_path,
            InstallScope::Global => &context.home,
        };
        let mut plan = UninstallPlan::for_scope(&context.scope);
        plan.plan_agent(agent, context);
        #[cfg(feature = "tui")]
        {
            places.push(plan.fingerprint());
        }
        let prefix = format!("{} / ", agent.name());
        for (label, path, finding) in plan.findings() {
            let label = label.strip_prefix(&prefix).unwrap_or(label);
            let has_content = matches!(finding, Finding::Owned);
            owned |= has_content;
            unreadable |= matches!(finding, Finding::Failed(_) | Finding::Kept(OUTSIDE_PROJECT));
            // A registration that the user has customized is also present.
            mcp |= label.contains("MCP")
                && match finding {
                    // Some entries cover more than the server, so their
                    // content alone does not prove a registration.
                    Finding::Owned => label == MCP_LABEL || path.is_some_and(holds_server),
                    Finding::Kept(reason) => [USER_APPROVALS, USER_TRUST].contains(&reason),
                    Finding::Clear | Finding::Failed(_) => false,
                };
            if let Finding::Kept(reason) | Finding::Failed(reason) = finding {
                let place = path.map_or_else(String::new, |path| format!(" ({})", path.display()));
                let outcome = if [USER_APPROVALS, USER_TRUST].contains(&reason) {
                    ". A removal keeps this entry"
                } else {
                    ""
                };
                notes.push(format!("{label}{place}: {reason}{outcome}"));
            }
            if let Some(path) = path {
                notes.extend(link_note(path, base));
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
        for path in agent.install_paths(context) {
            #[cfg(feature = "tui")]
            places.push(agents::uninstall::place_fingerprint(&path));
            if !files.iter().any(|file| Path::new(&file.path) == path) {
                install_notes.extend(link_note(&path, base));
                files.push(ManagedFile {
                    label: INSTALL_ONLY_LABEL.to_owned(),
                    path: path.display().to_string(),
                    has_tokensave_content: None,
                });
            }
        }
    }
    if !local && id == "claude" {
        if let Ok(directory) = std::env::current_dir() {
            let files = claude_project_files(&directory);
            #[cfg(feature = "tui")]
            places.extend(
                files
                    .iter()
                    .map(|path| agents::uninstall::place_fingerprint(path)),
            );
            install_notes.extend(claude_project_notes(&directory, &files));
        }
    }
    let state = if !supported {
        State::Unsupported
    } else if mcp || registered.iter().any(|known| known == id) {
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
        #[cfg(feature = "tui")]
        fingerprint: fingerprint(&places, &[&notes, &install_notes]),
        files,
        notes,
        install_notes,
    }
}

#[cfg(feature = "tui")]
fn fingerprint(places: &[[u8; 32]], notes: &[&[String]]) -> [u8; 32] {
    use sha2::{Digest as _, Sha256};

    let mut hash = Sha256::new();
    for place in places {
        hash.update(place);
    }
    for note in notes.iter().copied().flatten() {
        hash.update((note.len() as u64).to_le_bytes());
        hash.update(note);
    }
    hash.finalize().into()
}

/// Whether a JSON configuration registers `TokenSave` as an MCP server.
fn holds_server(path: &Path) -> bool {
    let mut config = agents::load_jsonc_file(path);
    [&["mcpServers"][..], &["mcp"], &["mcp", "servers"]]
        .iter()
        .any(|keys| agents::uninstall::remove_mcp(&mut config, keys))
}

/// Name the real file when a link leads out of its usual place, because
/// installers write through links.
fn link_note(path: &Path, base: &Path) -> Option<String> {
    let expected = match path.strip_prefix(base) {
        Ok(rest) => Some(base.canonicalize().ok()?.join(rest)),
        // An environment variable placed the configuration elsewhere.
        Err(_) if path.ancestors().any(Path::is_symlink) => None,
        Err(_) => return None,
    };
    let target = match agents::resolve_symlink_target(path) {
        Ok(target) => target,
        Err(error) => return Some(error),
    };
    // The file may not exist yet, so resolve its nearest existing directory.
    let actual = target.ancestors().find_map(|ancestor| {
        let rest = target.strip_prefix(ancestor).ok()?;
        let mut actual = ancestor.canonicalize().ok()?;
        actual.extend(rest);
        Some(actual)
    })?;
    (Some(&actual) != expected.as_ref()).then(|| {
        format!(
            "{} leads to {}. Changes are written there.",
            path.display(),
            actual.display()
        )
    })
}

/// The configuration of the current directory that a global Claude Code install
/// cleans up, which no global path mentions.
fn claude_project_files(directory: &Path) -> [PathBuf; 2] {
    [
        directory.join(".mcp.json"),
        directory.join(".claude").join("settings.local.json"),
    ]
}

fn claude_project_notes(directory: &Path, files: &[PathBuf]) -> Vec<String> {
    files
    .iter()
    .filter(|path| {
        let config = agents::load_jsonc_file(path);
        config.pointer("/mcpServers/tokensave").is_some()
            || config["enabledMcpjsonServers"]
                .as_array()
                .is_some_and(|servers| servers.iter().any(|name| name == "tokensave"))
    })
    .flat_map(|path| {
        let note = format!(
            "A global install also removes TokenSave from {}, and deletes the file if nothing else is left.",
            path.display()
        );
        std::iter::once(note).chain(link_note(path, directory))
    })
    .collect()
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
    use std::fs::File;
    use std::io::{Read as _, Seek as _, SeekFrom};
    use std::path::Path;
    use std::process::{ExitStatus, Stdio};
    use std::sync::Arc;
    use std::time::Duration;

    use tokensave_tui::{
        InstallAction, InstallAgent, InstallChange, InstallFile, InstallInventory, InstallOutcome,
        InstallResult, InstallState,
    };
    use tokio::process::Command;
    use tokio::sync::Mutex;

    use super::{collect, collect_current, State};
    use crate::agents::{self, InstallScope};
    use crate::errors::Result;

    mod constants {
        use std::time::Duration;

        pub(super) const AGENT_TIMEOUT: Duration = Duration::from_secs(120);
        pub(super) const MAX_OUTPUT_LINES: usize = 40;
        pub(super) const STILL_RUNNING: &str =
            "An earlier change is still running. Try again when it has finished.";
        /// The end of each output stream that is shown.
        pub(super) const MAX_OUTPUT_BYTES: u64 = 16 * 1024;
    }

    pub(crate) fn inventory(local: bool) -> Result<InstallInventory> {
        let report = collect_current(local)?;
        Ok(InstallInventory {
            project: report.project_path,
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
                    install_notes: agent.install_notes,
                    fingerprint: agent.fingerprint,
                })
                .collect(),
        })
    }

    /// Apply the reviewed changes in order, one agent at a time. `project`
    /// selects the project scope; `None` is the global scope. `running` stays
    /// locked while a command runs, so that a later batch cannot overlap it.
    ///
    /// Each change runs the existing command in a child process with captured
    /// output, so installers cannot draw over the terminal view and a failure
    /// stays with its agent.
    ///
    /// Nothing starts if an agent's files changed after the review.
    pub(crate) async fn apply(
        executable: &Path,
        project: Option<&Path>,
        changes: Vec<InstallChange>,
        running: &Arc<Mutex<()>>,
    ) -> Vec<InstallResult> {
        let scope = project.map_or(InstallScope::Global, |project| InstallScope::Local {
            project_path: project.to_owned(),
        });
        // An earlier installer could still write after the check below.
        if running.try_lock().is_err() {
            return refuse(changes, |_| constants::STILL_RUNNING);
        }
        let reviewed = changes.clone();
        let check = tokio::task::spawn_blocking(move || {
            agents::home_dir().map(|home| changed_since_review(&home, &scope, &reviewed))
        });
        match check.await {
            Ok(Some(changed)) if changed.is_empty() => {}
            Ok(Some(changed)) => {
                return refuse(changes, |change| {
                    if changed.contains(&change.id) {
                        "Its files changed after the review. Review the changes again."
                    } else {
                        "Nothing was applied, because another agent's files changed."
                    }
                });
            }
            Ok(None) | Err(_) => {
                return refuse(changes, |_| "The current state could not be checked.");
            }
        }
        apply_with_timeout(
            executable,
            project,
            changes,
            running,
            constants::AGENT_TIMEOUT,
        )
        .await
    }

    /// The agents whose inventory differs from the reviewed one.
    fn changed_since_review(
        home: &Path,
        scope: &InstallScope,
        changes: &[InstallChange],
    ) -> Vec<String> {
        let current = collect(home, scope).agents;
        changes
            .iter()
            .filter(|change| {
                !current
                    .iter()
                    .any(|agent| agent.id == change.id && agent.fingerprint == change.fingerprint)
            })
            .map(|change| change.id.clone())
            .collect()
    }

    fn refuse(
        changes: Vec<InstallChange>,
        reason: impl Fn(&InstallChange) -> &'static str,
    ) -> Vec<InstallResult> {
        changes
            .into_iter()
            .map(|change| InstallResult {
                output: vec![reason(&change).to_owned()],
                outcome: InstallOutcome::NotStarted,
                change,
            })
            .collect()
    }

    async fn apply_with_timeout(
        executable: &Path,
        project: Option<&Path>,
        changes: Vec<InstallChange>,
        running: &Arc<Mutex<()>>,
        timeout: Duration,
    ) -> Vec<InstallResult> {
        let mut results = Vec::with_capacity(changes.len());
        let mut blocked = false;
        for change in changes {
            let (outcome, output) = if blocked {
                (InstallOutcome::NotStarted, Vec::new())
            } else {
                run(executable, project, &change, running, timeout).await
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

    /// The exit status and the end of both output streams.
    ///
    /// The command writes to unnamed temporary files, not to pipes. A command
    /// that outlives the terminal view must not fail halfway through its
    /// changes because nothing reads its messages any more.
    async fn capture(mut command: Command) -> std::io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
        let (stdout, stderr) = (tempfile::tempfile()?, tempfile::tempfile()?);
        let status = command
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
            .spawn()?
            .wait()
            .await?;
        Ok((status, read_end(stdout)?, read_end(stderr)?))
    }

    fn read_end(mut file: File) -> std::io::Result<Vec<u8>> {
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(
            length.saturating_sub(constants::MAX_OUTPUT_BYTES),
        ))?;
        let mut end = Vec::new();
        file.take(constants::MAX_OUTPUT_BYTES)
            .read_to_end(&mut end)?;
        Ok(end)
    }

    async fn run(
        executable: &Path,
        project: Option<&Path>,
        change: &InstallChange,
        running: &Arc<Mutex<()>>,
        timeout: Duration,
    ) -> (InstallOutcome, Vec<String>) {
        let Ok(guard) = Arc::clone(running).try_lock_owned() else {
            return (
                InstallOutcome::NotStarted,
                vec![constants::STILL_RUNNING.to_owned()],
            );
        };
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
        // Closing the terminal signals its foreground process group.
        #[cfg(unix)]
        command.process_group(0);
        // The task holds the guard until the command ends, even past the limit.
        let task = tokio::spawn(async move {
            let output = capture(command).await;
            drop(guard);
            output
        });
        let finished = match tokio::time::timeout(timeout, task).await {
            Err(_) => return (InstallOutcome::StillRunning, Vec::new()),
            Ok(Ok(output)) => output,
            Ok(Err(error)) => Err(std::io::Error::other(error)),
        };
        match finished {
            Err(error) => (
                InstallOutcome::Failed,
                vec![format!("could not start the command: {error}")],
            ),
            Ok((status, stdout, stderr)) => {
                let outcome = if status.success() {
                    InstallOutcome::Applied
                } else {
                    InstallOutcome::Failed
                };
                let mut lines = plain_lines(&stderr);
                lines.extend(plain_lines(&stdout));
                if outcome == InstallOutcome::Failed && lines.is_empty() {
                    lines.push(format!("the command ended with {status}"));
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
        use super::super::{claude_project_files, claude_project_notes};
        use super::*;

        #[test]
        fn only_the_end_of_the_output_is_kept() {
            use std::io::Write as _;

            let mut file = tempfile::tempfile().unwrap();
            file.write_all(&vec![b'a'; 100_000]).unwrap();
            file.write_all(b"the last words").unwrap();
            let kept = read_end(file).unwrap();
            assert_eq!(kept.len() as u64, constants::MAX_OUTPUT_BYTES);
            assert!(kept.ends_with(b"the last words"));
        }

        #[test]
        fn a_review_is_refused_after_its_files_changed() {
            let directory = tempfile::tempdir().unwrap();
            let home = directory.path().join("home");
            let project = directory.path().join("project");
            let config = project.join(".cursor").join("mcp.json");
            std::fs::create_dir(&home).unwrap();
            std::fs::create_dir_all(config.parent().unwrap()).unwrap();
            let scope = InstallScope::Local {
                project_path: project,
            };
            let reviewed = || {
                collect(&home, &scope)
                    .agents
                    .into_iter()
                    .filter(|agent| ["cursor", "claude"].contains(&agent.id))
                    .map(|agent| InstallChange {
                        id: agent.id.to_owned(),
                        name: agent.name.to_owned(),
                        action: InstallAction::Remove,
                        fingerprint: agent.fingerprint,
                    })
                    .collect::<Vec<_>>()
            };
            let changes = reviewed();
            assert_eq!(changes.len(), 2);
            assert!(changed_since_review(&home, &scope, &changes).is_empty());
            let server = |other: &str| {
                format!(
                    r#"{{"mcpServers":{{"tokensave":{{"command":"tokensave","args":["serve"]}}{other}}}}}"#
                )
            };
            std::fs::write(&config, server("")).unwrap();
            assert_eq!(changed_since_review(&home, &scope, &changes), ["cursor"]);
            // Other content of a file that a removal rewrites also counts.
            let changes = reviewed();
            std::fs::write(&config, server(r#","other":{"command":"x"}"#)).unwrap();
            assert_eq!(changed_since_review(&home, &scope, &changes), ["cursor"]);
        }

        #[test]
        fn agents_that_share_a_project_registration_report_the_same_file() {
            let directory = tempfile::tempdir().unwrap();
            let project_path = directory.path().join("project");
            std::fs::create_dir_all(&project_path).unwrap();
            let registration = project_path.join(".mcp.json");
            std::fs::write(
                &registration,
                r#"{"mcpServers":{"tokensave":{"command":"tokensave","args":["serve"]}}}"#,
            )
            .unwrap();
            let scope = InstallScope::Local { project_path };
            let agents = collect(&directory.path().join("home"), &scope).agents;
            // The review compares these paths to warn before a removal.
            for id in ["claude", "plank"] {
                let agent = agents.iter().find(|agent| agent.id == id).unwrap();
                assert!(
                    agent.files.iter().any(|file| {
                        Path::new(&file.path) == registration
                            && file.has_tokensave_content == Some(true)
                    }),
                    "{id}"
                );
            }
        }

        #[test]
        fn only_the_owner_of_shared_project_rules_reports_their_content() {
            let directory = tempfile::tempdir().unwrap();
            let project_path = directory.path().join("project");
            std::fs::create_dir_all(&project_path).unwrap();
            let rules = project_path.join("AGENTS.md");
            crate::agents::rules::write_rules_block(&rules, "pi", "Use TokenSave.").unwrap();
            let scope = InstallScope::Local { project_path };
            let agents = collect(&directory.path().join("home"), &scope).agents;
            // The review of an install compares the paths and names the owner.
            for (id, owns) in [("pi", true), ("droid", false), ("opencode", false)] {
                let agent = agents.iter().find(|agent| agent.id == id).unwrap();
                let file = agent
                    .files
                    .iter()
                    .find(|file| Path::new(&file.path) == rules)
                    .unwrap();
                assert_eq!(file.has_tokensave_content, Some(owns), "{id}");
            }
        }

        #[cfg(unix)]
        #[test]
        fn a_review_is_refused_after_a_link_changed_its_target() {
            use std::os::unix::fs::symlink;

            let directory = tempfile::tempdir().unwrap();
            let home = directory.path().join("home");
            let changes = |id| {
                let agents = collect(&home, &InstallScope::Global).agents;
                let agent = agents.into_iter().find(|agent| agent.id == id);
                agent
                    .map(|agent| InstallChange {
                        id: agent.id.to_owned(),
                        name: agent.name.to_owned(),
                        action: InstallAction::Install,
                        fingerprint: agent.fingerprint,
                    })
                    .into_iter()
                    .collect::<Vec<_>>()
            };
            let changed = |reviewed: &[InstallChange]| {
                changed_since_review(&home, &InstallScope::Global, reviewed)
            };
            // A removal has nothing to do in the last two files.
            for (id, settings) in [
                ("claude", home.join(".claude").join("settings.json")),
                ("kiro", home.join(".kiro").join("settings").join("cli.json")),
                (
                    "antigravity",
                    home.join(".gemini")
                        .join("antigravity-cli")
                        .join("settings.json"),
                ),
            ] {
                std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
                // The fixture cannot stand in for a directory outside its home.
                if id == "claude" && std::env::var_os("CLAUDE_CONFIG_DIR").is_some() {
                    continue;
                }
                // One target exists and one does not.
                for (first, second) in [("one", "two"), ("two", "three")] {
                    std::fs::write(home.join("one"), "{}").unwrap();
                    let _ = std::fs::remove_file(&settings);
                    symlink(home.join(first), &settings).unwrap();
                    let reviewed = changes(id);
                    assert!(changed(&reviewed).is_empty());
                    let agents = collect(&home, &InstallScope::Global).agents;
                    let agent = agents.iter().find(|agent| agent.id == id).unwrap();
                    let notes = [agent.notes.join(" "), agent.install_notes.join(" ")].join(" ");
                    let named = format!("{} leads to", settings.display());
                    assert!(notes.contains(&named), "{id}: {notes}");
                    std::fs::remove_file(&settings).unwrap();
                    symlink(home.join(second), &settings).unwrap();
                    assert_eq!(changed(&reviewed), [id], "{first} to {second}");
                }
                std::fs::remove_file(&settings).unwrap();
                std::fs::write(&settings, "{}").unwrap();
                let reviewed = changes(id);
                std::fs::write(&settings, r#"{"theme":"dark"}"#).unwrap();
                assert_eq!(changed(&reviewed), [id]);
            }
        }

        #[cfg(unix)]
        #[test]
        fn a_link_outside_the_home_directory_is_named() {
            let directory = tempfile::tempdir().unwrap();
            let base = directory.path().canonicalize().unwrap();
            let (home, shared) = (base.join("home"), base.join("shared"));
            std::fs::create_dir(&home).unwrap();
            std::fs::create_dir(&shared).unwrap();
            let config = base.join("claude");
            let path = config.join("settings.json");
            assert_eq!(super::super::link_note(&path, &home), None);
            std::os::unix::fs::symlink(&shared, &config).unwrap();
            let note = super::super::link_note(&path, &home).unwrap();
            let target = shared.join("settings.json");
            assert!(note.contains(target.to_str().unwrap()), "{note}");
        }

        #[tokio::test]
        async fn nothing_is_checked_while_an_earlier_change_runs() {
            let running: Arc<Mutex<()>> = Arc::default();
            let _guard = Arc::clone(&running).lock_owned().await;
            let change = InstallChange {
                id: "demo".to_owned(),
                name: "Demo".to_owned(),
                action: InstallAction::Install,
                fingerprint: [0; 32],
            };
            let results = apply(Path::new("unused"), None, vec![change], &running).await;
            assert_eq!(results[0].outcome, InstallOutcome::NotStarted);
            assert_eq!(results[0].output, [constants::STILL_RUNNING]);
        }

        #[test]
        fn a_project_file_that_an_install_deletes_changes_its_fingerprint() {
            let directory = tempfile::tempdir().unwrap();
            let files = claude_project_files(directory.path());
            let state = || {
                let places = files
                    .each_ref()
                    .map(|path| agents::uninstall::place_fingerprint(path));
                crate::install_report::fingerprint(
                    &places,
                    &[&claude_project_notes(directory.path(), &files)],
                )
            };
            let absent = state();
            let server = r#"{"mcpServers":{"tokensave":{"command":"tokensave"}}}"#;
            std::fs::write(&files[0], server).unwrap();
            let present = state();
            assert_ne!(present, absent);
            std::fs::write(&files[0], server.replace("}}}", "},\"other\":{}}}")).unwrap();
            assert_ne!(state(), present);
        }

        #[cfg(unix)]
        #[test]
        fn a_command_left_running_finishes_after_the_view_has_gone() {
            use std::os::unix::fs::PermissionsExt as _;

            let directory = tempfile::tempdir().unwrap();
            let program = directory.path().join("fake-tokensave");
            std::fs::write(
                &program,
                "#!/bin/sh\nsleep 1\necho progress >&2 || exit 1\necho finished > done\n",
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let results = runtime.block_on(apply_with_timeout(
                &program,
                Some(directory.path()),
                vec![InstallChange {
                    id: "demo".to_owned(),
                    name: "Demo".to_owned(),
                    action: InstallAction::Install,
                    fingerprint: [0; 32],
                }],
                &Arc::default(),
                Duration::from_millis(100),
            ));
            assert_eq!(results[0].outcome, InstallOutcome::StillRunning);
            drop(runtime);
            let done = directory.path().join("done");
            for _ in 0..100 {
                if done.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("the command did not finish");
        }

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
                fingerprint: [0; 32],
            };
            let running = Arc::default();
            let results = apply_with_timeout(
                &program,
                Some(&project),
                vec![
                    change("broken", InstallAction::Install),
                    change("fine", InstallAction::Remove),
                    change("stuck", InstallAction::Reinstall),
                    change("later", InstallAction::Install),
                ],
                &running,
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

            let next = || vec![change("fine", InstallAction::Install)];
            let limit = Duration::from_secs(1);
            let overlapping =
                apply_with_timeout(&program, Some(&project), next(), &running, limit).await;
            assert_eq!(overlapping[0].outcome, InstallOutcome::NotStarted);
            drop(running.lock().await);
            let afterwards =
                apply_with_timeout(&program, Some(&project), next(), &running, limit).await;
            assert_eq!(afterwards[0].outcome, InstallOutcome::Applied);
        }
    }
}
