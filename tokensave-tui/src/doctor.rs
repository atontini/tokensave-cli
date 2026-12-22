//! Read-only installation diagnostics supplied by the CLI.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, List, ListState, Paragraph, Wrap};

use crate::theme::Theme;

mod constants {
    pub(super) const SIDE_BY_SIDE_WIDTH: u16 = 76;
    pub(super) const GROUPS_WIDTH: u16 = 31;
}

/// Outcome of an individual diagnostic.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Passed,
    Warning,
    Failed,
    Info,
    Skipped,
}

impl CheckStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Passed => "Pass",
            Self::Warning => "Warn",
            Self::Failed => "Fail",
            Self::Info => "Info",
            Self::Skipped => "Skip",
        }
    }

    fn style(self, theme: Theme) -> Style {
        match self {
            Self::Passed => theme.success(),
            Self::Warning => theme.warning(),
            Self::Failed => theme.error(),
            Self::Info | Self::Skipped => Style::default(),
        }
    }
}

/// A diagnostic message, including any suggested command.
pub struct DoctorCheck {
    pub status: CheckStatus,
    pub message: String,
}

/// Diagnostics for one area of the installation.
pub struct DoctorSection {
    pub title: String,
    pub checks: Vec<DoctorCheck>,
}

impl DoctorSection {
    fn status(&self) -> CheckStatus {
        [
            CheckStatus::Failed,
            CheckStatus::Warning,
            CheckStatus::Passed,
            CheckStatus::Skipped,
        ]
        .into_iter()
        .find(|status| self.checks.iter().any(|check| check.status == *status))
        .unwrap_or(CheckStatus::Info)
    }
}

#[derive(Default)]
pub(crate) struct DoctorView {
    snapshot: Option<Result<Vec<DoctorSection>, String>>,
    groups: ListState,
    details_focused: bool,
    detail_offset: u16,
}

impl DoctorView {
    pub(crate) fn poll(
        &mut self,
        load: &mut impl FnMut() -> Option<Result<Vec<DoctorSection>, String>>,
    ) -> bool {
        if self.snapshot.is_some() {
            return false;
        }
        let Some(snapshot) = load() else { return false };
        if snapshot.as_ref().is_ok_and(|sections| !sections.is_empty()) {
            self.groups.select_first();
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
        if matches!(key.code, KeyCode::Char('r' | 'R')) && self.snapshot.is_some() {
            *self = Self::default();
            return true;
        }
        let Some(Ok(sections)) = &self.snapshot else {
            return false;
        };
        let Some(selected) = self.groups.selected() else {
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
                KeyCode::Home => self.detail_offset = 0,
                KeyCode::End => self.detail_offset = u16::MAX,
                _ => return false,
            }
        } else {
            match key.code {
                KeyCode::Enter => self.details_focused = true,
                KeyCode::Up => self.groups.select(Some(selected.saturating_sub(1))),
                KeyCode::Down => self
                    .groups
                    .select(Some((selected + 1).min(sections.len() - 1))),
                KeyCode::Home => self.groups.select_first(),
                KeyCode::End => self.groups.select(Some(sections.len() - 1)),
                _ => return false,
            }
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        if area.is_empty() {
            return;
        }
        let sections = match &self.snapshot {
            Some(Ok(sections)) if !sections.is_empty() => sections,
            Some(Ok(_)) => {
                frame.render_widget(Paragraph::new("No diagnostics available. R Reload"), area);
                return;
            }
            Some(Err(error)) => {
                let message = format!("{error}\nR Retry");
                frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), area);
                return;
            }
            None => {
                frame.render_widget(Paragraph::new("Running read-only diagnostics..."), area);
                return;
            }
        };

        let summary_height = if area.height >= 7 {
            2
        } else if area.height >= 5 {
            1
        } else {
            0
        };
        let keys_height = u16::from(area.height >= 4);
        let [summary, body, keys] = Layout::vertical([
            Constraint::Length(summary_height),
            Constraint::Min(0),
            Constraint::Length(keys_height),
        ])
        .areas(area);
        if summary_height > 0 {
            render_summary(frame, summary, theme, sections);
        }

        if keys_height > 0 {
            let shortcuts = if self.details_focused {
                "Arrows Scroll Esc Back R Reload"
            } else {
                "Arrows Select Enter Open R Reload"
            };
            frame.render_widget(Paragraph::new(shortcuts), keys);
        }

        let show_panel_title = body.height >= 4;
        let (groups, detail) = if body.width >= constants::SIDE_BY_SIDE_WIDTH {
            let [groups, detail] = Layout::horizontal([
                Constraint::Length(constants::GROUPS_WIDTH),
                Constraint::Min(0),
            ])
            .areas(body);
            (Some(groups), Some(detail))
        } else if self.details_focused {
            (None, Some(body))
        } else {
            (Some(body), None)
        };

