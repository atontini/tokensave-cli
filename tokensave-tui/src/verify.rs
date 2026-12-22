//! Read-only verification results and per-finding details.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

/// One diagnostic returned by the verifier.
pub struct VerifyFinding {
    pub code: String,
    pub severity: String,
    pub entity: String,
    pub action: String,
    pub repair_status: String,
}

/// A bounded verification result, including incomplete checks.
pub struct VerifyReport {
    pub root: String,
    pub completed: bool,
    pub checked_files: u64,
    pub findings: u64,
    pub omitted: u64,
    pub diagnostics: Vec<VerifyFinding>,
}

pub(crate) struct VerifyView {
    deep: bool,
    cancelled: bool,
    report: Option<Result<VerifyReport, String>>,
    selected: usize,
    detail_offset: Option<u16>,
}

impl VerifyView {
    pub(crate) fn new(deep: bool) -> Self {
        Self {
            deep,
            cancelled: false,
            report: None,
            selected: 0,
            detail_offset: None,
        }
    }

    pub(crate) fn poll(
        &mut self,
        mut load: impl FnMut(bool) -> Option<Result<VerifyReport, String>>,
    ) -> bool {
        if self.report.is_some() || self.cancelled {
            return false;
        }
        let Some(report) = load(self.deep) else {
            return false;
        };
        self.report = Some(report);
        true
    }

