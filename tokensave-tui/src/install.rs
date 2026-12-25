//! Choose agent integrations, review every change, and apply after confirmation.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

use constants::{BACKUP_NOTICE, NOTE_PREFIX, RULES_LABEL};

mod constants {
    pub(super) const DETAIL_PANEL_WIDTH: u16 = 92;
    /// A heading, two lines of the review and the controls.
    pub(super) const REVIEW_HEIGHT: u16 = 4;
    /// The shortest controls that name both answers.
    pub(super) const REVIEW_WIDTH: u16 = 17;
    pub(super) const NOTE_PREFIX: &str = "  Note: ";
    /// The label that the CLI gives to a file with agent rules.
    pub(super) const RULES_LABEL: &str = "Agent rules";
    pub(super) const BACKUP_NOTICE: &str = "  The previous content of a file can be saved next to it as FILE.bak, replacing an older backup.";
}

pub(crate) const SHORTCUTS: &[&str] = &[
    "Up / Down  Select an agent or scroll",
    "Home / End  First or last agent",
    "Space  Mark an install, reinstall, or removal",
    "G  Switch global and project scope and clear marks",
    "D  Show the selected agent's files and notes",
    "Enter  Review the marked changes",
    "Y  Apply the changes in the review",
    "Esc  Return to the list",
    "R  Reload and clear marks",
];

/// Whether TokenSave is set up for an agent in the current scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallState {
    Installed,
    Partial,
    /// A managed file could not be inspected.
    Unknown,
    NotInstalled,
    /// The agent has no project-scoped configuration.
    Unsupported,
}

impl InstallState {
    fn label(self) -> &'static str {
        match self {
            Self::Installed => "Installed",
            Self::Partial => "Partial",
            Self::Unknown => "Could not check",
            Self::NotInstalled => "Not installed",
            Self::Unsupported => "Global only",
        }
    }
}

/// A file that an integration manages in the current scope.
pub struct InstallFile {
    pub label: String,
    pub path: String,
    /// `None` when the agent's notes explain why this is not known.
    pub has_tokensave_content: Option<bool>,
}

/// One supported agent and its integration in the current scope.
pub struct InstallAgent {
    pub id: String,
    pub name: String,
    pub detected: bool,
    pub state: InstallState,
    pub files: Vec<InstallFile>,
    pub notes: Vec<String>,
    /// What an install changes besides `files`.
    pub install_notes: Vec<String>,
    /// Identifies what was inspected. Copied into the reviewed changes.
    pub fingerprint: [u8; 32],
}

/// Every supported agent in one scope. A project selects the project scope.
pub struct InstallInventory {
    pub project: Option<PathBuf>,
    pub executable: Option<String>,
    pub agents: Vec<InstallAgent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallAction {
    Install,
    Reinstall,
    Remove,
}

impl InstallAction {
    fn label(self) -> &'static str {
        match self {
            Self::Install => "Install",
            Self::Reinstall => "Reinstall",
            Self::Remove => "Remove",
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Install => "[+]",
            Self::Reinstall => "[r]",
            Self::Remove => "[-]",
        }
    }
}

/// One reviewed change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallChange {
    pub id: String,
    pub name: String,
    pub action: InstallAction,
    /// The agent's state in the review. The host refuses a different one.
    pub fingerprint: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Applied,
    Failed,
    /// The command exceeded its time limit and was left to finish.
    StillRunning,
    NotStarted,
}

/// What happened to one reviewed change, with the installer's messages.
pub struct InstallResult {
    pub change: InstallChange,
    pub outcome: InstallOutcome,
    pub output: Vec<String>,
}

/// A read-only inventory, or changes the user confirmed.
pub enum InstallRequest<'a> {
    Inventory {
        local: bool,
    },
    Apply {
        /// The reviewed project, or `None` for the global scope.
        project: Option<&'a Path>,
        changes: &'a [InstallChange],
    },
}

pub enum InstallUpdate {
    Inventory(InstallInventory),
    Applied(Vec<InstallResult>),
}

enum Step {
    Loading,
    Browsing,
    Detail(u16),
    /// The changes are fixed here, so what is applied is what was shown.
    Confirming {
        project: Option<PathBuf>,
        changes: Vec<InstallChange>,
        lines: Vec<String>,
        offset: u16,
        /// Whether the last frame accepted an answer.
        shown: bool,
        /// Whether the scope and every action, or the end, have been visible.
        read: bool,
        /// The width that `offset` counts wrapped rows for.
        width: u16,
    },
    /// The marked changes would undo each other.
    Conflict {
        lines: Vec<String>,
        offset: u16,
    },
    Applying {
        project: Option<PathBuf>,
        changes: Vec<InstallChange>,
    },
    Results {
        results: Vec<InstallResult>,
        offset: u16,
    },
}

pub(crate) struct InstallView {
    local: bool,
    step: Step,
    inventory: Option<InstallInventory>,
    marks: Vec<Option<InstallAction>>,
    cursor: usize,
    error: Option<String>,
}

impl InstallView {
    pub(crate) fn new(local: bool) -> Self {
        Self {
            local,
            step: Step::Loading,
            inventory: None,
            marks: Vec::new(),
            cursor: 0,
            error: None,
        }
    }

