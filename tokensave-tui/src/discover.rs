//! Browser for missed navigation opportunities in recorded Claude Code turns.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph, Wrap};

use crate::display::format_token_count;
use crate::theme::Theme;

mod constants {
    pub(super) const DETAIL_PANEL_WIDTH: u16 = 92;
}

pub(crate) const SHORTCUTS: &[&str] = &[
    "Tab  Switch opportunities and Bash exclusions",
    "Up / Down  Select a row or scroll its details",
    "Enter  Inspect the selected row",
    "Home / End  First or last row",
    "Esc  Return to the list",
    "T  Change the reporting window",
    "R  Reload recorded turns",
    "Run tokensave discover to import new sessions",
];

/// One native navigation tool and its suggested TokenSave queries.
pub struct DiscoverOpportunity {
    pub tool: &'static str,
    pub suggestion: &'static str,
    pub turns: u64,
    pub measured: u64,
    pub addressable: u64,
    pub recoverable: u64,
}

/// One reason for excluding classified Bash searches.
pub struct DiscoverExclusion {
    pub reason: &'static str,
    pub description: &'static str,
    pub turns: u64,
}

/// Navigation analysis and measurement coverage for one time window.
pub struct DiscoverReport {
    pub examined: u64,
    pub replaceable: u64,
    pub measured: u64,
    pub addressable: u64,
    pub recoverable: u64,
    pub recoverable_fraction: f64,
    pub opportunities: Vec<DiscoverOpportunity>,
    pub exclusions: Vec<DiscoverExclusion>,
}

pub(crate) struct DiscoverView {
    ranges: &'static [&'static str],
    range: usize,
    report: Option<Result<DiscoverReport, String>>,
    exclusions: bool,
    selected: usize,
    detail_scroll: Option<u16>,
}

