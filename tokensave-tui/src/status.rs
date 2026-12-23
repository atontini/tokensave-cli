//! Project status and scrollable index distributions.

use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, Wrap};

use crate::display::format_number;
use crate::theme::Theme;

mod constants {
    pub(super) const SIDE_BY_SIDE_WIDTH: u16 = 76;
    pub(super) const PANEL_GAP: u16 = 2;
    pub(super) const SUMMARY_HEIGHT: u16 = 5;
    pub(super) const SYNC_SUMMARY_HEIGHT: u16 = 2;
    pub(super) const SECONDS_PER_MINUTE: u64 = 60;
    pub(super) const MINUTES_PER_HOUR: u64 = 60;
    pub(super) const HOURS_PER_DAY: u64 = 24;
}

/// Read-only snapshot of a project's selected index. Timestamps are Unix seconds.
pub struct StatusReport {
    pub project_root: String,
    pub checkout_branch: Option<String>,
    pub index_branch: Option<String>,
    pub branch_warning: Option<String>,
    pub index_sync_in_progress: bool,
    pub commits_since_index_update: Option<usize>,
    pub file_count: u64,
    pub node_count: u64,
    pub edge_count: u64,
    pub last_sync_at: u64,
    pub files_by_language: Vec<(String, u64)>,
    pub nodes_by_kind: Vec<(String, u64)>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Distribution {
    #[default]
    Languages,
    NodeKinds,
}

#[derive(Default)]
pub(crate) struct StatusView {
    snapshot: Option<Result<StatusReport, String>>,
    focus: Distribution,
    language_offset: usize,
    kind_offset: usize,
    selected_index: bool,
}

impl StatusView {
    pub(crate) fn for_selected_index() -> Self {
        Self {
            selected_index: true,
            ..Self::default()
        }
    }

    pub(crate) fn poll(
        &mut self,
        load: &mut impl FnMut() -> Option<Result<StatusReport, String>>,
    ) -> bool {
        if self.snapshot.is_some() {
            return false;
        }
        let Some(mut snapshot) = load() else {
            return false;
        };
        if let Ok(report) = &mut snapshot {
            for rows in [&mut report.files_by_language, &mut report.nodes_by_kind] {
                rows.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            }
            self.language_offset = self
                .language_offset
                .min(report.files_by_language.len().saturating_sub(1));
            self.kind_offset = self
                .kind_offset
                .min(report.nodes_by_kind.len().saturating_sub(1));
        }
        self.snapshot = Some(snapshot);
        true
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        if matches!(key.code, KeyCode::Char('r' | 'R')) {
            return self.snapshot.take().is_some();
        }
        let Some(Ok(report)) = &self.snapshot else {
            return false;
        };
        let (offset, len) = match self.focus {
            Distribution::Languages => (&mut self.language_offset, report.files_by_language.len()),
            Distribution::NodeKinds => (&mut self.kind_offset, report.nodes_by_kind.len()),
        };
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Distribution::Languages => Distribution::NodeKinds,
                    Distribution::NodeKinds => Distribution::Languages,
                };
            }
            KeyCode::Up => *offset = offset.saturating_sub(1),
            KeyCode::Down => *offset = (*offset + 1).min(len.saturating_sub(1)),
            KeyCode::Home => *offset = 0,
            KeyCode::End => *offset = len.saturating_sub(1),
            _ => return false,
        }
        true
    }

    pub(crate) fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let report = match &self.snapshot {
            Some(Ok(report)) => report,
            Some(Err(error)) => {
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::styled("Project status unavailable", theme.accent()),
                        Line::raw(error.as_str()),
                        Line::raw("R  Retry"),
                    ])
                    .wrap(Wrap { trim: true }),
                    area,
                );
                return;
            }
            None => {
                frame.render_widget(Paragraph::new("Loading project status..."), area);
                return;
            }
        };

        let mut summary_height = area.height.saturating_sub(3).min(constants::SUMMARY_HEIGHT);
        if report.index_sync_in_progress {
            summary_height = summary_height.max(area.height.min(constants::SYNC_SUMMARY_HEIGHT));
        }
        let [summary, distributions, footer] = Layout::vertical([
            Constraint::Length(summary_height),
            Constraint::Min(0),
            Constraint::Length(area.height.saturating_sub(summary_height).min(1)),
        ])
        .areas(area);
        let lines = summary_lines(report, theme, self.selected_index);
        frame.render_widget(Paragraph::new(lines), summary);
        frame.render_widget(Paragraph::new("Tab Panel  Up/Down  R Reload"), footer);

        let panels = [
            (
                Distribution::Languages,
                "Languages by files",
                &report.files_by_language,
                self.language_offset,
            ),
            (
                Distribution::NodeKinds,
                "Node kinds",
                &report.nodes_by_kind,
                self.kind_offset,
            ),
        ];
        if distributions.width >= constants::SIDE_BY_SIDE_WIDTH {
            let areas: [Rect; 2] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)])
                .spacing(constants::PANEL_GAP)
                .areas(distributions);
            for ((panel, title, rows, offset), area) in panels.into_iter().zip(areas) {
                render_distribution(frame, area, title, rows, offset, self.focus == panel, theme);
            }
        } else if let Some((_, title, rows, offset)) =
            panels.into_iter().find(|panel| panel.0 == self.focus)
        {
            render_distribution(frame, distributions, title, rows, offset, true, theme);
        }
    }
}

