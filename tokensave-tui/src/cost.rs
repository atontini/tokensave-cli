//! Cost summaries, UTC trend sparklines, and model/agent/task breakdowns.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState, Wrap};
use time::OffsetDateTime;

use crate::display::{format_number, format_token_count};
use crate::theme::{ASCII_BORDER, Theme};

mod constants {
    pub(super) const WIDE_WIDTH: u16 = 92;
    pub(super) const WIDE_FULL_HEIGHT: u16 = 18;
    pub(super) const COMPACT_CHART_MIN_HEIGHT: u16 = 15;
    pub(super) const BAR_WIDTH: u16 = 8;
    pub(super) const BAR_MIN_PANEL_WIDTH: u16 = 64;
    pub(super) const COST_COL_WIDTH: u16 = 11;
    pub(super) const METRIC_COL_WIDTH: u16 = 8;
    pub(super) const STATUS_COL_WIDTH: u16 = 8;
    pub(super) const MAX_FILTER_CHARS: usize = 64;
    pub(super) const SECONDS_PER_HOUR: u64 = 3_600;
    pub(super) const SECONDS_PER_DAY: u64 = 86_400;
    pub(super) const SPARKLINE_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    pub(super) const ASCII_LEVELS: [char; 8] = ['_', '-', '~', ':', '=', '+', '*', '#'];
}

/// Supported time windows and initial range supplied by the host.
pub struct CostOptions {
    pub ranges: &'static [&'static str],
    pub initial_range: &'static str,
}

/// Coverage quality for one local session accounting source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CostCoverageState {
    Complete,
    Partial,
    Absent,
}

impl CostCoverageState {
    fn label(self) -> &'static str {
        match self {
            Self::Complete => "Complete",
            Self::Partial => "Partial",
            Self::Absent => "Absent",
        }
    }

    fn style(self, theme: Theme) -> Style {
        match self {
            Self::Complete => theme.success(),
            Self::Partial => theme.warning(),
            Self::Absent => Style::default(),
        }
    }
}

/// One UTC interval bucket in the trend chart.
pub struct CostBucket {
    pub start_unix_seconds: u64,
    pub end_unix_seconds_exclusive: u64,
    pub estimated_cost_usd: Option<f64>,
    pub reported_cost_usd: Option<f64>,
    pub recorded_tokens: Option<u64>,
}

/// Per-model usage and cost row.
pub struct CostModelRow {
    pub provider: String,
    pub model: String,
    pub estimated_cost_usd: Option<f64>,
    pub reported_cost_usd: Option<f64>,
    pub recorded_tokens: Option<u64>,
    pub turns: u64,
}

impl CostModelRow {
    fn total_usd(&self) -> f64 {
        self.estimated_cost_usd.unwrap_or(0.0) + self.reported_cost_usd.unwrap_or(0.0)
    }

    fn display_name(&self) -> String {
        format!("{} / {}", sanitize(&self.provider), sanitize(&self.model))
    }

    fn cost_label(&self) -> String {
        match (self.estimated_cost_usd, self.reported_cost_usd) {
            (Some(est), Some(rep)) => format!("{} est+rep", format_usd(est + rep)),
            (Some(est), None) => format!("{} est", format_usd(est)),
            (None, Some(rep)) => format!("{} rep", format_usd(rep)),
            (None, None) => "--".to_owned(),
        }
    }
}

/// Per-agent usage, native credit unit, and source coverage row.
pub struct CostAgentRow {
    pub agent: String,
    pub coverage: CostCoverageState,
    /// Pre-formatted spend or native unit label (for example `$4.20 est`,
    /// `$1.25 sub`, `1.5k cred`, `900 AIU`, or `--`).
    pub spend_label: String,
    /// Pre-formatted usage detail (for example `12.4k tok 62%c` or `3 rows`).
    pub usage_label: String,
}

/// Per-task category row from classified Claude turns.
pub struct CostTaskRow {
    pub category: String,
    pub estimated_cost_usd: f64,
    pub turns: u64,
}

/// Machine-wide cost snapshot for the active UTC time window.
pub struct CostReport {
    pub ledger_present: bool,
    pub start_unix_seconds: u64,
    pub end_unix_seconds_exclusive: u64,
    pub bucket_seconds: u64,
    pub today_estimated_usd: Option<f64>,
    pub today_reported_usd: Option<f64>,
    pub range_estimated_usd: Option<f64>,
    pub range_reported_usd: Option<f64>,
    pub recorded_tokens: Option<u64>,
    pub droid_credits: Option<u64>,
    pub copilot_aiu: Option<String>,
    pub estimated_tokens_saved: Option<u64>,
    pub recorded_mcp_calls: Option<u64>,
    pub buckets: Vec<CostBucket>,
    pub by_model: Vec<CostModelRow>,
    pub by_agent: Vec<CostAgentRow>,
    pub by_task: Vec<CostTaskRow>,
    pub models_omitted: usize,
    pub tasks_omitted: usize,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    Models,
    Agents,
    Tasks,
}

