//! Compare code-quality findings at two indexed branch tips.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

mod constants {
    pub(super) const COMPACT_REPORT_HEIGHT: u16 = 10;
    pub(super) const DETAIL_PANEL_WIDTH: u16 = 92;
    pub(super) const ALL_CONTROLS_WIDTH: u16 = 72;
    pub(super) const MAX_SEARCH_BYTES: usize = 256;
    pub(super) const SHORT_COMMIT: usize = 8;
    pub(super) const CHECKOUT: &str = "HEAD";
}

pub(crate) const SHORTCUTS: &[&str] = &[
    "Up / Down  Select a row or scroll",
    "Home / End  First or last row",
    "Enter  Choose a branch or inspect a finding",
    "F  Change the status filter",
    "/  Search files, symbols, and codes",
    "L  Show limitations and settings",
    "B  Choose other branches",
    "Esc  Go back, cancel, or clear the search",
    "R  Compare again",
];

/// How a finding differs between the two tips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityStatus {
    New,
    Worsened,
    Resolved,
    Improved,
    Unchanged,
}

impl QualityStatus {
    const ALL: [Self; 5] = [
        Self::New,
        Self::Worsened,
        Self::Resolved,
        Self::Improved,
        Self::Unchanged,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Worsened => "Worsened",
            Self::Resolved => "Resolved",
            Self::Improved => "Improved",
            Self::Unchanged => "Unchanged",
        }
    }

    fn is_regression(self) -> bool {
        matches!(self, Self::New | Self::Worsened)
    }
}

/// One metric that crossed its threshold on at least one side.
pub struct QualityFinding {
    pub status: QualityStatus,
    pub code: String,
    pub severity: String,
    pub file: String,
    pub symbol: Option<String>,
    pub line: Option<u32>,
    pub base_value: Option<u32>,
    pub target_value: Option<u32>,
    pub confidence: String,
    pub explanation: String,
}

impl QualityFinding {
    /// The symbol without its file prefix, or the file for file-level findings.
    fn subject(&self) -> &str {
        self.symbol.as_deref().map_or(self.file.as_str(), |symbol| {
            symbol
                .strip_prefix(self.file.as_str())
                .and_then(|name| name.strip_prefix("::"))
                .unwrap_or(symbol)
        })
    }

    /// A signed change, or `None` when one side has no value.
    fn delta(&self) -> Option<String> {
        let change = i64::from(self.target_value?) - i64::from(self.base_value?);
        Some(if change == 0 {
            "0".to_owned()
        } else {
            format!("{change:+}")
        })
    }
}

/// A finished comparison. An incomplete one must not read as a clean result.
pub struct QualityReport {
    /// Root of the compared project.
    pub project: String,
    pub base: String,
    pub target: String,
    pub base_commit: String,
    pub target_commit: String,
    pub complete: bool,
    pub findings: Vec<QualityFinding>,
    pub limitations: Vec<String>,
}

/// Initial selection and the comparison settings in use.
pub struct QualityOptions {
    pub base: Option<String>,
    /// The checked-out branch if omitted.
    pub target: Option<String>,
    pub settings: Vec<String>,
}

#[derive(Clone, Copy)]
pub enum QualityRequest<'a> {
    Branches,
    Compare { base: &'a str, target: &'a str },
}

/// A tracked branch of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QualityBranch {
    pub name: String,
    /// Whether its index file exists.
    pub indexed: bool,
}

pub enum QualityUpdate {
    Branches {
        project: String,
        branches: Vec<QualityBranch>,
    },
    Report(QualityReport),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Changes,
    Only(QualityStatus),
    All,
}

impl Filter {
    fn next(self) -> Self {
        match self {
            Self::Changes => Self::Only(QualityStatus::New),
            Self::Only(QualityStatus::New) => Self::Only(QualityStatus::Worsened),
            Self::Only(QualityStatus::Worsened) => Self::Only(QualityStatus::Resolved),
            Self::Only(QualityStatus::Resolved) => Self::Only(QualityStatus::Improved),
            Self::Only(QualityStatus::Improved) => Self::Only(QualityStatus::Unchanged),
            Self::Only(QualityStatus::Unchanged) => Self::All,
            Self::All => Self::Changes,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Changes => "Changes",
            Self::Only(status) => status.label(),
            Self::All => "All",
        }
    }

    fn includes(self, status: QualityStatus) -> bool {
        match self {
            Self::Changes => status != QualityStatus::Unchanged,
            Self::Only(only) => status == only,
            Self::All => true,
        }
    }
}