    /// Whether the review or a running change must receive every key.
    pub(crate) fn is_modal(&self) -> bool {
        matches!(self.step, Step::Confirming { .. } | Step::Applying { .. })
    }

    pub(crate) fn is_applying(&self) -> bool {
        matches!(self.step, Step::Applying { .. })
    }

    pub(crate) fn poll(
        &mut self,
        load: impl FnOnce(InstallRequest<'_>) -> Option<Result<InstallUpdate, String>>,
    ) -> bool {
        let request = match &self.step {
            Step::Loading => InstallRequest::Inventory { local: self.local },
            Step::Applying { project, changes } => InstallRequest::Apply {
                project: project.as_deref(),
                changes,
            },
            _ => return false,
        };
        let Some(update) = load(request) else {
            return false;
        };
        match update {
            Ok(InstallUpdate::Inventory(inventory)) => {
                self.marks = vec![None; inventory.agents.len()];
                self.cursor = self.cursor.min(inventory.agents.len().saturating_sub(1));
                self.inventory = Some(inventory);
                self.step = Step::Browsing;
            }
            Ok(InstallUpdate::Applied(results)) => {
                self.step = Step::Results { results, offset: 0 };
            }
            Err(error) => {
                self.error = Some(if self.is_applying() {
                    format!("{error}\nSome changes may have been applied. Reload to check.")
                } else {
                    error
                });
                self.inventory = None;
                self.step = Step::Browsing;
            }
        }
        true
    }

    fn reload(&mut self) {
        self.step = Step::Loading;
        self.inventory = None;
        self.marks.clear();
        self.error = None;
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if let Step::Confirming { offset, shown, .. } = &mut self.step {
            let plain = !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
            match key.code {
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                KeyCode::Char('y' | 'Y') if plain && *shown && key.kind == KeyEventKind::Press => {
                    if let Step::Confirming {
                        project, changes, ..
                    } = std::mem::replace(&mut self.step, Step::Browsing)
                    {
                        self.step = Step::Applying { project, changes };
                    }
                }
                _ => self.step = Step::Browsing,
            }
            return true;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match &mut self.step {
            Step::Loading | Step::Applying { .. } | Step::Confirming { .. } => return false,
            Step::Detail(offset) => match key.code {
                KeyCode::Esc | KeyCode::Char('d' | 'D') => self.step = Step::Browsing,
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                _ => return false,
            },
            Step::Conflict { offset, .. } => match key.code {
                KeyCode::Esc | KeyCode::Enter => self.step = Step::Browsing,
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                _ => return false,
            },
            Step::Results { offset, .. } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('r' | 'R') => self.reload(),
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                _ => return false,
            },
            Step::Browsing => return self.browse(key),
        }
        true
    }

    fn browse(&mut self, key: KeyEvent) -> bool {
        let last = self.marks.len().saturating_sub(1);
        match key.code {
            KeyCode::Char('r' | 'R') => self.reload(),
            KeyCode::Char('g' | 'G') if key.kind == KeyEventKind::Press => {
                self.local = !self.local;
                self.reload();
            }
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = last,
            KeyCode::Char('d' | 'D') if self.selected().is_some() => self.step = Step::Detail(0),
            KeyCode::Char(' ') if key.kind == KeyEventKind::Press => {
                let Some(state) = self.selected().map(|agent| agent.state) else {
                    return false;
                };
                let Some(mark) = self.marks.get_mut(self.cursor) else {
                    return false;
                };
                *mark = next_mark(state, *mark);
            }
            KeyCode::Enter => return self.review(),
            _ => return false,
        }
        true
    }

    fn selected(&self) -> Option<&InstallAgent> {
        self.inventory.as_ref()?.agents.get(self.cursor)
    }

    fn review(&mut self) -> bool {
        let Some(inventory) = &self.inventory else {
            return false;
        };
        let marked: Vec<_> = inventory
            .agents
            .iter()
            .zip(&self.marks)
            .filter_map(|(agent, mark)| mark.map(|action| (agent, action)))
            .collect();
        if marked.is_empty() {
            return false;
        }
        let lines = conflict_lines(&marked);
        if !lines.is_empty() {
            self.step = Step::Conflict { lines, offset: 0 };
            return true;
        }
        self.step = Step::Confirming {
            project: inventory.project.clone(),
            lines: review_lines(inventory, &marked),
            changes: marked
                .iter()
                .map(|(agent, action)| InstallChange {
                    id: agent.id.clone(),
                    name: agent.name.clone(),
                    action: *action,
                    fingerprint: agent.fingerprint,
                })
                .collect(),
            offset: 0,
            shown: false,
            read: false,
            width: 0,
        };
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [title, body, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 2)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let wide = area.width >= constants::DETAIL_PANEL_WIDTH;
        let mut heading = Line::raw("");
        let mut controls = "";
        match &mut self.step {
            Step::Loading => {
                frame.render_widget(Paragraph::new("Checking agent integrations..."), body);
            }
            Step::Applying { changes, .. } => {
                let text = format!(
                    "Applying {} reviewed changes, one agent at a time...",
                    changes.len()
                );
                frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), body);
            }
            Step::Confirming {
                shown,
                read,
                offset,
                ..
            } if area.height < constants::REVIEW_HEIGHT || area.width < constants::REVIEW_WIDTH => {
                *shown = false;
                // Keys pressed while nothing is shown do not count as reading.
                if !*read {
                    *offset = 0;
                }
                frame.render_widget(Paragraph::new("Enlarge the terminal to review"), body);
            }
            Step::Confirming {
                changes,
                lines,
                offset,
                shown,
                read,
                width,
                ..
            } => {
                // Wrapped again, the same offset can skip rows not yet shown.
                if *width != body.width {
                    *width = body.width;
                    if !*read {
                        *offset = 0;
                    }
                }
                heading = Line::styled(
                    format!("Apply these {} changes?", changes.len()),
                    theme.warning(),
                );
                let text: Vec<_> = lines.iter().map(|line| Line::raw(line.as_str())).collect();
                let rows = |lines: &[Line<'_>]| {
                    Paragraph::new(lines.to_vec())
                        .wrap(Wrap { trim: false })
                        .line_count(body.width)
                };
                let height = usize::from(body.height);
                // The scope, one line for each change, then the backup warning.
                let installing = changes
                    .iter()
                    .any(|change| change.action != InstallAction::Remove);
                let summary = rows(&text[..=changes.len() + usize::from(installing)]);
                let total = rows(&text);
                *offset = scroll_text(frame, body, text, *offset);
                // Notes name effects that the summary does not, so with notes
                // the summary alone is not enough.
                let noted = lines.iter().any(|line| line.starts_with(NOTE_PREFIX));
                *read |= (summary <= height && !noted) || usize::from(*offset) + height >= total;
                *shown = *read;
                controls = match (*read, area.width) {
                    (true, 58..) => "Y Apply  Up/Down Scroll  Any other key cancels",
                    (true, 26..) => "Y Apply  Other keys cancel",
                    (true, _) => "Y Apply  N Cancel",
                    (false, 31..) => "Down Read on  Other keys cancel",
                    (false, _) => "Down On  N Cancel",
                };
            }
            Step::Conflict { lines, offset } => {
                heading = Line::styled("These changes conflict", theme.warning());
                controls = "Esc Back  Up/Down Scroll";
                let text = lines.iter().map(|line| Line::raw(line.as_str())).collect();
                *offset = scroll_text(frame, body, text, *offset);
            }
            Step::Results { results, offset } => {
                let applied = results
                    .iter()
                    .filter(|result| result.outcome == InstallOutcome::Applied)
                    .count();
                let style = if applied == results.len() {
                    theme.success()
                } else {
                    theme.error()
                };
                heading = Line::styled(format!("Applied {applied} of {}", results.len()), style);
                controls = "Enter Back  Up/Down Scroll";
                *offset = scroll_text(frame, body, result_lines(results, theme), *offset);
            }
            Step::Browsing | Step::Detail(_) => {
                if let Some(error) = &self.error {
                    let mut lines = vec![Line::styled(
                        "Agent integrations unavailable",
                        theme.warning(),
                    )];
                    lines.extend(error.lines().map(Line::raw));
                    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), body);
                    controls = "R Reload  G Scope";
                } else if let Some(inventory) = &self.inventory {
                    let marked = self.marks.iter().flatten().count();
                    let scope = inventory.project.as_ref().map_or_else(
                        || "Global".to_owned(),
                        |path| format!("Project {}", path.display()),
                    );
                    heading = Line::raw(format!("{marked} marked | Scope: {scope}"));
                    let agent = inventory.agents.get(self.cursor);
                    if let Step::Detail(offset) = &mut self.step {
                        controls = "Up/Down Scroll  Esc Back";
                        if let Some(agent) = agent {
                            let lines = detail_lines(agent, theme);
                            *offset = scroll_text(frame, body, lines, *offset);
                        }
                    } else {
                        controls = if area.width >= 58 {
                            "Space Mark  Enter Review  G Scope  D Details  R Reload"
                        } else {
                            "Space Mark  Enter Review  G Scope"
                        };
                        let [list, _, detail] = Layout::horizontal([
                            Constraint::Fill(1),
                            Constraint::Length(if wide { 2 } else { 0 }),
                            Constraint::Fill(u16::from(wide)),
                        ])
                        .areas(body);
                        render_list(frame, list, inventory, &self.marks, self.cursor, theme);
                        if wide && let Some(agent) = agent {
                            frame.render_widget(
                                Paragraph::new(detail_lines(agent, theme))
                                    .wrap(Wrap { trim: false }),
                                detail,
                            );
                        }
                    }
                }
            }
        }
        frame.render_widget(Paragraph::new(heading), title);
        frame.render_widget(Paragraph::new(controls), footer);
    }
}