impl Panel {
    fn next(self) -> Self {
        match self {
            Self::Models => Self::Agents,
            Self::Agents => Self::Tasks,
            Self::Tasks => Self::Models,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Models => Self::Tasks,
            Self::Agents => Self::Models,
            Self::Tasks => Self::Agents,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Models => "By model",
            Self::Agents => "By agent & coverage",
            Self::Tasks => "By task (Claude)",
        }
    }
}

#[derive(Default)]
struct TableSelection {
    state: TableState,
    filter: String,
    visible_rows: usize,
}

impl TableSelection {
    fn reset_rows(&mut self, len: usize) {
        self.state.select((len > 0).then_some(0));
        *self.state.offset_mut() = 0;
    }

    fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.state.select(None);
            *self.state.offset_mut() = 0;
        } else {
            let next = self.state.selected().map_or(0, |idx| idx.min(len - 1));
            self.state.select(Some(next));
        }
    }
}

pub(crate) struct CostView {
    ranges: &'static [&'static str],
    range: &'static str,
    snapshot: Option<Result<CostReport, String>>,
    focus: Panel,
    models: TableSelection,
    agents: TableSelection,
    tasks: TableSelection,
    filter_draft: Option<String>,
}

impl CostView {
    pub(crate) fn new(options: CostOptions) -> Self {
        Self {
            ranges: options.ranges,
            range: options.initial_range,
            snapshot: None,
            focus: Panel::Models,
            models: TableSelection::default(),
            agents: TableSelection::default(),
            tasks: TableSelection::default(),
            filter_draft: None,
        }
    }

    pub(crate) fn poll(
        &mut self,
        load: &mut impl FnMut(&'static str) -> Option<Result<CostReport, String>>,
    ) -> bool {
        if self.snapshot.is_some() {
            return false;
        }
        let Some(snapshot) = load(self.range) else {
            return false;
        };
        if let Ok(report) = &snapshot {
            let models_len = filtered_models(&report.by_model, &self.models.filter).len();
            let agents_len = filtered_agents(&report.by_agent, &self.agents.filter).len();
            let tasks_len = filtered_tasks(&report.by_task, &self.tasks.filter).len();
            self.models.reset_rows(models_len);
            self.agents.reset_rows(agents_len);
            self.tasks.reset_rows(tasks_len);
        }
        self.snapshot = Some(snapshot);
        true
    }

    pub(crate) fn handle_filter_key(&mut self, key: KeyEvent) -> Option<bool> {
        let draft = self.filter_draft.as_mut()?;
        if key.kind == KeyEventKind::Release {
            return Some(false);
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !control && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c' | 'C') if control => return None,
            KeyCode::Esc => self.filter_draft = None,
            KeyCode::Enter => {
                let filter = draft.trim().to_owned();
                self.filter_draft = None;
                self.apply_active_filter(filter);
            }
            KeyCode::Backspace => {
                draft.pop();
            }
            KeyCode::Char(ch)
                if plain
                    && !ch.is_control()
                    && draft.chars().count() < constants::MAX_FILTER_CHARS =>
            {
                draft.push(ch);
            }
            _ => return Some(false),
        }
        Some(true)
    }

    fn apply_active_filter(&mut self, filter: String) {
        let selection = self.focused_selection_mut();
        if selection.filter != filter {
            selection.filter = filter;
            *selection.state.offset_mut() = 0;
            let len = self.focused_filtered_len();
            self.focused_selection_mut().reset_rows(len);
        }
    }

    fn reload(&mut self) {
        self.snapshot = None;
        self.models.state = TableState::default();
        self.agents.state = TableState::default();
        self.tasks.state = TableState::default();
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('t' | 'T') => {
                let next = self
                    .ranges
                    .iter()
                    .copied()
                    .skip_while(|candidate| *candidate != self.range)
                    .nth(1)
                    .or_else(|| self.ranges.first().copied());
                if let Some(next) = next {
                    self.range = next;
                    self.reload();
                }
            }
            KeyCode::Char('r' | 'R') if self.snapshot.is_some() => self.reload(),
            KeyCode::Char('/') => {
                let current = self.focused_selection().filter.clone();
                self.filter_draft = Some(current);
            }
            KeyCode::Esc if !self.focused_selection().filter.is_empty() => {
                self.apply_active_filter(String::new());
            }
            KeyCode::Tab => self.focus = self.focus.next(),
            KeyCode::BackTab => self.focus = self.focus.prev(),
            _ => return self.navigate(key.code),
        }
        true
    }

    fn focused_selection(&self) -> &TableSelection {
        match self.focus {
            Panel::Models => &self.models,
            Panel::Agents => &self.agents,
            Panel::Tasks => &self.tasks,
        }
    }

    fn focused_selection_mut(&mut self) -> &mut TableSelection {
        match self.focus {
            Panel::Models => &mut self.models,
            Panel::Agents => &mut self.agents,
            Panel::Tasks => &mut self.tasks,
        }
    }

    fn focused_filtered_len(&self) -> usize {
        let Some(Ok(report)) = &self.snapshot else {
            return 0;
        };
        match self.focus {
            Panel::Models => filtered_models(&report.by_model, &self.models.filter).len(),
            Panel::Agents => filtered_agents(&report.by_agent, &self.agents.filter).len(),
            Panel::Tasks => filtered_tasks(&report.by_task, &self.tasks.filter).len(),
        }
    }