enum Step {
    /// Loading or choosing from the tracked branches.
    ChooseBase,
    ChooseTarget,
    Comparing,
    Cancelled,
    Browsing,
    Search,
    Detail(u16),
    Notes(u16),
}

pub(crate) struct QualityDiffView {
    base: Option<String>,
    target: String,
    settings: Vec<String>,
    step: Step,
    branches: Option<Result<Vec<QualityBranch>, String>>,
    /// Root of the project that the branches belong to.
    project: String,
    report: Option<Result<QualityReport, String>>,
    rerun_notice: Option<String>,
    filter: Filter,
    search: String,
    cursor: usize,
}

impl QualityDiffView {
    pub(crate) fn new(options: QualityOptions) -> Self {
        Self {
            step: if options.base.is_some() {
                Step::Comparing
            } else {
                Step::ChooseBase
            },
            base: options.base,
            target: options
                .target
                .unwrap_or_else(|| constants::CHECKOUT.to_owned()),
            settings: options.settings,
            branches: None,
            project: String::new(),
            report: None,
            rerun_notice: None,
            filter: Filter::Changes,
            search: String::new(),
            cursor: 0,
        }
    }

    /// Forget the branches of the previous project.
    pub(crate) fn project_changed(&mut self) {
        self.target = constants::CHECKOUT.to_owned();
        self.choose_branches();
    }

    fn choose_branches(&mut self) {
        self.base = None;
        self.branches = None;
        self.report = None;
        self.rerun_notice = None;
        self.cursor = 0;
        self.search.clear();
        self.step = Step::ChooseBase;
    }

    pub(crate) fn captures_keys(&self) -> bool {
        matches!(self.step, Step::Search)
    }

