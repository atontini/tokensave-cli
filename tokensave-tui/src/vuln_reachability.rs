//! Browser for dependency advisory reachability against the local call index.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

mod constants {
    pub(super) const DETAIL_PANEL_WIDTH: u16 = 92;
    pub(super) const MAX_FILTER_CHARS: usize = 128;
    pub(super) const MIN_PACKAGE_COLUMN_CHARS: usize = 6;
    pub(super) const SECONDS_PER_MINUTE: u64 = 60;
    pub(super) const SECONDS_PER_HOUR: u64 = 3_600;
    pub(super) const SECONDS_PER_DAY: u64 = 86_400;
}

pub(crate) const SHORTCUTS: &[&str] = &[
    "Up / Down  Select a finding or scroll details",
    "Home / End  First or last finding or detail line",
    "Enter  Inspect the selected finding",
    "Esc  Cancel check, exit details, or clear filters",
    "F  Cycle verdict filter",
    "/  Filter by advisory or package",
    "O  Confirm and refresh advisories from OSV online",
    "R  Reload cached advisory data offline",
];

/// Reachability classification for one matched advisory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VulnVerdict {
    Reachable,
    ImportedNotCalled,
    NotReachable,
    Unknown,
}

impl VulnVerdict {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Reachable => "Reachable",
            Self::ImportedNotCalled => "Imported but not called",
            Self::NotReachable => "Not reachable",
            Self::Unknown => "Unknown",
        }
    }

    /// Leaves space for the package next to a full-length advisory ID.
    const fn list_label(self) -> &'static str {
        match self {
            Self::ImportedNotCalled => "Imported only",
            _ => self.label(),
        }
    }

    fn style(self, theme: Theme) -> Style {
        match self {
            Self::Reachable => theme.error(),
            Self::ImportedNotCalled | Self::Unknown => theme.warning(),
            Self::NotReachable => theme.canvas(),
        }
    }

    const fn explanation(self) -> &'static str {
        match self {
            Self::Reachable => {
                "Indexed call evidence connects a project symbol to an affected dependency symbol."
            }
            Self::ImportedNotCalled => {
                "The index contains a matching import with no matching direct call; dynamic or unindexed calls may still invoke affected code."
            }
            Self::NotReachable => {
                "The index contains no matching import for the advisory symbols. Not reachable reflects static evidence only."
            }
            Self::Unknown => {
                "Unknown is not safe: advisory symbol metadata is missing or indexed call evidence is inconclusive."
            }
        }
    }
}

const fn next_verdict_filter(current: Option<VulnVerdict>) -> Option<VulnVerdict> {
    match current {
        None => Some(VulnVerdict::Reachable),
        Some(VulnVerdict::Reachable) => Some(VulnVerdict::ImportedNotCalled),
        Some(VulnVerdict::ImportedNotCalled) => Some(VulnVerdict::NotReachable),
        Some(VulnVerdict::NotReachable) => Some(VulnVerdict::Unknown),
        Some(VulnVerdict::Unknown) => None,
    }
}

/// Counts per reachability verdict before report truncation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VulnCounts {
    pub reachable: usize,
    pub imported_not_called: usize,
    pub not_reachable: usize,
    pub unknown: usize,
}

/// One advisory finding with its dependency and static call evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VulnFinding {
    pub advisory: String,
    pub ecosystem: String,
    pub package: String,
    pub version: String,
    pub approximate_version: bool,
    pub verdict: VulnVerdict,
    pub call_path: Option<[String; 2]>,
}

/// Dependency advisory reachability report for one project snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VulnReachabilityReport {
    pub project_root: String,
    /// Branch whose index supplied the evidence when the checkout has none.
    pub borrowed_index: Option<String>,
    pub online: bool,
    pub advisory_data_available: bool,
    pub advisory_data_age_seconds: Option<u64>,
    pub note: Option<String>,
    pub queried_dependencies: usize,
    pub unresolved_dependencies: usize,
    pub counts: VulnCounts,
    pub omitted_findings: usize,
    pub findings: Vec<VulnFinding>,
}

impl VulnReachabilityReport {
    /// Whether an online check fell back to what the cache held. A successful
    /// refresh stamps the data with the time of the check, so its age is zero.
    /// A note on older data, or on none, reports why the refresh failed.
    fn refresh_failed(&self) -> bool {
        self.online
            && self.queried_dependencies > 0
            && self.note.is_some()
            && self.advisory_data_age_seconds != Some(0)
    }
}

/// Poll token identifying a single load generation and network mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VulnRequest {
    pub generation: u64,
    pub online: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Loading { online: bool },
    Browse,
    ConfirmOnline,
    Cancelled,
}

pub(crate) struct VulnReachabilityView {
    step: Step,
    generation: u64,
    report: Option<Result<VulnReachabilityReport, String>>,
    /// Why the latest check failed while an earlier report stays on screen.
    reload_error: Option<String>,
    verdict_filter: Option<VulnVerdict>,
    filter: String,
    original_filter: Option<String>,
    /// The selection to restore when a search is cancelled.
    original_selected: usize,
    matches: Vec<usize>,
    selected: usize,
    detail_scroll: Option<u16>,
    /// Whether the last frame showed the whole online disclosure.
    disclosure_shown: bool,
}

impl VulnReachabilityView {
    pub(crate) fn new(initial_online: bool) -> Self {
        Self {
            step: Step::Loading {
                online: initial_online,
            },
            generation: 1,
            report: None,
            reload_error: None,
            verdict_filter: None,
            filter: String::new(),
            original_filter: None,
            original_selected: 0,
            matches: Vec::new(),
            selected: 0,
            detail_scroll: None,
            disclosure_shown: false,
        }
    }

    pub(crate) fn captures_keys(&self) -> bool {
        matches!(self.step, Step::ConfirmOnline) || self.original_filter.is_some()
    }