    fn navigate(&mut self, key: KeyCode) -> bool {
        let len = self.focused_filtered_len();
        let Some(last) = len.checked_sub(1) else {
            return false;
        };
        let selection = self.focused_selection_mut();
        let current = selection.state.selected().unwrap_or(0).min(last);
        let page = selection.visible_rows.max(1);
        let next = match key {
            KeyCode::Up => current.saturating_sub(1),
            KeyCode::Down => current.saturating_add(1).min(last),
            KeyCode::PageUp => current.saturating_sub(page),
            KeyCode::PageDown => current.saturating_add(page).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        };
        selection.state.select(Some(next));
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        if area.is_empty() {
            return;
        }
        let summary_rows = if area.height >= 10 {
            3
        } else if area.height >= 7 {
            2
        } else if area.height >= 5 {
            1
        } else {
            0
        };
        let footer_rows = u16::from(area.height >= 4 || self.filter_draft.is_some());
        let [summary_area, body, footer] = Layout::vertical([
            Constraint::Length(summary_rows),
            Constraint::Min(0),
            Constraint::Length(footer_rows),
        ])
        .areas(area);

        if footer_rows > 0 {
            self.render_footer(frame, footer, theme);
        }

        let header = Line::styled(
            format!("Machine-wide | Range {}", range_label(self.range)),
            theme.accent(),
        );
        let Some(result) = &self.snapshot else {
            frame.render_widget(Paragraph::new(vec![header]), summary_area);
            frame.render_widget(Paragraph::new("Loading local session costs..."), body);
            return;
        };
        let report = match result {
            Ok(report) => report,
            Err(error) => {
                frame.render_widget(Paragraph::new(vec![header]), summary_area);
                let message = format!("{error}\nR Retry");
                frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), body);
                return;
            }
        };

        let summary_lines = build_summary_lines(report, self.range, summary_area.width, theme);
        frame.render_widget(Paragraph::new(summary_lines), summary_area);

        if !report.ledger_present {
            frame.render_widget(
                Paragraph::new("No local session transcripts or accounting ledger found."),
                body,
            );
            return;
        }

        if body.width >= constants::WIDE_WIDTH && body.height >= constants::WIDE_FULL_HEIGHT {
            let upper_height = (body.height / 2).max(7);
            let [upper, lower] =
                Layout::vertical([Constraint::Length(upper_height), Constraint::Min(0)])
                    .areas(body);
            let [chart_area, agents_area] =
                Layout::horizontal([Constraint::Fill(1); 2]).areas(upper);
            let [models_area, tasks_area] =
                Layout::horizontal([Constraint::Fill(1); 2]).areas(lower);

            render_trend_panel(frame, chart_area, report, theme);
            self.render_panel(frame, agents_area, theme, Panel::Agents);
            self.render_panel(frame, models_area, theme, Panel::Models);
            self.render_panel(frame, tasks_area, theme, Panel::Tasks);
        } else if body.height >= constants::COMPACT_CHART_MIN_HEIGHT {
            let chart = compact_chart_lines(report, body.width, theme);
            let chart_rows = u16::try_from(chart.len()).unwrap_or(4).min(body.height / 2);
            let [chart_area, table_area] =
                Layout::vertical([Constraint::Length(chart_rows), Constraint::Min(0)]).areas(body);
            frame.render_widget(Paragraph::new(chart), chart_area);
            self.render_panel(frame, table_area, theme, self.focus);
        } else {
            self.render_panel(frame, body, theme, self.focus);
        }
    }

    fn render_footer(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        if let Some(draft) = &self.filter_draft {
            let prompt = format!(
                "Filter {}: {}_  (Enter Apply  Esc Cancel)",
                self.focus.title(),
                draft
            );
            frame.render_widget(Paragraph::new(prompt).style(theme.accent()), area);
            return;
        }
        let shortcuts = [
            "Tab Models/Agents/Tasks  Arrows Scroll  / Filter  T Range  R Reload",
            "Tab Panels  Arrows  / Filter  T Range  R Reload",
            "Tab Panels  / Filter  T Range  R",
            "Tab / T R",
        ]
        .into_iter()
        .find(|text| text.len() <= usize::from(area.width))
        .unwrap_or("Tab T R");
        frame.render_widget(Paragraph::new(shortcuts), area);
    }

    fn render_panel(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme, panel: Panel) {
        if area.is_empty() {
            return;
        }
        // Extract immutable slice references from `self.snapshot` before borrowing
        // the panel's `TableSelection` mutably.
        let Some(Ok(report)) = &self.snapshot else {
            return;
        };
        let focused = self.focus == panel;
        match panel {
            Panel::Models => {
                let filter = self.models.filter.clone();
                let rows = filtered_models(&report.by_model, &filter);
                let title = panel_title(panel, focused, &filter, report.models_omitted);
                let block = adaptive_table_block(title, area.height, theme);
                let inner_rows = usize::from(area.height.saturating_sub(3));
                self.models.visible_rows = inner_rows;
                self.models.clamp(rows.len());
                if rows.is_empty() {
                    let msg =
                        empty_table_message(&filter, "No priced or token-metered models in range.");
                    let paragraph = match block {
                        Some(b) => Paragraph::new(msg).block(b),
                        None => Paragraph::new(msg),
                    };
                    frame.render_widget(paragraph, area);
                    return;
                }
                let bar_width = if area.width >= constants::BAR_MIN_PANEL_WIDTH {
                    constants::BAR_WIDTH
                } else {
                    0
                };
                let max_usd = rows
                    .iter()
                    .map(|row| row.total_usd())
                    .reduce(f64::max)
                    .unwrap_or(0.0);
                let max_tokens = rows
                    .iter()
                    .filter_map(|row| row.recorded_tokens)
                    .max()
                    .unwrap_or(0);
                let table_rows = rows.iter().map(|row| {
                    let tokens = row
                        .recorded_tokens
                        .map_or_else(|| "--".to_owned(), format_token_count);
                    let mut cells = vec![
                        Cell::from(row.display_name()),
                        Cell::from(Line::from(row.cost_label()).right_aligned()),
                        Cell::from(Line::from(tokens).right_aligned()),
                    ];
                    if bar_width > 0 {
                        let ratio = if max_usd > 0.0 {
                            row.total_usd() / max_usd
                        } else if max_tokens > 0 {
                            row.recorded_tokens.unwrap_or(0) as f64 / max_tokens as f64
                        } else {
                            0.0
                        };
                        cells.push(share_bar_cell(ratio, bar_width, theme));
                    }
                    Row::new(cells)
                });
                let mut widths = vec![
                    Constraint::Fill(1),
                    Constraint::Length(constants::COST_COL_WIDTH),
                    Constraint::Length(constants::METRIC_COL_WIDTH),
                ];
                let mut header = vec![
                    Cell::from("Provider / Model"),
                    Cell::from(Line::from("USD").right_aligned()),
                    Cell::from(Line::from("Tokens").right_aligned()),
                ];
                if bar_width > 0 {
                    widths.push(Constraint::Length(bar_width));
                    header.push(Cell::from(""));
                }
                let table = styled_table(
                    table_rows,
                    widths,
                    header,
                    block,
                    area.height,
                    focused,
                    theme,
                );
                frame.render_stateful_widget(table, area, &mut self.models.state);
            }
            Panel::Agents => {
                let filter = self.agents.filter.clone();
                let rows = filtered_agents(&report.by_agent, &filter);
                let title = panel_title(panel, focused, &filter, 0);
                let block = adaptive_table_block(title, area.height, theme);
                let inner_rows = usize::from(area.height.saturating_sub(3));
                self.agents.visible_rows = inner_rows;
                self.agents.clamp(rows.len());
                if rows.is_empty() {
                    let msg = empty_table_message(&filter, "No local agent sources configured.");
                    let paragraph = match block {
                        Some(b) => Paragraph::new(msg).block(b),
                        None => Paragraph::new(msg),
                    };
                    frame.render_widget(paragraph, area);
                    return;
                }
                let show_usage = area.width >= 44;
                let table_rows = rows.iter().map(|row| {
                    let mut cells = vec![
                        Cell::from(sanitize(&row.agent)),
                        Cell::from(Span::styled(
                            row.coverage.label(),
                            row.coverage.style(theme),
                        )),
                        Cell::from(Line::from(sanitize(&row.spend_label)).right_aligned()),
                    ];
                    if show_usage {
                        cells.push(Cell::from(
                            Line::from(sanitize(&row.usage_label)).right_aligned(),
                        ));
                    }
                    Row::new(cells)
                });
                let mut widths = vec![
                    Constraint::Fill(1),
                    Constraint::Length(constants::STATUS_COL_WIDTH),
                    Constraint::Length(constants::COST_COL_WIDTH),
                ];
                let mut header = vec![
                    Cell::from("Agent"),
                    Cell::from("Coverage"),
                    Cell::from(Line::from("Spend / Unit").right_aligned()),
                ];
                if show_usage {
                    widths.push(Constraint::Length(14));
                    header.push(Cell::from(Line::from("Usage").right_aligned()));
                }
                let table = styled_table(
                    table_rows,
                    widths,
                    header,
                    block,
                    area.height,
                    focused,
                    theme,
                );
                frame.render_stateful_widget(table, area, &mut self.agents.state);
            }
            Panel::Tasks => {
                let filter = self.tasks.filter.clone();
                let rows = filtered_tasks(&report.by_task, &filter);
                let title = panel_title(panel, focused, &filter, report.tasks_omitted);
                let block = adaptive_table_block(title, area.height, theme);
                let inner_rows = usize::from(area.height.saturating_sub(3));
                self.tasks.visible_rows = inner_rows;
                self.tasks.clamp(rows.len());
                if rows.is_empty() {
                    let msg =
                        empty_table_message(&filter, "No classified Claude task turns in range.");
                    let paragraph = match block {
                        Some(b) => Paragraph::new(msg).block(b),
                        None => Paragraph::new(msg),
                    };
                    frame.render_widget(paragraph, area);
                    return;
                }
                let bar_width = if area.width >= constants::BAR_MIN_PANEL_WIDTH {
                    constants::BAR_WIDTH
                } else {
                    0
                };
                let max_usd = rows
                    .iter()
                    .map(|row| row.estimated_cost_usd)
                    .reduce(f64::max)
                    .unwrap_or(0.0);
                let table_rows = rows.iter().map(|row| {
                    let mut cells = vec![
                        Cell::from(sanitize(&row.category)),
                        Cell::from(
                            Line::from(format!("{} est", format_usd(row.estimated_cost_usd)))
                                .right_aligned(),
                        ),
                        Cell::from(Line::from(format_number(row.turns)).right_aligned()),
                    ];
                    if bar_width > 0 {
                        let ratio = if max_usd > 0.0 {
                            row.estimated_cost_usd / max_usd
                        } else {
                            0.0
                        };
                        cells.push(share_bar_cell(ratio, bar_width, theme));
                    }
                    Row::new(cells)
                });
                let mut widths = vec![
                    Constraint::Fill(1),
                    Constraint::Length(constants::COST_COL_WIDTH),
                    Constraint::Length(constants::METRIC_COL_WIDTH),
                ];
                let mut header = vec![
                    Cell::from("Category"),
                    Cell::from(Line::from("Est. USD").right_aligned()),
                    Cell::from(Line::from("Turns").right_aligned()),
                ];
                if bar_width > 0 {
                    widths.push(Constraint::Length(bar_width));
                    header.push(Cell::from(""));
                }
                let table = styled_table(
                    table_rows,
                    widths,
                    header,
                    block,
                    area.height,
                    focused,
                    theme,
                );
                frame.render_stateful_widget(table, area, &mut self.tasks.state);
            }
        }
    }
}

