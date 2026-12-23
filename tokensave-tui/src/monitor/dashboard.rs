//! Ratatui dashboard rendering and keyboard navigation.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Row, Table, TableState, Wrap};

use super::history::{HistoryView, trend_lines};
use super::input::MonitorAction;
use crate::display::{format_number, format_token_count};
use crate::theme::Theme;
use crate::{AccountingReport, Activity, ActivityRow, CoverageState};

const MAX_FILTER_CHARS: usize = 64;

mod constants {
    /// Shortcut hints, longest first. The first one that fits is shown.
    pub(super) const HINTS: [&str; 5] = [
        "Tab Focus  Enter Project  S Sort  / Filter  H History  ? Help  Q Quit",
        "Tab Focus  / Filter  H History  ? Help  Q Quit",
        "/ Filter  H History  ? Help  Q Quit",
        "/ Filter  H History  ? Help",
        "?|/|H|Tab",
    ];
    pub(super) const COUNT_HEADING: &str = "Est. tokens";
    pub(super) const SHORT_COUNT_HEADING: &str = "Est.";
    /// Name columns to keep, besides the one in the frame, before counts are
    /// shortened.
    pub(super) const NAME_COLUMNS: usize = 8;
    /// Borders, the selection marker, and one name column.
    pub(super) const TABLE_FRAME_WIDTH: u16 = 5;
    pub(super) const SHARE_WIDTH: u16 = 8;
    /// The share column with its bar.
    pub(super) const SHARE_BAR_WIDTH: u16 = 16;
    pub(super) const SHARE_BAR_CELLS: usize = 7;
    /// The narrowest table that shows share bars.
    pub(super) const SHARE_BAR_MIN_TABLE: u16 = 50;
    /// The narrowest view that pairs its panels side by side.
    pub(super) const WIDE_VIEW: u16 = 110;
    /// The narrowest view with a usage chart. It fits 30 buckets on one line.
    pub(super) const TREND_MIN_VIEW: u16 = 114;
    /// Two charts, the covered time, the legend and the borders.
    pub(super) const TREND_HEIGHT: u16 = 6;
}

#[derive(Default)]
struct Selection {
    name: Option<String>,
    sort_by_name: bool,
    rows_visible: usize,
    table: TableState,
    filter: String,
}

impl Selection {
    fn prepare_rows(&self, rows: &mut Vec<ActivityRow<'_>>) {
        if !self.filter.is_empty() {
            let query = self.filter.to_lowercase();
            rows.retain(|row| row.name.to_lowercase().contains(&query));
        }
        if self.sort_by_name {
            rows.sort_unstable_by(|a, b| a.name.cmp(b.name));
        }
    }

