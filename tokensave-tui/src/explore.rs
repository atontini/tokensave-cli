//! Interactive browser over a host-provided, read-only symbol index.

use std::collections::VecDeque;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

mod constants {
    pub(super) const DETAIL_WIDTH: u16 = 92;
    pub(super) const HISTORY_LIMIT: usize = 32;
    pub(super) const QUERY_BYTES: usize = 1024;
    /// Rows for the query, the list tabs and the key hints.
    pub(super) const CONTROL_ROWS: u16 = 3;
    /// Rows the header leaves for the list: one relationship.
    pub(super) const MIN_LIST_ROWS: u16 = 3;
}

pub(crate) const SHORTCUTS: &[&str] = &[
    "/  Edit query, Enter to search",
    "Tab / Shift+Tab  Results, Callers, Callees, Impact, Dead code",
    "Up / Down  Select a row or scroll details",
    "Enter  Inspect a result or follow a graph row",
    "D  Read the details and the selected row in full",
    "Esc / Backspace  Return to the list or previous symbol",
    "R  Reload the index view",
];

/// A relationship list of one symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExploreRelation {
    Callers,
    Callees,
    Impact,
}

/// A single background read requested by Explore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExploreRequest {
    Search(String),
    Focus(String),
    Related(String, ExploreRelation),
    DeadCode,
}

/// One bounded list and its coverage.
pub struct ExploreRows<T> {
    pub rows: Vec<T>,
    pub limit: usize,
    pub truncated: bool,
}

/// A navigable row with optional evidence for its relationship to the focus.
pub struct ExploreRow {
    pub id: String,
    pub title: String,
    pub location: String,
    pub evidence: Option<String>,
}

/// Presentation data for the selected symbol.
pub struct ExploreDetail {
    pub title: String,
    pub lines: Vec<String>,
    pub impact_depth: u32,
}

/// Read-only index identity and warnings.
pub struct ExploreIndex {
    pub project: String,
    pub branch: Option<String>,
    pub last_index_at: Option<u64>,
    /// Identifies the index content; rows of different revisions must not mix.
    pub revision: String,
    pub warnings: Vec<String>,
}

/// The result of one background read.
pub enum ExploreUpdate {
    Search {
        index: ExploreIndex,
        matches: ExploreRows<ExploreRow>,
    },
    Focus(Box<ExploreDetail>),
    Related(ExploreRows<ExploreRow>),
    DeadCode(ExploreRows<ExploreRow>),
}

/// Why a background read has no result.
pub enum ExploreFailure {
    /// The index changed after the search that the request belongs to.
    IndexChanged,
    /// The requested symbol is not in the index.
    SymbolMissing,
    Unavailable(String),
    Error(String),
}

/// Results carry the request generation so superseded work can be discarded.
pub type ExplorePoll = Option<(u64, Result<ExploreUpdate, ExploreFailure>)>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    Results,
    Callers,
    Callees,
    Impact,
    DeadCode,
}

impl Panel {
    const ALL: [Self; 5] = [
        Self::Results,
        Self::Callers,
        Self::Callees,
        Self::Impact,
        Self::DeadCode,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Results => "Results",
            Self::Callers => "Callers",
            Self::Callees => "Callees",
            Self::Impact => "Impact",
            Self::DeadCode => "Dead code",
        }
    }

    /// The relationship list to read, with the name of one of its rows.
    fn relation(self) -> Option<(ExploreRelation, &'static str)> {
        match self {
            Self::Callers => Some((ExploreRelation::Callers, "caller")),
            Self::Callees => Some((ExploreRelation::Callees, "callee")),
            Self::Impact => Some((ExploreRelation::Impact, "impact")),
            Self::Results | Self::DeadCode => None,
        }
    }

    fn cycle(self, backwards: bool) -> Self {
        let count = Self::ALL.len();
        let step = if backwards { count - 1 } else { 1 };
        Self::ALL[(self as usize + step) % count]
    }
}

struct HistoryEntry {
    id: Option<String>,
    panel: Panel,
    selected: usize,
}

#[derive(Default)]
pub(crate) struct ExploreView {
    query: String,
    edit: Option<String>,
    generation: u64,
    index: Option<ExploreIndex>,
    matches: Option<ExploreRows<ExploreRow>>,
    dead_code: Option<ExploreRows<ExploreRow>>,
    focus: Option<String>,
    detail: Option<Box<ExploreDetail>>,
    /// The list of the current relationship panel, read when it is opened.
    related: Option<ExploreRows<ExploreRow>>,
    failure: Option<ExploreFailure>,
    panel: Panel,
    selected: usize,
    result_selected: usize,
    history: VecDeque<HistoryEntry>,
    detail_scroll: Option<u16>,
    /// Whether the open details include the selected row.
    reading_row: bool,
    wide: bool,
    /// Whether the last frame had no space for the selected row.
    rows_hidden: bool,
    /// Whether a sync replaced the rows the user was browsing.
    index_changed: bool,
    /// The list and symbol to open again after such a sync.
    place: Option<(Panel, Option<String>)>,
    /// Whether the focus comes from `place` and may no longer exist.
    restored: bool,
}

