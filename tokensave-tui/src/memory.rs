//! Live and recorded memory diagnostics for local TokenSave processes.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use time::OffsetDateTime;

use crate::theme::Theme;

mod constants {
    use super::Duration;

    pub(super) const REFRESH_INTERVAL: Duration = Duration::from_secs(2);
    pub(super) const SIDE_BY_SIDE_WIDTH: u16 = 76;
    pub(super) const BYTES_PER_MIB: u64 = 1024 * 1024;
}

/// One local process sample and its recorded high-water mark, when available.
pub struct MemoryRow {
    pub pid: u64,
    pub parent_pid: Option<u64>,
    pub first_recorded_at: u64,
    pub last_recorded_at: u64,
    pub live_rss_bytes: Option<u64>,
    pub last_recorded_rss_bytes: Option<u64>,
    pub peak_recorded_rss_bytes: Option<u64>,
    pub samples: u64,
    pub graph_nodes: Option<u64>,
    pub kind: String,
    pub project: String,
    pub phase: String,
    pub peak_phase: String,
}

impl MemoryRow {
    fn identity(&self) -> (u64, u64) {
        (self.pid, self.first_recorded_at)
    }

    fn details(&self, sampled_at: u64, theme: Theme) -> Paragraph<'static> {
        let record_age = if self.last_recorded_at > 0 {
            format!("{}s ago", sampled_at.saturating_sub(self.last_recorded_at))
        } else {
            "Unavailable".to_owned()
        };
        Paragraph::new(vec![
            Line::styled(format!("PID {}  {}", self.pid, self.kind), theme.accent()),
            Line::raw(format!("Project: {}", text_or_unknown(&self.project))),
            Line::raw(format!(
                "Recorded parent PID: {}",
                value_or_unknown(self.parent_pid)
            )),
            Line::raw(format!("Live RSS: {}", rss(self.live_rss_bytes))),
            Line::raw(format!(
                "Last recorded RSS: {}",
                rss(self.last_recorded_rss_bytes)
            )),
            Line::raw(format!(
                "Recorded peak RSS: {}",
                rss(self.peak_recorded_rss_bytes)
            )),
            Line::raw(format!("Peak phase: {}", text_or_unknown(&self.peak_phase))),
            Line::raw(format!("Last phase: {}", text_or_unknown(&self.phase))),
            Line::raw(format!("Last record: {record_age}")),
            Line::raw(format!("Samples: {}", self.samples)),
            Line::raw(format!(
                "Graph nodes: {}",
                value_or_unknown(self.graph_nodes)
            )),
        ])
        .wrap(Wrap { trim: true })
    }
}

/// Resident memory sampled at a single refresh, scoped to the local telemetry table.
pub struct MemoryReport {
    pub sampled_at: u64,
    pub processes: Vec<MemoryRow>,
}

#[derive(Default)]
pub(crate) struct MemoryView {
    snapshot: Option<Result<MemoryReport, String>>,
    next_refresh: Option<Instant>,
    selection: Option<(u64, u64)>,
    details_focused: bool,
    detail_offset: u16,
}