    fn index(&self, rows: &[ActivityRow<'_>]) -> Option<usize> {
        self.name
            .as_deref()
            .and_then(|name| rows.iter().position(|row| row.name == name))
            .or_else(|| (!rows.is_empty()).then_some(0))
    }

    fn navigate(&mut self, action: MonitorAction, mut rows: Vec<ActivityRow<'_>>) {
        if action == MonitorAction::Sort {
            self.sort_by_name = !self.sort_by_name;
        }
        self.prepare_rows(&mut rows);
        let Some(index) = self.index(&rows) else {
            return;
        };
        let page = self.rows_visible.max(1);
        let next = match action {
            MonitorAction::ScrollUp => index.saturating_sub(1),
            MonitorAction::ScrollDown => index + 1,
            MonitorAction::PageUp => index.saturating_sub(page),
            MonitorAction::PageDown => index.saturating_add(page),
            MonitorAction::ScrollTop => 0,
            MonitorAction::ScrollBottom => rows.len() - 1,
            _ => index,
        }
        .min(rows.len() - 1);
        self.name = Some(rows[next].name.to_owned());
    }
}

/// Selection, focus and presentation state for the interactive monitor.
#[derive(Default)]
pub struct Dashboard {
    projects: Selection,
    tools: Selection,
    project: Option<String>,
    tools_focused: bool,
    help: bool,
    filter_draft: Option<String>,
    pub(super) history: HistoryView,
    /// The last frame showed the usage chart, so its history must stay fresh.
    pub(super) trend_visible: bool,
    pub(super) activity_stale: bool,
    pub(super) accounting_loaded: bool,
    pub(super) accounting_stale: bool,
}

impl Dashboard {
    pub(super) fn handle_filter_key(&mut self, key: KeyEvent) -> Option<bool> {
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
                let selection = if self.tools_focused {
                    &mut self.tools
                } else {
                    &mut self.projects
                };
                if selection.filter != filter {
                    selection.filter = filter;
                    *selection.table.offset_mut() = 0;
                }
                self.filter_draft = None;
            }
            KeyCode::Backspace => {
                draft.pop();
            }
            KeyCode::Char(ch)
                if plain && !ch.is_control() && draft.chars().count() < MAX_FILTER_CHARS =>
            {
                draft.push(ch);
            }
            _ => return Some(false),
        }
        Some(true)
    }

    /// Apply keyboard input to the dashboard and its live activity.
    pub fn apply_action(&mut self, action: MonitorAction, state: &mut impl Activity) -> bool {
        match action {
            MonitorAction::Quit | MonitorAction::Noop => return false,
            MonitorAction::Help => self.help = !self.help,
            MonitorAction::Back if self.help => self.help = false,
            _ if self.help => return true,
            _ if self.history.open => self.history.handle(action),
            MonitorAction::History | MonitorAction::Range => self.history.open = true,
            MonitorAction::Reset => {
                state.reset();
                self.projects.name = None;
                self.tools.name = None;
                self.project = None;
            }
            MonitorAction::Filter => {
                let selection = if self.tools_focused {
                    &self.tools
                } else {
                    &self.projects
                };
                self.filter_draft = Some(selection.filter.clone());
            }
            MonitorAction::Back => {
                self.project = None;
                self.tools_focused = false;
                self.tools.name = None;
            }
            MonitorAction::FocusNext => self.tools_focused = !self.tools_focused,
            MonitorAction::OpenProject if !self.tools_focused => {
                let mut rows = state.project_rows();
                self.projects.prepare_rows(&mut rows);
                if let Some(index) = self.projects.index(&rows) {
                    self.project = Some(rows[index].name.to_owned());
                    self.tools.name = None;
                    self.tools_focused = true;
                }
            }
            MonitorAction::Redraw | MonitorAction::OpenProject => {}
            _ if self.tools_focused => {
                self.tools
                    .navigate(action, state.tool_rows(self.project.as_deref()));
            }
            _ => self.projects.navigate(action, state.project_rows()),
        }
        true
    }

    pub(super) fn render(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        state: &impl Activity,
        report: Option<&AccountingReport>,
        theme: Theme,
    ) {
        if area.is_empty() {
            return;
        }
        frame.render_widget(Block::new().style(theme.canvas()), area);
        self.trend_visible = false;
        if let Some(draft) = &self.filter_draft {
            let table = if self.tools_focused {
                "tools"
            } else {
                "projects"
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "Enter Apply / Esc Cancel\nEmpty clears the filter\n> {draft}"
                ))
                .block(theme.panel().title(format!(" Filter {table} ")))
                .wrap(Wrap { trim: false }),
                area,
            );
            return;
        }
        if self.help {
            frame.render_widget(
                Paragraph::new("Tab / Shift+Tab  Switch tables\nUp / Down / PgUp / PgDn  Move selection\nHome / End  First or last row\nEnter  Show tools for selected project\nEsc  Show all tools or close help\nS  Sort focused table by name or tokens\n/  Filter focused table\nH  History   T  History range\nCtrl+R  Clear live activity totals\nQ / Ctrl+C  Quit")
                    .block(theme.panel().title(" Keyboard shortcuts ")),
                area,
            );
            return;
        }
        if self.history.open {
            self.history.render(frame, area, theme);
            return;
        }

        let (activity, activity_style) = if self.activity_stale {
            ("Activity feed stale", theme.warning())
        } else if state.incomplete() {
            ("Partial activity", theme.warning())
        } else {
            ("Live activity", theme.success())
        };
        let accounting = match report.map(|report| report.updated_at) {
            Some(at) => {
                let hours = (at / 3600) % 24;
                let minutes = (at / 60) % 60;
                let label = if self.accounting_stale {
                    "Stale since"
                } else {
                    "Updated"
                };
                format!(" · {label} {hours:02}:{minutes:02} UTC")
            }
            None if self.accounting_loaded => " · Accounting unavailable".to_owned(),
            None => " · Loading accounting".to_owned(),
        };
        let title = Span::styled("TokenSave Monitor", theme.accent());
        let activity = Span::styled(activity, activity_style);
        let freshness = Span::styled(
            accounting,
            if self.accounting_stale {
                theme.warning()
            } else if report.is_none() && self.accounting_loaded {
                theme.error()
            } else {
                theme.muted()
            },
        );
        if area.height < 6 {
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(title),
                    Line::from(vec![activity, freshness]),
                    Line::styled("? Help / Q Quit", theme.muted()),
                ]),
                area,
            );
            return;
        }

        let wide = area.width >= constants::WIDE_VIEW;
        let metric_height = if area.width >= 80 { 3 } else { 6 };
        let compact = area.height < metric_height + 13;
        let min_table_height = if wide { 4 } else { 8 };
        let panel_limit = area
            .height
            .saturating_sub(metric_height + min_table_height + 2);
        // Coverage keeps the full width when half of it would hide a line.
        let half = area.width / 2;
        let half_coverage = coverage_lines(report, half, theme);
        let half_height = wrapped_height(&half_coverage, half);
        let trend =
            !compact && area.width >= constants::TREND_MIN_VIEW && half_height <= panel_limit;
        let (coverage, coverage_width) = if trend {
            (half_coverage, half)
        } else {
            (coverage_lines(report, area.width, theme), area.width)
        };
        let coverage_height = if compact || (coverage.is_empty() && !trend) {
            0
        } else {
            let trend_height = if trend { constants::TREND_HEIGHT } else { 0 };
            wrapped_height(&coverage, coverage_width)
                .max(trend_height)
                .min(panel_limit)
        };
        let main = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(if compact { 0 } else { metric_height }),
            Constraint::Length(coverage_height),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);

        frame.render_widget(
            Line::from(vec![title, Span::raw("  /  "), activity, freshness]),
            main[0],
        );
        if !compact {
            render_metrics(frame, main[1], report, self.accounting_loaded, theme);
            if coverage_height > 0 {
                let mut coverage_area = main[2];
                if trend {
                    let [trend, right] = Layout::horizontal([
                        Constraint::Fill(1),
                        Constraint::Length(coverage_width),
                    ])
                    .areas(main[2]);
                    coverage_area = right;
                    self.trend_visible = true;
                    let stale = if self.history.stale { " · Stale" } else { "" };
                    let title =
                        format!(" Usage over time · {}{stale} ", self.history.range.label());
                    let lines = trend_lines(&self.history, trend.width.saturating_sub(2), theme);
                    frame.render_widget(
                        Paragraph::new(lines).block(theme.panel().title(title)),
                        trend,
                    );
                }
                let coverage = if coverage.is_empty() {
                    vec![if report.is_some() {
                        Line::styled("No provider coverage", theme.muted())
                    } else if self.accounting_loaded {
                        Line::styled("Accounting unavailable", theme.error())
                    } else {
                        Line::styled("Loading accounting", theme.muted())
                    }]
                } else {
                    coverage
                };
                frame.render_widget(
                    Paragraph::new(coverage).wrap(Wrap { trim: false }).block(
                        theme
                            .panel()
                            .title(" Provider coverage · Today UTC / rolling 7d "),
                    ),
                    coverage_area,
                );
            }
        }

        let mut projects = state.project_rows();
        let total = projects
            .iter()
            .map(|row| row.estimated_tokens_saved)
            .fold(0, u64::saturating_add);
        self.projects.prepare_rows(&mut projects);
        let project_title = format!("Projects · {} est. tokens", format_token_count(total));
        let scope = self.project.as_deref().map_or_else(
            || "Tools · All projects".to_owned(),
            |name| format!("Tools · {}", terminal_label(name)),
        );
        let mut tools = state.tool_rows(self.project.as_deref());
        self.tools.prepare_rows(&mut tools);

        let areas = if wide {
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .split(main[3])
        } else {
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(main[3])
        };
        let single_table = compact && main[3].height < 8 && !wide;
        let (project_area, tool_area) = if single_table {
            (main[3], main[3])
        } else {
            (areas[0], areas[1])
        };
        if !single_table || !self.tools_focused {
            render_table(
                frame,
                project_area,
                table_panel(theme, !self.tools_focused, &project_title, &self.projects),
                &projects,
                &mut self.projects,
                Some(total),
                theme,
            );
        }
        if !single_table || self.tools_focused {
            render_table(
                frame,
                tool_area,
                table_panel(theme, self.tools_focused, &scope, &self.tools),
                &tools,
                &mut self.tools,
                None,
                theme,
            );
        }

        let hint = constants::HINTS
            .into_iter()
            .find(|hint| hint.len() <= usize::from(area.width))
            .unwrap_or("?");
        frame.render_widget(Line::styled(hint, theme.muted()), main[4]);
    }
}