/// The change after `mark` for an agent in `state`, ending with no change.
fn next_mark(state: InstallState, mark: Option<InstallAction>) -> Option<InstallAction> {
    use InstallAction::{Install, Reinstall, Remove};
    let choices: &[InstallAction] = match state {
        InstallState::Installed => &[Reinstall, Remove],
        InstallState::Partial | InstallState::Unknown => &[Install, Remove],
        InstallState::NotInstalled => &[Install],
        InstallState::Unsupported => &[],
    };
    match mark {
        None => choices.first(),
        Some(current) => choices.iter().skip_while(|item| **item != current).nth(1),
    }
    .copied()
}

fn render_list(
    frame: &mut Frame<'_>,
    area: Rect,
    inventory: &InstallInventory,
    marks: &[Option<InstallAction>],
    cursor: usize,
    theme: Theme,
) {
    let height = usize::from(area.height);
    let first = cursor.saturating_sub(height.saturating_sub(1));
    let lines: Vec<_> = inventory
        .agents
        .iter()
        .zip(marks)
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(index, (agent, mark))| {
            let mark = match (mark, agent.state) {
                (Some(action), _) => action.mark(),
                (None, InstallState::Unsupported) => "   ",
                (None, _) => "[ ]",
            };
            let status = match (agent.detected, agent.state) {
                (true, state) => state.label().to_owned(),
                (false, InstallState::NotInstalled) => "Not detected".to_owned(),
                (false, state) => format!("{} | Not detected", state.label()),
            };
            let pointer = if index == cursor { ">" } else { " " };
            let text = format!("{pointer} {mark} {}  {status}", agent.name);
            if index == cursor {
                Line::styled(text, theme.selected())
            } else {
                Line::raw(text)
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn detail_lines(agent: &InstallAgent, theme: Theme) -> Vec<Line<'_>> {
    let mut lines = vec![
        Line::styled(agent.name.as_str(), theme.accent()),
        Line::raw(format!("State: {}", agent.state.label())),
        Line::raw(if agent.detected {
            "Agent detected on this machine"
        } else {
            "Agent not detected on this machine"
        }),
    ];
    if agent.state == InstallState::Unsupported {
        lines.push(Line::raw(
            "This agent has no project-scoped configuration. Press G for the global scope.",
        ));
        return lines;
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled("Managed files", theme.accent()));
    if agent.files.is_empty() {
        lines.push(Line::raw("Not reported by this integration"));
    }
    for file in &agent.files {
        let content = match file.has_tokensave_content {
            Some(true) => "has TokenSave content",
            Some(false) => "no TokenSave content",
            None => "see notes",
        };
        lines.push(Line::raw(format!("{} ({content})", file.label)));
        lines.push(Line::raw(format!("  {}", file.path)));
    }
    for (heading, notes) in [
        ("Notes", &agent.notes),
        ("When installing", &agent.install_notes),
    ] {
        if !notes.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(heading, theme.accent()));
            lines.extend(notes.iter().map(|note| Line::raw(note.as_str())));
        }
    }
    lines
}