impl ExploreView {
    pub(crate) fn new(query: Option<String>) -> Self {
        Self {
            query: query.unwrap_or_default().trim().to_owned(),
            ..Self::default()
        }
    }

    pub(crate) fn reload(&mut self) {
        self.index = None;
        self.matches = None;
        self.dead_code = None;
        self.panel = Panel::Results;
        self.selected = 0;
        self.result_selected = 0;
        self.history.clear();
        self.detail_scroll = None;
        self.index_changed = false;
        self.place = None;
        self.restored = false;
        self.set_focus(None);
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.failure = None;
    }

    fn set_focus(&mut self, id: Option<String>) {
        self.focus = id;
        self.detail = None;
        self.related = None;
        self.invalidate();
    }

    /// Record the open symbol and its list position for Backspace.
    fn remember(&mut self, panel: Panel, selected: usize) {
        if self.history.len() == constants::HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(HistoryEntry {
            id: self.focus.take(),
            panel,
            selected,
        });
    }

    fn request(&self) -> Option<ExploreRequest> {
        if self.failure.is_some() {
            return None;
        }
        if self.matches.is_none() {
            return Some(ExploreRequest::Search(self.query.clone()));
        }
        if self.panel == Panel::DeadCode && self.dead_code.is_none() {
            return Some(ExploreRequest::DeadCode);
        }
        let focus = self.focus.as_ref()?;
        if self.detail.is_none() {
            return Some(ExploreRequest::Focus(focus.clone()));
        }
        let (relation, _) = self.panel.relation().filter(|_| self.related.is_none())?;
        Some(ExploreRequest::Related(focus.clone(), relation))
    }

    pub(crate) fn poll(
        &mut self,
        load: impl FnOnce(u64, ExploreRequest, Option<&str>) -> ExplorePoll,
    ) -> bool {
        let Some(request) = self.request() else {
            return false;
        };
        let revision = self.index.as_ref().map(|index| index.revision.as_str());
        let Some((generation, update)) = load(self.generation, request, revision) else {
            return false;
        };
        if generation != self.generation {
            return false;
        }
        match update {
            Ok(ExploreUpdate::Search { index, matches }) => {
                let mut id = matches.rows.first().map(|row| row.id.clone());
                if let Some((panel, focus)) = self.place.take() {
                    let result = matches
                        .rows
                        .iter()
                        .position(|row| Some(&row.id) == focus.as_ref());
                    self.result_selected = result.unwrap_or(0);
                    // Only the relationship lists need the symbol.
                    if focus.is_some() || panel == Panel::DeadCode {
                        self.panel = panel;
                    }
                    if self.panel == Panel::Results {
                        self.selected = self.result_selected;
                    }
                    if focus.is_some() && (result.is_some() || panel != Panel::Results) {
                        self.restored = true;
                        id = focus;
                    }
                }
                self.index = Some(index);
                self.matches = Some(matches);
                self.set_focus(id);
            }
            Ok(ExploreUpdate::Focus(detail)) => {
                self.detail = Some(detail);
                self.restored = false;
            }
            Ok(ExploreUpdate::Related(rows)) => {
                self.selected = self.selected.min(rows.rows.len().saturating_sub(1));
                self.related = Some(rows);
            }
            Ok(ExploreUpdate::DeadCode(rows)) => self.dead_code = Some(rows),
            Err(ExploreFailure::IndexChanged) => {
                let place = (self.panel, self.focus.take());
                self.reload();
                self.index_changed = true;
                self.place = Some(place);
            }
            Err(ExploreFailure::SymbolMissing) if self.restored => {
                // The sync removed the symbol, so use the first result instead.
                self.restored = false;
                if self.panel != Panel::DeadCode {
                    self.panel = Panel::Results;
                    self.selected = 0;
                }
                self.result_selected = 0;
                let first = self
                    .matches
                    .as_ref()
                    .and_then(|matches| matches.rows.first());
                let id = first.map(|row| row.id.clone());
                self.set_focus(id);
            }
            Err(error) => self.failure = Some(error),
        }
        true
    }

    fn rows(&self) -> Option<&ExploreRows<ExploreRow>> {
        match self.panel {
            Panel::Results => self.matches.as_ref(),
            Panel::Callers | Panel::Callees | Panel::Impact => self.related.as_ref(),
            Panel::DeadCode => self.dead_code.as_ref(),
        }
    }

    fn row(&self) -> Option<&ExploreRow> {
        self.rows()?.rows.get(self.selected)
    }