fn render_metrics(
    frame: &mut Frame<'_>,
    area: Rect,
    report: Option<&AccountingReport>,
    accounting_loaded: bool,
    theme: Theme,
) {
    // Say why a value is missing.
    let missing = match (report, accounting_loaded) {
        (Some(_), _) => "No estimate",
        (None, true) => "Unavailable",
        (None, false) => "Loading",
    };
    let money = |value: Option<f64>| {
        value.map_or_else(|| missing.to_owned(), |value| format!("${value:.2}"))
    };
    let cards = [
        (
            "Est. USD today UTC",
            money(report.and_then(|r| r.today_utc.estimated_cost_usd)),
            theme.accent(),
        ),
        (
            "Est. USD past 7d",
            money(report.and_then(|r| r.rolling_7_days.estimated_cost_usd)),
            theme.accent(),
        ),
        (
            "Est. lifetime saved",
            report
                .and_then(|r| r.lifetime_estimated_tokens_saved)
                .map_or_else(
                    || missing.to_owned(),
                    |tokens| format!("{} tokens", format_token_count(tokens)),
                ),
            theme.success(),
        ),
        (
            " Efficiency ",
            "Different windows".to_owned(),
            theme.warning(),
        ),
    ];
    let columns = if area.width >= 80 { 4 } else { 2 };
    let rows = Layout::vertical(vec![Constraint::Length(3); 4 / columns]).split(area);
    for (row, cards) in rows.iter().zip(cards.chunks(columns)) {
        let cells =
            Layout::horizontal(vec![Constraint::Ratio(1, columns as u32); columns]).split(*row);
        for (cell, (label, value, style)) in cells.iter().zip(cards) {
            frame.render_widget(
                Paragraph::new(value.as_str())
                    .style(if value == missing {
                        theme.inactive()
                    } else {
                        *style
                    })
                    .add_modifier(Modifier::BOLD)
                    .block(theme.panel().title(*label)),
                *cell,
            );
        }
    }
}