impl MemoryView {
    pub(crate) fn poll(
        &mut self,
        now: Instant,
        load: &mut impl FnMut() -> Option<Result<MemoryReport, String>>,
    ) -> bool {
        if self.next_refresh.is_some_and(|next| now < next) {
            return false;
        }
        let Some(snapshot) = load() else {
            return false;
        };
        if let Ok(report) = &snapshot
            && !report
                .processes
                .iter()
                .any(|row| Some(row.identity()) == self.selection)
        {
            self.selection = report.processes.first().map(MemoryRow::identity);
            self.details_focused = false;
            self.detail_offset = 0;
        }
        self.snapshot = Some(snapshot);
        self.next_refresh = Some(now + constants::REFRESH_INTERVAL);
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
            self.next_refresh = None;
            return true;
        }
        let Some(Ok(report)) = &self.snapshot else {
            return false;
        };
        let Some(selected) = self.selected_index(report) else {
            return false;
        };
        if self.details_focused {
            match key.code {
                KeyCode::Esc => {
                    self.details_focused = false;
                    self.detail_offset = 0;
                }
                KeyCode::Up => self.detail_offset = self.detail_offset.saturating_sub(1),
                KeyCode::Down => self.detail_offset = self.detail_offset.saturating_add(1),
                _ => return false,
            }
        } else {
            let last = report.processes.len() - 1;
            let index = match key.code {
                KeyCode::Enter => {
                    self.details_focused = true;
                    selected
                }
                KeyCode::Up => selected.saturating_sub(1),
                KeyCode::Down => (selected + 1).min(last),
                KeyCode::Home => 0,
                KeyCode::End => last,
                _ => return false,
            };
            self.selection = Some(report.processes[index].identity());
        }
        true
    }

    fn selected_index(&self, report: &MemoryReport) -> Option<usize> {
        report
            .processes
            .iter()
            .position(|row| Some(row.identity()) == self.selection)
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let Some(Ok(report)) = &self.snapshot else {
            let message = match &self.snapshot {
                Some(Err(error)) => vec![
                    Line::styled("Memory telemetry unavailable. R Retry", theme.warning()),
                    Line::raw(error),
                ],
                _ => vec![Line::raw("Loading local memory telemetry...")],
            };
            frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), area);
            return;
        };
        let Some(selected) = self.selected_index(report) else {
            frame.render_widget(
                Paragraph::new("No memory samples recorded yet.\nRun tokensave serve or sync to record samples.")
                    .wrap(Wrap { trim: true }),
                area,
            );
            return;
        };
        let [summary, body, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 3)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let readable = report
            .processes
            .iter()
            .filter(|row| row.live_rss_bytes.is_some())
            .count();
        let sampled = i64::try_from(report.sampled_at)
            .ok()
            .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok())
            .map_or_else(String::new, |time| {
                format!(
                    "  |  {:02}:{:02}:{:02} UTC",
                    time.hour(),
                    time.minute(),
                    time.second()
                )
            });
        frame.render_widget(
            Paragraph::new(format!(
                "Live RSS {readable}/{}{sampled}",
                report.processes.len()
            )),
            summary,
        );
        let controls = if self.details_focused {
            "Up/Down  Esc Back  R Refresh"
        } else {
            "Up/Down  Enter Details  R Refresh"
        };
        frame.render_widget(Paragraph::new(controls), footer);

        let (list, detail) = if self.details_focused {
            (Rect::ZERO, body)
        } else if body.width >= constants::SIDE_BY_SIDE_WIDTH {
            let [list, detail] = Layout::horizontal([Constraint::Fill(1); 2]).areas(body);
            (list, detail)
        } else {
            (body, Rect::ZERO)
        };

        if list.height > 0 {
            let (header, rows) = if list.height > 1 {
                let [header, rows] =
                    Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(list);
                (header, rows)
            } else {
                (Rect::ZERO, list)
            };
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "      PID     Live RSS  Project",
                    theme.accent(),
                )),
                header,
            );
            let height = usize::from(rows.height);
            let first = selected.saturating_sub(height.saturating_sub(1));
            let lines: Vec<_> = report
                .processes
                .iter()
                .enumerate()
                .skip(first)
                .take(height)
                .map(|(index, row)| {
                    let (mark, style) = if index == selected {
                        (">", theme.selected())
                    } else {
                        (" ", theme.canvas())
                    };
                    Line::styled(
                        format!(
                            "{mark} {:>7} {:>12}  {}",
                            row.pid,
                            rss(row.live_rss_bytes),
                            row.project
                        ),
                        style,
                    )
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), rows);
        }

        if detail.height > 0 && detail.width > 0 {
            let paragraph = report.processes[selected].details(report.sampled_at, theme);
            let last = paragraph
                .line_count(detail.width)
                .saturating_sub(usize::from(detail.height));
            self.detail_offset = self
                .detail_offset
                .min(u16::try_from(last).unwrap_or(u16::MAX));
            frame.render_widget(paragraph.scroll((self.detail_offset, 0)), detail);
        }
    }
}

