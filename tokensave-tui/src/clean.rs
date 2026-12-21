//! Preview, selection, and confirmation for stale project registrations.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

/// Eligible registrations for the chosen project or the machine-wide scope.
pub struct CleanPreview {
    pub project: Option<String>,
    pub eligible: Vec<String>,
    pub dry_run: bool,
}

/// Removal counts after the host rechecked the confirmed registrations.
pub struct CleanOutcome {
    pub removed: usize,
    pub skipped: usize,
}

/// A pending cleanup operation for the host to poll.
pub enum CleanRequest<'a> {
    Preview,
    Apply(&'a [String]),
}

/// The completed result of a cleanup request.
pub enum CleanUpdate {
    Preview(CleanPreview),
    Applied(CleanOutcome),
}

#[derive(Default)]
enum Step {
    #[default]
    Loading,
    Browsing,
    Confirming(u16),
    Applying(Vec<String>),
}

#[derive(Default)]
pub(crate) struct CleanView {
    step: Step,
    preview: Option<CleanPreview>,
    selected: Vec<bool>,
    cursor: usize,
    outcome: Option<CleanOutcome>,
    error: Option<String>,
}

impl CleanView {
    pub(crate) fn is_modal(&self) -> bool {
        matches!(&self.step, Step::Confirming(_) | Step::Applying(_))
    }

    pub(crate) fn is_applying(&self) -> bool {
        matches!(&self.step, Step::Applying(_))
    }

