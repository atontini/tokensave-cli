//! Recorded latency and bottleneck browser.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

/// One operation's recorded timing series.
pub struct ProfileRow {
    pub name: String,
    pub count: u64,
    pub errors: u64,
    pub cancellations: u64,
    pub slow: u64,
    pub total_ms: f64,
    pub exclusive_ms: f64,
    pub mean_ms: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub max_ms: f64,
    pub tail_reliable: bool,
}

/// Evidence from the profiling analyzer for one bottleneck.
pub struct ProfileFinding {
    pub subject: String,
    pub impact_us: u64,
    pub estimated: bool,
    pub evidence: String,
    pub hypothesis: Option<String>,
}

/// Operations and bottlenecks grouped by storage engine.
pub struct ProfileEngine {
    pub name: String,
    pub rows: Vec<ProfileRow>,
    pub findings: Vec<ProfileFinding>,
}

/// A report for one scope and time window.
pub struct ProfileReport {
    pub scope: &'static str,
    pub since: String,
    pub engines: Vec<ProfileEngine>,
}

#[derive(Clone, Copy, Default)]
enum Panel {
    #[default]
    Total,
    Slow,
    Findings,
}

impl Panel {
    fn next(self) -> Self {
        match self {
            Self::Total => Self::Slow,
            Self::Slow => Self::Findings,
            Self::Findings => Self::Total,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Total => "Cumulative time",
            Self::Slow => "Slow calls",
            Self::Findings => "Bottlenecks",
        }
    }
}

#[derive(Default)]
pub(crate) struct ProfileView {
    report: Option<Result<ProfileReport, String>>,
    engine: usize,
    panel: Panel,
    order: Vec<usize>,
    selected: usize,
    detail: Option<u16>,
}

impl ProfileView {
    pub(crate) fn poll(
        &mut self,
        load: impl FnOnce() -> Option<Result<ProfileReport, String>>,
    ) -> bool {
        if self.report.is_some() {
            return false;
        }
        let Some(report) = load() else {
            return false;
        };
        self.report = Some(report);
        self.engine = self.engine.min(self.engine_count().saturating_sub(1));
        self.reorder();
        true
    }

    fn engine_count(&self) -> usize {
        self.report
            .as_ref()
            .and_then(|report| report.as_ref().ok())
            .map_or(0, |report| report.engines.len())
    }

    fn reorder(&mut self) {
        self.order.clear();
        self.selected = 0;
        self.detail = None;
        let Some(Ok(report)) = &self.report else {
            return;
        };
        let Some(engine) = report.engines.get(self.engine) else {
            return;
        };
        match self.panel {
            Panel::Findings => self.order.extend(0..engine.findings.len()),
            Panel::Total => self.order.extend(0..engine.rows.len()),
            Panel::Slow => {
                self.order.extend(
                    engine
                        .rows
                        .iter()
                        .enumerate()
                        .filter(|(_, row)| row.slow > 0)
                        .map(|(index, _)| index),
                );
                self.order
                    .sort_by_key(|&index| std::cmp::Reverse(engine.rows[index].slow));
            }
        }
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('r' | 'R') if self.report.is_some() => {
                self.report = None;
                self.reorder();
            }
            KeyCode::Tab if self.engine_count() > 0 => {
                self.panel = self.panel.next();
                self.reorder();
            }
            KeyCode::Char('e' | 'E') if self.engine_count() > 1 => {
                self.engine = (self.engine + 1) % self.engine_count();
                self.reorder();
            }
            KeyCode::Esc if self.detail.is_some() => self.detail = None,
            KeyCode::Up if self.detail.is_some() => {
                self.detail = self.detail.map(|offset| offset.saturating_sub(1));
            }
            KeyCode::Down if self.detail.is_some() => {
                self.detail = self.detail.map(|offset| offset.saturating_add(1));
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.order.len().saturating_sub(1))
            }
            KeyCode::Enter if !self.order.is_empty() => self.detail = Some(0),
            _ => return false,
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [title, body, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 2)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let report = match &self.report {
            None => {
                frame.render_widget(Paragraph::new("Loading recorded profiling data..."), body);
                return;
            }
            Some(Err(error)) => {
                frame.render_widget(
                    Paragraph::new(error.as_str()).wrap(Wrap { trim: true }),
                    body,
                );
                frame.render_widget(Paragraph::new("R Retry"), footer);
                return;
            }
            Some(Ok(report)) => report,
        };
        let Some(engine) = report.engines.get(self.engine) else {
            frame.render_widget(
                Paragraph::new(format!(
                    "No {} profiling samples in {}.",
                    report.scope, report.since
                )),
                body,
            );
            frame.render_widget(Paragraph::new("R Reload"), footer);
            return;
        };
        let heading = format!(
            "{} | {} | {} | {}",
            self.panel.label(),
            engine.name,
            report.scope,
            report.since
        );
        frame.render_widget(Paragraph::new(Line::styled(heading, theme.accent())), title);