fn rss(bytes: Option<u64>) -> String {
    bytes.map_or_else(
        || "Unavailable".to_owned(),
        |bytes| format!("{:.1} MiB", bytes as f64 / constants::BYTES_PER_MIB as f64),
    )
}

fn value_or_unknown(value: Option<u64>) -> String {
    value.map_or_else(|| "Unavailable".to_owned(), |value| value.to_string())
}

fn text_or_unknown(value: &str) -> &str {
    if value.is_empty() {
        "Unavailable"
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn row(pid: u64, first_recorded_at: u64, live_rss_bytes: Option<u64>) -> MemoryRow {
        MemoryRow {
            pid,
            parent_pid: Some(12),
            first_recorded_at,
            last_recorded_at: 20,
            live_rss_bytes,
            last_recorded_rss_bytes: Some(constants::BYTES_PER_MIB),
            peak_recorded_rss_bytes: Some(2 * constants::BYTES_PER_MIB),
            samples: 3,
            graph_nodes: None,
            kind: "serve".to_owned(),
            project: "example".to_owned(),
            phase: "idle".to_owned(),
            peak_phase: "sync:resolve:build_caches".to_owned(),
        }
    }

    fn load(view: &mut MemoryView, now: Instant, processes: Vec<MemoryRow>) -> bool {
        let mut report = Some(Ok(MemoryReport {
            sampled_at: 25,
            processes,
        }));
        view.poll(now, &mut || report.take())
    }

    fn render(view: &mut MemoryView, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
            .unwrap();
        let buffer = terminal.backend().buffer();
        buffer.content.iter().map(|cell| cell.symbol()).collect()
    }

    fn press(view: &mut MemoryView, code: KeyCode) {
        assert!(view.handle(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    #[test]
    fn refresh_is_bounded_and_preserves_a_selected_process_identity() {
        let start = Instant::now();
        let mut view = MemoryView::default();
        assert!(load(
            &mut view,
            start,
            vec![row(10, 5, None), row(20, 7, None)]
        ));
        press(&mut view, KeyCode::Down);
        press(&mut view, KeyCode::Enter);
        assert!(!view.poll(start, &mut || panic!("refresh interval has not elapsed")));

        let next = start + constants::REFRESH_INTERVAL;
        assert!(load(
            &mut view,
            next,
            vec![row(20, 7, Some(constants::BYTES_PER_MIB))]
        ));
        assert!(view.details_focused);
        assert!(render(&mut view, 34, 16).contains("Live RSS: 1.0 MiB"));
        press(&mut view, KeyCode::Char('r'));
        assert!(load(&mut view, next, vec![row(20, 8, None)]));
        assert!(
            !view.details_focused,
            "a reused PID must not keep the previous details"
        );
    }

    #[test]
    fn wide_and_compact_views_distinguish_live_rss_from_recorded_peaks() {
        let mut view = MemoryView::default();
        assert!(load(&mut view, Instant::now(), vec![row(120, 10, None)]));
        let wide = render(&mut view, 90, 15);
        assert!(wide.contains("Live RSS 0/1") && wide.contains("Recorded peak RSS: 2.0 MiB"));
        assert!(render(&mut view, 30, 8).contains(">     120  Unavailable"));

        press(&mut view, KeyCode::Enter);
        for _ in 0..10 {
            press(&mut view, KeyCode::Down);
        }
        let narrow = render(&mut view, 30, 8);
        assert!(narrow.contains("Last record: 5s ago"));
        assert!(narrow.contains("Graph nodes: Unavailable"));
        press(&mut view, KeyCode::Esc);
        assert!(render(&mut view, 30, 8).contains("Enter Details"));
    }

    #[test]
    fn loading_empty_and_error_states_are_visible() {
        let mut view = MemoryView::default();
        let now = Instant::now();
        assert!(render(&mut view, 60, 6).contains("Loading local memory telemetry"));
        assert!(view.poll(now, &mut || Some(Err("Permission denied".to_owned()))));
        assert!(render(&mut view, 60, 6).contains("Permission denied"));
        press(&mut view, KeyCode::Char('r'));
        assert!(load(&mut view, now, vec![]));
        assert!(render(&mut view, 60, 6).contains("No memory samples recorded yet"));
    }
}