fn build_summary_lines(
    report: &CostReport,
    range: &str,
    width: u16,
    theme: Theme,
) -> Vec<Line<'static>> {
    let updated = utc_stamp(report.end_unix_seconds_exclusive.saturating_sub(1));
    let title = if width >= 64 {
        format!(
            "Machine-wide | Range {} | Updated {updated} UTC",
            range_label(range)
        )
    } else {
        format!("Machine-wide | {}", range_label(range))
    };

    let range_est = report
        .range_estimated_usd
        .map_or_else(|| "--".to_owned(), format_usd);
    let range_rep = report
        .range_reported_usd
        .map_or_else(|| "--".to_owned(), format_usd);
    let today_est = report
        .today_estimated_usd
        .map_or_else(|| "--".to_owned(), format_usd);
    let tokens = report
        .recorded_tokens
        .map_or_else(|| "--".to_owned(), format_token_count);

    let mut kpi =
        format!("Est. {range_est} | Rep. {range_rep} | Today est. {today_est} | {tokens} tok");
    if width >= 88 {
        if let Some(credits) = report.droid_credits {
            kpi.push_str(&format!(" | Droid {} cred", format_token_count(credits)));
        }
        if let Some(aiu) = &report.copilot_aiu {
            kpi.push_str(&format!(" | Copilot {aiu} AIU"));
        }
    }

    let mut note = if width >= 70 {
        String::from("API-equiv. est. & partial reported USD; full billed spend unavailable")
    } else if width >= 52 {
        String::from("Est. & partial reported USD; full billed unavailable")
    } else {
        String::from("Full billed spend unavailable")
    };
    if width >= 84
        && let (Some(saved), Some(calls)) =
            (report.estimated_tokens_saved, report.recorded_mcp_calls)
        && calls > 0
    {
        note.push_str(&format!(
            " | {} est. saved ({} MCP calls)",
            format_token_count(saved),
            format_number(calls)
        ));
    }

    vec![
        Line::styled(title, theme.accent()),
        Line::raw(kpi),
        Line::raw(note),
    ]
}

