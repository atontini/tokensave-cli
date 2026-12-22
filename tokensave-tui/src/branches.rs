//! Read-only inspection of a project's tracked branch indexes.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::projects::ProjectIndex;
use crate::status::sync_age;
use crate::theme::Theme;

mod constants {
    pub(super) const WIDE_LAYOUT: u16 = 76;
    pub(super) const SUMMARY_LINES: u16 = 4;
}

/// Tracked branch metadata for one local project.
pub struct BranchReport {
    pub project: PathBuf,
    pub checkout_branch: Option<String>,
    pub default_branch: Option<String>,
    pub project_sync_in_progress: bool,
    pub branches: Vec<BranchRow>,
}

/// Local index file size and last sync timestamp recorded for a tracked branch.
pub struct BranchRow {
    pub name: String,
    pub parent: Option<String>,
    pub index_size: Option<String>,
    pub last_sync_unix_seconds: Option<u64>,
}

#[derive(Default)]
pub(crate) struct BranchesView {
    project: Option<PathBuf>,
    report: Option<Result<BranchReport, String>>,
    selected: usize,
}

impl BranchesView {
    pub(crate) fn set_project(&mut self, project: &Path) {
        if self.project.as_deref() != Some(project) {
            self.project = Some(project.to_path_buf());
            self.report = None;
            self.selected = 0;
        }
    }

    pub(crate) fn poll(
        &mut self,
        load: &mut impl FnMut(Option<&Path>) -> Option<Result<BranchReport, String>>,
    ) -> bool {
        if self.report.is_some() {
            return false;
        }
        let Some(report) = load(self.project.as_deref()) else {
            return false;
        };
        if let Ok(report) = &report {
            self.selected = self.selected.min(report.branches.len().saturating_sub(1));
        }
        self.report = Some(report);
        true
    }