    pub(crate) fn poll(
        &mut self,
        load: impl FnOnce(QualityRequest<'_>) -> Option<Result<QualityUpdate, String>>,
    ) -> bool {
        let request = match (&self.step, &self.base) {
            (Step::ChooseBase, _) if self.branches.is_none() => QualityRequest::Branches,
            (Step::Comparing, Some(base)) => QualityRequest::Compare {
                base,
                target: &self.target,
            },
            _ => return false,
        };
        let comparing = matches!(request, QualityRequest::Compare { .. });
        match load(request) {
            None => return false,
            Some(Ok(QualityUpdate::Branches { project, branches })) => {
                self.project = project;
                self.branches = Some(Ok(branches));
            }
            Some(Ok(QualityUpdate::Report(mut report))) => {
                report.findings.sort_by_key(|finding| finding.status as u8);
                self.report = Some(Ok(report));
                self.cursor = 0;
                self.step = Step::Browsing;
            }
            Some(Err(error)) if comparing => {
                if matches!(self.report, Some(Ok(_))) {
                    self.rerun_notice = Some(format!("Rerun failed, old report: {error}"));
                } else {
                    self.report = Some(Err(error));
                }
                self.step = Step::Browsing;
            }
            Some(Err(error)) => self.branches = Some(Err(error)),
        }
        true
    }

    /// Stop waiting for a comparison. The host must then drop it.
    pub(crate) fn cancel(&mut self, key: KeyEvent) -> bool {
        let cancelled = matches!(self.step, Step::Comparing) && key.code == KeyCode::Esc;
        if cancelled {
            if matches!(self.report, Some(Ok(_))) {
                self.rerun_notice = Some("Rerun cancelled, old report".to_owned());
                self.step = Step::Browsing;
            } else {
                self.step = Step::Cancelled;
            }
        }
        cancelled
    }

    fn options(&self) -> Vec<&str> {
        let Some(Ok(branches)) = &self.branches else {
            return Vec::new();
        };
        let targets = matches!(self.step, Step::ChooseTarget);
        // A target from the command line can be any ref, not only a tracked name.
        let requested = Some(self.target.as_str()).filter(|target| {
            targets
                && *target != constants::CHECKOUT
                && !branches.iter().any(|branch| branch.name == *target)
        });
        targets
            .then_some(constants::CHECKOUT)
            .into_iter()
            .chain(requested)
            .chain(branches.iter().map(|branch| branch.name.as_str()))
            .collect()
    }

    /// Whether the index file of a tracked branch is missing.
    fn unindexed(&self, name: &str) -> bool {
        matches!(&self.branches, Some(Ok(branches))
            if branches.iter().any(|branch| branch.name == name && !branch.indexed))
    }

    fn visible(&self) -> Vec<&QualityFinding> {
        let Some(Ok(report)) = &self.report else {
            return Vec::new();
        };
        let needle = self.search.to_lowercase();
        report
            .findings
            .iter()
            .filter(|finding| self.filter.includes(finding.status))
            .filter(|finding| {
                needle.is_empty()
                    || [&finding.file, &finding.code]
                        .into_iter()
                        .chain(&finding.symbol)
                        .any(|text| text.to_lowercase().contains(&needle))
            })
            .collect()
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match &mut self.step {
            Step::Comparing => return false,
            Step::ChooseBase | Step::ChooseTarget => return self.choose(key.code),
            Step::Cancelled => match key.code {
                KeyCode::Char('r' | 'R') => self.step = Step::Comparing,
                KeyCode::Char('b' | 'B') => self.choose_branches(),
                _ => return false,
            },
            Step::Search => {
                match key.code {
                    KeyCode::Enter => self.step = Step::Browsing,
                    KeyCode::Esc => {
                        self.search.clear();
                        self.step = Step::Browsing;
                    }
                    KeyCode::Backspace => {
                        self.search.pop();
                    }
                    KeyCode::Char(character)
                        if self.search.len() + character.len_utf8()
                            <= constants::MAX_SEARCH_BYTES =>
                    {
                        self.search.push(character);
                    }
                    _ => return false,
                }
                self.cursor = 0;
            }
            Step::Detail(offset) | Step::Notes(offset) => match key.code {
                KeyCode::Esc => self.step = Step::Browsing,
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                _ => return false,
            },
            Step::Browsing => return self.browse(key.code),
        }
        true
    }

    fn choose(&mut self, code: KeyCode) -> bool {
        let options = self.options();
        let last = options.len().saturating_sub(1);
        match code {
            KeyCode::Char('r' | 'R') if self.branches.is_some() => self.choose_branches(),
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = last,
            KeyCode::Esc if matches!(self.step, Step::ChooseTarget) => {
                self.step = Step::ChooseBase;
                self.cursor = 0;
            }
            KeyCode::Enter => {
                let Some(choice) = options.get(self.cursor).map(|&choice| choice.to_owned()) else {
                    return false;
                };
                if self.unindexed(&choice) {
                    return false;
                }
                if matches!(self.step, Step::ChooseBase) {
                    self.base = Some(choice);
                    self.step = Step::ChooseTarget;
                    self.cursor = self
                        .options()
                        .iter()
                        .position(|option| *option == self.target)
                        .unwrap_or_default();
                } else {
                    self.target = choice;
                    self.report = None;
                    self.step = Step::Comparing;
                }
            }
            _ => return false,
        }
        true
    }

    fn browse(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('r' | 'R') => {
                self.rerun_notice = None;
                self.step = Step::Comparing;
                return true;
            }
            KeyCode::Char('b' | 'B') => {
                self.choose_branches();
                return true;
            }
            _ => {}
        }
        if !matches!(self.report, Some(Ok(_))) {
            return false;
        }
        let count = self.visible().len();
        match code {
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(count.saturating_sub(1)),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = count.saturating_sub(1),
            KeyCode::Enter if count > 0 => self.step = Step::Detail(0),
            KeyCode::Char('l' | 'L') => self.step = Step::Notes(0),
            KeyCode::Char('/') => self.step = Step::Search,
            KeyCode::Char('f' | 'F') => {
                self.filter = self.filter.next();
                self.cursor = 0;
            }
            KeyCode::Esc if !self.search.is_empty() => {
                self.search.clear();
                self.cursor = 0;
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [body, footer] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let wide = area.width >= constants::DETAIL_PANEL_WIDTH;
        let controls = match &self.step {
            Step::ChooseBase | Step::ChooseTarget => {
                self.render_choice(frame, body, theme);
                if matches!(self.step, Step::ChooseTarget) {
                    "Enter Compare  Esc Back"
                } else {
                    "Enter Choose  R Reload"
                }
            }
            Step::Comparing => {
                let text = format!(
                    "Comparing {} -> {} and checking both indexes...",
                    self.base.as_deref().unwrap_or_default(),
                    self.target
                );
                frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), body);
                "Esc Cancel"
            }
            Step::Cancelled => {
                frame.render_widget(Paragraph::new("Comparison cancelled."), body);
                "R Compare  B Branches"
            }
            Step::Browsing | Step::Search | Step::Detail(_) | Step::Notes(_) => {
                self.render_report(frame, body, theme, wide);
                match (&self.step, &self.report) {
                    (_, Some(Err(_))) => "R Retry  B Branches",
                    (Step::Detail(_) | Step::Notes(_), _) => "Up/Down Scroll  Esc Back",
                    (Step::Search, _) => "Enter Done  Esc Clear",
                    _ if area.width >= constants::ALL_CONTROLS_WIDTH => {
                        "Enter Details  F Filter  / Search  L Limits  B Branches  R Rerun"
                    }
                    _ => "Enter Open  F Filter  / Search  L Limits",
                }
            }
        };
        frame.render_widget(Paragraph::new(controls), footer);
    }

