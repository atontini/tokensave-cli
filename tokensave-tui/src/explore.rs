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
}

pub(crate) const SHORTCUTS: &[&str] = &[
    "/  Edit query, Enter to search",
    "Tab / Shift+Tab  Results, Callers, Callees, Impact, Dead code",
    "Up / Down  Select a row or scroll details",
    "Enter  Inspect a result or follow a graph row",
    "Esc / Backspace  Return to the list or previous symbol",
    "R  Reload the index view",
];

/// A single background read requested by Explore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExploreRequest {
    Search(String),
    Focus(String),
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
    pub callers: ExploreRows<ExploreRow>,
    pub callees: ExploreRows<ExploreRow>,
    pub impact: ExploreRows<ExploreRow>,
    pub impact_depth: u32,
}

/// Read-only index identity and warnings.
pub struct ExploreIndex {
    pub project: String,
    pub branch: Option<String>,
    pub last_index_at: Option<u64>,
    pub warnings: Vec<String>,
}

/// The result of one background read.
pub enum ExploreUpdate {
    Search {
        index: ExploreIndex,
        matches: ExploreRows<ExploreRow>,
    },
    Focus(Box<ExploreDetail>),
    DeadCode(ExploreRows<ExploreRow>),
}

/// Distinguish an unavailable index from a failed read.
pub enum ExploreFailure {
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
    failure: Option<ExploreFailure>,
    panel: Panel,
    selected: usize,
    result_selected: usize,
    history: VecDeque<HistoryEntry>,
    detail_scroll: Option<u16>,
    wide: bool,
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
        self.set_focus(None);
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.failure = None;
    }

    fn set_focus(&mut self, id: Option<String>) {
        self.focus = id;
        self.detail = None;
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
        if self.detail.is_none() {
            return self.focus.clone().map(ExploreRequest::Focus);
        }
        None
    }

    pub(crate) fn poll(
        &mut self,
        load: impl FnOnce(u64, ExploreRequest, Option<&str>) -> ExplorePoll,
    ) -> bool {
        let Some(request) = self.request() else {
            return false;
        };
        let branch = self
            .index
            .as_ref()
            .and_then(|index| index.branch.as_deref());
        let Some((generation, update)) = load(self.generation, request, branch) else {
            return false;
        };
        if generation != self.generation {
            return false;
        }
        match update {
            Ok(ExploreUpdate::Search { index, matches }) => {
                let id = matches.rows.first().map(|row| row.id.clone());
                self.index = Some(index);
                self.matches = Some(matches);
                self.set_focus(id);
            }
            Ok(ExploreUpdate::Focus(detail)) => {
                self.detail = Some(detail);
                if let Some(rows) = self.rows() {
                    self.selected = self.selected.min(rows.rows.len().saturating_sub(1));
                }
            }
            Ok(ExploreUpdate::DeadCode(rows)) => self.dead_code = Some(rows),
            Err(error) => self.failure = Some(error),
        }
        true
    }

    fn rows(&self) -> Option<&ExploreRows<ExploreRow>> {
        match self.panel {
            Panel::Results => self.matches.as_ref(),
            Panel::Callers => Some(&self.detail.as_ref()?.callers),
            Panel::Callees => Some(&self.detail.as_ref()?.callees),
            Panel::Impact => Some(&self.detail.as_ref()?.impact),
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
            KeyCode::Enter if self.panel == Panel::Results && self.focus.is_some() => {
                self.detail_scroll = Some(0);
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
            Constraint::Length(self.header_height(area)),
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
        frame.render_widget(Paragraph::new(query_text).style(theme.accent()), query);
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
        } else {
            "/ Search  Tab Lists  Enter Open  Esc Back  R Reload"
        };
        frame.render_widget(Paragraph::new(controls), footer);

        if let Some(failure) = &self.failure {
            let text = match failure {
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

    fn header_height(&self, area: Rect) -> u16 {
        let Some(index) = &self.index else { return 1 };
        let paragraph = Paragraph::new(Self::header_lines(index)).wrap(Wrap { trim: true });
        let lines = u16::try_from(paragraph.line_count(area.width)).unwrap_or(u16::MAX);
        lines.min(area.height.saturating_sub(4))
    }

    fn header_lines(index: &ExploreIndex) -> Vec<Line<'_>> {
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
        let mut lines = vec![
            Line::raw(format!("Project  {} | Read-only", index.project)),
            Line::raw(format!(
                "Index branch  {} | Last indexed  {date}",
                index.branch.as_deref().unwrap_or("unavailable")
            )),
        ];
        lines.extend(
            index
                .warnings
                .iter()
                .map(|warning| Line::raw(format!("Warning: {warning}"))),
        );
        lines
    }

    fn render_header(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let lines = self
            .index
            .as_ref()
            .map_or_else(|| vec![Line::raw("Read-only graph")], Self::header_lines);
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
            lines.push(Line::styled(
                "Candidates | Dynamic use is outside graph coverage",
                theme.accent(),
            ));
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
        let has_edges = matches!(self.panel, Panel::Callers | Panel::Callees | Panel::Impact);
        let row_height = if has_edges { 3 } else { 2 };
        let visible = usize::from(area.height).saturating_sub(lines.len()) / row_height;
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
        if self.panel == Panel::DeadCode {
            if let Some(row) = self.row() {
                frame.render_widget(
                    Paragraph::new(format!(
                        "{}\n{}\nEnter to explore candidate",
                        row.title, row.location
                    ))
                    .wrap(Wrap { trim: true }),
                    area,
                );
            }
            return;
        }
        let Some(detail) = &self.detail else {
            if self.focus.is_some() {
                frame.render_widget(Paragraph::new("Loading symbol details..."), area);
            }
            return;
        };
        let prefix = if self.detail_scroll.is_some() {
            "> Focus"
        } else {
            "Focus"
        };
        let mut lines = vec![Line::styled(
            format!("{prefix}  {}", detail.title),
            theme.accent(),
        )];
        if self.detail_scroll.is_none()
            && let Some(evidence) = self.row().and_then(|row| row.evidence.as_deref())
        {
            lines.push(Line::raw(evidence));
        }
        lines.extend(detail.lines.iter().map(|line| Line::raw(line.as_str())));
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
                warnings: vec!["Fallback index".into()],
            },
            matches: rows(items),
        }
    }

    fn detail(id: &str) -> ExploreUpdate {
        let caller = ExploreRow {
            evidence: Some("calls | line 9 | heuristic".into()),
            ..row("caller")
        };
        ExploreUpdate::Focus(Box::new(ExploreDetail {
            title: id.into(),
            lines: vec!["Source preview".into(), format!("12  fn {id}() {{}}")],
            callers: ExploreRows {
                truncated: true,
                ..rows(vec![caller])
            },
            callees: rows(Vec::new()),
            impact: rows(Vec::new()),
            impact_depth: 2,
        }))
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
        let Ok(mut terminal) = Terminal::new(TestBackend::new(width, 20));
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

        key(&mut view, KeyCode::Tab);
        assert!(draw(&mut view, 120).contains("No indexed relationships"));
        key(&mut view, KeyCode::Tab);
        assert!(draw(&mut view, 120).contains("Up to 2 hops"));
        key(&mut view, KeyCode::Tab);
        load(
            &mut view,
            ExploreRequest::DeadCode,
            ExploreUpdate::DeadCode(rows(vec![row("unused")])),
        );
        let wide = draw(&mut view, 120);
        assert!(wide.contains("Dynamic use is outside graph coverage"));
        assert!(wide.contains("> unused"));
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