    pub(crate) fn selected_target(&self) -> Option<ProjectIndex> {
        let Some(Ok(report)) = &self.report else {
            return None;
        };
        let branch = report.branches.get(self.selected)?;
        branch.index_size.as_ref()?;
        Some(ProjectIndex {
            path: report.project.clone(),
            branch: Some(branch.name.clone()),
        })
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        if matches!(key.code, KeyCode::Char('r' | 'R')) {
            return self.report.take().is_some();
        }
        let Some(Ok(report)) = &self.report else {
            return false;
        };
        let last = report.branches.len().saturating_sub(1);
        self.selected = match key.code {
            KeyCode::Up => self.selected.saturating_sub(1),
            KeyCode::Down => (self.selected + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        };
        true
    }

    pub(crate) fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let report = match &self.report {
            Some(Ok(report)) => report,
            Some(Err(error)) => {
                frame.render_widget(
                    Paragraph::new(format!("Branches unavailable. R Retry\n{error}"))
                        .wrap(Wrap { trim: true }),
                    area,
                );
                return;
            }
            None => {
                frame.render_widget(Paragraph::new("Loading tracked branches..."), area);
                return;
            }
        };

        let wide = area.width >= constants::WIDE_LAYOUT;
        let footer_height = u16::from(area.height > 2);
        let header_height = match (wide, report.project_sync_in_progress) {
            (true, _) => area.height.saturating_sub(2).min(constants::SUMMARY_LINES),
            (false, true) => u16::from(area.height > 3),
            (false, false) => u16::from(area.height > constants::SUMMARY_LINES),
        };
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(header_height),
            Constraint::Min(0),
            Constraint::Length(footer_height),
        ])
        .areas(area);

        let mut summary = Vec::new();
        if report.project_sync_in_progress {
            summary.push(Line::styled("Project sync in progress", theme.warning()));
        }
        summary.extend([
            Line::styled(report.project.to_string_lossy(), theme.accent()),
            Line::raw(format!(
                "Checkout: {}",
                report.checkout_branch.as_deref().unwrap_or("Unknown")
            )),
            Line::raw(format!(
                "Default: {}",
                report.default_branch.as_deref().unwrap_or("Unknown")
            )),
        ]);
        frame.render_widget(Paragraph::new(summary), header);

        let Some(branch) = report.branches.get(self.selected) else {
            frame.render_widget(Paragraph::new("No tracked branches in this project."), body);
            frame.render_widget(Paragraph::new("R Reload"), footer);
            return;
        };
        let controls = if branch.index_size.is_some() {
            "Up/Down  Enter Status  R Reload"
        } else {
            "Up/Down  R Reload"
        };
        frame.render_widget(Paragraph::new(controls), footer);

        let (list, detail) = if wide {
            let [list, detail] = Layout::horizontal([Constraint::Fill(1); 2]).areas(body);
            (list, detail)
        } else {
            let [list, detail] = Layout::vertical([
                Constraint::Min(0),
                Constraint::Length(body.height.saturating_sub(1).min(1)),
            ])
            .areas(body);
            (list, detail)
        };
        let height = usize::from(list.height);
        let first = self.selected.saturating_sub(height.saturating_sub(1));
        let rows: Vec<_> = report
            .branches
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(index, branch)| {
                let selected = index == self.selected;
                let style = if selected {
                    theme.selected()
                } else {
                    theme.canvas()
                };
                let marker = if selected { "> " } else { "  " };
                let current = report.checkout_branch.as_deref() == Some(&branch.name);
                let default = report.default_branch.as_deref() == Some(&branch.name);
                let role = match (current, default) {
                    (true, true) => "*+ ",
                    (true, false) => "* ",
                    (false, true) => "+ ",
                    (false, false) => "",
                };
                Line::from(vec![
                    Span::raw(marker),
                    Span::raw(role),
                    Span::raw(branch.name.as_str()),
                ])
                .style(style)
            })
            .collect();
        frame.render_widget(Paragraph::new(rows), list);

        let size = branch.index_size.as_deref().unwrap_or("Unavailable");
        let sync = sync_age(branch.last_sync_unix_seconds.unwrap_or_default());
        let details = if wide {
            vec![
                Line::styled(branch.name.as_str(), theme.accent()),
                Line::raw(format!("Index size: {size}")),
                Line::raw(sync),
                Line::raw(format!(
                    "Parent: {}",
                    branch.parent.as_deref().unwrap_or("--")
                )),
            ]
        } else {
            vec![Line::raw(format!("DB {size} | {sync}"))]
        };
        frame.render_widget(Paragraph::new(details), detail);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    #[test]
    fn branch_sizes_and_sync_state_remain_visible_at_both_widths() {
        let project = PathBuf::from("example");
        let mut view = BranchesView::default();
        let mut report = Some(Ok(BranchReport {
            project: project.clone(),
            checkout_branch: Some("main".into()),
            default_branch: Some("main".into()),
            project_sync_in_progress: true,
            branches: vec![
                BranchRow {
                    name: "main".into(),
                    parent: None,
                    index_size: Some("12 KB".into()),
                    last_sync_unix_seconds: Some(1),
                },
                BranchRow {
                    name: "topic".into(),
                    parent: Some("main".into()),
                    index_size: None,
                    last_sync_unix_seconds: None,
                },
            ],
        }));
        assert!(view.poll(&mut |_| report.take()));
        assert_eq!(view.selected_target().as_ref().unwrap().path, project);
        assert_eq!(
            view.selected_target().unwrap().branch.as_deref(),
            Some("main")
        );
        for (width, height) in [(36, 4), (100, 20)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
                .unwrap();
            let content: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            for label in ["Project sync in progress", "> *+ main", "12 KB", "Synced"] {
                assert!(content.contains(label), "{label} missing from {content}");
            }
        }
        let key = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        assert!(view.handle(key));
        assert!(view.selected_target().is_none());
    }
}