fn render_trend_panel(frame: &mut Frame<'_>, area: Rect, report: &CostReport, theme: Theme) {
    let block = panel_block("Cost & token trend (UTC)".to_owned(), theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }
    let width = usize::from(inner.width).max(1);
    let mut lines = Vec::new();
    let est_values: Vec<Option<f64>> = report
        .buckets
        .iter()
        .map(|b| b.estimated_cost_usd)
        .collect();
    let rep_values: Vec<Option<f64>> = report.buckets.iter().map(|b| b.reported_cost_usd).collect();
    let tok_values: Vec<Option<f64>> = report
        .buckets
        .iter()
        .map(|b| b.recorded_tokens.map(|t| t as f64))
        .collect();

    plot(
        &mut lines,
        "Est. USD",
        &est_values,
        format_usd,
        width,
        theme,
    );
    plot(
        &mut lines,
        "Rep. USD",
        &rep_values,
        format_usd,
        width,
        theme,
    );
    plot(
        &mut lines,
        "Tokens",
        &tok_values,
        |v| format_token_count(v as u64),
        width,
        theme,
    );

    let last = report.buckets.last();
    let partial = last.is_some_and(|bucket| {
        bucket
            .end_unix_seconds_exclusive
            .saturating_sub(bucket.start_unix_seconds)
            < report.bucket_seconds
    });
    let cadence = match report.bucket_seconds {
        constants::SECONDS_PER_HOUR => "1h bins".to_owned(),
        seconds => format!("{}d bins", (seconds / constants::SECONDS_PER_DAY).max(1)),
    };
    let legend = if partial {
        format!("{cadence} | . missing | 0 zero | * partial last bin")
    } else {
        format!("{cadence} | . missing | 0 zero")
    };
    lines.push(Line::raw(legend));
    if let Some((first, last)) = report.buckets.first().zip(last) {
        let last_tag = if partial { "Last*" } else { "Last" };
        let first_s = utc_stamp(first.start_unix_seconds);
        let first_e = utc_stamp(first.end_unix_seconds_exclusive);
        let last_s = utc_stamp(last.start_unix_seconds);
        let last_e = utc_stamp(last.end_unix_seconds_exclusive);
        let single =
            format!("First {first_s} ..< {first_e} | {last_tag} {last_s} ..< {last_e} UTC");
        if single.len() <= width {
            lines.push(Line::raw(single));
        } else {
            lines.push(Line::raw(format!("First {first_s} ..< {first_e} UTC")));
            lines.push(Line::raw(format!("{last_tag} {last_s} ..< {last_e} UTC")));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn compact_chart_lines(report: &CostReport, width: u16, theme: Theme) -> Vec<Line<'static>> {
    let width = usize::from(width).max(1);
    let mut lines = Vec::new();
    let est_values: Vec<Option<f64>> = report
        .buckets
        .iter()
        .map(|b| b.estimated_cost_usd)
        .collect();
    let rep_values: Vec<Option<f64>> = report.buckets.iter().map(|b| b.reported_cost_usd).collect();
    plot(
        &mut lines,
        "Est. USD",
        &est_values,
        format_usd,
        width,
        theme,
    );
    if rep_values.iter().any(Option::is_some) {
        plot(
            &mut lines,
            "Rep. USD",
            &rep_values,
            format_usd,
            width,
            theme,
        );
    }
    if let Some((first, last)) = report.buckets.first().zip(report.buckets.last()) {
        lines.push(Line::raw(format!(
            "UTC {} ..< {}",
            utc_stamp(first.start_unix_seconds),
            utc_stamp(last.end_unix_seconds_exclusive),
        )));
    }
    lines
}

fn plot(
    lines: &mut Vec<Line<'static>>,
    label: &str,
    values: &[Option<f64>],
    format_peak: impl Fn(f64) -> String,
    width: usize,
    theme: Theme,
) {
    let Some(peak) = values.iter().flatten().copied().reduce(f64::max) else {
        lines.push(Line::raw(format!("{label}: No recorded data")));
        return;
    };
    let levels = if matches!(theme, Theme::Monochrome) {
        constants::ASCII_LEVELS
    } else {
        constants::SPARKLINE_LEVELS
    };
    let scale = peak.max(f64::EPSILON);
    let chart: String = values
        .iter()
        .map(|value| match value {
            None => '.',
            Some(value) if *value <= 0.0 => '0',
            Some(value) => {
                let top = (levels.len() - 1) as f64;
                levels[((value / scale) * top).round().clamp(0.0, top) as usize]
            }
        })
        .collect();
    let caption = format!("{label} peak {}", format_peak(peak));
    if caption.len() + 2 + chart.chars().count() <= width {
        lines.push(Line::from(vec![
            Span::raw(format!("{caption}  ")),
            Span::styled(chart, theme.chart()),
        ]));
    } else {
        lines.push(Line::raw(caption));
        lines.push(Line::styled(chart, theme.chart()));
    }
}

fn panel_title(panel: Panel, focused: bool, filter: &str, omitted: usize) -> String {
    let mut title = if focused {
        format!(" > {}", panel.title())
    } else {
        format!(" {}", panel.title())
    };
    if !filter.is_empty() {
        title.push_str(&format!(" [/{filter}]"));
    }
    if omitted > 0 {
        title.push_str(&format!(" ({omitted} omitted)"));
    }
    title.push(' ');
    title
}

fn panel_block(title: String, theme: Theme) -> Block<'static> {
    let block = Block::bordered().title(Line::styled(title, theme.accent()));
    if matches!(theme, Theme::Monochrome) {
        block.border_set(ASCII_BORDER)
    } else {
        block
    }
}

fn adaptive_table_block(title: String, height: u16, theme: Theme) -> Option<Block<'static>> {
    if height >= 5 {
        Some(panel_block(title, theme))
    } else if height >= 3 {
        Some(Block::new().title(Line::styled(title, theme.accent())))
    } else {
        None
    }
}

