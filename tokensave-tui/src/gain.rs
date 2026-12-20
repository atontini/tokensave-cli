//! Historical savings and recorded tool calls supplied by the CLI.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};

use crate::display::format_number;
use crate::theme::Theme;

mod constants {
    pub(super) const SIDE_BY_SIDE_WIDTH: u16 = 84;
    pub(super) const HISTORY_BAR_WIDTH: u16 = 10;
    pub(super) const HISTORY_BAR_MIN_PANEL_WIDTH: u16 = 42;
    pub(super) const SAVED_WIDTH: u16 = 10;
    pub(super) const CALLS_WIDTH: u16 = 7;
}

/// Scope and time window requested from the ledger.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GainFilter {
    pub all: bool,
    pub range: &'static str,
}

/// The supported time windows and initial filter supplied by the host.
pub struct GainOptions {
    pub ranges: &'static [&'static str],
    pub initial: GainFilter,
}

/// One daily or per-tool aggregation from the savings ledger.
pub struct GainRow {
    pub label: String,
    pub saved_tokens: u64,
    pub calls: u64,
}

/// A report for the active Gain filter.
pub struct GainReport {
    pub project: Option<String>,
    pub ledger_present: bool,
    pub saved_tokens: u64,
    pub calls: u64,
    pub history: Vec<GainRow>,
    pub by_tool: Vec<GainRow>,
    pub history_days_omitted: usize,
    pub tools_omitted: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    History,
    Tools,
}

impl Panel {
    fn other(self) -> Self {
        match self {
            Self::History => Self::Tools,
            Self::Tools => Self::History,
        }
    }

    fn rows(self, report: &GainReport) -> &[GainRow] {
        match self {
            Self::History => &report.history,
            Self::Tools => &report.by_tool,
        }
    }
}

pub(crate) struct GainView {
    ranges: &'static [&'static str],
    filter: GainFilter,
    snapshot: Option<Result<GainReport, String>>,
    focus: Panel,
    history: TableState,
    tools: TableState,
}

impl GainView {
    pub(crate) fn new(options: GainOptions) -> Self {
        Self {
            ranges: options.ranges,
            filter: options.initial,
            snapshot: None,
            focus: Panel::History,
            history: TableState::default(),
            tools: TableState::default(),
        }
    }

    pub(crate) fn poll(
        &mut self,
        load: &mut impl FnMut(GainFilter) -> Option<Result<GainReport, String>>,
    ) -> bool {
        if self.snapshot.is_some() {
            return false;
        }
        let Some(snapshot) = load(self.filter) else {
            return false;
        };
        if let Ok(report) = &snapshot {
            self.history
                .select((!report.history.is_empty()).then_some(0));
            self.tools.select((!report.by_tool.is_empty()).then_some(0));
        }
        self.snapshot = Some(snapshot);
        true
    }