    /// Stop waiting for a running check. The host must then drop the check.
    pub(crate) fn cancel(&mut self, key: KeyEvent) -> bool {
        if self.report.is_some() || self.cancelled || key.code != KeyCode::Esc {
            return false;
        }
        self.cancelled = true;
        true
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || (self.report.is_none() && !self.cancelled)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('r' | 'R') => {
                *self = Self::new(self.deep);
                return true;
            }
            KeyCode::Char('d' | 'D') => {
                *self = Self::new(!self.deep);
                return true;
            }
            _ => {}
        }
        let Some(Ok(report)) = &self.report else {
            return false;
        };
        if let Some(offset) = &mut self.detail_offset {
            match key.code {
                KeyCode::Esc => self.detail_offset = None,
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                _ => return false,
            }
        } else {
            let Some(last) = report.diagnostics.len().checked_sub(1) else {
                return false;
            };
            match key.code {
                KeyCode::Up => self.selected = self.selected.saturating_sub(1),
                KeyCode::Down => self.selected = (self.selected + 1).min(last),
                KeyCode::Home => self.selected = 0,
                KeyCode::End => self.selected = last,
                KeyCode::Enter => self.detail_offset = Some(0),
                _ => return false,
            }
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let mode = if self.deep { "Deep" } else { "Quick" };
        let [summary, location, content, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 2)),
            Constraint::Length(u16::from(area.height > 4)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let report = match &self.report {
            None => {
                let (state, controls) = if self.cancelled {
                    ("cancelled.", "R Retry  D Change depth")
                } else {
                    ("running...", "Esc Cancel")
                };
                frame.render_widget(Paragraph::new(format!("{mode} check {state}")), content);
                frame.render_widget(Paragraph::new(controls), footer);
                return;
            }
            Some(Err(error)) => {
                frame.render_widget(
                    Paragraph::new(Line::styled("Verification unavailable", theme.warning())),
                    summary,
                );
                frame.render_widget(
                    Paragraph::new(error.as_str()).wrap(Wrap { trim: true }),
                    content,
                );
                frame.render_widget(Paragraph::new("R Retry  D Change depth"), footer);
                return;
            }
            Some(Ok(report)) => report,
        };
        let (status, style) = if report.completed {
            ("Complete", theme.accent())
        } else {
            ("Incomplete", theme.warning())
        };
        let summary_line = format!(
            "{status} | {} findings | {} files",
            report.findings, report.checked_files
        );
        frame.render_widget(Paragraph::new(Line::styled(summary_line, style)), summary);
        let mode_line = format!("{mode} | {} omitted | {}", report.omitted, report.root);
        frame.render_widget(Paragraph::new(mode_line), location);

        if let Some(offset) = &mut self.detail_offset
            && let Some(finding) = report.diagnostics.get(self.selected)
            && content.width > 0
        {
            let details = Paragraph::new(vec![
                Line::styled(
                    format!("{} [{}]", finding.code, finding.severity),
                    theme.accent(),
                ),
                Line::raw(finding.entity.as_str()),
                Line::raw(format!("Action: {}", finding.action)),
                Line::raw(format!("Repair: {}", finding.repair_status)),
            ])
            .wrap(Wrap { trim: false });
            let last = details
                .line_count(content.width)
                .saturating_sub(usize::from(content.height));
            *offset = (*offset).min(u16::try_from(last).unwrap_or(u16::MAX));
            frame.render_widget(details.scroll((*offset, 0)), content);
            frame.render_widget(Paragraph::new("Up/Down  Esc Back"), footer);
            return;
        }
        if report.diagnostics.is_empty() {
            frame.render_widget(Paragraph::new("No findings to display."), content);
            frame.render_widget(Paragraph::new("D Depth  R Rerun"), footer);
            return;
        }
        let height = usize::from(content.height);
        let first = self.selected.saturating_sub(height.saturating_sub(1));
        let lines: Vec<_> = report
            .diagnostics
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(index, finding)| {
                let (mark, style) = if index == self.selected {
                    (">", theme.selected())
                } else {
                    (" ", theme.canvas())
                };
                Line::styled(
                    format!(
                        "{mark} [{}] {}  {}",
                        finding.severity, finding.code, finding.entity
                    ),
                    style,
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), content);
        frame.render_widget(Paragraph::new("Enter Details  D Depth  R Rerun"), footer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render(view: &mut VerifyView, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 10)).unwrap();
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
    fn partial_checks_show_findings_and_switch_depth_explicitly() {
        let mut view = VerifyView::new(false);
        assert!(render(&mut view, 36).contains("Quick check running"));
        assert!(view.poll(|deep| {
            assert!(!deep);
            Some(Ok(VerifyReport {
                root: "fixture".to_owned(),
                completed: false,
                checked_files: 0,
                findings: 2,
                omitted: 1,
                diagnostics: vec![VerifyFinding {
                    code: "DATABASE_MISSING".to_owned(),
                    severity: "error".to_owned(),
                    entity: "fixture.db".to_owned(),
                    action: "Restore from backup.".to_owned(),
                    repair_status: "not_attempted".to_owned(),
                }],
            }))
        }));
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(view.handle(key(KeyCode::Enter)));
        for width in [36, 90] {
            let details = render(&mut view, width);
            assert!(details.contains("Incomplete"));
            assert!(details.contains("1 omitted"));
            assert!(details.contains("Restore from backup."));
        }
        assert!(view.handle(key(KeyCode::Esc)));
        assert!(view.handle(key(KeyCode::Char('d'))));
        assert!(view.poll(|deep| {
            assert!(deep);
            Some(Err("fixture could not start".to_owned()))
        }));
        assert!(render(&mut view, 36).contains("fixture could not start"));
        assert!(view.handle(key(KeyCode::Char('r'))));
        assert!(render(&mut view, 36).contains("Deep check running"));
    }

    #[test]
    fn a_cancelled_check_stays_stopped_until_a_new_one_starts() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut view = VerifyView::new(true);
        assert!(!view.poll(|_| None));
        assert!(!view.handle(key(KeyCode::Char('r'))));
        assert!(render(&mut view, 36).contains("Esc Cancel"));

        assert!(view.cancel(key(KeyCode::Esc)));
        assert!(render(&mut view, 36).contains("Deep check cancelled"));
        assert!(!view.poll(|_| panic!("a cancelled check must not restart by itself")));
        assert!(!view.cancel(key(KeyCode::Esc)));

        assert!(view.handle(key(KeyCode::Char('d'))));
        assert!(view.poll(|deep| {
            assert!(!deep);
            Some(Err("finished".to_owned()))
        }));
        assert!(!view.cancel(key(KeyCode::Esc)));
    }
}