        if let Some(groups) = groups {
            let items = sections.iter().map(|section| {
                let status = section.status();
                Line::from(vec![
                    Span::styled(format!("{:<4} ", status.label()), status.style(theme)),
                    Span::raw(section.title.as_str()),
                ])
            });
            let mut list = List::new(items)
                .highlight_symbol(if self.details_focused { "  " } else { "> " })
                .highlight_style(theme.selected());
            if show_panel_title {
                list = list
                    .block(Block::new().title(Line::styled("Diagnostic groups", theme.accent())));
            }
            frame.render_stateful_widget(list, groups, &mut self.groups);
        }

        if let Some(detail) = detail
            && let Some(section) = self.groups.selected().and_then(|index| sections.get(index))
        {
            let paragraph = details(section, theme, self.details_focused, show_panel_title);
            let max_offset = paragraph
                .line_count(detail.width)
                .saturating_sub(usize::from(detail.height));
            self.detail_offset = self
                .detail_offset
                .min(u16::try_from(max_offset).unwrap_or(u16::MAX));
            frame.render_widget(paragraph.scroll((self.detail_offset, 0)), detail);
        }
    }
}

fn render_summary(frame: &mut Frame<'_>, area: Rect, theme: Theme, sections: &[DoctorSection]) {
    let (mut passed, mut warnings, mut failed) = (0, 0, 0);
    for check in sections.iter().flat_map(|section| &section.checks) {
        match check.status {
            CheckStatus::Passed => passed += 1,
            CheckStatus::Warning => warnings += 1,
            CheckStatus::Failed => failed += 1,
            CheckStatus::Info | CheckStatus::Skipped => {}
        }
    }
    let counts = Line::from(vec![
        Span::styled(format!("{passed} passed"), theme.success()),
        Span::raw("  "),
        Span::styled(format!("{warnings} warnings"), theme.warning()),
        Span::raw("  "),
        Span::styled(format!("{failed} failed"), theme.error()),
    ]);
    let summary = if area.height >= 2 {
        vec![
            Line::styled("Installation health (read-only)", theme.accent()),
            counts,
        ]
    } else {
        vec![counts]
    };
    frame.render_widget(Paragraph::new(summary), area);
}

fn details(
    section: &DoctorSection,
    theme: Theme,
    focused: bool,
    show_title: bool,
) -> Paragraph<'_> {
    let mut lines = Vec::new();
    for check in &section.checks {
        let message = check
            .message
            .replace(|c: char| c.is_control() && c != '\n', " ");
        let mut message = Text::from(message);
        if let Some(first) = message.lines.first_mut() {
            first.spans.insert(
                0,
                Span::styled(
                    format!("{}  ", check.status.label()),
                    check.status.style(theme),
                ),
            );
        }
        lines.extend(message.lines);
    }
    let mut paragraph = Paragraph::new(lines).wrap(Wrap { trim: true });
    if show_title {
        let title = if focused {
            Line::styled(format!("> {}", section.title), theme.accent())
        } else {
            Line::styled(section.title.as_str(), theme.accent())
        };
        paragraph = paragraph.block(Block::new().title(title));
    }
    paragraph
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn draw(view: &mut DoctorView, width: u16, height: u16) -> String {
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
    fn diagnostics_are_browsable_at_narrow_and_wide_sizes() {
        let mut view = DoctorView::default();
        let mut report = Some(Ok(vec![
            DoctorSection {
                title: "Current project".into(),
                checks: vec![DoctorCheck {
                    status: CheckStatus::Passed,
                    message: "Index found".into(),
                }],
            },
            DoctorSection {
                title: "Agent integrations".into(),
                checks: vec![DoctorCheck {
                    status: CheckStatus::Warning,
                    message: format!(
                        "Agent settings need attention.\n{}Run tokensave install",
                        "Configuration detail\n".repeat(12)
                    ),
                }],
            },
        ]));
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(view.poll(&mut || report.take()));
        assert!(draw(&mut view, 96, 20).contains("Index found"));
        let narrow = draw(&mut view, 36, 10);
        assert!(narrow.contains("> Pass Current project"));
        assert!(narrow.contains("Warn Agent integrations"));
        assert!(!narrow.contains("Index found"));
        assert!(view.handle(key(KeyCode::Down)));
        assert!(view.handle(key(KeyCode::Enter)));
        let details = draw(&mut view, 36, 10);
        assert!(details.contains("> Agent integrations"));
        assert!(details.contains("Agent settings need attention."));
        assert!(view.handle(key(KeyCode::End)));
        assert!(draw(&mut view, 36, 10).contains("Run tokensave install"));
        assert!(view.handle(key(KeyCode::Esc)));
        assert!(draw(&mut view, 36, 10).contains("> Warn Agent integrations"));
    }

    #[test]
    fn loading_errors_and_reload_are_visible() {
        let mut view = DoctorView::default();
        assert!(draw(&mut view, 36, 10).contains("Running read-only diagnostics..."));
        assert!(view.poll(&mut || Some(Err("Diagnostic task failed".into()))));
        assert!(draw(&mut view, 36, 10).contains("R Retry"));
        assert!(view.handle(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)));
        assert!(view.poll(&mut || Some(Ok(Vec::new()))));
        assert!(draw(&mut view, 36, 10).contains("No diagnostics available. R Reload"));
    }
}