fn coverage_lines(
    report: Option<&AccountingReport>,
    width: u16,
    theme: Theme,
) -> Vec<Line<'static>> {
    let Some(report) = report else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    let today = &report.today_utc;
    let week = &report.rolling_7_days;
    let usd =
        |value: Option<f64>| value.map_or_else(|| "N/A".to_owned(), |value| format!("${value:.2}"));
    if today.reported_pi_cost_usd.is_some() || week.reported_pi_cost_usd.is_some() {
        lines.push(Line::from(format!(
            "Pi reported USD {} / {}",
            usd(today.reported_pi_cost_usd),
            usd(week.reported_pi_cost_usd)
        )));
    }
    if today.reported_augment_subagent_cost_usd.is_some()
        || week.reported_augment_subagent_cost_usd.is_some()
    {
        lines.push(Line::from(format!(
            "Augment subagent USD {} / {}",
            usd(today.reported_augment_subagent_cost_usd),
            usd(week.reported_augment_subagent_cost_usd)
        )));
    }
    let amount = |value: Option<u64>| value.map_or_else(|| "N/A".to_owned(), format_token_count);
    if report.droid_raw_tokens_7_days.is_some() {
        lines.push(Line::from(format!(
            "Droid credits {} / {} · {} raw tokens (7d)",
            amount(today.droid_credits),
            amount(week.droid_credits),
            amount(report.droid_raw_tokens_7_days),
        )));
    }
    if today.copilot_nano_aiu.is_some() || week.copilot_nano_aiu.is_some() {
        let aiu =
            |value: Option<u64>| value.map_or_else(|| "N/A".to_owned(), crate::display::format_aiu);
        lines.push(Line::from(format!(
            "Copilot AIU {} / {}",
            aiu(today.copilot_nano_aiu),
            aiu(week.copilot_nano_aiu)
        )));
    }
    let columns = usize::from(width.saturating_sub(2) / 22).clamp(1, 4);
    for sources in report.provider_coverage.chunks(columns) {
        let mut spans = Vec::new();
        for source in sources {
            if !spans.is_empty() {
                spans.push(Span::styled(" · ", theme.muted()));
            }
            let (label, style) = match source.state {
                CoverageState::Complete => ("complete", theme.success()),
                CoverageState::Partial => ("partial", theme.warning()),
                CoverageState::Absent => ("absent", theme.inactive()),
            };
            spans.push(Span::raw(format!("{} ", terminal_label(&source.agent))));
            spans.push(Span::styled(label, style));
        }
        lines.push(Line::from(spans));
    }

    if let Some(model) = report.top_model_today.as_deref() {
        lines.push(Line::from(format!(
            "Top model today · {} · {}",
            usd(report.top_model_today_accounted_usd),
            terminal_label(model)
        )));
    }
    lines
}

/// Height of a bordered panel whose lines wrap. The first word of a wrapped
/// name moves to the next row, so each long line counts one spare row.
fn wrapped_height(lines: &[Line<'_>], width: u16) -> u16 {
    let inner = usize::from(width.saturating_sub(2)).max(1);
    let rows: usize = lines
        .iter()
        .map(|line| match line.width().div_ceil(inner) {
            0 | 1 => 1,
            rows => rows + 1,
        })
        .sum();
    u16::try_from(rows + 2).unwrap_or(u16::MAX)
}

fn terminal_label(name: &str) -> String {
    name.chars().filter(|ch| !ch.is_control()).collect()
}

fn table_panel(theme: Theme, focused: bool, title: &str, selection: &Selection) -> Block<'static> {
    let focus = if focused { "> " } else { "  " };
    let sort = if selection.sort_by_name {
        "Name"
    } else {
        "Tokens"
    };
    let filter = if selection.filter.is_empty() {
        ""
    } else {
        "Filtered · "
    };
    let panel = theme
        .panel()
        .title(format!("{focus}{filter}{title} · {sort} "));
    if focused {
        panel.border_style(theme.accent())
    } else {
        panel
    }
}

/// Format the token counts and the width of their column. A clipped number
/// still looks valid, so counts are shortened, then replaced by a marker.
fn count_cells(rows: &[ActivityRow<'_>], available: usize) -> (Vec<String>, usize) {
    let largest = rows.iter().map(|row| row.estimated_tokens_saved).max();
    let digits = largest.unwrap_or(0).max(1).ilog10() as usize + 1;
    let exact = digits + (digits - 1) / 3 + constants::NAME_COLUMNS <= available;
    let cells: Vec<_> = rows
        .iter()
        .map(|row| {
            if exact {
                return format_number(row.estimated_tokens_saved);
            }
            let count = format_token_count(row.estimated_tokens_saved);
            if count.len() <= available {
                count
            } else {
                "-".to_owned()
            }
        })
        .collect();
    let longest = cells.iter().map(String::len).max().unwrap_or(0);
    let heading = if constants::COUNT_HEADING.len() + constants::NAME_COLUMNS <= available {
        constants::COUNT_HEADING
    } else {
        constants::SHORT_COUNT_HEADING
    };
    let width = longest.max(heading.len().min(available));
    (cells, width)
}

fn share_line(fraction: f64, show_bar: bool, theme: Theme) -> Line<'static> {
    if !show_bar {
        return Line::from(format!("{:.1}%", fraction * 100.0));
    }
    // Different characters keep the bar readable without color and in the
    // selected row, whose style replaces both colors.
    let (fill, track) = if matches!(theme, Theme::Monochrome) {
        ("#", ".")
    } else {
        ("█", "░")
    };
    let cells = constants::SHARE_BAR_CELLS;
    let filled = ((fraction * cells as f64).round() as usize).min(cells);
    Line::from(vec![
        Span::raw(format!("{:>5.1}% ", fraction * 100.0)),
        Span::styled(fill.repeat(filled), theme.chart()),
        Span::styled(track.repeat(cells - filled), theme.track()),
    ])
}