    pub(crate) fn poll(
        &mut self,
        load: impl FnOnce(VulnRequest) -> Option<(VulnRequest, Result<VulnReachabilityReport, String>)>,
    ) -> bool {
        let Step::Loading { online } = self.step else {
            return false;
        };
        let request = VulnRequest {
            generation: self.generation,
            online,
        };
        let Some((completed, report)) = load(request) else {
            return false;
        };
        if completed != request {
            return false;
        }
        self.step = Step::Browse;
        self.detail_scroll = None;
        let report = match (report, &self.report) {
            // An online result can be costly to repeat, so it stays.
            (Err(error), Some(Ok(_))) => {
                self.reload_error = Some(error);
                return true;
            }
            (report, _) => report,
        };
        self.reload_error = None;
        let selected = match &self.report {
            Some(Ok(earlier)) => self
                .matches
                .get(self.selected)
                .and_then(|index| earlier.findings.get(*index))
                .cloned(),
            _ => None,
        };
        self.report = Some(report);
        self.apply_filter();
        if let (Some(selected), Some(Ok(report))) = (selected, &self.report) {
            let same = |finding: &VulnFinding| {
                finding.advisory == selected.advisory
                    && finding.ecosystem == selected.ecosystem
                    && finding.package == selected.package
                    && finding.version == selected.version
            };
            if let Some(position) = self
                .matches
                .iter()
                .position(|index| report.findings.get(*index).is_some_and(same))
            {
                self.selected = position;
            }
        }
        true
    }

    /// Stop waiting for a running check. The host must then drop the running worker.
    pub(crate) fn cancel(&mut self, key: KeyEvent) -> bool {
        if !matches!(self.step, Step::Loading { .. })
            || key.kind == KeyEventKind::Release
            || key.code != KeyCode::Esc
        {
            return false;
        }
        self.generation = self.generation.wrapping_add(1);
        self.step = if self.report.is_some() {
            Step::Browse
        } else {
            Step::Cancelled
        };
        true
    }

    /// Clean up modal or online-refresh state when leaving the view. Returns whether
    /// an in-flight online task must be cancelled by the host.
    pub(crate) fn leave(&mut self) -> bool {
        if let Some(original) = self.original_filter.take() {
            self.filter = original;
            self.selected = self.original_selected;
            self.apply_filter();
        }
        match self.step {
            Step::Loading { online: true } => {
                self.generation = self.generation.wrapping_add(1);
                self.step = if self.report.is_some() {
                    Step::Browse
                } else {
                    Step::Loading { online: false }
                };
                true
            }
            Step::ConfirmOnline => {
                self.step = if self.report.is_some() {
                    Step::Browse
                } else {
                    Step::Cancelled
                };
                false
            }
            Step::Loading { online: false } | Step::Browse | Step::Cancelled => false,
        }
    }

    fn start_load(&mut self, online: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.detail_scroll = None;
        self.step = Step::Loading { online };
    }