    fn render_choice(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let heading = match &self.branches {
            None => {
                frame.render_widget(Paragraph::new("Loading tracked branches..."), area);
                return;
            }
            Some(Err(error)) => {
                render_error(frame, area, "Tracked branches unavailable", error, theme);
                return;
            }
            Some(Ok(branches)) if branches.is_empty() => {
                let text = "No tracked branches. Add an index with `tokensave branch add`.";
                frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), area);
                return;
            }
            Some(Ok(_)) => match (&self.step, &self.base) {
                (Step::ChooseTarget, Some(base)) => {
                    format!("Base: {base} | Choose the target to check")
                }
                _ => "Choose the base branch to compare against".to_owned(),
            },
        };
        // A short terminal keeps its rows for the branches.
        let title_height = if area.height > 5 { 2 } else { 1 };
        let [title, list] =
            Layout::vertical([Constraint::Length(title_height), Constraint::Min(0)]).areas(area);
        let heading = vec![
            Line::styled(heading, theme.accent()),
            Line::raw(format!("Project: {}", self.project)),
        ];
        frame.render_widget(Paragraph::new(heading), title);
        let rows = self
            .options()
            .into_iter()
            .map(|option| {
                if option == constants::CHECKOUT {
                    "HEAD (the branch checked out now)".to_owned()
                } else if self.unindexed(option) {
                    format!("{option} (index file missing)")
                } else {
                    option.to_owned()
                }
            })
            .collect();
        render_rows(frame, list, rows, self.cursor, theme);
    }

    fn render_report(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme, wide: bool) {
        let report = match &self.report {
            Some(Ok(report)) => report,
            Some(Err(error)) => {
                render_error(frame, area, "Comparison failed", error, theme);
                return;
            }
            None => return,
        };
        let area = if let Some(notice) = &self.rerun_notice {
            let [warning, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
            frame.render_widget(
                Paragraph::new(notice.as_str()).style(theme.warning()),
                warning,
            );
            rest
        } else {
            area
        };
        if let Step::Notes(offset) = &mut self.step {
            let mut lines = vec![Line::styled("Limitations", theme.accent())];
            let limitation = |text: &String| Line::raw(format!("- {text}"));
            if report.complete {
                lines.extend(report.limitations.iter().map(limitation));
            } else {
                // The engine appends the reasons for an incomplete result.
                lines.extend(report.limitations.iter().rev().map(limitation));
            }
            lines.push(Line::raw(""));
            lines.push(Line::styled("Settings", theme.accent()));
            lines.extend(self.settings.iter().map(|line| Line::raw(line.as_str())));
            *offset = scroll_text(frame, area, lines, *offset);
            return;
        }

        let visible = self.visible();
        let count = |status| {
            report
                .findings
                .iter()
                .filter(|finding| finding.status == status)
                .count()
        };
        let regressions = report
            .findings
            .iter()
            .filter(|finding| finding.status.is_regression())
            .count();
        let verdict = match (report.complete, regressions) {
            (false, _) => Line::styled(
                format!("INCOMPLETE | Regressions so far: {regressions} | L Why"),
                theme.warning(),
            ),
            (true, 0) => Line::styled(
                "Complete | No regressions detected in the indexed data",
                theme.success(),
            ),
            (true, _) => Line::styled(
                format!("Complete | Regressions: {regressions}"),
                theme.error(),
            ),
        };
        let counts: Vec<_> = QualityStatus::ALL
            .into_iter()
            .map(|status| format!("{} {}", status.label(), count(status)))
            .collect();
        let hidden = report.findings.len() - visible.len();
        let mut shown = format!("Filter: {} | {hidden} hidden", self.filter.label());
        if matches!(self.step, Step::Search) || !self.search.is_empty() {
            // First, so that a narrow terminal does not cut the typed text.
            shown = format!("Search: {} | {shown}", self.search);
        }
        // The verdict comes first because a short terminal clips the rest. A
        // search or filter that hides findings follows it.
        let narrowed = matches!(self.step, Step::Search)
            || !self.search.is_empty()
            || self.filter != Filter::Changes;
        let compact = narrowed && area.height < constants::COMPACT_REPORT_HEIGHT;
        let summary = if compact {
            // Reserve a row for the active search or filter even if the
            // verdict itself would wrap at this width.
            Paragraph::new(vec![verdict, Line::raw(shown)])
        } else {
            let mut lines = vec![
                verdict,
                Line::raw(format!(
                    "{} ({}) -> {} ({}) | Branch tips",
                    report.base,
                    short(&report.base_commit),
                    report.target,
                    short(&report.target_commit)
                )),
                Line::raw(counts.join(" | ")),
                Line::raw(format!("Project: {}", report.project)),
            ];
            lines.insert(if narrowed { 1 } else { 3 }, Line::raw(shown));
            Paragraph::new(lines).wrap(Wrap { trim: true })
        };
        let height = u16::try_from(summary.line_count(area.width)).unwrap_or(u16::MAX);
        let available = if compact {
            area.height.min(2)
        } else {
            area.height.saturating_sub(2).max(1)
        };
        let [header, content] = Layout::vertical([
            Constraint::Length(height.min(available)),
            Constraint::Min(0),
        ])
        .areas(area);

        let selected = visible.get(self.cursor).copied();
        if let (Step::Detail(offset), Some(finding), false) = (&self.step, selected, wide) {
            let [verdict, body] = Layout::vertical([
                Constraint::Length(u16::from(!report.complete)),
                Constraint::Min(0),
            ])
            .areas(area);
            let incomplete = Line::styled("INCOMPLETE comparison", theme.warning());
            frame.render_widget(Paragraph::new(incomplete), verdict);
            let offset = scroll_text(frame, body, detail_lines(finding, report, theme), *offset);
            self.step = Step::Detail(offset);
            return;
        }
        frame.render_widget(summary, header);
        if visible.is_empty() {
            let text = if !report.complete && report.findings.is_empty() {
                "INCOMPLETE: no findings so far. L shows why."
            } else if report.findings.is_empty() {
                "No metric crossed its threshold on either branch."
            } else if self.search.is_empty() {
                "No findings match. F changes the filter."
            } else {
                "No findings match. / then Esc clears the search. F changes the filter."
            };
            frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), content);
            return;
        }
        let [list, _, detail] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(if wide { 2 } else { 0 }),
            Constraint::Fill(u16::from(wide)),
        ])
        .areas(content);
        let rows = visible
            .iter()
            .map(|finding| {
                format!(
                    "{:<9} {}  {}  {}",
                    finding.status.label(),
                    values(finding),
                    finding.subject(),
                    finding.code
                )
            })
            .collect();
        render_rows(frame, list, rows, self.cursor, theme);
        if wide && let Some(finding) = selected {
            let lines = detail_lines(finding, report, theme);
            let offset = match self.step {
                Step::Detail(offset) => offset,
                _ => 0,
            };
            let offset = scroll_text(frame, detail, lines, offset);
            if let Step::Detail(current) = &mut self.step {
                *current = offset;
            }
        }
    }
}