/// The files whose TokenSave content a removal deletes and `other` also has.
fn shared_files<'a>(
    removed: &'a InstallAgent,
    other: &'a InstallAgent,
) -> impl Iterator<Item = &'a str> {
    removed
        .files
        .iter()
        .filter(|file| file.has_tokensave_content == Some(true))
        .filter(|file| other.files.iter().any(|known| known.path == file.path))
        .map(|file| file.path.as_str())
}

/// Installs and removals that write the same file. Their order would decide
/// the result, and a removal could undo an install that was just reported.
fn conflict_lines(marked: &[(&InstallAgent, InstallAction)]) -> Vec<String> {
    let mut lines = Vec::new();
    let removals = marked
        .iter()
        .filter(|(_, action)| *action == InstallAction::Remove);
    for (removed, _) in removals {
        for (agent, action) in marked {
            if *action == InstallAction::Remove {
                continue;
            }
            lines.extend(shared_files(removed, agent).map(|path| {
                format!(
                    "{} is marked for removal and {} for {}, but both use {path}.",
                    removed.name,
                    agent.name,
                    action.label().to_lowercase()
                )
            }));
        }
    }
    if !lines.is_empty() {
        lines.push("Nothing was changed. Apply the removal first, then the install.".to_owned());
    }
    lines
}

/// Other agents that use a file which a change touches.
/// Agents can share a registration, so a change can remove or replace it for
/// all of them. In a shared rules file each agent has its own block.
fn sharing_notes(
    inventory: &InstallInventory,
    marked: &[(&InstallAgent, InstallAction)],
    agent: &InstallAgent,
    removing: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    for other in &inventory.agents {
        let also_marked = marked.iter().any(|(marked, _)| marked.id == other.id);
        // A removal of both is what the user asked for.
        if other.id == agent.id || (removing && also_marked) {
            continue;
        }
        for file in &agent.files {
            let shared = other.files.iter().find(|known| known.path == file.path);
            let Some(shared) = shared else { continue };
            let path = &file.path;
            let owned = shared.has_tokensave_content == Some(true);
            let rules = file.label == RULES_LABEL && shared.label == RULES_LABEL;
            if rules {
                let changes = !removing || file.has_tokensave_content == Some(true);
                if changes && (owned || also_marked) {
                    notes.push(format!(
                        "{} keeps its own rules block in the same file: {path}",
                        other.name
                    ));
                }
            } else if removing {
                if owned && file.has_tokensave_content == Some(true) {
                    notes.push(format!(
                        "{} uses the same file. This can also remove TokenSave from {}: {path}",
                        other.name, other.name
                    ));
                }
            } else if also_marked {
                notes.push(format!(
                    "{} is installed in the same file. The later install can replace the earlier one's content: {path}",
                    other.name
                ));
            } else if owned {
                notes.push(format!(
                    "{} uses the same file. This can replace or remove its TokenSave content: {path}",
                    other.name
                ));
            }
        }
    }
    notes
}