fn summary_lines(report: &StatusReport, theme: Theme, selected_index: bool) -> Vec<Line<'_>> {
    let checkout = report.checkout_branch.as_deref().unwrap_or("Unavailable");
    let index = report.index_branch.as_deref().unwrap_or("Single database");
    let project = Line::styled(report.project_root.as_str(), theme.accent());
    let totals = Line::raw(format!(
        "{} files | {} nodes | {} edges",
        format_number(report.file_count),
        format_number(report.node_count),
        format_number(report.edge_count),
    ));
    let checkout = Line::raw(format!("Checkout {checkout}"));
    let index = Line::raw(format!("Index {index} | {}", sync_age(report.last_sync_at)));
    if report.index_sync_in_progress {
        // Keep the notice and totals together when the summary is clipped.
        let warning = Line::raw("Index update in progress");
        return vec![warning, totals, project, checkout, index];
    }

    let freshness = if report.branch_warning.is_some() {
        "Using fallback index".to_owned()
    } else {
        match report.commits_since_index_update {
            Some(1) => "1 commit since index update".to_owned(),
            Some(count) => format!("{count} commits since index update"),
            None => "Commit freshness unavailable".to_owned(),
        }
    };
    let freshness = Line::raw(freshness);
    if selected_index {
        vec![index, project, totals, checkout, freshness]
    } else {
        vec![project, totals, checkout, index, freshness]
    }
}