fn short(commit: &str) -> &str {
    commit.get(..constants::SHORT_COMMIT).unwrap_or(commit)
}

fn value(value: Option<u32>) -> String {
    value.map_or_else(|| "absent".to_owned(), |value| value.to_string())
}

fn values(finding: &QualityFinding) -> String {
    let delta = finding
        .delta()
        .map_or_else(String::new, |delta| format!(" ({delta})"));
    format!(
        "{} -> {}{delta}",
        value(finding.base_value),
        value(finding.target_value)
    )
}

fn detail_lines<'a>(
    finding: &'a QualityFinding,
    report: &'a QualityReport,
    theme: Theme,
) -> Vec<Line<'a>> {
    let location = finding.line.map_or_else(
        || finding.file.clone(),
        |line| format!("{}:{line}", finding.file),
    );
    vec![
        Line::styled(finding.subject(), theme.accent()),
        Line::raw(location),
        Line::raw(format!("{} | {}", finding.status.label(), finding.code)),
        Line::raw(""),
        Line::raw(format!("{}: {}", report.base, value(finding.base_value))),
        Line::raw(format!(
            "{}: {}",
            report.target,
            value(finding.target_value)
        )),
        Line::raw(format!(
            "Change: {}",
            finding
                .delta()
                .unwrap_or_else(|| "one side has no value".to_owned())
        )),
        Line::raw(""),
        Line::raw(format!("Severity: {}", finding.severity)),
        Line::raw(format!("Confidence: {}", finding.confidence)),
        Line::raw(finding.explanation.as_str()),
    ]
}