fn styled_table<'a>(
    rows: impl IntoIterator<Item = Row<'a>>,
    widths: Vec<Constraint>,
    header: Vec<Cell<'a>>,
    block: Option<Block<'a>>,
    height: u16,
    focused: bool,
    theme: Theme,
) -> Table<'a> {
    let mut table = Table::new(rows, widths)
        .row_highlight_style(if focused {
            theme.selected()
        } else {
            theme.canvas()
        })
        .highlight_symbol(if focused { "> " } else { "  " });
    if let Some(block) = block {
        table = table.block(block);
    }
    if height >= 4 {
        table = table.header(Row::new(header).style(theme.accent()));
    }
    table
}

fn share_bar_cell(ratio: f64, width: u16, theme: Theme) -> Cell<'static> {
    let filled = (ratio.clamp(0.0, 1.0) * f64::from(width)).round() as usize;
    Cell::from("#".repeat(filled)).style(theme.chart())
}

fn empty_table_message(filter: &str, default_msg: &'static str) -> String {
    if filter.is_empty() {
        default_msg.to_owned()
    } else {
        format!("No rows matching \"{filter}\". Press Esc to clear.")
    }
}

fn filtered_models<'a>(rows: &'a [CostModelRow], filter: &str) -> Vec<&'a CostModelRow> {
    let query = filter.to_lowercase();
    rows.iter()
        .filter(|row| {
            query.is_empty()
                || row.model.to_lowercase().contains(&query)
                || row.provider.to_lowercase().contains(&query)
        })
        .collect()
}