    pub(crate) fn poll(
        &mut self,
        mut load: impl FnMut(CleanRequest<'_>) -> Option<Result<CleanUpdate, String>>,
    ) -> bool {
        let request = match &self.step {
            Step::Loading => CleanRequest::Preview,
            Step::Applying(paths) => CleanRequest::Apply(paths),
            _ => return false,
        };
        let Some(result) = load(request) else {
            return false;
        };
        match result {
            Ok(CleanUpdate::Preview(preview)) => {
                self.selected = vec![false; preview.eligible.len()];
                self.cursor = 0;
                self.preview = Some(preview);
                self.step = Step::Browsing;
            }
            Ok(CleanUpdate::Applied(result)) => {
                self.outcome = Some(result);
                self.preview = None;
                self.step = Step::Loading;
            }
            Err(error) => {
                self.error = Some(error);
                self.preview = None;
                self.step = Step::Browsing;
            }
        }
        true
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        if let Step::Confirming(offset) = &mut self.step {
            match key.code {
                KeyCode::Esc | KeyCode::Char('n' | 'N') => self.step = Step::Browsing,
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                KeyCode::Char('y' | 'Y') if key.kind == KeyEventKind::Press => {
                    self.step = Step::Applying(self.chosen().map(str::to_owned).collect());
                }
                _ => return false,
            }
            return true;
        }
        if !matches!(&self.step, Step::Browsing) {
            return false;
        }
        if matches!(key.code, KeyCode::Char('r' | 'R')) {
            *self = Self::default();
            return true;
        }
        let Some(preview) = &self.preview else {
            return false;
        };
        match key.code {
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => {
                self.cursor = (self.cursor + 1).min(preview.eligible.len().saturating_sub(1))
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = preview.eligible.len().saturating_sub(1),
            KeyCode::Char(' ') if !preview.dry_run && key.kind == KeyEventKind::Press => {
                if let Some(selected) = self.selected.get_mut(self.cursor) {
                    *selected = !*selected;
                }
            }
            KeyCode::Enter if !preview.dry_run && self.selected.contains(&true) => {
                self.step = Step::Confirming(0);
            }
            _ => return false,
        }
        true
    }

    fn chosen(&self) -> impl Iterator<Item = &str> {
        self.preview
            .iter()
            .flat_map(|preview| preview.eligible.iter())
            .zip(&self.selected)
            .filter_map(|(path, selected)| selected.then_some(path.as_str()))
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let summary_height = u16::from(area.height > 2);
        let [status, body, footer] = Layout::vertical([
            Constraint::Length(summary_height),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);

        if self.is_applying() {
            frame.render_widget(Paragraph::new("Removing selected registrations..."), body);
            return;
        }
        if let Some(error) = &self.error {
            frame.render_widget(Paragraph::new("R Retry"), footer);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::styled("Cleanup unavailable", theme.warning()),
                    Line::raw(error),
                ])
                .wrap(Wrap { trim: true }),
                body,
            );
            return;
        }
        let Some(preview) = &self.preview else {
            frame.render_widget(Paragraph::new("Checking registration eligibility..."), body);
            return;
        };
        if let Step::Confirming(offset) = self.step {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "Remove the listed registrations?",
                    theme.warning(),
                )),
                status,
            );
            frame.render_widget(Paragraph::new("Y Remove  Esc Cancel  Up/Down"), footer);
            let list = Paragraph::new(self.chosen().map(Line::raw).collect::<Vec<_>>())
                .wrap(Wrap { trim: false });
            let last = list
                .line_count(body.width)
                .saturating_sub(usize::from(body.height));
            let offset = offset.min(u16::try_from(last).unwrap_or(u16::MAX));
            frame.render_widget(list.scroll((offset, 0)), body);
            self.step = Step::Confirming(offset);
            return;
        }

        let summary = self.outcome.as_ref().map_or_else(
            || {
                let scope = if preview.project.is_some() {
                    "Project"
                } else {
                    "Global"
                };
                let selected = self.chosen().count();
                if preview.dry_run {
                    format!("{scope} | Dry run | {} eligible", preview.eligible.len())
                } else {
                    format!(
                        "{scope} | {} eligible | {selected} selected",
                        preview.eligible.len()
                    )
                }
            },
            |result| format!("Removed {} | Skipped {}", result.removed, result.skipped),
        );
        frame.render_widget(Paragraph::new(summary), status);
        if preview.eligible.is_empty() {
            frame.render_widget(Paragraph::new("No stale project registrations."), body);
            frame.render_widget(Paragraph::new("R Reload"), footer);
            return;
        }

        let height = usize::from(body.height);
        let first = self.cursor.saturating_sub(height.saturating_sub(1));
        let lines: Vec<_> = preview
            .eligible
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(index, path)| {
                let (cursor, style) = if index == self.cursor {
                    (">", theme.selected())
                } else {
                    (" ", theme.canvas())
                };
                let checkmark = if self.selected[index] { "[x]" } else { "[ ]" };
                Line::styled(format!("{cursor} {checkmark} {path}"), style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        let controls = if preview.dry_run {
            "Up/Down  R Reload"
        } else {
            "Space Mark  Enter Review  R Reload"
        };
        frame.render_widget(Paragraph::new(controls), footer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn preview(dry_run: bool) -> CleanView {
        let mut view = CleanView::default();
        assert!(view.poll(|request| {
            assert!(matches!(request, CleanRequest::Preview));
            Some(Ok(CleanUpdate::Preview(CleanPreview {
                project: None,
                eligible: vec!["/first fixture".to_owned(), "/second fixture".to_owned()],
                dry_run,
            })))
        }));
        view
    }

    fn press(view: &mut CleanView, key: KeyCode) -> bool {
        view.handle(KeyEvent::new(key, KeyModifiers::NONE))
    }

    fn render(view: &mut CleanView, width: u16) -> String {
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
    fn only_a_confirmed_subset_reaches_the_host() {
        let mut view = preview(false);
        assert!(!press(&mut view, KeyCode::Enter));
        assert!(press(&mut view, KeyCode::Down));
        assert!(press(&mut view, KeyCode::Char(' ')));
        assert!(press(&mut view, KeyCode::Enter));
        assert!(view.is_modal());
        for width in [32, 90] {
            let screen = render(&mut view, width);
            assert!(screen.contains("/second fixture"));
            assert!(!screen.contains("/first fixture"));
            assert!(screen.contains("Y Remove"));
        }
        assert!(!view.poll(|_| panic!("the host must wait for confirmation")));
        assert!(press(&mut view, KeyCode::Esc));
        assert!(!view.is_modal());
        assert!(press(&mut view, KeyCode::Enter));
        assert!(press(&mut view, KeyCode::Char('y')));
        assert!(view.is_applying());
        assert!(!press(&mut view, KeyCode::Char('y')));
        assert!(view.poll(|request| {
            let CleanRequest::Apply(paths) = request else {
                panic!("expected the confirmed subset");
            };
            assert_eq!(paths, ["/second fixture"]);
            Some(Ok(CleanUpdate::Applied(CleanOutcome {
                removed: 1,
                skipped: 0,
            })))
        }));
        assert!(!view.is_modal());
        assert!(view.poll(|request| {
            assert!(matches!(request, CleanRequest::Preview));
            Some(Ok(CleanUpdate::Preview(CleanPreview {
                project: None,
                eligible: vec!["/first fixture".to_owned()],
                dry_run: false,
            })))
        }));
        assert!(render(&mut view, 32).contains("Removed 1 | Skipped 0"));
    }

    #[test]
    fn dry_run_never_enters_confirmation() {
        let mut view = preview(true);
        assert!(!press(&mut view, KeyCode::Char(' ')));
        assert!(!press(&mut view, KeyCode::Enter));
        assert!(!press(&mut view, KeyCode::Char('y')));
        assert!(!view.poll(|_| panic!("dry run must not write")));
        assert!(render(&mut view, 40).contains("Dry run"));
    }
}