impl DiscoverView {
    pub(crate) fn new(ranges: &'static [&'static str], initial: &'static str) -> Self {
        Self {
            ranges,
            range: ranges
                .iter()
                .position(|&range| range == initial)
                .unwrap_or_default(),
            report: None,
            exclusions: false,
            selected: 0,
            detail_scroll: None,
        }
    }

    fn range(&self) -> &'static str {
        self.ranges.get(self.range).copied().unwrap_or_default()
    }

    pub(crate) fn poll(
        &mut self,
        load: impl FnOnce(&'static str) -> Option<Result<DiscoverReport, String>>,
    ) -> bool {
        if self.report.is_some() {
            return false;
        }
        let Some(report) = load(self.range()) else {
            return false;
        };
        self.report = Some(report);
        true
    }

    fn row_count(&self) -> usize {
        match &self.report {
            Some(Ok(report)) if self.exclusions => report.exclusions.len(),
            Some(Ok(report)) => report.opportunities.len(),
            _ => 0,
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
            KeyCode::Char('t' | 'T') if self.report.is_some() && self.ranges.len() > 1 => {
                self.range = (self.range + 1) % self.ranges.len();
                self.reload();
            }
            KeyCode::Char('r' | 'R') if self.report.is_some() => self.reload(),
            KeyCode::Tab | KeyCode::BackTab => {
                self.exclusions = !self.exclusions;
                self.selected = 0;
                self.detail_scroll = None;
            }
            KeyCode::Enter if self.row_count() > 0 => self.detail_scroll = Some(0),
            KeyCode::Esc if self.detail_scroll.is_some() => self.detail_scroll = None,
            KeyCode::Up if self.detail_scroll.is_some() => {
                self.detail_scroll = self.detail_scroll.map(|offset| offset.saturating_sub(1));
            }
            KeyCode::Down if self.detail_scroll.is_some() => {
                self.detail_scroll = self.detail_scroll.map(|offset| offset.saturating_add(1));
            }
            KeyCode::Home if self.detail_scroll.is_some() => self.detail_scroll = Some(0),
            KeyCode::End if self.detail_scroll.is_some() => self.detail_scroll = Some(u16::MAX),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.row_count().saturating_sub(1),
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.row_count().saturating_sub(1))
            }
            _ => return false,
        }
        true
    }

    fn reload(&mut self) {
        self.report = None;
        self.selected = 0;
        self.detail_scroll = None;
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [title, body, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 2)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 3)),
        ])
        .areas(area);
        let heading = format!("Claude Code navigation | {}", self.range());
        frame.render_widget(Paragraph::new(heading).style(theme.accent()), title);
        let report = match &self.report {
            None => {
                frame.render_widget(Paragraph::new("Loading recorded turns..."), body);
                return;
            }
            Some(Err(error)) => {
                frame.render_widget(
                    Paragraph::new(error.as_str())
                        .style(theme.error())
                        .wrap(Wrap { trim: true }),
                    body,
                );
                frame.render_widget(Paragraph::new("T Range  R Retry"), footer);
                return;
            }
            Some(Ok(report)) => report,
        };

        frame.render_widget(
            Paragraph::new(if self.detail_scroll.is_some() {
                "Up/Down Scroll  Esc Back"
            } else {
                "Tab Panel  T Range  Enter  R Reload"
            }),
            footer,
        );

        let coverage = format!(
            "{} examined | {} replaceable | {}/{} measured",
            report.examined, report.replaceable, report.measured, report.replaceable,
        );
        let estimate = if report.replaceable == 0 {
            "Nothing to estimate: no replaceable turns".to_owned()
        } else {
            token_summary(report.measured, report.addressable, report.recoverable)
        };
        let summary = vec![Line::raw(coverage), Line::raw(estimate)];
        let summary = Paragraph::new(summary).wrap(Wrap { trim: true });
        let height = u16::try_from(summary.line_count(body.width)).unwrap_or(u16::MAX);
        let available = body.height.saturating_sub(2);
        if height > available {
            // Keep the totals on screen when the summary has no room.
            let totals = Paragraph::new(self.compact_totals(report, title.width))
                .style(theme.canvas().patch(theme.accent()));
            frame.render_widget(Clear, title);
            frame.render_widget(totals, title);
        }
        let [summary_area, content] = Layout::vertical([
            Constraint::Length(if height > available { 0 } else { height }),
            Constraint::Min(0),
        ])
        .areas(body);
        frame.render_widget(summary, summary_area);

        let wide = area.width >= constants::DETAIL_PANEL_WIDTH;
        let (list, detail) = if wide {
            let [list, detail] =
                Layout::horizontal([Constraint::Percentage(53), Constraint::Min(0)])
                    .spacing(2)
                    .areas(content);
            (Some(list), detail)
        } else if self.detail_scroll.is_some() {
            (None, content)
        } else {
            (Some(content), Rect::default())
        };

        if let Some(list) = list {
            self.render_rows(frame, list, report, theme, wide);
        }
        if detail.width > 0 {
            self.detail_scroll = render_detail(
                frame,
                detail,
                report,
                theme,
                self.exclusions,
                self.selected,
                self.detail_scroll,
            );
        }
    }

    /// Range, coverage, and estimate in one line. Picks the longest form that
    /// fits, because a clipped number or unit still looks valid.
    fn compact_totals(&self, report: &DiscoverReport, width: u16) -> String {
        let range = self.range();
        if report.replaceable == 0 {
            return format!("{range}: none replaceable");
        }
        if report.measured == 0 {
            return format!("{range}: no sizes");
        }
        let estimate = format!("~{} est.", format_token_count(report.recoverable));
        let measured = format_token_count(report.measured);
        let replaceable = format_token_count(report.replaceable);
        let percent = report.measured.saturating_mul(100) / report.replaceable.max(1);
        [
            format!("{range} | {measured}/{replaceable} measured | {estimate}"),
            format!("{range} {measured}/{replaceable} sized {estimate}"),
            format!("{range} {percent}% sized {estimate}"),
            estimate,
        ]
        .into_iter()
        .find(|line| line.len() <= usize::from(width))
        .unwrap_or_else(|| "Too narrow".to_owned())
    }

    fn render_rows(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        report: &DiscoverReport,
        theme: Theme,
        wide: bool,
    ) {
        let [heading, rows] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        let heading_text = match (self.exclusions, wide) {
            (true, _) => "[Bash exclusions]  Opportunities",
            (false, true) => "  [Opportunities]     Turns         Est. tokens",
            (false, false) => "[Opportunities]  Bash exclusions",
        };
        frame.render_widget(Paragraph::new(heading_text).style(theme.accent()), heading);
        let count = self.row_count();
        if count == 0 {
            let message = if self.exclusions {
                "No recorded Bash exclusions in this window."
            } else if report.examined == 0 {
                "No recorded Claude Code turns in this window. Press T for another window, or run tokensave discover to import local sessions."
            } else {
                "No replaceable navigation turns in this window."
            };
            frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), rows);
            return;
        }

        let visible = usize::from(rows.height);
        let first = self.selected.saturating_sub(visible.saturating_sub(1));
        let lines: Vec<_> = (first..count)
            .take(visible)
            .map(|index| {
                let selected = index == self.selected;
                let marker = if selected { ">" } else { " " };
                let text = if self.exclusions {
                    let exclusion = &report.exclusions[index];
                    format!(
                        "{marker} {:>5}  {}",
                        exclusion.turns,
                        exclusion.reason.replace('_', " ")
                    )
                } else {
                    let row = &report.opportunities[index];
                    if wide {
                        let estimate = if row.measured == 0 {
                            "-".into()
                        } else {
                            row.recoverable.to_string()
                        };
                        format!(
                            "{marker} {:<16} {:>8} {:>19}",
                            row.tool, row.turns, estimate
                        )
                    } else {
                        format!("{marker} {}  {} turns", row.tool, row.turns)
                    }
                };
                if selected && self.detail_scroll.is_none() {
                    Line::styled(text, theme.selected())
                } else {
                    Line::raw(text)
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), rows);
    }
}