fn review_lines(
    inventory: &InstallInventory,
    marked: &[(&InstallAgent, InstallAction)],
) -> Vec<String> {
    let mut lines = vec![inventory.project.as_ref().map_or_else(
        || "Scope: Global (your user configuration)".to_owned(),
        |path| format!("Scope: Project {}", path.display()),
    )];
    // The renderer relies on these lines following the scope.
    lines.extend(
        marked
            .iter()
            .map(|(agent, action)| format!("{} {} {}", action.mark(), action.label(), agent.name)),
    );
    let installing = marked
        .iter()
        .any(|(_, action)| *action != InstallAction::Remove);
    if installing {
        lines.push("Can replace older FILE.bak backups.".to_owned());
    }
    for (agent, action) in marked {
        lines.push(String::new());
        lines.push(agent.name.clone());
        if !agent.detected && *action != InstallAction::Remove {
            lines.push(format!(
                "{NOTE_PREFIX}This agent was not detected on this machine."
            ));
        }
        let removing = *action == InstallAction::Remove;
        let paths: Vec<_> = agent
            .files
            .iter()
            .filter(|file| !removing || file.has_tokensave_content == Some(true))
            .map(|file| format!("    {} ({})", file.path, file.label))
            .collect();
        lines.push(
            match (removing, paths.is_empty()) {
                (true, false) => "  Removes TokenSave content from:",
                (true, true) => "  No removable content was found in the managed files.",
                (false, false) => "  Can create or update these files, among others:",
                (false, true) => "  The integration does not report its paths.",
            }
            .to_owned(),
        );
        lines.extend(paths);
        let sharing = sharing_notes(inventory, marked, agent, removing);
        let mut notes: Vec<_> = sharing.iter().chain(&agent.notes).collect();
        if !removing {
            lines.push(BACKUP_NOTICE.to_owned());
            notes.extend(&agent.install_notes);
        }
        lines.extend(notes.iter().map(|note| format!("{NOTE_PREFIX}{note}")));
    }
    lines.push(String::new());
    if installing {
        lines.push(inventory.executable.as_ref().map_or_else(
            || "  Note: The tokensave executable was not found, so installs will fail.".to_owned(),
            |path| format!("Registers: {path}, unless an existing registration still works."),
        ));
        lines.push(
            "Tool permissions: the defaults of `tokensave install`. Existing approvals are kept."
                .to_owned(),
        );
        if inventory.project.is_none() {
            lines.push(
                "Installing also stops tracking agents that are no longer on this machine."
                    .to_owned(),
            );
        }
    }
    if inventory.project.is_none() {
        lines.push("Updates TokenSave's own list of installed agents.".to_owned());
    } else {
        lines.push(
            "TokenSave's own settings in your user configuration can also be updated.".to_owned(),
        );
    }
    lines.push("Git hooks are not changed.".to_owned());
    lines
}

fn result_lines(results: &[InstallResult], theme: Theme) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    for result in results {
        let (label, style) = match result.outcome {
            InstallOutcome::Applied => ("Applied", theme.success()),
            InstallOutcome::Failed => ("Failed", theme.error()),
            InstallOutcome::StillRunning => (
                "Still running past the time limit, left to finish",
                theme.warning(),
            ),
            InstallOutcome::NotStarted => ("Not started", theme.warning()),
        };
        lines.push(Line::styled(
            format!(
                "{label}: {} {}",
                result.change.action.label(),
                result.change.name
            ),
            style,
        ));
    }
    // Outcomes come first so that one agent's messages cannot hide another's
    // failure. Failures also come before the messages of applied changes.
    let (applied, unfinished): (Vec<_>, Vec<_>) = results
        .iter()
        .filter(|result| !result.output.is_empty())
        .partition(|result| result.outcome == InstallOutcome::Applied);
    for result in unfinished.into_iter().chain(applied) {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            format!("Messages: {}", result.change.name),
            theme.accent(),
        ));
        lines.extend(
            result
                .output
                .iter()
                .map(|line| Line::raw(format!("  {line}"))),
        );
    }
    lines
}