fn render_table(
    frame: &mut Frame<'_>,
    area: Rect,
    block: Block<'static>,
    rows: &[ActivityRow<'_>],
    selection: &mut Selection,
    total: Option<u64>,
    theme: Theme,
) {
    if area.is_empty() {
        return;
    }
    if rows.is_empty() {
        let message = if selection.filter.is_empty() {
            "No observed activity"
        } else {
            "No matching rows"
        };
        frame.render_widget(
            Paragraph::new(message).style(theme.muted()).block(block),
            area,
        );
        return;
    }

    let index = selection.index(rows);
    selection.table.select(index);
    selection.name = index.map(|i| rows[i].name.to_owned());
    selection.rows_visible = usize::from(area.height.saturating_sub(3));

    let show_share = total.is_some() && area.width >= 40;
    let show_bar = show_share && area.width >= constants::SHARE_BAR_MIN_TABLE;
    let share_width = match (show_share, show_bar) {
        (true, true) => constants::SHARE_BAR_WIDTH,
        (true, false) => constants::SHARE_WIDTH,
        (false, _) => 0,
    };
    // One gap before each value.
    let gaps = 1 + u16::from(show_share);
    let reserved = constants::TABLE_FRAME_WIDTH + share_width + gaps;
    let available = usize::from(area.width.saturating_sub(reserved));
    let (counts, count_width) = count_cells(rows, available);
    let mut widths = vec![
        Constraint::Min(1),
        Constraint::Length(u16::try_from(count_width).unwrap_or(u16::MAX)),
    ];
    let count_heading = if count_width >= constants::COUNT_HEADING.len() {
        constants::COUNT_HEADING
    } else {
        constants::SHORT_COUNT_HEADING
    };
    let mut headers = vec![
        Line::from("Name"),
        Line::from(count_heading).right_aligned(),
    ];
    if show_share {
        headers.push(Line::from("Share").right_aligned());
        widths.push(Constraint::Length(share_width));
    }
    let rendered = rows.iter().zip(counts).map(|(row, count)| {
        let mut values = vec![
            Line::from(terminal_label(row.name)),
            Line::from(count).right_aligned(),
        ];
        if show_share {
            values.push(
                total
                    .filter(|&total| total > 0)
                    .map_or_else(
                        || Line::from("N/A"),
                        |total| {
                            let fraction = row.estimated_tokens_saved as f64 / total as f64;
                            share_line(fraction, show_bar, theme)
                        },
                    )
                    .right_aligned(),
            );
        }
        Row::new(values)
    });
    let table = Table::new(rendered, widths)
        .header(Row::new(headers).style(theme.muted().add_modifier(Modifier::BOLD)))
        .block(block)
        .highlight_symbol("> ")
        .row_highlight_style(theme.selected());
    frame.render_stateful_widget(table, area, &mut selection.table);
}

#[cfg(test)]
mod tests {
    use super::super::input::classify_event;
    use super::*;
    use crate::{AccountingWindow, SourceCoverage};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::style::Color;
    use ratatui::{Terminal, backend::TestBackend};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct TestActivity(Vec<(&'static str, &'static str, u64)>);

    fn entry(
        project: &'static str,
        tool: &'static str,
        tokens: u64,
    ) -> (&'static str, &'static str, u64) {
        (project, tool, tokens)
    }

    fn rows(items: impl Iterator<Item = (&'static str, u64)>) -> Vec<ActivityRow<'static>> {
        let mut totals = BTreeMap::new();
        for (name, tokens) in items {
            *totals.entry(name).or_default() += tokens;
        }
        let mut rows: Vec<_> = totals
            .into_iter()
            .map(|(name, estimated_tokens_saved)| ActivityRow {
                name,
                estimated_tokens_saved,
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.estimated_tokens_saved));
        rows
    }

    impl Activity for TestActivity {
        fn refresh(&mut self) -> std::io::Result<bool> {
            Ok(false)
        }
        fn incomplete(&self) -> bool {
            false
        }
        fn project_rows(&self) -> Vec<ActivityRow<'_>> {
            rows(self.0.iter().map(|&(project, _, tokens)| (project, tokens)))
        }
        fn tool_rows(&self, project: Option<&str>) -> Vec<ActivityRow<'_>> {
            rows(
                self.0
                    .iter()
                    .filter(|&&(name, _, _)| project.is_none_or(|project| name == project))
                    .map(|&(_, tool, tokens)| (tool, tokens)),
            )
        }
        fn reset(&mut self) {
            self.0.clear();
        }
        fn accounting_update(&mut self) -> Option<Option<AccountingReport>> {
            None
        }
    }

    fn draw(
        terminal: &mut Terminal<TestBackend>,
        dashboard: &mut Dashboard,
        state: &TestActivity,
        cache: &Option<AccountingReport>,
    ) -> String {
        terminal
            .draw(|frame| {
                dashboard.render(frame, frame.area(), state, cache.as_ref(), Theme::TrueColor)
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..buf.area().height)
            .map(|y| {
                (0..buf.area().width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(dashboard: &mut Dashboard, state: &mut TestActivity, code: KeyCode) {
        let action = classify_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        assert!(dashboard.apply_action(action, state));
    }

    #[test]
    fn dashboard_resizes_with_shared_totals_and_honest_cost_labels() {
        let mut state = TestActivity::default();
        state.0.extend([
            entry("alpha", "tokensave_context", 600),
            entry("bravo", "tokensave_context", 300),
            entry("bravo", "tokensave_search", 100),
        ]);
        let cache = Some(AccountingReport {
            updated_at: 1_700_000_000,
            today_utc: AccountingWindow {
                estimated_cost_usd: Some(3.0),
                reported_pi_cost_usd: Some(1.0),
                reported_augment_subagent_cost_usd: Some(0.63),
                ..Default::default()
            },
            rolling_7_days: AccountingWindow {
                estimated_cost_usd: Some(299.0),
                reported_pi_cost_usd: Some(1.0),
                reported_augment_subagent_cost_usd: Some(1.0),
                ..Default::default()
            },
            provider_coverage: ["augment", "claude", "codex", "copilot", "droid", "pi"]
                .into_iter()
                .map(|agent| SourceCoverage {
                    agent: agent.to_owned(),
                    state: CoverageState::Partial,
                })
                .collect(),
            lifetime_estimated_tokens_saved: Some(1_000),
            ..Default::default()
        });
        let mut dashboard = Dashboard::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        // The shared shell reserves four rows for navigation and shortcuts.
        for (width, height) in [(80, 20), (80, 24), (120, 40), (200, 50)] {
            terminal.backend_mut().resize(width, height);
            let screen = draw(&mut terminal, &mut dashboard, &state, &cache);
            for expected in [
                "TokenSave Monitor",
                "Updated 22:13 UTC",
                "Est. USD today UTC",
                "$3.00",
                "$299.00",
                "1.0k tokens",
                "Efficiency",
                "Different windows",
                "augment partial",
                "$0.63",
                "Projects",
                "Tools",
                "alpha",
                "tokensave_context",
                "900",
            ] {
                assert!(
                    screen.contains(expected),
                    "missing {expected} in {width}×{height}\n{screen}"
                );
            }
        }
        terminal.backend_mut().resize(44, 24);
        let screen = draw(&mut terminal, &mut dashboard, &state, &cache);
        assert!(screen.contains("Pi reported USD $1.00 / $1.00"), "{screen}");
        assert!(
            screen.contains("Augment subagent USD $0.63 / $1.00"),
            "{screen}"
        );
        for (width, height) in [(34, 10), (24, 3), (16, 1), (0, 0)] {
            terminal.backend_mut().resize(width, height);
            draw(&mut terminal, &mut dashboard, &state, &cache);
        }
    }

    #[test]
    fn dashboard_styles_keep_coverage_focus_and_selection_distinct() {
        let mut state = TestActivity::default();
        state
            .0
            .extend([entry("demo-api", "tokensave_context", 900)]);
        let report = AccountingReport {
            today_utc: AccountingWindow {
                estimated_cost_usd: Some(3.0),
                ..Default::default()
            },
            lifetime_estimated_tokens_saved: Some(1_000),
            provider_coverage: [
                ("claude", CoverageState::Complete),
                ("codex", CoverageState::Partial),
                ("copilot", CoverageState::Absent),
            ]
            .into_iter()
            .map(|(agent, state)| SourceCoverage {
                agent: agent.to_owned(),
                state,
            })
            .collect(),
            ..Default::default()
        };
        let mut dashboard = Dashboard {
            activity_stale: true,
            ..Default::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(200, 30)).unwrap();
        for theme in [
            Theme::TrueColor,
            Theme::Ansi256,
            Theme::Ansi16,
            Theme::Monochrome,
        ] {
            terminal
                .draw(|frame| dashboard.render(frame, frame.area(), &state, Some(&report), theme))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let position = |text: &str| {
                for (y, row) in buffer
                    .content
                    .chunks(usize::from(buffer.area.width))
                    .enumerate()
                {
                    let line: String = row.iter().map(|cell| cell.symbol()).collect();
                    if let Some(byte) = line.find(text) {
                        let x = line[..byte].chars().count();
                        return (x as u16, y as u16);
                    }
                }
                panic!("missing {text}");
            };
            let cell = |text: &str| &buffer[position(text)];

            for (text, style) in [
                ("TokenSave Monitor", theme.accent()),
                ("Activity feed stale", theme.warning()),
                ("Updated", theme.muted()),
                ("$3.00", theme.accent()),
                ("1.0k tokens", theme.success()),
                ("Different windows", theme.warning()),
                ("complete", theme.success()),
                ("partial", theme.warning()),
                ("absent", theme.inactive()),
            ] {
                assert_eq!(
                    cell(text).fg,
                    style.fg.unwrap_or(buffer[(0, 0)].fg),
                    "{text}"
                );
            }
            let border = |title| {
                let (x, y) = position(title);
                let corner = (0..x).rev().find(|&x| buffer[(x, y)].symbol() == "┌");
                buffer[(corner.unwrap(), y)].style()
            };
            if !matches!(theme, Theme::Monochrome) {
                assert_ne!(border("Projects ·"), border("Tools ·"));
            }
            cell("> Projects");
            let selection = cell("> demo-api");
            match theme {
                Theme::TrueColor | Theme::Ansi256 => {
                    assert_eq!(selection.bg, theme.selected().bg.unwrap());
                }
                Theme::Ansi16 | Theme::Monochrome => {
                    assert!(selection.modifier.contains(Modifier::REVERSED));
                    assert_eq!(selection.bg, Color::Reset);
                }
            }
            if matches!(theme, Theme::Monochrome) {
                cell("+> Projects");
                cell("#######");
            } else {
                assert_eq!(
                    cell("███████").fg,
                    theme.selected().fg.unwrap_or(buffer[(0, 0)].fg)
                );
            }
        }

        dashboard.accounting_loaded = true;
        terminal.backend_mut().resize(34, 8);
        let empty = TestActivity::default();
        let screen = draw(&mut terminal, &mut dashboard, &empty, &None);
        assert!(screen.contains("No observed activity"));
        assert!(screen.contains("/ Filter  H History  ? Help"));
    }

    #[test]
    fn wide_views_show_usage_over_time_and_explain_missing_values() {
        let state = TestActivity(vec![
            entry("alpha", "tokensave_context", 750),
            entry("bravo", "tokensave_search", 250),
        ]);
        let mut dashboard = Dashboard::default();
        for (width, height, trend) in [
            (80, 20, false),
            (113, 40, false),
            (114, 16, true),
            (120, 20, true),
            (160, 50, true),
            (120, 15, false),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let screen = draw(&mut terminal, &mut dashboard, &state, &None);
            assert_eq!(
                screen.contains("Usage over time · Today UTC"),
                trend,
                "{width}×{height}\n{screen}"
            );
            assert_eq!(dashboard.trend_visible, trend);
            assert!(
                screen.contains("alpha") && screen.contains("? Help"),
                "{screen}"
            );
        }

        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("Loading history"), "{screen}");
        assert!(screen.contains("Loading accounting"), "{screen}");
        assert!(screen.contains(" 75.0% █████░░"), "{screen}");
        dashboard.accounting_loaded = true;
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("Unavailable"), "{screen}");
        assert!(screen.contains("Accounting unavailable"), "{screen}");

        let model = "provider/a-long-model-name-that-needs-a-second-line";
        let report = Some(AccountingReport {
            top_model_today: Some(model.to_owned()),
            top_model_today_accounted_usd: Some(12.34),
            provider_coverage: (0..7)
                .map(|index| SourceCoverage {
                    agent: format!("provider-{index}"),
                    state: CoverageState::Partial,
                })
                .collect(),
            ..Default::default()
        });
        for (width, height) in [(114, 40), (114, 19), (114, 16), (120, 24)] {
            terminal.backend_mut().resize(width, height);
            let screen = draw(&mut terminal, &mut dashboard, &state, &report);
            assert!(screen.contains("No estimate"), "{screen}");
            assert!(!screen.contains("N/A"), "{screen}");
            assert!(screen.contains("$12.34"), "{width}×{height}\n{screen}");
            assert!(screen.contains("second-line"), "{width}×{height}\n{screen}");
            assert!(screen.contains("provider-6"), "{width}×{height}\n{screen}");
            assert_eq!(screen.contains("Usage over time"), height >= 19, "{height}");
        }

        // Another screen does not keep the history fresh for a hidden chart.
        let mut state = state;
        key(&mut dashboard, &mut state, KeyCode::Char('?'));
        draw(&mut terminal, &mut dashboard, &state, &report);
        assert!(!dashboard.trend_visible);
    }

    #[test]
    fn counts_are_shortened_instead_of_clipped_and_shares_line_up() {
        let state = TestActivity(vec![
            entry("large", "tokensave_context", 19_000_000_900),
            entry("small", "tokensave_search", 1_000_000_100),
        ]);
        for (width, height) in [
            (160, 50),
            (120, 40),
            (100, 30),
            (80, 24),
            (44, 24),
            (30, 24),
            (20, 24),
            (14, 24),
            (10, 24),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut dashboard = Dashboard::default();
            let screen = draw(&mut terminal, &mut dashboard, &state, &None);
            let row = screen.lines().find(|line| line.contains("│> ")).unwrap();
            let counts: Vec<_> = row
                .split(['│', ' ', '"'])
                .filter(|cell| cell.contains(|ch: char| ch.is_ascii_digit()) && !cell.contains('%'))
                .collect();
            assert!(
                counts
                    .iter()
                    .all(|count| ["19,000,000,900", "19000.0M"].contains(count)),
                "{width}: {screen}"
            );
            assert!(
                !counts.is_empty() || row.contains(" -"),
                "{width}: {screen}"
            );
            if width >= 44 {
                let percent = |name| {
                    let line = screen.lines().find(|line| line.contains(name)).unwrap();
                    line.chars().position(|ch| ch == '%').unwrap()
                };
                assert_eq!(percent("large"), percent("small"), "{screen}");
            }
        }
    }

    #[test]
    fn the_longest_shortcut_hint_that_fits_is_shown() {
        let state = TestActivity(vec![entry("alpha", "tokensave_context", 600)]);
        for (width, expected) in [
            (69, 0),
            (68, 1),
            (46, 1),
            (45, 2),
            (35, 2),
            (34, 3),
            (27, 3),
            (26, 4),
            (10, 4),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            let screen = draw(&mut terminal, &mut Dashboard::default(), &state, &None);
            let hint = constants::HINTS[expected];
            assert!(screen.contains(hint), "{width}: {screen}");
        }
    }

    #[test]
    fn a_focused_tools_table_marks_counts_that_do_not_fit() {
        let state = TestActivity(vec![
            entry("demo", "tokensave_context", 19_000_000_900),
            entry("demo", "tokensave_search", 100),
        ]);
        let mut dashboard = Dashboard {
            tools_focused: true,
            ..Dashboard::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(12, 24)).unwrap();
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(
            screen.contains(" -│") && screen.contains("100│"),
            "{screen}"
        );

        // Short counts leave their space to the names.
        let state = TestActivity(vec![entry("demo", "tokensave_context", 600)]);
        let mut terminal = Terminal::new(TestBackend::new(17, 24)).unwrap();
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("> tokens"), "{screen}");
    }

    #[test]
    fn dashboard_keeps_selection_through_sort_refresh_and_drilldown() {
        let mut state = TestActivity::default();
        state.0.extend([
            entry("alpha", "tokensave_context", 600),
            entry("bravo", "tokensave_search", 300),
        ]);
        let mut dashboard = Dashboard::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let cache = None;
        draw(&mut terminal, &mut dashboard, &state, &cache);

        let release = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Down,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(classify_event(&release), MonitorAction::Noop);
        key(&mut dashboard, &mut state, KeyCode::Down);
        key(&mut dashboard, &mut state, KeyCode::Char('s'));
        state.0.extend([entry("aardvark", "tokensave_read", 900)]);
        draw(&mut terminal, &mut dashboard, &state, &cache);
        key(&mut dashboard, &mut state, KeyCode::Enter);

        let details = draw(&mut terminal, &mut dashboard, &state, &cache);
        assert!(details.contains("Tools · bravo"));
        assert!(details.contains("tokensave_search"));
        assert!(!details.contains("tokensave_context"));
        key(&mut dashboard, &mut state, KeyCode::Tab);
        key(&mut dashboard, &mut state, KeyCode::Home);
        key(&mut dashboard, &mut state, KeyCode::Enter);
        let details = draw(&mut terminal, &mut dashboard, &state, &cache);
        assert!(details.contains("Tools · aardvark"));
        key(&mut dashboard, &mut state, KeyCode::Esc);
        assert!(
            draw(&mut terminal, &mut dashboard, &state, &cache).contains("Tools · All projects")
        );
        key(&mut dashboard, &mut state, KeyCode::Char('?'));
        assert!(draw(&mut terminal, &mut dashboard, &state, &cache).contains("Keyboard shortcuts"));
        key(&mut dashboard, &mut state, KeyCode::Esc);
        assert!(dashboard.apply_action(MonitorAction::Reset, &mut state));
        assert!(
            draw(&mut terminal, &mut dashboard, &state, &cache).contains("No observed activity")
        );
    }

    #[test]
    fn focused_filters_keep_project_scope_and_handle_empty_results() {
        let mut state = TestActivity(vec![
            entry("quiet-3", "tokensave_read", 600),
            entry("quiet-3", "tokensave_context", 200),
            entry("bravo", "tokensave_context", 200),
        ]);
        let mut dashboard = Dashboard::default();
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let input = |dashboard: &mut Dashboard, code| {
            assert_eq!(
                dashboard.handle_filter_key(KeyEvent::new(code, KeyModifiers::NONE)),
                Some(true)
            );
        };
        key(&mut dashboard, &mut state, KeyCode::Char('/'));
        for ch in "Q-3".chars() {
            input(&mut dashboard, KeyCode::Char(ch));
        }
        assert!(draw(&mut terminal, &mut dashboard, &state, &None).contains("Filter projects"));
        input(&mut dashboard, KeyCode::Esc);
        assert!(draw(&mut terminal, &mut dashboard, &state, &None).contains("bravo"));

        key(&mut dashboard, &mut state, KeyCode::Char('/'));
        for ch in "QUIET".chars() {
            input(&mut dashboard, KeyCode::Char(ch));
        }
        input(&mut dashboard, KeyCode::Enter);
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("Filtered · Projects"));
        assert!(screen.contains("quiet-3"));
        assert!(!screen.contains("bravo"));
        assert!(screen.contains("80.0%"));
        key(&mut dashboard, &mut state, KeyCode::Enter);
        key(&mut dashboard, &mut state, KeyCode::Char('/'));
        input(&mut dashboard, KeyCode::Char('z'));
        input(&mut dashboard, KeyCode::Enter);
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("Tools · quiet-3"));
        assert!(screen.contains("No matching rows"));

        key(&mut dashboard, &mut state, KeyCode::Char('/'));
        input(&mut dashboard, KeyCode::Backspace);
        input(&mut dashboard, KeyCode::Enter);
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("tokensave_read"));
        assert!(screen.contains("Filtered · Projects"));
        assert!(!screen.contains("No matching rows"));
    }

    #[test]
    fn history_renders_separate_metrics_and_switches_range_at_shell_size() {
        use crate::{
            HistoricalBucket, HistoricalPerformance, HistoricalUsage, HistoryRange, HistoryReport,
        };

        let mut state = TestActivity::default();
        let mut dashboard = Dashboard::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        key(&mut dashboard, &mut state, KeyCode::Char('h'));
        assert!(draw(&mut terminal, &mut dashboard, &state, &None).contains("Loading history"));
        dashboard.history.report = Some(HistoryReport {
            start_unix_seconds: 0,
            end_unix_seconds_exclusive: 7_200,
            bucket_seconds: 3_600,
            buckets: vec![
                HistoricalBucket {
                    start_unix_seconds: 0,
                    end_unix_seconds_exclusive: 3_600,
                    usage: HistoricalUsage {
                        recorded_tokens: Some(5_000),
                        estimated_cost_usd: Some(2.0),
                        ..Default::default()
                    },
                },
                HistoricalBucket {
                    start_unix_seconds: 3_600,
                    end_unix_seconds_exclusive: 7_200,
                    usage: HistoricalUsage {
                        reported_cost_usd: Some(4.0),
                        ..Default::default()
                    },
                },
            ],
            providers: Vec::new(),
            models: Vec::new(),
            model_count: 0,
            tools: Vec::new(),
            tool_count: 0,
            performance: vec![HistoricalPerformance {
                engine: "libsql".to_owned(),
                operation: "mcp.graph_traversal".to_owned(),
                samples: 3,
                mean_ms: Some(2.0),
                p95_ms: None,
            }],
        });
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        for expected in [
            "Today UTC",
            "Est. USD",
            "Reported USD",
            "█.",
            ".█",
            "peak $2.00",
            "peak $4.00",
            "peak 5.0k",
            "No records in this range",
        ] {
            assert!(screen.contains(expected), "missing {expected}\n{screen}");
        }
        for _ in 0..3 {
            key(&mut dashboard, &mut state, KeyCode::Tab);
        }
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("mcp.graph_traversal"));
        assert!(screen.contains("mean 2.00 ms"));
        key(&mut dashboard, &mut state, KeyCode::Char('t'));
        assert_eq!(dashboard.history.range, HistoryRange::Week);
        let screen = draw(&mut terminal, &mut dashboard, &state, &None);
        assert!(screen.contains("7 UTC days"));
        assert!(screen.contains("Loading history"));
        key(&mut dashboard, &mut state, KeyCode::Esc);
        assert!(draw(&mut terminal, &mut dashboard, &state, &None).contains("Projects"));
    }
}