    fn reload(&mut self) {
        self.snapshot = None;
        self.history = TableState::default();
        self.tools = TableState::default();
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('t' | 'T') if key.kind == KeyEventKind::Press => {
                let next = self
                    .ranges
                    .iter()
                    .copied()
                    .skip_while(|range| *range != self.filter.range)
                    .nth(1)
                    .or_else(|| self.ranges.first().copied());
                if let Some(next) = next {
                    self.filter.range = next;
                    self.reload();
                }
            }
            KeyCode::Char('p' | 'P') if key.kind == KeyEventKind::Press => {
                self.filter.all = !self.filter.all;
                self.reload();
            }
            KeyCode::Char('r' | 'R') if self.snapshot.is_some() => self.reload(),
            KeyCode::Tab | KeyCode::BackTab => self.focus = self.focus.other(),
            _ => return self.navigate(key.code),
        }
        true
    }

    fn navigate(&mut self, key: KeyCode) -> bool {
        let Some(Ok(report)) = &self.snapshot else {
            return false;
        };
        let state = match self.focus {
            Panel::History => &mut self.history,
            Panel::Tools => &mut self.tools,
        };
        let Some(current) = state.selected() else {
            return false;
        };
        let Some(last) = self.focus.rows(report).len().checked_sub(1) else {
            return false;
        };
        let next = match key {
            KeyCode::Up => current.saturating_sub(1),
            KeyCode::Down => current.saturating_add(1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        };
        state.select(Some(next));
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [summary, body, keys] = Layout::vertical([
            Constraint::Length(4),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        let shortcuts = if area.width >= 58 {
            "Tab History/Tools  Arrows Scroll  T Range  P Scope  R Reload"
        } else {
            "Tab Tables T Range P Scope R Reload"
        };
        frame.render_widget(Paragraph::new(shortcuts), keys);
        let scope = if self.filter.all {
            "All projects"
        } else {
            "Project"
        };
        let mut lines = vec![Line::styled(
            format!("{scope} | Range {}", self.filter.range),
            theme.accent(),
        )];
        let report = match &self.snapshot {
            Some(Ok(report)) => report,
            Some(Err(error)) => {
                frame.render_widget(Paragraph::new(lines), summary);
                frame.render_widget(
                    Paragraph::new(error.as_str()).wrap(ratatui::widgets::Wrap { trim: true }),
                    body,
                );
                return;
            }
            None => {
                frame.render_widget(Paragraph::new(lines), summary);
                frame.render_widget(Paragraph::new("Loading savings ledger..."), body);
                return;
            }
        };
        lines.push(Line::raw(format!(
            "{} est. tokens saved | {} calls",
            format_number(report.saved_tokens),
            format_number(report.calls),
        )));
        lines.push(Line::raw("Verified A/B savings unavailable"));
        if let Some(project) = &report.project {
            let label = if project.chars().count() > usize::from(area.width) {
                std::path::Path::new(project)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(project)
            } else {
                project
            };
            lines.push(Line::raw(label.replace(char::is_control, " ")));
        }
        frame.render_widget(Paragraph::new(lines), summary);
        if !report.ledger_present {
            frame.render_widget(Paragraph::new("No savings ledger recorded yet."), body);
            return;
        }
        if report.history.is_empty() && report.by_tool.is_empty() {
            frame.render_widget(
                Paragraph::new("No calls found for this scope and range."),
                body,
            );
            return;
        }
        if body.width >= constants::SIDE_BY_SIDE_WIDTH {
            let [history, tools] = Layout::horizontal([Constraint::Fill(1); 2]).areas(body);
            self.render_panel(frame, history, theme, Panel::History);
            self.render_panel(frame, tools, theme, Panel::Tools);
        } else {
            self.render_panel(frame, body, theme, self.focus);
        }
    }

    fn render_panel(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme, panel: Panel) {
        let Some(Ok(report)) = &self.snapshot else {
            return;
        };
        let rows = panel.rows(report);
        let (label, column, omitted, state) = match panel {
            Panel::History => (
                "Daily history",
                "Day (UTC)",
                report.history_days_omitted,
                &mut self.history,
            ),
            Panel::Tools => ("By tool", "Tool", report.tools_omitted, &mut self.tools),
        };
        let focused = panel == self.focus;
        let mut title = if focused {
            format!("> {label}")
        } else {
            label.to_owned()
        };
        if omitted > 0 {
            title.push_str(&format!(" ({omitted} omitted)"));
        }
        let block = Block::new().title(Line::styled(title, theme.accent()));
        if rows.is_empty() {
            frame.render_widget(Paragraph::new("No rows found.").block(block), area);
            return;
        }
        let bar_width =
            if panel == Panel::History && area.width >= constants::HISTORY_BAR_MIN_PANEL_WIDTH {
                constants::HISTORY_BAR_WIDTH
            } else {
                0
            };
        let max = rows
            .iter()
            .map(|row| row.saved_tokens)
            .max()
            .unwrap_or_default();
        let cells = rows.iter().map(|row| {
            let mut cells = vec![
                Cell::from(row.label.replace(char::is_control, " ")),
                count_cell(row.saved_tokens, constants::SAVED_WIDTH),
                count_cell(row.calls, constants::CALLS_WIDTH),
            ];
            if bar_width > 0 {
                let units = u128::from(row.saved_tokens) * u128::from(bar_width);
                let length = units.checked_div(u128::from(max)).unwrap_or_default();
                cells.push(
                    Cell::from("#".repeat(usize::try_from(length).unwrap_or_default()))
                        .style(theme.accent()),
                );
            }
            Row::new(cells)
        });
        let mut widths = vec![
            Constraint::Fill(1),
            Constraint::Length(constants::SAVED_WIDTH),
            Constraint::Length(constants::CALLS_WIDTH),
        ];
        let mut headings = vec![
            Cell::from(column),
            Cell::from(Line::from("Est. saved").right_aligned()),
            Cell::from(Line::from("Calls").right_aligned()),
        ];
        if bar_width > 0 {
            widths.push(Constraint::Length(bar_width));
            headings.push(Cell::from(""));
        }
        let table = Table::new(cells, widths)
            .block(block)
            .header(Row::new(headings).style(theme.accent()))
            .row_highlight_style(if focused {
                theme.selected()
            } else {
                theme.canvas()
            })
            .highlight_symbol(if focused { "> " } else { "  " });
        frame.render_stateful_widget(table, area, state);
    }
}

fn count_cell(value: u64, width: u16) -> Cell<'static> {
    let full = format_number(value);
    let label = if full.len() <= usize::from(width) {
        full
    } else {
        format!("{value:.1e}")
    };
    Cell::from(Line::from(label).right_aligned())
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn view() -> GainView {
        GainView::new(GainOptions {
            ranges: &["7d", "30d", "all"],
            initial: GainFilter {
                all: false,
                range: "30d",
            },
        })
    }

    fn row(label: &str, tokens: u64) -> GainRow {
        GainRow {
            label: label.to_owned(),
            saved_tokens: tokens,
            calls: 1,
        }
    }

    fn report() -> GainReport {
        GainReport {
            project: Some("/a/demo/project".into()),
            ledger_present: true,
            saved_tokens: 300,
            calls: 2,
            history: vec![row("2026-12-20", 200), row("2026-12-19", 100)],
            by_tool: vec![row("tokensave_read", 200), row("tokensave_search", 100)],
            history_days_omitted: 1,
            tools_omitted: 0,
        }
    }

    fn render(view: &mut GainView, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 16)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn adaptive_tables_keep_focus_and_selection() {
        let mut view = view();
        assert!(view.poll(&mut |_| Some(Ok(report()))));
        let wide = render(&mut view, 96);
        assert!(wide.contains("Daily history (1 omitted)"));
        assert!(wide.contains("By tool"));
        assert!(wide.contains("##########"));
        assert!(wide.contains("Verified A/B savings unavailable"));
        assert!(!render(&mut view, 36).contains("By tool"));
        assert!(view.handle(key(KeyCode::Down)));
        assert!(view.handle(key(KeyCode::Tab)));
        assert!(render(&mut view, 36).contains("> By tool"));
        assert!(view.handle(key(KeyCode::BackTab)));
        assert_eq!(view.history.selected(), Some(1));
    }

    #[test]
    fn filters_and_reload_request_the_current_scope() {
        let mut view = view();
        assert!(view.poll(&mut |filter| {
            assert_eq!(filter.range, "30d");
            assert!(!filter.all);
            Some(Ok(report()))
        }));
        assert!(view.handle(key(KeyCode::Char('t'))));
        assert!(view.handle(key(KeyCode::Char('p'))));
        assert!(render(&mut view, 36).contains("All projects | Range all"));
        assert!(view.poll(&mut |filter| {
            assert_eq!(filter.range, "all");
            assert!(filter.all);
            Some(Err("Ledger unavailable".into()))
        }));
        assert!(render(&mut view, 36).contains("Ledger unavailable"));
        assert!(view.handle(key(KeyCode::Char('r'))));
        assert!(view.poll(&mut |filter| {
            assert!(filter.all);
            Some(Ok(GainReport {
                ledger_present: false,
                ..report()
            }))
        }));
        assert!(render(&mut view, 36).contains("No savings ledger recorded yet."));
    }
}