        if let Some(offset) = &mut self.detail
            && let Some(&index) = self.order.get(self.selected)
            && body.width > 0
        {
            let lines = if matches!(self.panel, Panel::Findings) {
                finding_details(&engine.findings[index])
            } else {
                row_details(&engine.rows[index])
            };
            let details = Paragraph::new(lines).wrap(Wrap { trim: true });
            let last = details
                .line_count(body.width)
                .saturating_sub(usize::from(body.height));
            *offset = (*offset).min(u16::try_from(last).unwrap_or(u16::MAX));
            frame.render_widget(details.scroll((*offset, 0)), body);
            frame.render_widget(Paragraph::new("Up/Down  Esc Back"), footer);
            return;
        }
        let controls = if report.engines.len() > 1 {
            "Tab Panel  E Engine  Enter Details  R Reload"
        } else {
            "Tab Panel  Enter Details  R Reload"
        };
        frame.render_widget(Paragraph::new(controls), footer);
        if self.order.is_empty() {
            frame.render_widget(Paragraph::new("No entries in this panel."), body);
            return;
        }
        let height = usize::from(body.height);
        let first = self.selected.saturating_sub(height.saturating_sub(1));
        let lines: Vec<_> = self
            .order
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(position, &index)| {
                let (mark, style) = if position == self.selected {
                    (">", theme.selected())
                } else {
                    (" ", theme.canvas())
                };
                let text = match self.panel {
                    Panel::Total => {
                        let row = &engine.rows[index];
                        format!("{:>10.2} ms  {}", row.total_ms, row.name)
                    }
                    Panel::Slow => {
                        let row = &engine.rows[index];
                        format!("{:>5} slow  {}", row.slow, row.name)
                    }
                    Panel::Findings => {
                        let finding = &engine.findings[index];
                        let estimate = if finding.estimated { "~" } else { "" };
                        format!("{estimate}{} us  {}", finding.impact_us, finding.subject)
                    }
                };
                Line::styled(format!("{mark} {text}"), style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}

fn row_details(row: &ProfileRow) -> Vec<Line<'_>> {
    let ms = |value: Option<f64>| {
        value.map_or_else(
            || "Unavailable".to_owned(),
            |value| format!("{value:.2} ms"),
        )
    };
    let tail = if row.tail_reliable {
        ""
    } else {
        " (low sample count)"
    };
    vec![
        Line::raw(row.name.as_str()),
        Line::raw(format!(
            "{} calls | {} slow | {} errors | {} cancelled",
            row.count, row.slow, row.errors, row.cancellations
        )),
        Line::raw(format!(
            "Total {:.2} ms | Exclusive {:.2} ms",
            row.total_ms, row.exclusive_ms
        )),
        Line::raw(format!(
            "Mean {} | Max {:.2} ms",
            ms(row.mean_ms),
            row.max_ms
        )),
        Line::raw(format!("P50 {}", ms(row.p50_ms))),
        Line::raw(format!("P95 {}{tail}", ms(row.p95_ms))),
        Line::raw(format!("P99 {}{tail}", ms(row.p99_ms))),
        Line::raw("Percentiles are histogram bucket upper bounds."),
    ]
}

fn finding_details(finding: &ProfileFinding) -> Vec<Line<'_>> {
    let estimate = if finding.estimated {
        "Estimated impact"
    } else {
        "Impact"
    };
    let mut lines = vec![
        Line::raw(finding.subject.as_str()),
        Line::raw(format!("{estimate}: {} us", finding.impact_us)),
        Line::raw(finding.evidence.as_str()),
    ];
    if let Some(hypothesis) = &finding.hypothesis {
        lines.push(Line::raw(format!("Hypothesis: {hypothesis}")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(view: &mut ProfileView, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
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
    fn timings_and_estimated_bottlenecks_are_browsable_at_both_widths() {
        let mut view = ProfileView::default();
        assert!(view.poll(|| Some(Ok(ProfileReport {
            scope: "global",
            since: "24h".to_owned(),
            engines: vec![ProfileEngine {
                name: "libsql".to_owned(),
                rows: vec![ProfileRow {
                    name: "db.fixture".to_owned(),
                    count: 2,
                    errors: 0,
                    cancellations: 0,
                    slow: 1,
                    total_ms: 20.0,
                    exclusive_ms: 10.0,
                    mean_ms: Some(10.0),
                    p50_ms: Some(9.0),
                    p95_ms: Some(19.0),
                    p99_ms: Some(19.0),
                    max_ms: 18.0,
                    tail_reliable: false,
                }],
                findings: vec![ProfileFinding {
                    subject: "db.fixture".to_owned(),
                    impact_us: 12,
                    estimated: true,
                    evidence: "Two recorded calls".to_owned(),
                    hypothesis: None,
                }],
            }],
        }))));
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(screen(&mut view, 36).contains("20.00 ms"));
        assert!(view.handle(key(KeyCode::Enter)));
        assert!(screen(&mut view, 36).contains("low sample count"));
        assert!(view.handle(key(KeyCode::Tab)));
        assert!(screen(&mut view, 80).contains("1 slow"));
        assert!(view.handle(key(KeyCode::Tab)));
        assert!(view.handle(key(KeyCode::Enter)));
        assert!(screen(&mut view, 36).contains("Estimated impact: 12 us"));
        assert!(screen(&mut view, 80).contains("Two recorded calls"));
    }
}
