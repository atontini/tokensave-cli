//! Ratatui dashboard rendering and keyboard navigation.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Paragraph, Row, Table, TableState, Wrap};

use super::history::HistoryView;
use super::input::MonitorAction;
use crate::display::{format_number, format_token_count};
use crate::theme::Theme;
use crate::{AccountingReport, Activity, ActivityRow, CoverageState};

const MAX_FILTER_CHARS: usize = 64;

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
        if let Some(draft) = &self.filter_draft {
            let table = if self.tools_focused {
                "tools"
            } else {
                "projects"
            };
            frame.render_widget(
                Paragraph::new(format!(
                    "Enter Apply · Esc Cancel\nEmpty clears the filter\n> {draft}"
                ))
                .block(Block::bordered().title(format!(" Filter {table} ")))
                .wrap(Wrap { trim: false }),
                area,
            );
            return;
        }
        if self.help {
            frame.render_widget(
                Paragraph::new("Tab / Shift+Tab  Switch tables\n↑ ↓ / PgUp / PgDn  Move selection\nHome / End  First or last row\nEnter  Show tools for selected project\nEsc  Show all tools or close help\nS  Sort focused table by name or tokens\n/  Filter focused table\nH  History   T  History range\nCtrl+R  Clear live activity totals\nQ / Ctrl+C  Quit")
                    .block(Block::bordered().title(" Keyboard shortcuts ")),
                area,
            );
            return;
        }
        if self.history.open {
            self.history.render(frame, area, theme);
            return;
        }

        let activity = if self.activity_stale {
            "Activity feed stale"
        } else if state.incomplete() {
            "Partial activity"
        } else {
            "Live activity"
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
        if area.height < 6 {
            frame.render_widget(
                Paragraph::new(format!(
                    "TokenSave Monitor\n{activity}{accounting}\n? Help · Q Quit"
                )),
                area,
            );
            return;
        }

        let coverage = coverage_lines(report, area.width);
        let metric_height = if area.width >= 80 { 3 } else { 6 };
        let compact = area.height < metric_height + 13;
        let coverage_height = if compact || coverage.is_empty() {
            0
        } else {
            let min_table_height = if area.width >= 110 { 4 } else { 8 };
            (coverage.len() as u16 + 2).min(
                area.height
                    .saturating_sub(metric_height + min_table_height + 2),
            )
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
            Paragraph::new(format!("TokenSave Monitor  ·  {activity}{accounting}"))
                .style(Style::default().add_modifier(Modifier::BOLD)),
            main[0],
        );
        if !compact {
            render_metrics(frame, main[1], report);
            if coverage_height > 0 {
                frame.render_widget(
                    Paragraph::new(coverage.join("\n")).block(
                        Block::bordered().title(" Provider coverage · Today UTC / rolling 7d "),
                    ),
                    main[2],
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

        let areas = if area.width >= 110 {
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .split(main[3])
        } else {
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(main[3])
        };
        if compact && main[3].height < 8 && area.width < 110 {
            if self.tools_focused {
                render_table(frame, main[3], &scope, &tools, &mut self.tools, true, None);
            } else {
                render_table(
                    frame,
                    main[3],
                    &project_title,
                    &projects,
                    &mut self.projects,
                    true,
                    Some(total),
                );
            }
        } else {
            render_table(
                frame,
                areas[0],
                &project_title,
                &projects,
                &mut self.projects,
                !self.tools_focused,
                Some(total),
            );
            render_table(
                frame,
                areas[1],
                &scope,
                &tools,
                &mut self.tools,
                self.tools_focused,
                None,
            );
        }

        let hint = if area.width >= 80 {
            "Tab Focus · Enter Project · S Sort · / Filter · H History · ? Help · Q Quit"
        } else {
            "/ Filter · H History · ? Help · Q Quit"
        };
        frame.render_widget(Paragraph::new(hint), main[4]);
    }
}

fn render_metrics(frame: &mut Frame<'_>, area: Rect, report: Option<&AccountingReport>) {
    let money =
        |value: Option<f64>| value.map_or_else(|| "N/A".to_owned(), |value| format!("${value:.2}"));
    let cards = [
        (
            "Est. USD today UTC",
            money(report.and_then(|r| r.today_utc.estimated_cost_usd)),
        ),
        (
            "Est. USD past 7d",
            money(report.and_then(|r| r.rolling_7_days.estimated_cost_usd)),
        ),
        (
            "Est. lifetime saved",
            report
                .and_then(|r| r.lifetime_estimated_tokens_saved)
                .map_or_else(
                    || "N/A".to_owned(),
                    |tokens| format!("{} tokens", format_token_count(tokens)),
                ),
        ),
        (" Efficiency ", "Different windows".to_owned()),
    ];
    let columns = if area.width >= 80 { 4 } else { 2 };
    let rows = Layout::vertical(vec![Constraint::Length(3); 4 / columns]).split(area);
    for (row, cards) in rows.iter().zip(cards.chunks(columns)) {
        let cells =
            Layout::horizontal(vec![Constraint::Ratio(1, columns as u32); columns]).split(*row);
        for (cell, (label, value)) in cells.iter().zip(cards) {
            frame.render_widget(
                Paragraph::new(value.as_str())
                    .style(Style::default().add_modifier(Modifier::BOLD))
                    .block(Block::bordered().title(*label)),
                *cell,
            );
        }
    }
}

fn coverage_lines(report: Option<&AccountingReport>, width: u16) -> Vec<String> {
    let Some(report) = report else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    let today = &report.today_utc;
    let week = &report.rolling_7_days;
    let usd =
        |value: Option<f64>| value.map_or_else(|| "N/A".to_owned(), |value| format!("${value:.2}"));
    if today.reported_pi_cost_usd.is_some() || week.reported_pi_cost_usd.is_some() {
        lines.push(format!(
            "Pi reported USD {} / {}",
            usd(today.reported_pi_cost_usd),
            usd(week.reported_pi_cost_usd)
        ));
    }
    if today.reported_augment_subagent_cost_usd.is_some()
        || week.reported_augment_subagent_cost_usd.is_some()
    {
        lines.push(format!(
            "Augment subagent USD {} / {}",
            usd(today.reported_augment_subagent_cost_usd),
            usd(week.reported_augment_subagent_cost_usd)
        ));
    }
    let amount = |value: Option<u64>| value.map_or_else(|| "N/A".to_owned(), format_token_count);
    if report.droid_raw_tokens_7_days.is_some() {
        lines.push(format!(
            "Droid credits {} / {} · {} raw tokens (7d)",
            amount(today.droid_credits),
            amount(week.droid_credits),
            amount(report.droid_raw_tokens_7_days),
        ));
    }
    if today.copilot_nano_aiu.is_some() || week.copilot_nano_aiu.is_some() {
        let aiu =
            |value: Option<u64>| value.map_or_else(|| "N/A".to_owned(), crate::display::format_aiu);
        lines.push(format!(
            "Copilot AIU {} / {}",
            aiu(today.copilot_nano_aiu),
            aiu(week.copilot_nano_aiu)
        ));
    }
    let columns = usize::from(width.saturating_sub(2) / 22).clamp(1, 4);
    for sources in report.provider_coverage.chunks(columns) {
        lines.push(
            sources
                .iter()
                .map(|source| {
                    let state = match source.state {
                        CoverageState::Complete => "complete",
                        CoverageState::Partial => "partial",
                        CoverageState::Absent => "absent",
                    };
                    format!("{} {}", source.agent, state)
                })
                .collect::<Vec<_>>()
                .join(" · "),
        );
    }

    if let Some(model) = report.top_model_today.as_deref() {
        lines.push(format!(
            "Top model today · {} ({})",
            terminal_label(model),
            usd(report.top_model_today_accounted_usd)
        ));
    }
    lines
}

fn terminal_label(name: &str) -> String {
    name.chars().filter(|ch| !ch.is_control()).collect()
}

fn render_table(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    rows: &[ActivityRow<'_>],
    selection: &mut Selection,
    focused: bool,
    total: Option<u64>,
) {
    if area.is_empty() {
        return;
    }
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
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!("{focus}{filter}{title} · {sort} "));
    if rows.is_empty() {
        let message = if selection.filter.is_empty() {
            "No observed activity"
        } else {
            "No matching rows"
        };
        frame.render_widget(Paragraph::new(message).block(block), area);
        return;
    }

    let index = selection.index(rows);
    selection.table.select(index);
    selection.name = index.map(|i| rows[i].name.to_owned());
    selection.rows_visible = usize::from(area.height.saturating_sub(3));

    let show_share = total.is_some() && area.width >= 40;
    let show_bar = show_share && area.width >= 75;
    let mut widths = vec![Constraint::Min(1), Constraint::Length(13)];
    let mut headers = vec!["Name", "Est. tokens"];
    if show_share {
        headers.push("Share");
        widths.push(Constraint::Length(if show_bar { 16 } else { 8 }));
    }
    let rendered = rows.iter().map(|row| {
        let mut values = vec![
            terminal_label(row.name),
            format_number(row.estimated_tokens_saved),
        ];
        if show_share {
            values.push(total.filter(|&total| total > 0).map_or_else(
                || "N/A".to_owned(),
                |total| {
                    let fraction = row.estimated_tokens_saved as f64 / total as f64;
                    if show_bar {
                        let bar = "█".repeat((fraction * 7.0).round() as usize);
                        format!("{:>5.1}% {bar}", fraction * 100.0)
                    } else {
                        format!("{:.1}%", fraction * 100.0)
                    }
                },
            ));
        }
        Row::new(values)
    });
    let table = Table::new(rendered, widths)
        .header(Row::new(headers).style(Style::default().add_modifier(Modifier::BOLD)))
        .block(block)
        .highlight_symbol("› ")
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    frame.render_stateful_widget(table, area, &mut selection.table);
}

#[cfg(test)]
mod tests {
    use super::super::input::classify_event;
    use super::*;
    use crate::{AccountingWindow, SourceCoverage};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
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