fn render_error(frame: &mut Frame<'_>, area: Rect, title: &str, error: &str, theme: Theme) {
    let mut lines = vec![Line::styled(title, theme.warning())];
    lines.extend(error.lines().map(Line::raw));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
}

fn render_rows(frame: &mut Frame<'_>, area: Rect, rows: Vec<String>, cursor: usize, theme: Theme) {
    let height = usize::from(area.height);
    let first = cursor.saturating_sub(height.saturating_sub(1));
    let lines: Vec<_> = rows
        .into_iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(index, row)| {
            if index == cursor {
                Line::styled(format!("> {row}"), theme.selected())
            } else {
                Line::raw(format!("  {row}"))
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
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

    fn view(base: Option<&str>) -> QualityDiffView {
        QualityDiffView::new(QualityOptions {
            base: base.map(str::to_owned),
            target: None,
            settings: vec!["Cyclomatic complexity: 10".to_owned()],
        })
    }

    fn finding(
        status: QualityStatus,
        symbol: Option<&str>,
        base: Option<u32>,
        target: Option<u32>,
    ) -> QualityFinding {
        QualityFinding {
            status,
            code: "Q_COMPLEXITY".to_owned(),
            severity: "warning".to_owned(),
            file: "src/demo.rs".to_owned(),
            symbol: symbol.map(str::to_owned),
            line: symbol.map(|_| 7),
            base_value: base,
            target_value: target,
            confidence: "high".to_owned(),
            explanation: "Demo explanation.".to_owned(),
        }
    }

    fn report(complete: bool, findings: Vec<QualityFinding>) -> QualityUpdate {
        QualityUpdate::Report(QualityReport {
            project: "/demo/project".to_owned(),
            base: "main".to_owned(),
            target: "HEAD".to_owned(),
            base_commit: "0123456789abcdef".to_owned(),
            target_commit: "fedcba9876543210".to_owned(),
            complete,
            findings,
            limitations: vec![
                "Tip-to-tip comparison.".to_owned(),
                "stale indexed contents".to_owned(),
            ],
        })
    }

    fn all_statuses() -> Vec<QualityFinding> {
        vec![
            finding(QualityStatus::Unchanged, Some("steady"), Some(12), Some(12)),
            finding(QualityStatus::Improved, Some("better"), Some(20), Some(14)),
            finding(QualityStatus::Worsened, Some("worse"), Some(13), Some(21)),
            finding(
                QualityStatus::New,
                Some("src/demo.rs::fresh"),
                None,
                Some(11),
            ),
        ]
    }

    fn press(view: &mut QualityDiffView, code: KeyCode) -> bool {
        view.handle(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn screen(view: &mut QualityDiffView, width: u16, height: u16) -> String {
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

    fn branch(name: &str, indexed: bool) -> QualityBranch {
        QualityBranch {
            name: name.to_owned(),
            indexed,
        }
    }

    #[test]
    fn branches_are_chosen_explicitly_before_comparing() {
        let mut view = view(None);
        assert!(!press(&mut view, KeyCode::Enter));
        assert!(view.poll(|request| {
            assert!(matches!(request, QualityRequest::Branches));
            Some(Ok(QualityUpdate::Branches {
                project: "/demo/project".to_owned(),
                branches: vec![
                    branch("feature", true),
                    branch("main", true),
                    branch("stale", false),
                ],
            }))
        }));
        assert!(!view.poll(|_| panic!("no comparison before a choice")));
        press(&mut view, KeyCode::End);
        assert!(screen(&mut view, 60, 8).contains("Project: /demo/project"));
        assert!(screen(&mut view, 60, 8).contains("> stale (index file missing)"));
        assert!(!press(&mut view, KeyCode::Enter));
        press(&mut view, KeyCode::Home);
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Enter);
        let target = screen(&mut view, 60, 8);
        assert!(target.contains("Base: main"), "{target}");
        assert!(target.contains("> HEAD (the branch"), "{target}");
        assert!(!view.poll(|_| panic!("the target is not chosen yet")));
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Enter);
        assert!(view.poll(|request| {
            assert!(matches!(
                request,
                QualityRequest::Compare {
                    base: "main",
                    target: "feature"
                }
            ));
            Some(Ok(report(true, all_statuses())))
        }));
        view.project_changed();
        assert!(view.poll(|request| {
            assert!(matches!(request, QualityRequest::Branches));
            Some(Err("metadata is damaged".to_owned()))
        }));
        assert!(screen(&mut view, 60, 8).contains("metadata is damaged"));
    }

    #[test]
    fn a_cancelled_comparison_waits_for_an_explicit_retry() {
        let mut view = view(Some("main"));
        assert!(!view.poll(|_| None));
        assert!(!press(&mut view, KeyCode::Char('f')));
        assert!(view.cancel(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!view.poll(|_| panic!("a cancelled comparison must not restart")));
        assert!(screen(&mut view, 60, 6).contains("cancelled"));
        press(&mut view, KeyCode::Char('r'));
        assert!(view.poll(|_| Some(Err("target index is stale".to_owned()))));
        let error = screen(&mut view, 60, 6);
        assert!(error.contains("Comparison failed"), "{error}");
        assert!(error.contains("target index is stale"), "{error}");
        assert!(!error.contains("egressions"), "{error}");
    }

    #[test]
    fn reruns_keep_the_last_success_until_a_new_report_arrives() {
        let mut view = view(Some("main"));
        assert!(view.poll(|_| Some(Ok(report(true, all_statuses())))));
        assert!(press(&mut view, KeyCode::Down));

        assert!(press(&mut view, KeyCode::Char('r')));
        assert!(view.poll(|_| Some(Err("index locked".to_owned()))));
        let failed = screen(&mut view, 120, 16);
        assert!(failed.contains("Rerun failed, old report: index locked"));
        assert!(failed.contains("Regressions: 2"));
        let narrow = screen(&mut view, 36, 6);
        assert!(narrow.contains("Rerun failed, old report"), "{narrow}");
        assert_eq!(view.cursor, 1);

        assert!(press(&mut view, KeyCode::Char('r')));
        assert!(view.cancel(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        // A late result from the cancelled comparison must not replace the report.
        assert!(!view.poll(|_| Some(Ok(report(true, Vec::new())))));
        let cancelled = screen(&mut view, 120, 16);
        assert!(cancelled.contains("Rerun cancelled, old report"));
        assert!(cancelled.contains("Regressions: 2"));
        let narrow = screen(&mut view, 36, 6);
        assert!(narrow.contains("Rerun cancelled, old report"), "{narrow}");
        assert_eq!(view.cursor, 1);

        assert!(press(&mut view, KeyCode::Char('r')));
        assert!(view.poll(|_| Some(Ok(report(true, Vec::new())))));
        let updated = screen(&mut view, 120, 16);
        assert!(updated.contains("No regressions detected"));
        assert!(!updated.contains("old report"));
    }

    #[test]
    fn filters_keep_hidden_counts_and_missing_values_visible() {
        let mut view = view(Some("main"));
        assert!(view.poll(|_| Some(Ok(report(true, all_statuses())))));
        let changes = screen(&mut view, 120, 16);
        for expected in [
            "main (01234567) -> HEAD (fedcba98) | Branch tips",
            "Complete | Regressions: 2",
            "New 1 | Worsened 1 | Resolved 0 | Improved 1 | Unchanged 1",
            "Filter: Changes | 1 hidden",
            "> New       absent -> 11  fresh",
            "13 -> 21 (+8)  worse",
            "20 -> 14 (-6)  better",
            "one side has no value",
        ] {
            assert!(changes.contains(expected), "{expected}\n{changes}");
        }
        assert!(!changes.contains("steady"), "{changes}");

        press(&mut view, KeyCode::Char('/'));
        assert!(view.captures_keys());
        assert!(screen(&mut view, 80, 6).contains("Search:"));
        for character in "WORSE".chars() {
            press(&mut view, KeyCode::Char(character));
        }
        let narrow = screen(&mut view, 36, 6);
        assert!(narrow.contains("Search: WORSE"), "{narrow}");
        press(&mut view, KeyCode::Enter);
        assert_eq!(view.visible().len(), 1);
        press(&mut view, KeyCode::Esc);
        assert_eq!(view.visible().len(), 3);
        for expected in [1, 1, 0, 1, 1, 4, 3] {
            press(&mut view, KeyCode::Char('f'));
            assert_eq!(view.visible().len(), expected);
        }

        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Enter);
        let detail = screen(&mut view, 40, 14);
        for expected in [
            "worse",
            "src/demo.rs:7",
            "main: 13",
            "HEAD: 21",
            "Change: +8",
        ] {
            assert!(detail.contains(expected), "{expected}\n{detail}");
        }
        press(&mut view, KeyCode::Esc);
        press(&mut view, KeyCode::Char('l'));
        let notes = screen(&mut view, 40, 14);
        assert!(notes.contains("Tip-to-tip comparison."), "{notes}");
        assert!(notes.contains("Cyclomatic complexity: 10"), "{notes}");
    }

    #[test]
    fn a_requested_ref_outside_the_tracked_names_stays_selected() {
        let mut view = QualityDiffView::new(QualityOptions {
            base: None,
            target: Some("refs/heads/feature".to_owned()),
            settings: Vec::new(),
        });
        let branches = vec![branch("feature", true), branch("main", true)];
        assert!(view.poll(|_| Some(Ok(QualityUpdate::Branches {
            project: String::new(),
            branches,
        }))));
        press(&mut view, KeyCode::End);
        press(&mut view, KeyCode::Enter);
        assert!(screen(&mut view, 60, 10).contains("> refs/heads/feature"));
        press(&mut view, KeyCode::Enter);
        view.poll(|request| {
            assert!(matches!(
                request,
                QualityRequest::Compare {
                    base: "main",
                    target: "refs/heads/feature"
                }
            ));
            None
        });
    }

    #[test]
    fn short_reports_keep_the_active_search_or_filter_below_the_verdict() {
        let mut view = view(Some("main"));
        assert!(view.poll(|_| Some(Ok(report(false, all_statuses())))));
        press(&mut view, KeyCode::Char('f'));
        for height in [3, 5, 9] {
            let text = screen(&mut view, 28, height);
            assert!(text.contains("INCOMPLETE"), "{text}");
            assert!(text.contains("Filter: New"), "{text}");
        }
        press(&mut view, KeyCode::Char('/'));
        press(&mut view, KeyCode::Char('n'));
        for height in [3, 5, 9] {
            let text = screen(&mut view, 28, height);
            assert!(text.contains("INCOMPLETE"), "{text}");
            assert!(text.contains("Search: n"), "{text}");
        }
    }

    #[test]
    fn incomplete_results_never_read_as_clean() {
        for (complete, expected) in [(false, "INCOMPLETE"), (true, "No regressions detected")] {
            let mut view = view(Some("main"));
            assert!(view.poll(|_| Some(Ok(report(complete, Vec::new())))));
            for (width, height) in [(44, 12), (120, 12), (120, 4), (120, 3), (60, 2)] {
                let text = screen(&mut view, width, height);
                if height > 3 {
                    assert!(text.contains(expected), "{text}");
                }
                assert!(
                    complete || text.contains("INCOMPLETE"),
                    "{width}x{height}\n{text}"
                );
                assert!(complete || !text.contains("No regressions"), "{text}");
                assert!(complete || !text.contains("No metric"), "{text}");
            }
        }
        let mut view = view(Some("main"));
        assert!(view.poll(|_| Some(Ok(report(false, all_statuses())))));
        press(&mut view, KeyCode::Enter);
        for (width, height) in [(80, 24), (36, 3)] {
            let text = screen(&mut view, width, height);
            assert!(text.contains("INCOMPLETE"), "{width}x{height}\n{text}");
            press(&mut view, KeyCode::Down);
            let text = screen(&mut view, width, height);
            assert!(text.contains("INCOMPLETE"), "{width}x{height}\n{text}");
        }
        press(&mut view, KeyCode::Esc);
        assert!(screen(&mut view, 80, 24).contains("Project: /demo/project"));
        press(&mut view, KeyCode::Char('l'));
        let notes = screen(&mut view, 60, 8);
        assert!(notes.find("stale indexed") < notes.find("Tip-to-tip"));
        press(&mut view, KeyCode::Esc);
        for searched in [false, true] {
            for (width, height) in [(120, 4), (120, 3), (60, 2), (36, 3)] {
                let text = screen(&mut view, width, height);
                assert!(text.contains("INCOMPLETE"), "{width}x{height}\n{text}");
            }
            if !searched {
                press(&mut view, KeyCode::Char('/'));
                for character in "absent".chars() {
                    press(&mut view, KeyCode::Char(character));
                }
                press(&mut view, KeyCode::Enter);
            }
        }
        assert!(screen(&mut view, 120, 12).contains("Esc clears the search"));
        press(&mut view, KeyCode::Char('b'));
        assert!(view.search.is_empty());
        for size in [(1, 1), (10, 2)] {
            screen(&mut view, size.0, size.1);
        }
    }
}