fn filtered_agents<'a>(rows: &'a [CostAgentRow], filter: &str) -> Vec<&'a CostAgentRow> {
    let query = filter.to_lowercase();
    rows.iter()
        .filter(|row| {
            query.is_empty()
                || row.agent.to_lowercase().contains(&query)
                || row.coverage.label().to_lowercase().contains(&query)
        })
        .collect()
}

fn filtered_tasks<'a>(rows: &'a [CostTaskRow], filter: &str) -> Vec<&'a CostTaskRow> {
    let query = filter.to_lowercase();
    rows.iter()
        .filter(|row| query.is_empty() || row.category.to_lowercase().contains(&query))
        .collect()
}

fn range_label(range: &str) -> &str {
    match range {
        "today" => "Today UTC",
        "7d" => "7 UTC days",
        "30d" => "30 UTC days",
        "lifetime" | "all" => "Lifetime",
        other => other,
    }
}

fn format_usd(value: f64) -> String {
    if value > 0.0 && value < 0.01 {
        "<$0.01".to_owned()
    } else {
        format!("${value:.2}")
    }
}

fn sanitize(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

fn utc_stamp(seconds: u64) -> String {
    let Some(utc) = i64::try_from(seconds)
        .ok()
        .and_then(|ts| OffsetDateTime::from_unix_timestamp(ts).ok())
    else {
        return format!("{seconds}s");
    };
    format!("{} {:02}:{:02}", utc.date(), utc.hour(), utc.minute())
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn options() -> CostOptions {
        CostOptions {
            ranges: &["today", "7d", "30d", "lifetime"],
            initial_range: "7d",
        }
    }

    fn fixture_report() -> CostReport {
        const START: u64 = 1_753_833_600; // 2025-07-30 00:00 UTC
        const DAY: u64 = 86_400;
        CostReport {
            ledger_present: true,
            start_unix_seconds: START,
            end_unix_seconds_exclusive: START + 7 * DAY,
            bucket_seconds: DAY,
            today_estimated_usd: Some(2.50),
            today_reported_usd: Some(0.40),
            range_estimated_usd: Some(14.20),
            range_reported_usd: Some(1.25),
            recorded_tokens: Some(45_000),
            droid_credits: Some(1_500),
            copilot_aiu: Some("900".into()),
            estimated_tokens_saved: Some(120_000),
            recorded_mcp_calls: Some(18),
            buckets: (0..7)
                .map(|day| CostBucket {
                    start_unix_seconds: START + day * DAY,
                    end_unix_seconds_exclusive: START + (day + 1) * DAY,
                    estimated_cost_usd: if day % 2 == 0 { Some(4.0) } else { None },
                    reported_cost_usd: (day == 6).then_some(1.25),
                    recorded_tokens: (day % 2 == 0).then_some(10_000),
                })
                .collect(),
            by_model: vec![
                CostModelRow {
                    provider: "claude".into(),
                    model: "claude-opus-4-6".into(),
                    estimated_cost_usd: Some(12.00),
                    reported_cost_usd: None,
                    recorded_tokens: Some(30_000),
                    turns: 8,
                },
                CostModelRow {
                    provider: "antigravity".into(),
                    model: "unpriced-preview".into(),
                    estimated_cost_usd: None,
                    reported_cost_usd: None,
                    recorded_tokens: Some(15_000),
                    turns: 4,
                },
            ],
            by_agent: vec![
                CostAgentRow {
                    agent: "claude".into(),
                    coverage: CostCoverageState::Complete,
                    spend_label: "$12.00 est".into(),
                    usage_label: "30.0k tok 60%c".into(),
                },
                CostAgentRow {
                    agent: "augment".into(),
                    coverage: CostCoverageState::Partial,
                    spend_label: "$1.25 sub".into(),
                    usage_label: "1 row".into(),
                },
                CostAgentRow {
                    agent: "droid".into(),
                    coverage: CostCoverageState::Complete,
                    spend_label: "1.5k cred".into(),
                    usage_label: "8.0k tok".into(),
                },
                CostAgentRow {
                    agent: "copilot".into(),
                    coverage: CostCoverageState::Partial,
                    spend_label: "900 AIU".into(),
                    usage_label: "1 row".into(),
                },
            ],
            by_task: vec![
                CostTaskRow {
                    category: "Coding".into(),
                    estimated_cost_usd: 9.20,
                    turns: 5,
                },
                CostTaskRow {
                    category: "Exploration".into(),
                    estimated_cost_usd: 2.80,
                    turns: 3,
                },
            ],
            models_omitted: 0,
            tasks_omitted: 0,
        }
    }

    fn render(view: &mut CostView, width: u16, height: u16, theme: Theme) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), theme))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(usize::from(width))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn wide_and_narrow_layouts_preserve_honest_units_and_panel_focus() {
        let mut view = CostView::new(options());
        assert!(view.poll(&mut |range| {
            assert_eq!(range, "7d");
            Some(Ok(fixture_report()))
        }));

        let wide = render(&mut view, 112, 26, Theme::Monochrome);
        for expected in [
            "Machine-wide | Range 7 UTC days",
            "full billed spend unavailable",
            "120.0k est. saved (18 MCP calls)",
            "Cost & token trend (UTC)",
            "Est. USD peak $4.00  #.#.#.#",
            "> By model",
            "By agent & coverage",
            "By task (Claude)",
            "claude / claude-opus-4-6",
            "unpriced-preview",
            "1.5k cred",
            "900 AIU",
            "Coding",
        ] {
            assert!(wide.contains(expected), "missing {expected} in:\n{wide}");
        }
        // Unpriced Antigravity model and Droid/Copilot rows must not render $0.00.
        assert!(!wide.contains("$0.00"), "unexpected $0.00 in:\n{wide}");

        // Narrow 36x12 shows only the focused table and switches cleanly via Tab.
        let narrow_models = render(&mut view, 36, 12, Theme::Monochrome);
        assert!(narrow_models.contains("> By model"), "{narrow_models}");
        assert!(!narrow_models.contains("By task"), "{narrow_models}");

        assert!(view.handle(key(KeyCode::Tab)));
        let narrow_agents = render(&mut view, 36, 12, Theme::Monochrome);
        assert!(narrow_agents.contains("> By agent"), "{narrow_agents}");
        assert!(narrow_agents.contains("1.5k cred"), "{narrow_agents}");

        assert!(view.handle(key(KeyCode::Tab)));
        let narrow_tasks = render(&mut view, 36, 12, Theme::Monochrome);
        assert!(narrow_tasks.contains("> By task"), "{narrow_tasks}");
        assert!(narrow_tasks.contains("Coding"), "{narrow_tasks}");
    }

    #[test]
    fn filter_range_cycling_errors_and_empty_states_are_recoverable() {
        let mut view = CostView::new(options());
        assert!(
            render(&mut view, 48, 14, Theme::Monochrome).contains("Loading local session costs")
        );
        assert!(view.poll(&mut |_| Some(Ok(fixture_report()))));

        // Open `/` filter on Models and type "unpriced" (including chars like 'q'/'t' if typed).
        assert!(view.handle(key(KeyCode::Char('/'))));
        for ch in "unpriced".chars() {
            assert_eq!(view.handle_filter_key(key(KeyCode::Char(ch))), Some(true));
        }
        assert_eq!(view.handle_filter_key(key(KeyCode::Enter)), Some(true));
        let filtered = render(&mut view, 64, 16, Theme::Monochrome);
        assert!(filtered.contains("[/unpriced]"), "{filtered}");
        assert!(filtered.contains("unpriced-preview"), "{filtered}");
        assert!(!filtered.contains("claude-opus-4-6"), "{filtered}");

        // Esc clears active filter.
        assert!(view.handle(key(KeyCode::Esc)));
        let cleared = render(&mut view, 64, 16, Theme::Monochrome);
        assert!(cleared.contains("claude-opus-4-6"), "{cleared}");

        // `T` cycles range from 7d -> 30d and triggers reload.
        assert!(view.handle(key(KeyCode::Char('t'))));
        assert!(view.poll(&mut |range| {
            assert_eq!(range, "30d");
            Some(Err("Accounting database locked".into()))
        }));
        let err_screen = render(&mut view, 48, 12, Theme::Monochrome);
        assert!(
            err_screen.contains("Accounting database locked"),
            "{err_screen}"
        );
        assert!(err_screen.contains("R Retry"), "{err_screen}");

        // `R` retries and renders missing-ledger state cleanly.
        assert!(view.handle(key(KeyCode::Char('r'))));
        assert!(view.poll(&mut |_| {
            Some(Ok(CostReport {
                ledger_present: false,
                ..fixture_report()
            }))
        }));
        assert!(
            render(&mut view, 60, 12, Theme::Monochrome)
                .contains("No local session transcripts or accounting ledger found.")
        );
    }
}