fn scroll_text(frame: &mut Frame<'_>, area: Rect, lines: Vec<Line<'_>>, offset: u16) -> u16 {
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let last = text
        .line_count(area.width)
        .saturating_sub(usize::from(area.height));
    let offset = offset.min(u16::try_from(last).unwrap_or(u16::MAX));
    frame.render_widget(text.scroll((offset, 0)), area);
    offset
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn agent(name: &str, state: InstallState) -> InstallAgent {
        InstallAgent {
            id: name.to_lowercase(),
            name: name.to_owned(),
            detected: name != "Gamma",
            state,
            files: vec![InstallFile {
                label: "MCP server".to_owned(),
                path: format!("/demo/{name}.json"),
                has_tokensave_content: Some(state == InstallState::Installed),
            }],
            notes: Vec::new(),
            install_notes: Vec::new(),
            fingerprint: [7; 32],
        }
    }

    fn inventory(local: bool) -> InstallUpdate {
        InstallUpdate::Inventory(InstallInventory {
            project: local.then(|| PathBuf::from("/demo/project")),
            executable: Some("/demo/bin/tokensave".to_owned()),
            agents: vec![
                agent("Alpha", InstallState::Installed),
                agent("Beta", InstallState::NotInstalled),
                agent(
                    "Gamma",
                    if local {
                        InstallState::Unsupported
                    } else {
                        InstallState::Partial
                    },
                ),
            ],
        })
    }

    fn loaded(local: bool) -> InstallView {
        let mut view = InstallView::new(local);
        assert!(view.poll(|request| {
            assert!(
                matches!(request, InstallRequest::Inventory { local: scope } if scope == local)
            );
            Some(Ok(inventory(local)))
        }));
        view
    }

    fn press(view: &mut InstallView, code: KeyCode) -> bool {
        view.handle(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn screen(view: &mut InstallView, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(usize::from(width))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>() + "\n")
            .collect()
    }

    fn change(name: &str, action: InstallAction) -> InstallChange {
        InstallChange {
            id: name.to_lowercase(),
            name: name.to_owned(),
            action,
            fingerprint: [7; 32],
        }
    }

    #[test]
    fn nothing_is_marked_and_space_offers_only_valid_changes() {
        let mut view = loaded(false);
        assert_eq!(view.marks, [None; 3]);
        assert!(!press(&mut view, KeyCode::Enter));
        for expected in [
            Some(InstallAction::Reinstall),
            Some(InstallAction::Remove),
            None,
        ] {
            assert!(press(&mut view, KeyCode::Char(' ')));
            assert_eq!(view.marks[0], expected);
        }
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Char(' '));
        assert_eq!(view.marks[1], Some(InstallAction::Install));
        press(&mut view, KeyCode::Char(' '));
        assert_eq!(view.marks[1], None);

        let mut view = loaded(true);
        press(&mut view, KeyCode::End);
        press(&mut view, KeyCode::Char(' '));
        assert_eq!(view.marks[2], None);
        assert!(screen(&mut view, 100, 12).contains("no project-scoped configuration"));
    }

    #[test]
    fn only_y_applies_exactly_the_reviewed_changes() {
        let mut view = loaded(false);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Char(' '));
        for cancel in [
            KeyCode::Esc,
            KeyCode::Enter,
            KeyCode::Char('n'),
            KeyCode::Char('q'),
            KeyCode::Char(' '),
        ] {
            assert!(press(&mut view, KeyCode::Enter));
            assert!(view.is_modal());
            assert!(!view.poll(|_| panic!("the review must not start work")));
            assert!(press(&mut view, cancel));
            assert!(!view.is_modal());
            assert!(!view.poll(|_| panic!("cancelling must not start work")));
        }
        press(&mut view, KeyCode::Enter);
        view.handle(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert!(!view.is_applying());

        press(&mut view, KeyCode::Enter);
        let repeat =
            KeyEvent::new_with_kind(KeyCode::Char('y'), KeyModifiers::NONE, KeyEventKind::Repeat);
        view.handle(repeat);
        assert!(!view.is_applying());

        press(&mut view, KeyCode::Enter);
        let review = screen(&mut view, 100, 24);
        for expected in [
            "Apply these 2 changes?",
            "Scope: Global",
            "[-] Remove Alpha",
            "/demo/Alpha.json",
            "[+] Install Beta",
            "/demo/Beta.json",
            "FILE.bak, replacing an older backup",
            "Registers: /demo/bin/tokensave",
            "Git hooks are not changed.",
        ] {
            assert!(review.contains(expected), "{expected}\n{review}");
        }
        assert!(!review.contains("Gamma"));

        // Nothing can be confirmed while the review is not on the screen.
        assert!(screen(&mut view, 100, 3).contains("Enlarge the terminal"));
        press(&mut view, KeyCode::Char('y'));
        assert!(!view.is_applying() && !view.is_modal());
        press(&mut view, KeyCode::Enter);
        screen(&mut view, 100, 24);
        press(&mut view, KeyCode::Char('y'));
        assert!(view.is_applying());
        assert!(!press(&mut view, KeyCode::Esc));
        assert!(!view.poll(|_| None));
        assert!(view.poll(|request| {
            let InstallRequest::Apply { project, changes } = request else {
                panic!("expected the reviewed changes");
            };
            assert_eq!(project, None);
            let expected = [
                change("Alpha", InstallAction::Remove),
                change("Beta", InstallAction::Install),
            ];
            assert_eq!(changes, expected);
            let result = |index: usize, outcome, output: &str| InstallResult {
                change: expected[index].clone(),
                outcome,
                output: vec![output.to_owned()],
            };
            Some(Ok(InstallUpdate::Applied(vec![
                result(0, InstallOutcome::Applied, "removed content"),
                result(1, InstallOutcome::Failed, "cannot write file"),
            ])))
        }));
        let results = screen(&mut view, 44, 14);
        for expected in [
            "Applied 1 of 2",
            "Applied: Remove Alpha",
            "Failed: Install Beta",
            "cannot write file",
        ] {
            assert!(results.contains(expected), "{expected}\n{results}");
        }
        assert!(results.find("cannot write file") < results.find("removed content"));
        press(&mut view, KeyCode::Enter);
        assert!(view.poll(|request| {
            assert!(matches!(
                request,
                InstallRequest::Inventory { local: false }
            ));
            Some(Ok(inventory(false)))
        }));
        assert_eq!(view.marks, [None; 3]);
    }

    #[test]
    fn changing_scope_reloads_and_drops_marks() {
        let mut view = loaded(false);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Char('g'));
        assert!(!press(&mut view, KeyCode::Enter));
        assert!(view.poll(|request| {
            assert!(matches!(request, InstallRequest::Inventory { local: true }));
            Some(Ok(inventory(true)))
        }));
        assert_eq!(view.marks, [None; 3]);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        screen(&mut view, 80, 10);
        press(&mut view, KeyCode::Char('Y'));
        assert!(view.poll(|request| {
            assert!(matches!(
                request,
                InstallRequest::Apply {
                    project: Some(project),
                    changes: [InstallChange {
                        action: InstallAction::Reinstall,
                        ..
                    }]
                } if project == Path::new("/demo/project")
            ));
            Some(Err("task failed".to_owned()))
        }));
        let error = screen(&mut view, 80, 10);
        assert!(error.contains("task failed"), "{error}");
        assert!(error.contains("may have been applied"), "{error}");
    }

    #[test]
    fn confirming_needs_every_action_or_the_end_on_the_screen() {
        let mut view = loaded(false);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Char(' '));
        for (width, height) in [(20, 4), (20, 5), (16, 24)] {
            press(&mut view, KeyCode::Enter);
            let review = screen(&mut view, width, height);
            assert!(!review.contains("Y Apply"), "{review}");
            press(&mut view, KeyCode::Char('y'));
            assert!(!view.is_applying(), "{width}x{height}");
        }
        press(&mut view, KeyCode::Enter);
        while !screen(&mut view, 20, 5).contains("Y Apply") {
            assert!(press(&mut view, KeyCode::Down));
        }
        assert!(screen(&mut view, 20, 5).contains("changed."));
        // A larger terminal shows every action at once.
        press(&mut view, KeyCode::Esc);
        press(&mut view, KeyCode::Enter);
        let review = screen(&mut view, 44, 6);
        assert!(review.contains("[+] Install Beta"), "{review}");
        assert!(review.contains("Can replace older FILE.bak"), "{review}");
        press(&mut view, KeyCode::Char('y'));
        assert!(view.is_applying());
    }

    #[test]
    fn a_wider_terminal_does_not_skip_unread_notes() {
        let mut view = InstallView::new(false);
        view.poll(|_| {
            let mut update = inventory(false);
            if let InstallUpdate::Inventory(inventory) = &mut update {
                inventory.agents[0].notes = (0..12)
                    .map(|index| format!("Note {index} {}", "text ".repeat(20)))
                    .collect();
            }
            Some(Ok(update))
        });
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        for _ in 0..40 {
            assert!(!screen(&mut view, 40, 6).contains("Y Apply"));
            press(&mut view, KeyCode::Down);
        }
        let wide = screen(&mut view, 120, 6);
        assert!(wide.contains("Scope: Global"), "{wide}");
        assert!(!wide.contains("Y Apply"), "{wide}");
        // Scrolling while the review is hidden does not count either.
        for _ in 0..60 {
            assert!(screen(&mut view, 120, 3).contains("Enlarge"));
            press(&mut view, KeyCode::Down);
        }
        screen(&mut view, 120, 3);
        let restored = screen(&mut view, 120, 6);
        assert!(!restored.contains("Y Apply"), "{restored}");
        press(&mut view, KeyCode::Char('y'));
        assert!(!view.is_applying());
    }

    fn sharing() -> InstallView {
        let mut view = InstallView::new(false);
        view.poll(|_| {
            let mut update = inventory(false);
            if let InstallUpdate::Inventory(inventory) = &mut update {
                inventory.agents[1] = agent("Beta", InstallState::Installed);
                for agent in &mut inventory.agents[..2] {
                    agent.files[0].path = "/demo/shared.json".to_owned();
                }
            }
            Some(Ok(update))
        });
        view
    }

    #[test]
    fn a_removal_names_other_agents_that_use_the_same_file() {
        let mut view = sharing();
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        // The note has to be read before the change can be applied.
        assert!(!screen(&mut view, 80, 6).contains("Y Apply"));
        let review = screen(&mut view, 120, 24);
        assert!(
            review.contains("remove TokenSave from Beta: /demo/shared.json"),
            "{review}"
        );
        press(&mut view, KeyCode::Esc);
        // An agent without content of its own in the file loses nothing.
        if let Some(inventory) = &mut view.inventory {
            inventory.agents[1].files[0].has_tokensave_content = Some(false);
        }
        press(&mut view, KeyCode::Enter);
        let review = screen(&mut view, 120, 24);
        assert!(!review.contains("uses the same file"), "{review}");
        press(&mut view, KeyCode::Esc);
        if let Some(inventory) = &mut view.inventory {
            inventory.agents[1].files[0].has_tokensave_content = Some(true);
        }
        // Nobody is surprised when both are removed.
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        let review = screen(&mut view, 120, 24);
        assert!(review.contains("Apply these 2 changes?"), "{review}");
        assert!(!review.contains("uses the same file"), "{review}");
    }

    #[test]
    fn an_install_names_agents_whose_content_it_can_replace() {
        // Only Beta has content in the shared file, as with a rules block.
        let mut view = sharing();
        if let Some(inventory) = &mut view.inventory {
            inventory.agents[0].files[0].has_tokensave_content = Some(false);
        }
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        assert!(!screen(&mut view, 80, 6).contains("Y Apply"));
        let review = screen(&mut view, 140, 24);
        let note = "Beta uses the same file. This can replace or remove its TokenSave content";
        assert!(review.contains(note), "{review}");
        press(&mut view, KeyCode::Esc);

        // Two first installs also meet in the file.
        if let Some(inventory) = &mut view.inventory {
            for agent in &mut inventory.agents[..2] {
                agent.state = InstallState::NotInstalled;
                agent.files[0].has_tokensave_content = Some(false);
            }
        }
        view.marks = vec![None; 3];
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        let review = screen(&mut view, 140, 24);
        assert!(!review.contains("same file"), "{review}");
        press(&mut view, KeyCode::Esc);
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        let review = screen(&mut view, 140, 24);
        assert!(review.contains("Apply these 2 changes?"), "{review}");
        assert!(review.contains("The later install can replace"), "{review}");
    }

    #[test]
    fn agents_keep_their_own_rules_in_a_shared_rules_file() {
        for action in [InstallAction::Reinstall, InstallAction::Remove] {
            let mut view = sharing();
            if let Some(inventory) = &mut view.inventory {
                for agent in &mut inventory.agents[..2] {
                    agent.files[0].label = "Agent rules".to_owned();
                    agent.files[0].path = "/demo/AGENTS.md".to_owned();
                }
            }
            while view.marks[0] != Some(action) {
                press(&mut view, KeyCode::Char(' '));
            }
            press(&mut view, KeyCode::Enter);
            let review = screen(&mut view, 140, 24);
            let note = "Beta keeps its own rules block in the same file: /demo/AGENTS.md";
            assert!(review.contains(note), "{review}");
            for wrong in ["can replace", "can also remove"] {
                assert!(!review.contains(wrong), "{review}");
            }
        }
    }

    #[test]
    fn an_install_and_a_removal_of_the_same_file_cannot_be_applied_together() {
        let mut view = sharing();
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        let conflict = screen(&mut view, 120, 10);
        for expected in ["changes conflict", "/demo/shared.json", "removal first"] {
            assert!(conflict.contains(expected), "{expected}\n{conflict}");
        }
        press(&mut view, KeyCode::Char('y'));
        assert!(!view.is_applying());
        assert!(!view.poll(|_| panic!("a conflict must not start work")));
        assert!(press(&mut view, KeyCode::Esc));
        assert_eq!(view.marks[0], Some(InstallAction::Reinstall));
    }

    #[test]
    fn notes_must_be_read_and_install_notes_do_not_describe_a_removal() {
        for action in [InstallAction::Reinstall, InstallAction::Remove] {
            let mut view = InstallView::new(false);
            view.poll(|_| {
                let mut update = inventory(false);
                if let InstallUpdate::Inventory(inventory) = &mut update {
                    inventory.agents[0].notes = vec!["Leads elsewhere.".to_owned()];
                    inventory.agents[0].install_notes = vec!["Deletes a file.".to_owned()];
                }
                Some(Ok(update))
            });
            while view.marks[0] != Some(action) {
                press(&mut view, KeyCode::Char(' '));
            }
            press(&mut view, KeyCode::Enter);
            // The action fits, its notes do not.
            assert!(!screen(&mut view, 60, 6).contains("Y Apply"));
            let review = screen(&mut view, 100, 24);
            assert!(review.contains("Y Apply"), "{review}");
            assert!(review.contains("Note: Leads elsewhere."), "{review}");
            let removing = action == InstallAction::Remove;
            assert_eq!(review.contains("Deletes a file."), !removing, "{review}");
            assert_eq!(review.contains("FILE.bak"), !removing, "{review}");
        }
    }

    #[test]
    fn wide_and_narrow_layouts_show_state_and_details_without_color() {
        let mut view = loaded(false);
        let wide = screen(&mut view, 120, 14);
        assert!(wide.contains("> [ ] Alpha  Installed"), "{wide}");
        assert!(wide.contains("Gamma  Partial | Not detected"), "{wide}");
        assert!(wide.contains("/demo/Alpha.json"), "{wide}");
        let narrow = screen(&mut view, 40, 10);
        assert!(!narrow.contains("/demo/Alpha.json"), "{narrow}");
        press(&mut view, KeyCode::Char('d'));
        let details = screen(&mut view, 40, 10);
        assert!(details.contains("/demo/Alpha.json"), "{details}");
        press(&mut view, KeyCode::Esc);
        press(&mut view, KeyCode::Char(' '));
        press(&mut view, KeyCode::Enter);
        assert!(screen(&mut view, 36, 10).contains("Y Apply  Other keys cancel"));
        // Every review line stays reachable on a small screen.
        for _ in 0..60 {
            press(&mut view, KeyCode::Down);
            screen(&mut view, 40, 6);
        }
        assert!(screen(&mut view, 40, 6).contains("Git hooks are not changed."));
        for size in [(1, 1), (10, 2), (36, 3)] {
            screen(&mut view, size.0, size.1);
        }
    }
}