pub(crate) fn sync_age(timestamp: u64) -> String {
    use constants::{HOURS_PER_DAY, MINUTES_PER_HOUR, SECONDS_PER_MINUTE};

    if timestamp == 0 {
        return "Last sync unknown".to_owned();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let minutes = now.as_secs().saturating_sub(timestamp) / SECONDS_PER_MINUTE;
    let hours = minutes / MINUTES_PER_HOUR;
    let days = hours / HOURS_PER_DAY;
    if days > 0 {
        format!("Synced {days}d ago")
    } else if hours > 0 {
        format!("Synced {hours}h ago")
    } else {
        format!("Synced {minutes}m ago")
    }
}

fn render_distribution(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    rows: &[(String, u64)],
    offset: usize,
    focused: bool,
    theme: Theme,
) {
    let title = if focused {
        Line::styled(format!("[{title}]"), theme.selected())
    } else {
        Line::styled(title, theme.accent())
    };
    let block = Block::default().title(title);
    if rows.is_empty() {
        frame.render_widget(Paragraph::new("No entries").block(block), area);
        return;
    }
    let visible_height = usize::from(block.inner(area).height);
    let visible = rows.iter().skip(offset).take(visible_height);
    let count_width = visible
        .clone()
        .map(|(_, count)| format_number(*count).len())
        .max()
        .unwrap_or_default();
    let count_width = u16::try_from(count_width)
        .unwrap_or(u16::MAX)
        .min(area.width / 2);
    let rows = visible.map(|(name, count)| {
        Row::new([
            Cell::from(name.as_str()),
            Cell::from(Line::raw(format_number(*count)).right_aligned()),
        ])
    });
    frame.render_widget(
        Table::new(rows, [Constraint::Fill(1), Constraint::Length(count_width)]).block(block),
        area,
    );
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn render(view: &StatusView, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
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

    #[test]
    fn distributions_adapt_to_width_and_keep_their_own_offsets() {
        let mut view = StatusView::default();
        let report = StatusReport {
            project_root: "/demo/project".into(),
            checkout_branch: Some("main".into()),
            index_branch: Some("main".into()),
            branch_warning: None,
            index_sync_in_progress: false,
            commits_since_index_update: Some(1),
            file_count: 7,
            node_count: 12,
            edge_count: 4,
            last_sync_at: 0,
            files_by_language: vec![
                (
                    "A language label much longer than the width of the terminal".into(),
                    1,
                ),
                ("Rust".into(), 6),
            ],
            nodes_by_kind: vec![("function".into(), 12)],
        };
        let mut pending = Some(Ok(report));
        assert!(view.poll(&mut || pending.take()));
        let wide = render(&view, 100, 24);
        assert!(wide.contains("[Languages by files]"));
        assert!(wide.contains("Node kinds"));
        assert!(wide.contains("6  function"), "the panels must not touch");
        let split = render(&view, 76, 24);
        assert!(split.contains("6  function"), "{split}");
        let single = render(&view, 75, 24);
        assert!(!single.contains("function"), "{single}");
        assert!(wide.contains("1 commit since index update"));
        assert!(wide.find("Rust").unwrap() < wide.find("A language label").unwrap());

        assert!(view.handle(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
        assert!(view.handle(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
        let narrow = render(&view, 36, 12);
        assert!(narrow.contains("[Node kinds]"));
        assert!(narrow.contains("function"));
        assert!(!narrow.contains("Rust"));
        assert!(view.handle(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)));
        assert!(!render(&view, 36, 12).contains("Rust"));
        assert!(view.handle(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)));
        assert!(render(&view, 36, 12).contains("Rust"));
    }

    #[test]
    fn sync_warning_stays_visible_with_totals_in_short_status_views() {
        let view = StatusView {
            snapshot: Some(Ok(StatusReport {
                project_root: "/demo/project".into(),
                checkout_branch: Some("main".into()),
                index_branch: Some("main".into()),
                branch_warning: None,
                index_sync_in_progress: true,
                commits_since_index_update: None,
                file_count: 7,
                node_count: 12,
                edge_count: 4,
                last_sync_at: 0,
                files_by_language: vec![("Rust".into(), 7)],
                nodes_by_kind: Vec::new(),
            })),
            ..StatusView::default()
        };
        // At 36×10 the shell leaves six rows for the Status view.
        for height in [1, 2, 6, 8, 24] {
            let frame = render(&view, 36, height);
            assert!(
                frame.contains("Index update in progress"),
                "height {height}"
            );
            assert_eq!(frame.contains("7 files | 12 nodes | 4 edges"), height >= 2);
        }
    }

    #[test]
    fn loading_and_errors_render_and_retry_is_explicit() {
        let mut view = StatusView::default();
        assert!(render(&view, 36, 12).contains("Loading project status"));
        assert!(view.poll(&mut || Some(Err("Run tokensave init first".into()))));
        assert!(render(&view, 36, 12).contains("Run tokensave init first"));
        assert!(view.handle(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)));
        assert!(render(&view, 36, 12).contains("Loading project status"));
    }
}