fn token_summary(measured: u64, addressable: u64, recoverable: u64) -> String {
    if measured == 0 {
        "Tool-result sizes unavailable".into()
    } else {
        format!("{addressable} addressable | {recoverable} est. recoverable input tokens")
    }
}

fn render_detail(
    frame: &mut Frame<'_>,
    area: Rect,
    report: &DiscoverReport,
    theme: Theme,
    exclusions: bool,
    selected: usize,
    scroll: Option<u16>,
) -> Option<u16> {
    let (title, text) = if exclusions {
        let row = report.exclusions.get(selected)?;
        (
            row.reason.replace('_', " "),
            format!(
                "{} recorded turns\n\n{}\n\nA turn may contribute to more than one exclusion reason.",
                row.turns, row.description
            ),
        )
    } else {
        let row = report.opportunities.get(selected)?;
        (
            row.tool.into(),
            format!(
                "TokenSave queries: {}\n\n{}/{} turns with recorded tool-result sizes\n{}\n\nEstimate uses {:.0}% of measured tool-result tokens.",
                row.suggestion,
                row.measured,
                row.turns,
                token_summary(row.measured, row.addressable, row.recoverable),
                report.recoverable_fraction * 100.0,
            ),
        )
    };
    let [heading, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    let marker = if scroll.is_some() { "> " } else { "" };
    frame.render_widget(
        Paragraph::new(format!("{marker}{title}")).style(theme.accent()),
        heading,
    );
    let detail = Paragraph::new(text).wrap(Wrap { trim: true });
    let maximum = detail
        .line_count(body.width)
        .saturating_sub(usize::from(body.height));
    let scroll = scroll.map(|offset| offset.min(u16::try_from(maximum).unwrap_or(u16::MAX)));
    frame.render_widget(detail.scroll((scroll.unwrap_or(0), 0)), body);
    scroll
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    const RANGES: &[&str] = &["7d", "30d"];

    fn sample() -> DiscoverReport {
        DiscoverReport {
            examined: 12,
            replaceable: 5,
            measured: 3,
            addressable: 1200,
            recoverable: 600,
            recoverable_fraction: 0.5,
            opportunities: vec![
                DiscoverOpportunity {
                    tool: "Grep",
                    suggestion: "search / callers",
                    turns: 3,
                    measured: 3,
                    addressable: 1200,
                    recoverable: 600,
                },
                DiscoverOpportunity {
                    tool: "Read",
                    suggestion: "outline / read / node",
                    turns: 2,
                    measured: 0,
                    addressable: 0,
                    recoverable: 0,
                },
            ],
            exclusions: vec![DiscoverExclusion {
                reason: "mixed_with_other_tools",
                description: "same turn also used non-navigation tools",
                turns: 1,
            }],
        }
    }

    fn key(view: &mut DiscoverView, code: KeyCode) {
        assert!(view.handle(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn draw(view: &mut DiscoverView, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
            .unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn compact_totals_keep_the_canvas_and_home_and_end_move() {
        let mut view = DiscoverView::new(RANGES, "30d");
        view.poll(|_| Some(Ok(sample())));
        let theme = Theme::TrueColor;
        let mut terminal = Terminal::new(TestBackend::new(36, 5)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), theme))
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(Some(buffer[(0, 0)].bg), theme.canvas().bg);
        assert_eq!(Some(buffer[(35, 0)].bg), theme.canvas().bg);

        key(&mut view, KeyCode::End);
        assert_eq!(view.selected, 1);
        key(&mut view, KeyCode::Home);
        assert_eq!(view.selected, 0);
        key(&mut view, KeyCode::Enter);
        key(&mut view, KeyCode::End);
        draw(&mut view, 36);
        assert!(view.detail_scroll.is_some_and(|offset| offset < 100));
        key(&mut view, KeyCode::Home);
        assert_eq!(view.detail_scroll, Some(0));
    }

    #[test]
    fn wide_and_narrow_views_keep_coverage_visible_and_show_selected_details() {
        let mut view = DiscoverView::new(RANGES, "30d");
        assert!(view.poll(|range| {
            assert_eq!(range, "30d");
            Some(Ok(sample()))
        }));
        let wide = draw(&mut view, 120);
        assert!(wide.contains("3/5 measured"));
        assert!(wide.contains("600 est. recoverable input tokens"));
        assert!(wide.contains("> Grep"));
        assert!(wide.contains("TokenSave queries: search / callers"));
        key(&mut view, KeyCode::Down);

        let narrow = draw(&mut view, 40);
        assert!(narrow.contains("> Read"));
        assert!(!narrow.contains("outline / read / node"));
        key(&mut view, KeyCode::Enter);
        let narrow = draw(&mut view, 40);
        assert!(narrow.contains("outline / read / node"));
        assert!(narrow.contains("Tool-result sizes unavailable"));
        key(&mut view, KeyCode::Esc);
        assert!(draw(&mut view, 40).contains("> Read"));

        key(&mut view, KeyCode::Tab);
        assert!(draw(&mut view, 120).contains("same turn also used non-navigation tools"));
        key(&mut view, KeyCode::Char('t'));
        assert!(view.poll(|range| {
            assert_eq!(range, "7d");
            Some(Err("Unable to load report".into()))
        }));
        assert!(draw(&mut view, 40).contains("Unable to load report"));
        key(&mut view, KeyCode::Char('r'));
        assert!(draw(&mut view, 40).contains("Loading recorded turns"));
    }

    #[test]
    fn empty_reports_distinguish_missing_turns_and_missing_opportunities() {
        let mut view = DiscoverView::new(RANGES, "7d");
        let empty = |examined| DiscoverReport {
            examined,
            replaceable: 0,
            measured: 0,
            addressable: 0,
            recoverable: 0,
            recoverable_fraction: 0.5,
            opportunities: Vec::new(),
            exclusions: Vec::new(),
        };
        assert!(view.poll(|_| Some(Ok(empty(0)))));
        assert!(draw(&mut view, 40).contains("No recorded Claude Code turns"));
        key(&mut view, KeyCode::Char('r'));
        assert!(view.poll(|_| Some(Ok(empty(4)))));
        let none = draw(&mut view, 120);
        assert!(none.contains("No replaceable navigation turns"), "{none}");
        assert!(none.contains("Nothing to estimate"), "{none}");
        assert!(!none.contains("unavailable"), "{none}");
        assert_eq!(view.compact_totals(&empty(4), 36), "7d: none replaceable");
    }
}