    fn apply_filter(&mut self) {
        self.matches.clear();
        if let Some(Ok(report)) = &self.report {
            let needle = self.filter.trim().to_lowercase();
            for (index, finding) in report.findings.iter().enumerate() {
                if let Some(verdict) = self.verdict_filter
                    && finding.verdict != verdict
                {
                    continue;
                }
                if !needle.is_empty()
                    && !finding.advisory.to_lowercase().contains(&needle)
                    && !finding.package.to_lowercase().contains(&needle)
                {
                    continue;
                }
                self.matches.push(index);
            }
        }
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        if self.matches.is_empty() {
            self.detail_scroll = None;
        }
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if matches!(self.step, Step::ConfirmOnline) {
            if matches!(key.code, KeyCode::Char('y' | 'Y'))
                && key.kind == KeyEventKind::Press
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                // Consent counts only when the user could read what is sent.
                if self.disclosure_shown {
                    self.start_load(true);
                }
            } else {
                self.step = if self.report.is_some() {
                    Step::Browse
                } else {
                    Step::Cancelled
                };
            }
            return true;
        }
        if self.original_filter.is_some() {
            let control = key.modifiers.contains(KeyModifiers::CONTROL);
            if control && matches!(key.code, KeyCode::Char('c' | 'C')) {
                return false;
            }
            match key.code {
                KeyCode::Enter => {
                    self.original_filter = None;
                    return true;
                }
                KeyCode::Esc => {
                    self.filter = self.original_filter.take().unwrap_or_default();
                    self.selected = self.original_selected;
                    self.detail_scroll = None;
                    self.apply_filter();
                    return true;
                }
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(ch)
                    if !control
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && !ch.is_control()
                        && self.filter.chars().count() < constants::MAX_FILTER_CHARS =>
                {
                    self.filter.push(ch);
                }
                _ => return false,
            }
            self.selected = 0;
            self.detail_scroll = None;
            self.apply_filter();
            return true;
        }
        if matches!(self.step, Step::Loading { .. })
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('r' | 'R') => {
                self.start_load(false);
                return true;
            }
            KeyCode::Char('o' | 'O') if key.kind == KeyEventKind::Press => {
                self.step = Step::ConfirmOnline;
                self.disclosure_shown = false;
                return true;
            }
            _ => {}
        }
        if !matches!(self.step, Step::Browse) || !matches!(&self.report, Some(Ok(_))) {
            return false;
        }
        if let Some(offset) = &mut self.detail_scroll {
            match key.code {
                KeyCode::Esc => self.detail_scroll = None,
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                KeyCode::Home => *offset = 0,
                KeyCode::End => *offset = u16::MAX,
                KeyCode::Char('f' | 'F') => {
                    self.verdict_filter = next_verdict_filter(self.verdict_filter);
                    self.selected = 0;
                    // The details now describe another finding.
                    *offset = 0;
                    self.apply_filter();
                }
                KeyCode::Char('/') => {
                    self.detail_scroll = None;
                    self.original_filter = Some(self.filter.clone());
                    self.original_selected = self.selected;
                }
                _ => return false,
            }
            return true;
        }
        match key.code {
            KeyCode::Char('f' | 'F') => {
                self.verdict_filter = next_verdict_filter(self.verdict_filter);
                self.selected = 0;
                self.apply_filter();
            }
            KeyCode::Char('/') => {
                self.original_filter = Some(self.filter.clone());
                self.original_selected = self.selected;
            }
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.selected = 0;
                self.apply_filter();
            }
            KeyCode::Esc if self.verdict_filter.is_some() => {
                self.verdict_filter = None;
                self.selected = 0;
                self.apply_filter();
            }
            KeyCode::Enter if !self.matches.is_empty() => self.detail_scroll = Some(0),
            KeyCode::Up if !self.matches.is_empty() => {
                self.selected = self.selected.saturating_sub(1);
            }
            KeyCode::Down if !self.matches.is_empty() => {
                self.selected = (self.selected + 1).min(self.matches.len().saturating_sub(1));
            }
            KeyCode::Home if !self.matches.is_empty() => self.selected = 0,
            KeyCode::End if !self.matches.is_empty() => {
                self.selected = self.matches.len().saturating_sub(1);
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        // When the previous report has no rows, there may be no room in
        // the summary for the new error. Give its warning the first row.
        let show_title = area.height > 2 || (self.reload_error.is_some() && area.height > 0);
        let [title, body, footer] = Layout::vertical([
            Constraint::Length(u16::from(show_title)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);

        if matches!(self.step, Step::ConfirmOnline) {
            frame.render_widget(
                Paragraph::new(Line::styled("Confirm online OSV lookup", theme.warning())),
                title,
            );
            let disclosure = Paragraph::new(
                    "Declared dependency package names and versions (with their ecosystems) will be sent to OSV (api.osv.dev) if the local cache needs a refresh.\n\nNo source code or project file paths are sent.\n\nPress Y to proceed. Any other key cancels and stays offline.",
                )
                .wrap(Wrap { trim: true });
            let controls = "Y Send to OSV  Any other key Cancel";
            self.disclosure_shown = disclosure.line_count(body.width) <= usize::from(body.height)
                && footer.height > 0
                && usize::from(footer.width) >= controls.len();
            if self.disclosure_shown {
                frame.render_widget(disclosure, body);
                frame.render_widget(Paragraph::new(controls), footer);
            } else {
                frame.render_widget(
                    Paragraph::new("Enlarge the terminal to read what is sent to OSV.")
                        .wrap(Wrap { trim: true }),
                    body,
                );
                frame.render_widget(Paragraph::new("Any other key Cancel"), footer);
            }
            return;
        }

        if let Step::Loading { online } = self.step {
            let mode = if online {
                "Online OSV"
            } else {
                "Offline cache"
            };
            frame.render_widget(
                Paragraph::new(format!("Vulnerability reachability | {mode}"))
                    .style(theme.accent()),
                title,
            );
            let message = if online {
                "Checking advisories. If the cache needs a refresh, dependency names and versions are sent to OSV..."
            } else {
                "Loading cached vulnerability reachability..."
            };
            frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), body);
            frame.render_widget(Paragraph::new("Esc Cancel"), footer);
            return;
        }

        if matches!(self.step, Step::Cancelled) {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "Vulnerability check cancelled",
                    theme.warning(),
                )),
                title,
            );
            frame.render_widget(
                Paragraph::new(
                    "No report loaded. Press R to reload cached data offline or O to query OSV online.",
                )
                .wrap(Wrap { trim: true }),
                body,
            );
            frame.render_widget(Paragraph::new("O Query OSV  R Reload cache"), footer);
            return;
        }

        let report = match &self.report {
            None => {
                frame.render_widget(
                    Paragraph::new("Loading cached vulnerability reachability..."),
                    body,
                );
                return;
            }
            Some(Err(error)) => {
                frame.render_widget(
                    Paragraph::new(Line::styled("Vulnerability check failed", theme.error())),
                    title,
                );
                frame.render_widget(
                    Paragraph::new(error.as_str()).wrap(Wrap { trim: true }),
                    body,
                );
                frame.render_widget(Paragraph::new("O Query OSV  R Retry offline"), footer);
                return;
            }
            Some(Ok(report)) => report,
        };

        let refresh_failed = report.refresh_failed();
        let mode = match (report.online, refresh_failed) {
            (_, true) => "OSV refresh FAILED",
            // A fresh cache answers without contacting OSV.
            (true, false) => "OSV or fresh cache",
            (false, false) => "Offline",
        };
        let status = match (report.borrowed_index.is_some(), self.reload_error.is_some()) {
            (true, true) => "NOT THIS BRANCH, CHECK FAILED",
            (true, false) => "NOT THIS BRANCH",
            (false, true) => "CHECK FAILED, OLD REPORT",
            (false, false) => "Vulnerabilities",
        };
        // Keep both warnings above the summary, which short terminals can hide.
        let heading = format!("{status} | {mode}");
        let (heading, body) = if refresh_failed && heading.len() > usize::from(title.width) {
            let [warning, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(body);
            frame.render_widget(Paragraph::new(mode).style(theme.warning()), warning);
            (status.to_owned(), rest)
        } else {
            (heading, body)
        };
        let warning =
            refresh_failed || self.reload_error.is_some() || report.borrowed_index.is_some();
        let style = if warning {
            theme.warning()
        } else {
            theme.accent()
        };
        frame.render_widget(
            Paragraph::new(format!("{heading} | {}", report.project_root)).style(style),
            title,
        );

        let editing = self.original_filter.is_some();
        let controls = if editing {
            "Type to filter  Enter Apply  Esc Cancel"
        } else if self.detail_scroll.is_some() {
            "Up/Down Scroll  Esc Back  F Verdict  O OSV  R Reload"
        } else if !report.advisory_data_available || report.findings.is_empty() {
            "F Verdict  / Search  O Query OSV  R Reload"
        } else {
            "Enter Details  F Verdict  / Search  O OSV  R Reload"
        };
        frame.render_widget(Paragraph::new(controls), footer);

        let filter = self.filter_line(theme);
        let [filter_area, body] = Layout::vertical([
            Constraint::Length(u16::from(filter.is_some() && body.height > 0)),
            Constraint::Min(0),
        ])
        .areas(body);
        if let Some(filter) = filter {
            // While typing, a long search scrolls so that its end stays visible.
            let hidden = if editing {
                filter
                    .width()
                    .saturating_sub(usize::from(filter_area.width))
            } else {
                0
            };
            let hidden = u16::try_from(hidden).unwrap_or(u16::MAX);
            frame.render_widget(Paragraph::new(filter).scroll((0, hidden)), filter_area);
        }

        let summary_lines = self.summary_lines(report, theme);
        let summary = Paragraph::new(summary_lines).wrap(Wrap { trim: true });
        let summary_height = u16::try_from(summary.line_count(body.width)).unwrap_or(u16::MAX);
        let max_summary = if body.height >= 8 {
            body.height.saturating_sub(4)
        } else if body.height < 3 && !report.findings.is_empty() {
            0
        } else {
            body.height / 2
        };
        let [summary_area, content] = Layout::vertical([
            Constraint::Length(summary_height.min(max_summary)),
            Constraint::Min(0),
        ])
        .areas(body);
        frame.render_widget(summary, summary_area);

        if content.width == 0 || content.height == 0 {
            return;
        }

        if !report.advisory_data_available {
            render_unavailable(frame, content, report, theme);
            return;
        }

        if report.findings.is_empty() {
            render_no_advisories(frame, content, report, theme);
            return;
        }

        let wide = area.width >= constants::DETAIL_PANEL_WIDTH;
        let (list_area, detail_area) = if wide {
            let [list, detail] =
                Layout::horizontal([Constraint::Percentage(52), Constraint::Min(0)])
                    .spacing(2)
                    .areas(content);
            (Some(list), detail)
        } else if self.detail_scroll.is_some() {
            (None, content)
        } else {
            (Some(content), Rect::default())
        };

        if let Some(list_area) = list_area {
            self.render_list(frame, list_area, report, theme);
        }
        if detail_area.width > 0 && detail_area.height > 0 {
            self.detail_scroll = render_detail(
                frame,
                detail_area,
                report,
                theme,
                self.matches.get(self.selected).copied(),
                self.detail_scroll,
            );
        }
    }

    fn summary_lines<'a>(
        &'a self,
        report: &'a VulnReachabilityReport,
        theme: Theme,
    ) -> Vec<Line<'a>> {
        let status_span = if report.advisory_data_available {
            let age = report
                .advisory_data_age_seconds
                .map_or_else(|| "age unavailable".to_owned(), format_age);
            Span::styled(format!("Advisory data: available ({age})"), theme.accent())
        } else {
            Span::styled("Advisory data: UNAVAILABLE", theme.warning())
        };
        let mut lines = Vec::new();
        if let Some(error) = &self.reload_error {
            lines.push(Line::styled(
                format!("Check failed, showing the earlier report: {error}"),
                theme.error(),
            ));
        }
        if let Some(branch) = &report.borrowed_index {
            lines.push(Line::styled(
                format!("NOT THIS BRANCH: evidence is from {branch}. Use tokensave branch add to index another branch."),
                theme.warning(),
            ));
        }
        if report.refresh_failed() {
            let fallback = if report.advisory_data_available {
                "OSV refresh failed. Showing older cached advisories."
            } else {
                "OSV refresh failed. No cached advisories to show."
            };
            lines.push(Line::styled(fallback, theme.warning()));
        }
        lines.extend([
            Line::from(vec![
                status_span,
                Span::raw(format!(
                    " | Dependencies: {} queried, {} unresolved | Omitted: {}",
                    report.queried_dependencies,
                    report.unresolved_dependencies,
                    report.omitted_findings,
                )),
            ]),
            Line::raw(format!(
                "Reachable: {} | Imported but not called: {} | Not reachable: {} | Unknown: {}",
                report.counts.reachable,
                report.counts.imported_not_called,
                report.counts.not_reachable,
                report.counts.unknown,
            )),
            Line::styled(
                "Unknown is not safe; not reachable reflects static evidence only.",
                theme.warning(),
            ),
        ]);
        // Without advisory data, the message below the summary has the note.
        if let Some(note) = report
            .note
            .as_ref()
            .filter(|_| report.advisory_data_available)
        {
            lines.push(Line::raw(format!("Note: {note}")));
        }
        lines
    }

    /// The search or filter in use. It has its own row, so that a short
    /// terminal never hides what limits the findings.
    fn filter_line(&self, theme: Theme) -> Option<Line<'static>> {
        if self.original_filter.is_none() && self.filter.is_empty() && self.verdict_filter.is_none()
        {
            return None;
        }
        let verdict = self
            .verdict_filter
            .map_or("all verdicts", VulnVerdict::label);
        let text = if self.original_filter.is_some() {
            format!("Verdict: {verdict} | Search: {}_", self.filter)
        } else if self.filter.is_empty() {
            format!("Verdict filter: {verdict}")
        } else {
            format!("Verdict: {verdict} | Filter: {}", self.filter)
        };
        Some(Line::styled(text, theme.accent()))
    }

    fn render_list(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        report: &VulnReachabilityReport,
        theme: Theme,
    ) {
        let [heading, rows] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 1)),
            Constraint::Min(0),
        ])
        .areas(area);
        // A short terminal has no room for the summary that says this too.
        let mut title = format!(
            "Advisory findings ({}/{})",
            self.matches.len(),
            report.findings.len()
        );
        if self.reload_error.is_some() {
            title.push_str(", OLD");
        }
        if report.omitted_findings > 0 {
            title.push_str(&format!(", {} omitted", report.omitted_findings));
        }
        frame.render_widget(Paragraph::new(title).style(theme.accent()), heading);

        if self.matches.is_empty() {
            frame.render_widget(
                                Paragraph::new(if report.omitted_findings > 0 {
                    format!(
                        "No listed findings match the active filter. {} more were omitted from this report and may match.",
                        report.omitted_findings
                    )
                } else {
                    "No findings match the active filter. Press F to cycle verdicts or Esc to clear filters.".to_owned()
                })
                .wrap(Wrap { trim: true }),
                rows,
            );
            return;
        }

        let visible = usize::from(rows.height);
        let first = self.selected.saturating_sub(visible.saturating_sub(1));
        let width = usize::from(rows.width);
        let lines: Vec<_> = self
            .matches
            .iter()
            .enumerate()
            .skip(first)
            .take(visible)
            .map(|(position, &index)| {
                let finding = &report.findings[index];
                let selected = position == self.selected;
                let marker = if selected { "> " } else { "  " };
                let verdict_text = finding.verdict.list_label();
                let prefix = format!("{marker}{}", finding.advisory);
                let approx = if finding.approximate_version { "~" } else { "" };
                let package_label = format!("{} {approx}{}", finding.package, finding.version);
                let reserved = prefix.chars().count() + verdict_text.len() + 4;
                let left = if width > reserved + constants::MIN_PACKAGE_COLUMN_CHARS {
                    let budget = width - reserved;
                    let pkg = truncate_chars(&package_label, budget);
                    format!("{prefix}  {pkg:<budget$}  ")
                } else {
                    format!("{prefix}  ")
                };
                if selected && self.detail_scroll.is_none() {
                    Line::styled(format!("{left}{verdict_text}"), theme.selected())
                } else {
                    Line::from(vec![
                        Span::raw(left),
                        Span::styled(verdict_text, finding.verdict.style(theme)),
                    ])
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), rows);
    }
}