    pub(crate) fn handle_query_key(&mut self, key: KeyEvent) -> Option<bool> {
        let edit = self.edit.as_mut()?;
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        match key.code {
            KeyCode::Esc => self.edit = None,
            KeyCode::Enter => {
                self.query = edit.trim().to_owned();
                self.edit = None;
                self.reload();
            }
            KeyCode::Backspace => {
                edit.pop();
            }
            KeyCode::Char(ch) if edit.len() + ch.len_utf8() <= constants::QUERY_BYTES => {
                edit.push(ch)
            }
            _ => return Some(false),
        }
        Some(true)
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('/') => self.edit = Some(self.query.clone()),
            KeyCode::Char('r' | 'R') => self.reload(),
            KeyCode::Tab | KeyCode::BackTab if self.index.is_some() => {
                let left = (self.panel, self.selected);
                self.panel = self.panel.cycle(key.code == KeyCode::BackTab);
                self.related = None;
                self.selected = 0;
                self.detail_scroll = None;
                self.invalidate();
                if self.panel == Panel::Results {
                    self.selected = self.result_selected;
                    let id = self.row().map(|row| row.id.clone());
                    // The details must describe the highlighted result.
                    // Backspace still returns to the symbol that was open.
                    if id != self.focus {
                        self.remember(left.0, left.1);
                        self.set_focus(id);
                    }
                }
            }
            // The keys below act on a row that must be on screen.
            KeyCode::Enter | KeyCode::Up | KeyCode::Down | KeyCode::Char('d' | 'D')
                if self.rows_hidden =>
            {
                return false;
            }
            KeyCode::Char('d' | 'D') if self.detail_scroll.is_none() => {
                // Dead-code details describe a row, the others the focus.
                let readable = match self.panel {
                    Panel::DeadCode => self.row().is_some(),
                    _ => self.focus.is_some(),
                };
                if !readable {
                    return false;
                }
                self.detail_scroll = Some(0);
                self.reading_row = true;
            }
            KeyCode::Enter if self.panel == Panel::Results && self.focus.is_some() => {
                self.detail_scroll = Some(0);
                self.reading_row = false;
            }
            KeyCode::Enter if self.detail_scroll.is_none() => {
                let Some(row) = self.row() else { return false };
                let id = row.id.clone();
                self.remember(self.panel, self.selected);
                if self.panel == Panel::DeadCode {
                    self.panel = Panel::Callers;
                }
                self.selected = 0;
                self.set_focus(Some(id));
                self.detail_scroll = (!self.wide).then_some(0);
                self.reading_row = false;
            }
            KeyCode::Esc if self.detail_scroll.is_some() => {
                self.detail_scroll = None;
            }
            KeyCode::Esc | KeyCode::Backspace => {
                let Some(previous) = self.history.pop_back() else {
                    return false;
                };
                self.panel = previous.panel;
                self.selected = previous.selected;
                self.detail_scroll = None;
                self.set_focus(previous.id);
            }
            KeyCode::Up | KeyCode::Down if self.detail_scroll.is_some() => {
                self.detail_scroll = self.detail_scroll.map(|offset| match key.code {
                    KeyCode::Up => offset.saturating_sub(1),
                    _ => offset.saturating_add(1),
                });
            }
            KeyCode::Up | KeyCode::Down => {
                let count = self.rows().map_or(0, |rows| rows.rows.len());
                let selected = match key.code {
                    KeyCode::Up => self.selected.saturating_sub(1),
                    _ => (self.selected + 1).min(count.saturating_sub(1)),
                };
                if selected != self.selected {
                    self.selected = selected;
                    if self.panel == Panel::Results {
                        self.result_selected = selected;
                        self.history.clear();
                        self.set_focus(self.row().map(|row| row.id.clone()));
                    }
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [header, query, tabs, body, footer] = Layout::vertical([
            Constraint::Length(self.header_height(area, theme)),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        self.render_header(frame, header, theme);
        let query_text = match &self.edit {
            Some(edit) => format!("Search > {edit}_"),
            None if self.query.is_empty() => "/ Search symbols".into(),
            None => format!("Query  {}", self.query),
        };
        // While typing, a long query scrolls so that its end stays visible.
        let query_text = Line::raw(query_text);
        let hidden = if self.edit.is_some() {
            query_text.width().saturating_sub(usize::from(query.width))
        } else {
            0
        };
        let query_line = Paragraph::new(query_text).style(theme.accent());
        frame.render_widget(
            query_line.scroll((0, u16::try_from(hidden).unwrap_or(u16::MAX))),
            query,
        );
        let labels = Panel::ALL.map(|panel| {
            if panel == self.panel {
                format!("[{}]", panel.label())
            } else {
                panel.label().into()
            }
        });
        let heading = labels.join("  ");
        let heading = if heading.len() <= usize::from(tabs.width) {
            heading
        } else {
            format!("[{}]  Tab Switch lists", self.panel.label())
        };
        frame.render_widget(Paragraph::new(heading).style(theme.accent()), tabs);
        let controls = if self.edit.is_some() {
            "Enter Search  Esc Cancel"
        } else if self.detail_scroll.is_some() {
            "Up/Down Scroll  Esc List  Backspace Previous"
        } else if body.height == 0 && self.failure.is_none() {
            "Enlarge the terminal to browse"
        } else {
            "/ Search  Tab Lists  Enter Open  D Details  Esc Back  R Reload"
        };
        frame.render_widget(Paragraph::new(controls), footer);

        if let Some(failure) = &self.failure {
            let text = match failure {
                // `poll` reloads instead of storing this one.
                ExploreFailure::IndexChanged => "The index changed. Press R to reload.".into(),
                ExploreFailure::SymbolMissing => {
                    "Symbol no longer exists in this index. Press R to reload.".into()
                }
                ExploreFailure::Unavailable(reason) => format!("Index unavailable: {reason}"),
                ExploreFailure::Error(reason) => format!("Explore error: {reason}"),
            };
            frame.render_widget(
                Paragraph::new(text)
                    .style(theme.error())
                    .wrap(Wrap { trim: true }),
                body,
            );
            return;
        }

        self.rows_hidden = body.height == 0;
        if self.rows_hidden {
            return;
        }
        self.wide = area.width >= constants::DETAIL_WIDTH;
        if self.wide {
            let [list, detail] =
                Layout::horizontal([Constraint::Percentage(45), Constraint::Min(0)])
                    .spacing(2)
                    .areas(body);
            self.render_rows(frame, list, theme);
            self.render_detail(frame, detail, theme);
        } else if self.detail_scroll.is_some() {
            self.render_detail(frame, body, theme);
        } else {
            self.render_rows(frame, body, theme);
        }
    }

    fn header_height(&self, area: Rect, theme: Theme) -> u16 {
        let Some(index) = &self.index else { return 1 };
        let paragraph = Paragraph::new(self.header_lines(index, theme)).wrap(Wrap { trim: true });
        let lines = u16::try_from(paragraph.line_count(area.width)).unwrap_or(u16::MAX);
        lines.min(
            area.height
                .saturating_sub(constants::CONTROL_ROWS + constants::MIN_LIST_ROWS),
        )
    }

    /// Warnings come first, so that a short terminal cuts the identity instead.
    fn header_lines<'a>(&self, index: &'a ExploreIndex, theme: Theme) -> Vec<Line<'a>> {
        let date = index
            .last_index_at
            .and_then(|ts| i64::try_from(ts).ok())
            .and_then(|ts| time::OffsetDateTime::from_unix_timestamp(ts).ok())
            .map_or_else(
                || "unavailable".into(),
                |stamp| {
                    format!(
                        "{} {:02}:{:02} UTC",
                        stamp.date(),
                        stamp.hour(),
                        stamp.minute()
                    )
                },
            );
        let mut lines = Vec::new();
        if self.index_changed {
            lines.push(Line::styled(
                "The index changed, so the results were reloaded",
                theme.warning(),
            ));
        }
        lines.extend(
            index
                .warnings
                .iter()
                .map(|warning| Line::styled(format!("Warning: {warning}"), theme.warning())),
        );
        lines.extend([
            Line::raw(format!("Project  {} | Read-only", index.project)),
            Line::raw(format!(
                "Index branch  {} | Last indexed  {date}",
                index.branch.as_deref().unwrap_or("unavailable")
            )),
        ]);
        lines
    }

    fn render_header(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let lines = self.index.as_ref().map_or_else(
            || vec![Line::raw("Read-only graph")],
            |index| self.header_lines(index, theme),
        );
        frame.render_widget(
            Paragraph::new(lines)
                .style(theme.accent())
                .wrap(Wrap { trim: true }),
            area,
        );
    }

    fn render_rows(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let Some(rows) = self.rows() else {
            let text = if self.index.is_none() {
                "Loading index..."
            } else if self.panel == Panel::DeadCode {
                "Loading dead-code candidates..."
            } else if self.detail.is_some() {
                "Loading relationships..."
            } else if self.focus.is_some() {
                "Loading symbol..."
            } else {
                "Select a symbol to browse the graph."
            };
            frame.render_widget(Paragraph::new(text), area);
            return;
        };
        let mut lines = Vec::new();
        if self.panel == Panel::DeadCode {
            lines.extend(
                [
                    "Non-public fns, no trait methods",
                    "Dynamic use is not covered",
                ]
                .map(|line| Line::styled(line, theme.accent())),
            );
        }
        if self.panel == Panel::Impact
            && let Some(detail) = &self.detail
        {
            lines.push(Line::styled(
                format!("Incoming impact | Up to {} hops", detail.impact_depth),
                theme.accent(),
            ));
        }
        if rows.truncated {
            lines.push(Line::raw(format!("Truncated to {} rows", rows.limit)));
        }
        if rows.rows.is_empty() {
            let text = match self.panel {
                Panel::Results if self.query.is_empty() => "Press / to enter a symbol query.",
                Panel::Results => "No matching symbols.",
                Panel::DeadCode => "No dead-code candidates.",
                _ => "No indexed relationships.",
            };
            lines.push(Line::raw(text));
        }
        let row_height = if self.panel.relation().is_some() {
            3
        } else {
            2
        };
        let visible = usize::from(area.height).saturating_sub(lines.len()) / row_height;
        if visible == 0
            && let Some(row) = self.row()
        {
            // The selected row stays on screen in any height; D shows it in full.
            let evidence = row.evidence.as_deref().unwrap_or_default();
            lines.truncate(usize::from(area.height).saturating_sub(1));
            lines.push(Line::styled(
                format!("> {}  {}  {evidence}", row.title, row.location),
                theme.selected(),
            ));
            frame.render_widget(Paragraph::new(lines), area);
            return;
        }
        let first = self.selected.saturating_sub(visible.saturating_sub(1));
        for (index, row) in rows.rows.iter().enumerate().skip(first).take(visible) {
            let current = index == self.selected;
            let marker = if current { ">" } else { " " };
            let style = if current && self.detail_scroll.is_none() {
                theme.selected()
            } else {
                theme.canvas()
            };
            lines.push(Line::styled(format!("{marker} {}", row.title), style));
            lines.push(Line::styled(format!("  {}", row.location), style));
            if let Some(evidence) = &row.evidence {
                lines.push(Line::styled(format!("  {evidence}"), style));
            }
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn render_detail(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let reading = self.detail_scroll.is_some();
        let mut lines = Vec::new();
        if self.panel == Panel::DeadCode {
            let Some(row) = self.row() else { return };
            let marker = if reading { "> " } else { "" };
            lines.extend([
                Line::raw(format!("{marker}{}", row.title)),
                Line::raw(row.location.as_str()),
            ]);
            if !reading {
                lines.push(Line::raw("Enter to explore candidate"));
            }
        } else {
            let Some(detail) = &self.detail else {
                if self.focus.is_some() {
                    frame.render_widget(Paragraph::new("Loading symbol details..."), area);
                }
                return;
            };
            if (!reading || self.reading_row)
                && let Some((_, name)) = self.panel.relation()
                && let Some(row) = self.row()
            {
                if reading {
                    lines.push(Line::styled(
                        format!("Selected {name}  {}", row.title),
                        theme.accent(),
                    ));
                    lines.push(Line::raw(row.location.as_str()));
                }
                lines.extend(row.evidence.as_deref().map(Line::raw));
            }
            let prefix = if reading { "> Focus" } else { "Focus" };
            let title = Line::styled(format!("{prefix}  {}", detail.title), theme.accent());
            // The list already names the selected row when both are on screen.
            lines.insert(if reading { lines.len() } else { 0 }, title);
            lines.extend(detail.lines.iter().map(|line| Line::raw(line.as_str())));
        }
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let maximum = paragraph
            .line_count(area.width)
            .saturating_sub(usize::from(area.height));
        let scroll = self
            .detail_scroll
            .map(|offset| offset.min(u16::try_from(maximum).unwrap_or(u16::MAX)));
        frame.render_widget(paragraph.scroll((scroll.unwrap_or(0), 0)), area);
        self.detail_scroll = scroll;
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn rows(items: Vec<ExploreRow>) -> ExploreRows<ExploreRow> {
        ExploreRows {
            rows: items,
            limit: 1,
            truncated: false,
        }
    }

    fn row(id: &str) -> ExploreRow {
        ExploreRow {
            id: id.into(),
            title: id.into(),
            location: format!("src/{id}.rs:12  function"),
            evidence: None,
        }
    }

    fn matches(items: Vec<ExploreRow>) -> ExploreUpdate {
        ExploreUpdate::Search {
            index: ExploreIndex {
                project: "fixture".into(),
                branch: Some("main".into()),
                last_index_at: Some(1),
                revision: "one".into(),
                warnings: vec!["Fallback index".into()],
            },
            matches: rows(items),
        }
    }

    fn detail(id: &str) -> ExploreUpdate {
        ExploreUpdate::Focus(Box::new(ExploreDetail {
            title: id.into(),
            lines: vec!["Source preview".into(), format!("12  fn {id}() {{}}")],
            impact_depth: 2,
        }))
    }

    /// Answer the request for the list of `id` that the panel has just opened.
    fn load_related(view: &mut ExploreView, id: &str, relation: ExploreRelation) {
        let items = match relation {
            ExploreRelation::Callers => vec![ExploreRow {
                evidence: Some("calls | line 9 | heuristic".into()),
                ..row("caller")
            }],
            _ => Vec::new(),
        };
        let list = ExploreRows {
            truncated: !items.is_empty(),
            ..rows(items)
        };
        load(
            view,
            ExploreRequest::Related(id.into(), relation),
            ExploreUpdate::Related(list),
        );
    }

    fn key(view: &mut ExploreView, code: KeyCode) {
        assert!(
            view.handle(KeyEvent::new(code, KeyModifiers::NONE)),
            "{code:?}"
        );
    }

    fn load(view: &mut ExploreView, expected: ExploreRequest, update: ExploreUpdate) {
        assert!(view.poll(|generation, request, _| {
            assert_eq!(request, expected);
            Some((generation, Ok(update)))
        }));
    }

    fn draw(view: &mut ExploreView, width: u16) -> String {
        draw_at(view, width, 20)
    }

    fn draw_at(view: &mut ExploreView, width: u16, height: u16) -> String {
        let Ok(mut terminal) = Terminal::new(TestBackend::new(width, height));
        assert!(
            terminal
                .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
                .is_ok()
        );
        terminal.backend().to_string()
    }

    #[test]
    fn browse_graph_in_wide_and_narrow_layouts_and_return_to_previous_symbol() {
        let mut view = ExploreView::new(Some("sample".into()));
        load(
            &mut view,
            ExploreRequest::Search("sample".into()),
            matches(vec![row("sample")]),
        );
        load(
            &mut view,
            ExploreRequest::Focus("sample".into()),
            detail("sample"),
        );
        let wide = draw(&mut view, 120);
        assert!(wide.contains("> sample"));
        assert!(wide.contains("Last indexed"));
        assert!(wide.contains("Fallback index"));
        assert!(wide.contains("fn sample()"));

        let narrow = draw(&mut view, 40);
        assert!(narrow.contains("> sample"));
        assert!(!narrow.contains("fn sample()"));
        key(&mut view, KeyCode::Enter);
        assert!(draw(&mut view, 40).contains("fn sample()"));
        key(&mut view, KeyCode::Esc);
        key(&mut view, KeyCode::Tab);
        load_related(&mut view, "sample", ExploreRelation::Callers);
        let narrow = draw(&mut view, 40);
        assert!(narrow.contains("Truncated to 1 rows"));
        assert!(narrow.contains("calls | line 9 | heuristic"));
        assert!(narrow.contains("> caller"));

        key(&mut view, KeyCode::Enter);
        load(
            &mut view,
            ExploreRequest::Focus("caller".into()),
            detail("caller"),
        );
        assert!(draw(&mut view, 40).contains("fn caller()"));
        key(&mut view, KeyCode::Backspace);
        load(
            &mut view,
            ExploreRequest::Focus("sample".into()),
            detail("sample"),
        );
        assert!(draw(&mut view, 120).contains("fn sample()"));

        load_related(&mut view, "sample", ExploreRelation::Callers);
        key(&mut view, KeyCode::Tab);
        assert!(draw(&mut view, 120).contains("Loading relationships"));
        load_related(&mut view, "sample", ExploreRelation::Callees);
        assert!(draw(&mut view, 120).contains("No indexed relationships"));
        key(&mut view, KeyCode::Tab);
        load_related(&mut view, "sample", ExploreRelation::Impact);
        assert!(draw(&mut view, 120).contains("Up to 2 hops"));
        key(&mut view, KeyCode::Tab);
        load(
            &mut view,
            ExploreRequest::DeadCode,
            ExploreUpdate::DeadCode(rows(vec![row("unused")])),
        );
        let wide = draw(&mut view, 120);
        assert!(wide.contains("Dynamic use is not covered"));
        assert!(wide.contains("> unused"));
    }

    fn view_with_callers() -> ExploreView {
        let mut view = ExploreView::new(Some("sample".into()));
        load(
            &mut view,
            ExploreRequest::Search("sample".into()),
            matches(vec![row("sample")]),
        );
        load(
            &mut view,
            ExploreRequest::Focus("sample".into()),
            detail("sample"),
        );
        key(&mut view, KeyCode::Tab);
        load_related(&mut view, "sample", ExploreRelation::Callers);
        view
    }

    #[test]
    fn a_changed_index_replaces_every_cached_row() {
        let mut view = view_with_callers();
        key(&mut view, KeyCode::Tab);
        assert!(view.poll(|generation, _, revision| {
            assert_eq!(revision, Some("one"));
            Some((generation, Err(ExploreFailure::IndexChanged)))
        }));
        assert!(!draw(&mut view, 120).contains("sample()"));
        load(
            &mut view,
            ExploreRequest::Search("sample".into()),
            matches(vec![row("renamed")]),
        );
        // The symbol that was open is tried first, and no longer exists.
        assert!(view.poll(|generation, request, _| {
            assert_eq!(request, ExploreRequest::Focus("sample".into()));
            Some((generation, Err(ExploreFailure::SymbolMissing)))
        }));
        load(
            &mut view,
            ExploreRequest::Focus("renamed".into()),
            detail("renamed"),
        );
        assert!(draw(&mut view, 120).contains("The index changed"));
        key(&mut view, KeyCode::Char('r'));
        assert!(!view.index_changed);
    }

    #[test]
    fn a_changed_index_keeps_the_open_list_when_its_symbol_remains() {
        let mut view = view_with_callers();
        key(&mut view, KeyCode::Tab);
        let changed = |view: &mut ExploreView| {
            assert!(
                view.poll(|generation, _, _| Some((generation, Err(ExploreFailure::IndexChanged))))
            );
            let rows = matches(vec![row("other"), row("sample")]);
            load(view, ExploreRequest::Search("sample".into()), rows);
        };
        changed(&mut view);
        load(
            &mut view,
            ExploreRequest::Focus("sample".into()),
            detail("sample"),
        );
        load_related(&mut view, "sample", ExploreRelation::Callees);
        let screen = draw(&mut view, 120);
        assert!(screen.contains("[Callees]"), "{screen}");
        assert!(screen.contains("fn sample()"), "{screen}");
        key(&mut view, KeyCode::BackTab);
        key(&mut view, KeyCode::BackTab);
        assert!(draw(&mut view, 120).contains("> sample"));

        // Without the symbol, the view starts from the first result.
        key(&mut view, KeyCode::Tab);
        changed(&mut view);
        assert!(view.poll(|generation, request, _| {
            assert_eq!(request, ExploreRequest::Focus("sample".into()));
            Some((generation, Err(ExploreFailure::SymbolMissing)))
        }));
        load(
            &mut view,
            ExploreRequest::Focus("other".into()),
            detail("other"),
        );
        let screen = draw(&mut view, 120);
        assert!(
            screen.contains("[Results]") && screen.contains("> other"),
            "{screen}"
        );
    }

    #[test]
    fn a_changed_index_keeps_dead_code_open_without_its_symbol() {
        for has_results in [true, false] {
            let mut view = view_with_callers();
            for _ in 0..3 {
                key(&mut view, KeyCode::Tab);
            }
            if !has_results {
                view.set_focus(None);
            }
            assert!(
                view.poll(|generation, _, _| Some((generation, Err(ExploreFailure::IndexChanged))))
            );
            load(
                &mut view,
                ExploreRequest::Search("sample".into()),
                matches(has_results.then(|| row("other")).into_iter().collect()),
            );
            load(
                &mut view,
                ExploreRequest::DeadCode,
                ExploreUpdate::DeadCode(rows(vec![row("unused")])),
            );
            if has_results {
                assert!(view.poll(|generation, request, _| {
                    assert_eq!(request, ExploreRequest::Focus("sample".into()));
                    Some((generation, Err(ExploreFailure::SymbolMissing)))
                }));
                assert_eq!(view.request(), Some(ExploreRequest::Focus("other".into())));
            }
            let screen = draw(&mut view, 120);
            assert!(screen.contains("[Dead code]"), "{screen}");
            assert!(screen.contains("> unused"), "{screen}");
        }

        // Another failure is an error, not a missing symbol.
        let mut view = view_with_callers();
        key(&mut view, KeyCode::Tab);
        assert!(
            view.poll(|generation, _, _| Some((generation, Err(ExploreFailure::IndexChanged))))
        );
        load(
            &mut view,
            ExploreRequest::Search("sample".into()),
            matches(vec![row("other")]),
        );
        assert!(view.poll(|generation, _, _| Some((
            generation,
            Err(ExploreFailure::Error("Database read failed".into()))
        ))));
        assert!(draw(&mut view, 120).contains("Database read failed"));
    }

    #[test]
    fn a_long_query_shows_its_end_while_typing() {
        let mut view = view_with_callers();
        key(&mut view, KeyCode::Char('/'));
        for character in "a".repeat(60).chars().chain("the_end".chars()) {
            view.handle_query_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        assert!(draw(&mut view, 40).contains("the_end_"));
    }

    #[test]
    fn details_need_a_dead_code_row() {
        let mut view = view_with_callers();
        for _ in 0..3 {
            key(&mut view, KeyCode::Tab);
        }
        let details = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE);
        assert!(!view.handle(details));
        assert!(draw(&mut view, 40).contains("Loading dead-code candidates"));
        load(
            &mut view,
            ExploreRequest::DeadCode,
            ExploreUpdate::DeadCode(rows(vec![row("unused")])),
        );
        for width in [36, 40, 100] {
            let list = draw(&mut view, width);
            assert!(
                list.contains("Non-public fns, no trait methods"),
                "{width}\n{list}"
            );
            assert!(
                list.contains("Dynamic use is not covered"),
                "{width}\n{list}"
            );
        }
        assert!(view.handle(details));
        assert!(draw(&mut view, 40).contains("src/unused.rs"));
        let title = row("unused").title;
        assert_eq!(
            draw(&mut view, 100).matches(&format!("> {title}")).count(),
            2
        );
    }

    #[test]
    fn a_short_terminal_shows_the_row_that_keys_act_on() {
        for width in [120, 80, 40] {
            let mut view = view_with_callers();
            for height in [20, 10, 8, 7, 6, 5, 4] {
                let screen = draw_at(&mut view, width, height);
                assert!(screen.contains("> caller"), "{width}x{height}\n{screen}");
            }
            assert!(draw_at(&mut view, width, 7).contains("Fallback index"));
            let short = draw_at(&mut view, width, 3);
            assert!(short.contains("Enlarge the terminal to browse"), "{short}");
            assert!(!short.contains("Details"), "{short}");
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            assert!(!view.handle(enter));
            draw_at(&mut view, width, 4);
            assert!(view.handle(enter));
        }
    }

    #[test]
    fn details_and_edge_evidence_can_be_read_from_a_relationship_list() {
        let mut view = view_with_callers();
        for line in 0..30 {
            if let Some(detail) = &mut view.detail {
                detail.lines.push(format!("evidence {line}"));
            }
        }
        assert!(!draw(&mut view, 120).contains("evidence 29"));
        key(&mut view, KeyCode::Char('d'));
        for width in [120, 80, 16, 120] {
            let screen = draw(&mut view, width);
            assert!(screen.contains("Selected caller"), "{screen}");
            assert!(screen.contains("heuristic"), "{screen}");
        }
        for _ in 0..40 {
            key(&mut view, KeyCode::Down);
        }
        assert!(draw(&mut view, 120).contains("evidence 29"));
        key(&mut view, KeyCode::Esc);
        assert!(draw(&mut view, 120).contains("> caller"));
    }

    #[test]
    fn returning_to_results_shows_the_highlighted_result() {
        let mut view = ExploreView::new(Some("sample".into()));
        load(
            &mut view,
            ExploreRequest::Search("sample".into()),
            matches(vec![row("sample")]),
        );
        load(
            &mut view,
            ExploreRequest::Focus("sample".into()),
            detail("sample"),
        );
        key(&mut view, KeyCode::Tab);
        load_related(&mut view, "sample", ExploreRelation::Callers);
        key(&mut view, KeyCode::Enter);
        load(
            &mut view,
            ExploreRequest::Focus("caller".into()),
            detail("caller"),
        );
        key(&mut view, KeyCode::BackTab);
        load(
            &mut view,
            ExploreRequest::Focus("sample".into()),
            detail("sample"),
        );
        let screen = draw(&mut view, 120);
        assert!(screen.contains("> sample"));
        assert!(screen.contains("fn sample()"));
        key(&mut view, KeyCode::Backspace);
        load(
            &mut view,
            ExploreRequest::Focus("caller".into()),
            detail("caller"),
        );
        assert!(draw(&mut view, 120).contains("fn caller()"));
    }

    #[test]
    fn query_edit_captures_global_keys_and_discards_superseded_results() {
        let mut view = ExploreView::new(Some("old".into()));
        let mut old = 0;
        assert!(!view.poll(|generation, request, _| {
            assert_eq!(request, ExploreRequest::Search("old".into()));
            old = generation;
            None
        }));
        key(&mut view, KeyCode::Char('/'));
        for code in [
            KeyCode::Backspace,
            KeyCode::Backspace,
            KeyCode::Backspace,
            KeyCode::Char('q'),
            KeyCode::Char('1'),
            KeyCode::Char('?'),
            KeyCode::Enter,
        ] {
            assert_eq!(
                view.handle_query_key(KeyEvent::new(code, KeyModifiers::NONE)),
                Some(true)
            );
        }
        assert!(!view.poll(|generation, request, _| {
            assert_ne!(generation, old);
            assert_eq!(request, ExploreRequest::Search("q1?".into()));
            Some((old, Ok(matches(vec![row("obsolete")]))))
        }));
        assert!(draw(&mut view, 40).contains("Loading index"));
        load(
            &mut view,
            ExploreRequest::Search("q1?".into()),
            matches(Vec::new()),
        );
        assert!(draw(&mut view, 40).contains("No matching symbols"));
    }

    #[test]
    fn prompt_unavailable_and_error_states_are_distinct() {
        let mut view = ExploreView::default();
        load(
            &mut view,
            ExploreRequest::Search(String::new()),
            matches(Vec::new()),
        );
        assert!(draw(&mut view, 40).contains("Press / to enter a symbol query."));
        key(&mut view, KeyCode::Char('r'));
        assert!(view.poll(|generation, _, _| Some((
            generation,
            Err(ExploreFailure::Unavailable("Missing project index".into()))
        ))));
        assert!(draw(&mut view, 40).contains("Index unavailable"));
        key(&mut view, KeyCode::Char('r'));
        assert!(view.poll(|generation, _, _| Some((
            generation,
            Err(ExploreFailure::Error("Database read failed".into()))
        ))));
        assert!(draw(&mut view, 40).contains("Explore error: Database read failed"));
    }
}