fn render_unavailable(
    frame: &mut Frame<'_>,
    area: Rect,
    report: &VulnReachabilityReport,
    theme: Theme,
) {
    let mut lines = vec![Line::styled(
        "[UNAVAILABLE] Advisory data unavailable",
        theme.warning(),
    )];
    if report.queried_dependencies == 0 {
        lines.push(Line::raw(
            "No supported dependency with a queryable version was found in this project.",
        ));
    } else {
        lines.push(Line::raw(
            "No cached OSV advisory snapshot matches the current dependency versions. Advisory data unavailable does not mean no advisories exist. Press O to query OSV online or run tokensave vuln-reachability --online.",
        ));
    }
    if let Some(note) = &report.note {
        lines.push(Line::raw(format!("Report note: {note}")));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
}

fn render_no_advisories(
    frame: &mut Frame<'_>,
    area: Rect,
    report: &VulnReachabilityReport,
    theme: Theme,
) {
    let detail = if report.unresolved_dependencies > 0 {
        format!(
            "Advisory data is present and matched 0 advisories across {} queried dependencies ({} unresolved dependencies were not queried).",
            report.queried_dependencies, report.unresolved_dependencies
        )
    } else {
        format!(
            "Advisory data is present and matched 0 advisories across {} queried dependencies.",
            report.queried_dependencies
        )
    };
    let lines = vec![
        if report.refresh_failed() {
            Line::styled("No advisories in the older cached data", theme.warning())
        } else {
            Line::styled("No advisories found", theme.accent())
        },
        Line::raw(detail),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
}

fn render_detail(
    frame: &mut Frame<'_>,
    area: Rect,
    report: &VulnReachabilityReport,
    theme: Theme,
    finding_index: Option<usize>,
    scroll: Option<u16>,
) -> Option<u16> {
    let finding = report.findings.get(finding_index?)?;
    let [heading, body] = Layout::vertical([
        Constraint::Length(u16::from(area.height > 1)),
        Constraint::Min(0),
    ])
    .areas(area);
    let marker = if scroll.is_some() { "> " } else { "" };
    frame.render_widget(
        Paragraph::new(format!("{marker}Evidence: {}", finding.advisory)).style(theme.accent()),
        heading,
    );

    let version = if finding.approximate_version {
        format!("{} (approximate)", finding.version)
    } else {
        finding.version.clone()
    };
    let mut lines = vec![
        Line::raw(format!("Advisory: {}", finding.advisory)),
        Line::raw(format!("Ecosystem: {}", finding.ecosystem)),
        Line::raw(format!("Package: {}", finding.package)),
        Line::raw(format!("Version: {version}")),
        Line::from(vec![
            Span::raw("Verdict: "),
            Span::styled(finding.verdict.label(), finding.verdict.style(theme)),
        ]),
        Line::raw(format!("Explanation: {}", finding.verdict.explanation())),
    ];
    if let Some([caller, target]) = &finding.call_path {
        lines.push(Line::raw(format!("Call path: {caller} -> {target}")));
    }
    lines.push(Line::raw(
        "Caution: Unknown is not safe; not reachable reflects static evidence only.",
    ));

    let detail = Paragraph::new(lines).wrap(Wrap { trim: true });
    let maximum = detail
        .line_count(body.width)
        .saturating_sub(usize::from(body.height));
    let scroll = scroll.map(|offset| offset.min(u16::try_from(maximum).unwrap_or(u16::MAX)));
    frame.render_widget(detail.scroll((scroll.unwrap_or(0), 0)), body);
    scroll
}

fn format_age(seconds: u64) -> String {
    use constants::{SECONDS_PER_DAY, SECONDS_PER_HOUR, SECONDS_PER_MINUTE};

    if seconds >= SECONDS_PER_DAY {
        let days = seconds / SECONDS_PER_DAY;
        let hours = (seconds % SECONDS_PER_DAY) / SECONDS_PER_HOUR;
        if hours > 0 {
            format!("{days}d {hours}h old")
        } else {
            format!("{days}d old")
        }
    } else if seconds >= SECONDS_PER_HOUR {
        let hours = seconds / SECONDS_PER_HOUR;
        let minutes = (seconds % SECONDS_PER_HOUR) / SECONDS_PER_MINUTE;
        if minutes > 0 {
            format!("{hours}h {minutes}m old")
        } else {
            format!("{hours}h old")
        }
    } else if seconds >= SECONDS_PER_MINUTE {
        format!("{}m old", seconds / SECONDS_PER_MINUTE)
    } else {
        format!("{seconds}s old")
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(3);
    let prefix: String = text.chars().take(keep).collect();
    if max_chars >= 3 {
        format!("{prefix}...")
    } else {
        text.chars().take(max_chars).collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    pub(crate) fn sample_report(online: bool) -> VulnReachabilityReport {
        VulnReachabilityReport {
            project_root: "/workspace/synthetic-app".to_owned(),
            borrowed_index: None,
            online,
            advisory_data_available: true,
            advisory_data_age_seconds: Some(125),
            note: Some("Synthetic cache snapshot".to_owned()),
            queried_dependencies: 9,
            unresolved_dependencies: 2,
            counts: VulnCounts {
                reachable: 1,
                imported_not_called: 1,
                not_reachable: 1,
                unknown: 1,
            },
            omitted_findings: 3,
            findings: vec![
                VulnFinding {
                    advisory: "DEMO-001".to_owned(),
                    ecosystem: "Go".to_owned(),
                    package: "example.invalid/lib".to_owned(),
                    version: "1.2.3".to_owned(),
                    approximate_version: false,
                    verdict: VulnVerdict::Reachable,
                    call_path: Some([
                        "main.Caller".to_owned(),
                        "example.invalid/lib:Affected".to_owned(),
                    ]),
                },
                VulnFinding {
                    advisory: "DEMO-002".to_owned(),
                    ecosystem: "crates.io".to_owned(),
                    package: "demo-parser".to_owned(),
                    version: "0.4.0".to_owned(),
                    approximate_version: true,
                    verdict: VulnVerdict::ImportedNotCalled,
                    call_path: None,
                },
                VulnFinding {
                    advisory: "DEMO-003".to_owned(),
                    ecosystem: "crates.io".to_owned(),
                    package: "unused-helper".to_owned(),
                    version: "2.0.1".to_owned(),
                    approximate_version: false,
                    verdict: VulnVerdict::NotReachable,
                    call_path: None,
                },
                VulnFinding {
                    advisory: "DEMO-004".to_owned(),
                    ecosystem: "PyPI".to_owned(),
                    package: "mystery-pkg".to_owned(),
                    version: "3.1.0".to_owned(),
                    approximate_version: true,
                    verdict: VulnVerdict::Unknown,
                    call_path: None,
                },
            ],
        }
    }

    fn clean_report() -> VulnReachabilityReport {
        VulnReachabilityReport {
            project_root: "/workspace/app".to_owned(),
            borrowed_index: None,
            online: false,
            advisory_data_available: true,
            advisory_data_age_seconds: Some(10),
            note: None,
            queried_dependencies: 4,
            unresolved_dependencies: 1,
            counts: VulnCounts::default(),
            omitted_findings: 0,
            findings: Vec::new(),
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn draw(view: &mut VulnReachabilityView, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
            .unwrap();
        terminal.backend().to_string()
    }

    fn reload(view: &mut VulnReachabilityView, report: Result<VulnReachabilityReport, String>) {
        assert!(view.handle(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)));
        assert!(view.poll(|request| Some((request, report))));
    }

    #[test]
    fn a_failed_reload_keeps_the_report_and_a_new_one_keeps_the_selection() {
        let mut view = VulnReachabilityView::new(false);
        view.poll(|request| Some((request, Ok(sample_report(false)))));
        view.handle(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        reload(&mut view, Err("the index is locked".to_owned()));
        let failed = draw(&mut view, 120, 24);
        for expected in ["showing the earlier report", "index is locked", "DEMO-002"] {
            assert!(failed.contains(expected), "{expected}\n{failed}");
        }
        assert!(draw(&mut view, 44, 6).contains("OLD, 3 omitted"));

        // Without findings there is no list heading to say it.
        let mut clean = VulnReachabilityView::new(false);
        let mut none = sample_report(false);
        none.findings.clear();
        clean.poll(|request| Some((request, Ok(none))));
        reload(&mut clean, Err("the index is locked".to_owned()));
        for height in [1, 2, 3] {
            let text = draw(&mut clean, 36, height);
            assert!(text.contains("CHECK FAILED, OLD REPORT"), "{text}");
        }
        assert!(draw(&mut clean, 44, 4).contains("CHECK FAILED"));
        if let Some(Ok(report)) = &mut clean.report {
            report.borrowed_index = Some("main".to_owned());
        }
        assert!(draw(&mut clean, 44, 3).contains("NOT THIS BRANCH, CHECK FAILED"));

        // Cancelling a search returns to the selected finding.
        for code in [KeyCode::Char('/'), KeyCode::Char('x'), KeyCode::Esc] {
            view.handle(KeyEvent::new(code, KeyModifiers::NONE));
        }
        assert_eq!(view.selected, 1);

        // Leaving the view during a search does the same.
        for code in [KeyCode::Char('/'), KeyCode::Char('x')] {
            view.handle(KeyEvent::new(code, KeyModifiers::NONE));
        }
        view.leave();
        assert_eq!(view.selected, 1);

        // A successful lookup can carry a note, for example that it is not cached.
        let mut online = sample_report(true);
        online.advisory_data_age_seconds = Some(0);
        assert!(!online.refresh_failed());

        let mut newer = sample_report(false);
        let mut added = newer.findings[0].clone();
        added.advisory = "DEMO-000".to_owned();
        newer.findings.insert(0, added);
        reload(&mut view, Ok(newer));
        assert_eq!(view.selected, 2);
        assert!(!draw(&mut view, 120, 24).contains("earlier report"));
    }

    #[test]
    fn default_load_and_unconfirmed_online_prompts_request_offline_mode_only() {
        let mut view = VulnReachabilityView::new(false);
        let mut requests = Vec::new();
        assert!(view.poll(|request| {
            requests.push(request);
            assert!(!request.online, "default load must stay offline");
            Some((request, Ok(sample_report(false))))
        }));
        assert_eq!(requests.len(), 1);
        assert!(!requests[0].online);

        for cancel_key in [
            KeyCode::Esc,
            KeyCode::Char('n'),
            KeyCode::Char('N'),
            KeyCode::Enter,
            KeyCode::Char(' '),
            KeyCode::Char('q'),
        ] {
            assert!(view.handle(key(KeyCode::Char('o'))));
            assert!(view.captures_keys());
            let confirm_screen = draw(&mut view, 80, 16);
            assert!(
                confirm_screen.contains("Declared dependency package names and versions"),
                "{confirm_screen}"
            );
            assert!(confirm_screen.contains("sent to OSV"), "{confirm_screen}");
            assert!(
                !view.poll(|_| panic!("unconfirmed O prompt must never poll the host")),
                "poll ran before confirmation"
            );

            // Key release events must not confirm or dismiss the prompt prematurely.
            assert!(!view.handle(KeyEvent::new_with_kind(
                KeyCode::Char('y'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            )));
            assert!(view.captures_keys());

            assert!(view.handle(key(cancel_key)));
            assert!(!view.captures_keys());
            assert!(
                !view.poll(|_| panic!("cancelled O prompt must never trigger a load")),
                "cancelled prompt polled host"
            );
        }

        // Reload with R stays offline.
        assert!(view.handle(key(KeyCode::Char('r'))));
        assert!(view.poll(|request| {
            requests.push(request);
            assert!(!request.online, "R reload must stay offline");
            Some((request, Ok(sample_report(false))))
        }));

        // Only explicit Y after O requests online mode, and R afterwards returns to offline.
        assert!(view.handle(key(KeyCode::Char('O'))));
        // `Y` needs the whole disclosure on screen, also after a resize.
        for (width, height) in [(80, 16), (36, 2), (36, 6), (30, 16)] {
            draw(&mut view, width, height);
        }
        assert!(view.handle(key(KeyCode::Char('Y'))));
        assert!(view.captures_keys());
        assert!(!view.poll(|_| panic!("consent without the disclosure polled the host")));
        assert!(draw(&mut view, 36, 6).contains("Enlarge the terminal"));
        assert!(draw(&mut view, 80, 16).contains("Y Send to OSV"));
        assert!(view.handle(key(KeyCode::Char('Y'))));
        assert!(view.poll(|request| {
            requests.push(request);
            assert!(request.online, "confirmed Y must request online mode");
            Some((request, Ok(sample_report(true))))
        }));
        assert!(view.handle(key(KeyCode::Char('R'))));
        assert!(view.poll(|request| {
            requests.push(request);
            assert!(
                !request.online,
                "R after online refresh must request offline mode"
            );
            Some((request, Ok(sample_report(false))))
        }));
        assert_eq!(
            requests.iter().map(|req| req.online).collect::<Vec<_>>(),
            vec![false, false, true, false]
        );
    }

    #[test]
    fn online_start_applies_to_first_load_only_and_discards_stale_results() {
        let mut view = VulnReachabilityView::new(true);
        let mut first_request = None;
        assert!(!view.poll(|request| {
            assert!(request.online);
            first_request = Some(request);
            None
        }));
        let stale_online = first_request.unwrap();

        // Leaving while the online check is running cancels it and falls back to offline.
        assert!(view.leave());
        assert!(!view.poll(|request| {
            assert!(
                !request.online,
                "re-entry after leaving first load must be offline"
            );
            // Feed the stale online completion; it must be ignored.
            Some((stale_online, Ok(sample_report(true))))
        }));
        assert!(draw(&mut view, 80, 12).contains("Loading cached vulnerability reachability"));

        assert!(view.poll(|request| {
            assert!(!request.online);
            Some((request, Ok(sample_report(false))))
        }));

        // Start a confirmed online refresh, then cancel with Esc and ensure the previous
        // report stays intact and any late completion is discarded.
        assert!(view.handle(key(KeyCode::Char('o'))));
        draw(&mut view, 80, 16);
        assert!(view.handle(key(KeyCode::Char('y'))));
        let mut in_flight = None;
        assert!(!view.poll(|request| {
            assert!(request.online);
            in_flight = Some(request);
            None
        }));
        assert!(view.cancel(key(KeyCode::Esc)));
        assert!(!view.poll(|_| Some((in_flight.unwrap(), Err("stale failure".to_owned())))));
        assert!(draw(&mut view, 120, 22).contains("DEMO-001"));
    }

    #[test]
    fn the_split_layout_names_the_package_beside_a_full_advisory_id() {
        let mut view = VulnReachabilityView::new(false);
        let mut report = clean_report();
        report.findings = vec![VulnFinding {
            advisory: "GHSA-aaaa-bbbb-cccc".to_owned(),
            ecosystem: "npm".to_owned(),
            package: "demo".to_owned(),
            version: "1".to_owned(),
            approximate_version: false,
            verdict: VulnVerdict::ImportedNotCalled,
            call_path: None,
        }];
        view.poll(|request| Some((request, Ok(report))));
        let screen = draw(&mut view, constants::DETAIL_PANEL_WIDTH, 24);
        let row = screen
            .lines()
            .find(|line| line.contains("> GHSA-aaaa-bbbb-cccc"));
        assert!(
            row.is_some_and(|row| row.contains("demo 1") && row.contains("Imported only")),
            "{screen}"
        );
    }

    #[test]
    fn a_short_terminal_keeps_the_active_filter_visible() {
        // The shared shell leaves fewer rows than this at 80x12.
        for height in [12, 8, 6] {
            let mut view = VulnReachabilityView::new(false);
            let mut report = clean_report();
            report.borrowed_index = Some("main".to_owned());
            report.note = Some("A long synthetic note about the cache. ".repeat(6));
            report.findings = vec![VulnFinding {
                advisory: "DEMO-009".to_owned(),
                ecosystem: "PyPI".to_owned(),
                package: "demo-pkg".to_owned(),
                version: "1.0.0".to_owned(),
                approximate_version: false,
                verdict: VulnVerdict::Unknown,
                call_path: None,
            }];
            view.poll(|request| Some((request, Ok(report.clone()))));
            view.handle(key(KeyCode::Char('/')));
            view.handle(key(KeyCode::Char('d')));
            assert!(
                draw(&mut view, 80, height).contains("Search: d_"),
                "{height}"
            );
            view.handle(key(KeyCode::Enter));
            assert!(
                draw(&mut view, 80, height).contains("| Filter: d"),
                "{height}"
            );
        }
    }

    #[test]
    fn wide_and_narrow_views_render_verdicts_filters_details_and_cautions() {
        let mut view = VulnReachabilityView::new(false);
        assert!(view.poll(|request| Some((request, Ok(sample_report(false))))));

        let wide = draw(&mut view, 120, 24);
        assert!(wide.contains("Advisory data: available (2m old)"), "{wide}");
        assert!(
            wide.contains("Dependencies: 9 queried, 2 unresolved | Omitted: 3"),
            "{wide}"
        );
        assert!(
            wide.contains(
                "Reachable: 1 | Imported but not called: 1 | Not reachable: 1 | Unknown: 1"
            ),
            "{wide}"
        );
        assert!(
            wide.contains("Unknown is not safe; not reachable reflects static evidence only."),
            "{wide}"
        );
        assert!(wide.contains("Note: Synthetic cache snapshot"), "{wide}");
        assert!(wide.contains("> DEMO-001"), "{wide}");
        assert!(wide.contains("Imported but not called"), "{wide}");
        assert!(wide.contains("Not reachable"), "{wide}");
        assert!(
            wide.contains("Call path: main.Caller -> example.invalid/lib:Affected"),
            "{wide}"
        );

        // Select the second finding (approximate version) and inspect on narrow width.
        assert!(view.handle(key(KeyCode::Down)));
        let narrow_list = draw(&mut view, 44, 22);
        assert!(narrow_list.contains("> DEMO-002"), "{narrow_list}");
        assert!(
            narrow_list.contains("Imported but not called"),
            "{narrow_list}"
        );
        assert!(
            !narrow_list.contains("Ecosystem: crates.io"),
            "{narrow_list}"
        );

        assert!(view.handle(key(KeyCode::Enter)));
        let narrow_detail = draw(&mut view, 44, 22);
        assert!(
            narrow_detail.contains("Ecosystem: crates.io"),
            "{narrow_detail}"
        );
        assert!(
            narrow_detail.contains("Package: demo-parser"),
            "{narrow_detail}"
        );
        assert!(
            narrow_detail.contains("0.4.0 (approximate)"),
            "{narrow_detail}"
        );
        assert!(
            narrow_detail.contains("no matching direct call"),
            "{narrow_detail}"
        );
        assert!(view.handle(key(KeyCode::Esc)));
        assert!(draw(&mut view, 44, 22).contains("> DEMO-002"));

        // Cycle verdict filter with F: All -> Reachable -> ImportedNotCalled -> NotReachable -> Unknown -> All.
        assert!(view.handle(key(KeyCode::Char('f'))));
        assert_eq!(view.matches.len(), 1);
        assert!(draw(&mut view, 120, 22).contains("Verdict filter: Reachable"));
        for expected in ["Imported but not called", "Not reachable", "Unknown"] {
            assert!(view.handle(key(KeyCode::Char('f'))));
            assert_eq!(view.matches.len(), 1);
            assert!(draw(&mut view, 120, 22).contains(&format!("Verdict filter: {expected}")));
        }
        assert!(view.handle(key(KeyCode::Char('f'))));
        assert_eq!(view.matches.len(), 4);

        // The index can belong to another branch, and findings can be omitted.
        view.report
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap()
            .borrowed_index = Some("main".to_owned());
        for (width, height) in [(160, 50), (120, 40), (100, 30), (80, 24), (36, 8), (36, 6)] {
            let screen = draw(&mut view, width, height);
            assert!(
                screen.contains("NOT THIS BRANCH"),
                "{width}x{height}: {screen}"
            );
        }
        assert!(view.handle(key(KeyCode::Char('/'))));
        assert!(view.handle(key(KeyCode::Char('#'))));
        assert!(draw(&mut view, 160, 24).contains("3 more were omitted"));
        for ch in "a_long_search_with_its_end".chars() {
            assert!(view.handle(key(KeyCode::Char(ch))));
        }
        assert!(draw(&mut view, 36, 12).contains("with_its_end_"));
        assert!(view.handle(key(KeyCode::Esc)));

        // Filter by package or advisory with `/`, then clear with Esc.
        assert!(view.handle(key(KeyCode::Char('/'))));
        for ch in ['m', 'y', 's', 't', 'e', 'r', 'y'] {
            assert!(view.handle(key(KeyCode::Char(ch))));
        }
        assert!(view.handle(key(KeyCode::Enter)));
        assert_eq!(view.matches.len(), 1);
        assert!(draw(&mut view, 120, 22).contains("> DEMO-004"));
        assert!(view.handle(key(KeyCode::Esc)));
        assert_eq!(view.matches.len(), 4);
    }

    #[test]
    fn unavailable_advisory_data_is_distinct_from_no_advisories_and_errors() {
        let mut view = VulnReachabilityView::new(false);
        let unavailable = VulnReachabilityReport {
            project_root: "/workspace/app".to_owned(),
            borrowed_index: None,
            online: false,
            advisory_data_available: false,
            advisory_data_age_seconds: None,
            note: Some(
                "Advisory data is unavailable for these versions. Run vuln-reachability --online to populate the cache."
                    .to_owned(),
            ),
            queried_dependencies: 4,
            unresolved_dependencies: 0,
            counts: VulnCounts::default(),
            omitted_findings: 0,
            findings: Vec::new(),
        };
        assert!(view.poll(|request| Some((request, Ok(unavailable)))));
        let unavailable_screen = draw(&mut view, 100, 20);
        assert!(
            unavailable_screen.contains("[UNAVAILABLE] Advisory data unavailable"),
            "{unavailable_screen}"
        );
        assert_eq!(
            unavailable_screen.matches("for these versions").count(),
            1,
            "{unavailable_screen}"
        );
        assert!(
            unavailable_screen.contains("does not mean no advisories exist"),
            "{unavailable_screen}"
        );
        assert!(!unavailable_screen.contains("No advisories found"));

        assert!(view.handle(key(KeyCode::Char('r'))));
        assert!(view.poll(|request| Some((request, Ok(clean_report())))));
        let clean_screen = draw(&mut view, 100, 20);
        assert!(
            clean_screen.contains("No advisories found"),
            "{clean_screen}"
        );
        assert!(
            clean_screen.contains("matched 0 advisories"),
            "{clean_screen}"
        );
        assert!(!clean_screen.contains("[UNAVAILABLE]"));

        // A failed refresh keeps the old snapshot and must say so at any size.
        assert!(view.handle(key(KeyCode::Char('r'))));
        let stale = VulnReachabilityReport {
            online: true,
            advisory_data_age_seconds: Some(200_000),
            note: Some("OSV batch lookup failed; check connectivity and retry.".to_owned()),
            ..clean_report()
        };
        assert!(view.poll(|request| Some((request, Ok(stale)))));
        for (width, height) in [(160, 50), (120, 40), (100, 30), (80, 24), (80, 12), (36, 6)] {
            let screen = draw(&mut view, width, height);
            assert!(
                screen.contains("OSV refresh FAILED"),
                "{width}x{height}: {screen}"
            );
            assert!(!screen.contains("No advisories found"), "{screen}");
        }

        reload(&mut view, Err("index locked".to_owned()));
        for height in [3, 6] {
            let screen = draw(&mut view, 36, height);
            assert!(screen.contains("OSV refresh FAILED"), "{screen}");
            assert!(screen.contains("CHECK FAILED"), "{screen}");
        }
        if let Some(Ok(report)) = &mut view.report {
            report.borrowed_index = Some("main".to_owned());
        }
        for height in [3, 6] {
            let screen = draw(&mut view, 36, height);
            assert!(screen.contains("NOT THIS BRANCH, CHECK FAILED"), "{screen}");
            assert!(screen.contains("OSV refresh FAILED"), "{screen}");
        }

        let mut view = VulnReachabilityView::new(false);
        assert!(view.poll(|request| Some((request, Err("Project is not initialized".to_owned())))));
        let error_screen = draw(&mut view, 100, 20);
        assert!(
            error_screen.contains("Vulnerability check failed"),
            "{error_screen}"
        );
        assert!(
            error_screen.contains("Project is not initialized"),
            "{error_screen}"
        );
    }
}
