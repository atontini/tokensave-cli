//! Search and select a local project index without changing the checkout.

use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

mod constants {
    pub(super) const WIDE_LAYOUT: u16 = 76;
    pub(super) const MAX_FILTER_CHARS: usize = 128;
}

/// Exact project root and optional tracked branch to inspect.
#[derive(Clone, PartialEq, Eq)]
pub struct ProjectIndex {
    pub path: PathBuf,
    pub branch: Option<String>,
}

/// Registry entry or current project, with availability in the active channel.
pub struct ProjectRow {
    pub target: ProjectIndex,
    pub index_present: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct InventoryCounts {
    pub(crate) projects: usize,
    pub(crate) indexes: usize,
    pub(crate) on_disk: usize,
}

struct Inventory {
    rows: Vec<ProjectRow>,
    counts: InventoryCounts,
}

impl Inventory {
    fn new(rows: Vec<ProjectRow>) -> Self {
        let projects = rows
            .iter()
            .map(|row| row.target.path.as_path())
            .collect::<HashSet<_>>()
            .len();
        let counts = InventoryCounts {
            projects,
            indexes: rows.len(),
            on_disk: rows.iter().filter(|row| row.index_present).count(),
        };
        Self { rows, counts }
    }
}

#[derive(Default)]
pub(crate) struct ProjectsView {
    snapshot: Option<Result<Inventory, String>>,
    filter: String,
    original_filter: Option<String>,
    matches: Vec<usize>,
    selected: usize,
    first: usize,
}

impl ProjectsView {
    pub(crate) fn poll(
        &mut self,
        load: &mut impl FnMut() -> Option<Result<Vec<ProjectRow>, String>>,
    ) -> bool {
        if self.snapshot.is_some() {
            return false;
        }
        let Some(snapshot) = load() else {
            return false;
        };
        self.snapshot = Some(snapshot.map(Inventory::new));
        self.apply_filter();
        true
    }

    pub(crate) fn inventory_counts(&self) -> Option<Result<InventoryCounts, &str>> {
        self.snapshot.as_ref().map(|inventory| {
            inventory
                .as_ref()
                .map(|inventory| inventory.counts)
                .map_err(String::as_str)
        })
    }

    pub(crate) fn reload(&mut self) -> bool {
        self.snapshot.take().is_some()
    }

    fn apply_filter(&mut self) {
        self.matches.clear();
        if let Some(Ok(Inventory { rows, .. })) = &self.snapshot {
            let query = self.filter.trim().to_lowercase();
            self.matches
                .extend(rows.iter().enumerate().filter_map(|(i, row)| {
                    (query.is_empty()
                        || row
                            .target
                            .path
                            .to_string_lossy()
                            .to_lowercase()
                            .contains(&query)
                        || row
                            .target
                            .branch
                            .as_ref()
                            .is_some_and(|branch| branch.to_lowercase().contains(&query)))
                    .then_some(i)
                }));
        }
        self.selected = 0;
        self.first = 0;
    }

    fn selected_row(&self) -> Option<&ProjectRow> {
        let Some(Ok(Inventory { rows, .. })) = &self.snapshot else {
            return None;
        };
        rows.get(*self.matches.get(self.selected)?)
    }

    pub(crate) fn selected_target(&self) -> Option<&ProjectIndex> {
        let row = self.selected_row()?;
        row.index_present.then_some(&row.target)
    }

    pub(crate) fn selected_project(&self) -> Option<&std::path::Path> {
        self.selected_row().map(|row| row.target.path.as_path())
    }

    pub(crate) fn handle_filter_key(&mut self, key: KeyEvent) -> Option<bool> {
        self.original_filter.as_ref()?;
        if key.kind == KeyEventKind::Release {
            return Some(false);
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c' | 'C') if control => return None,
            KeyCode::Enter => {
                self.original_filter = None;
                return Some(true);
            }
            KeyCode::Esc => self.filter = self.original_filter.take().unwrap_or_default(),
            KeyCode::Backspace => {
                self.filter.pop();
            }
            KeyCode::Char(ch)
                if !control
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && !ch.is_control()
                    && self.filter.chars().count() < constants::MAX_FILTER_CHARS =>
            {
                self.filter.push(ch);
            }
            _ => return Some(false),
        }
        self.apply_filter();
        Some(true)
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('r' | 'R') => return self.reload(),
            KeyCode::Char('/') => self.original_filter = Some(self.filter.clone()),
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.apply_filter();
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.matches.len().saturating_sub(1))
            }
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.matches.len().saturating_sub(1),
            _ => return false,
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let (heading, empty) = match &self.snapshot {
            None => ("Loading projects...", None),
            Some(Err(error)) => (
                "Projects unavailable. Press R to retry.",
                Some(error.as_str()),
            ),
            Some(Ok(inventory)) if inventory.rows.is_empty() => {
                ("No registered or current indexed projects.", None)
            }
            Some(Ok(_)) if self.matches.is_empty() => ("No matching indexes.", None),
            Some(Ok(_)) => ("", None),
        };
        let editing = self.original_filter.is_some();
        let show_filter = editing || !self.filter.is_empty();
        let [query, body, footer] = Layout::vertical([
            Constraint::Length(u16::from(show_filter && area.height > 1)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 2)),
        ])
        .areas(area);

        if show_filter {
            let label = if editing { "Search" } else { "Filter" };
            frame.render_widget(
                Paragraph::new(format!("{label}: {}", self.filter)).style(theme.accent()),
                query,
            );
        }
        let controls = if editing {
            "Enter Apply  Esc Cancel"
        } else if self.selected_target().is_some() {
            "/ Find  B Branches  Enter Status"
        } else if self.selected_project().is_some() {
            "/ Find  B Branches  R Reload"
        } else {
            "/ Find  R Reload"
        };
        frame.render_widget(Paragraph::new(controls), footer);
        if !heading.is_empty() {
            let lines = std::iter::once(Line::styled(heading, theme.accent()))
                .chain(empty.map(Line::raw))
                .collect::<Vec<_>>();
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), body);
            return;
        }
        let Some(Ok(Inventory { rows, .. })) = &self.snapshot else {
            return;
        };
        let height = usize::from(body.height);
        self.first = self.first.clamp(
            self.selected.saturating_sub(height.saturating_sub(1)),
            self.selected,
        );
        self.first = self.first.min(self.matches.len().saturating_sub(height));
        let wide = area.width >= constants::WIDE_LAYOUT;
        let lines: Vec<_> = self
            .matches
            .iter()
            .enumerate()
            .skip(self.first)
            .take(height)
            .map(|(position, &index)| {
                let row = &rows[index];
                let path = &row.target.path;
                let project = if wide {
                    path.to_string_lossy()
                } else {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                };
                let branch = row.target.branch.as_deref().unwrap_or("single index");
                let (mark, style) = if position == self.selected {
                    ("> ", theme.selected())
                } else {
                    ("  ", theme.canvas())
                };
                let availability = if row.index_present {
                    Span::raw("On disk ")
                } else {
                    Span::styled("Missing ", theme.warning())
                };
                Line::from(vec![
                    Span::raw(mark),
                    availability,
                    Span::raw(format!("{project} [{branch}]")),
                ])
                .style(style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    #[test]
    fn filtering_and_scrolling_keep_the_target_visible_and_prevent_opening_missing_indexes() {
        let mut view = ProjectsView::default();
        let mut snapshot = Some(Ok(["main", "topic", "q7", "missing"]
            .map(|branch| ProjectRow {
                target: ProjectIndex {
                    path: PathBuf::from("workspace").join("example"),
                    branch: Some(branch.to_owned()),
                },
                index_present: branch != "missing",
            })
            .into()));
        assert!(view.poll(&mut || snapshot.take()));
        let counts = view.inventory_counts().unwrap().unwrap();
        assert_eq!((counts.projects, counts.indexes, counts.on_disk), (1, 4, 3));
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(view.handle(key(KeyCode::End)));
        assert!(view.selected_target().is_none());
        assert!(view.handle(key(KeyCode::Up)));

        for width in [36, 100] {
            let mut terminal = Terminal::new(TestBackend::new(width, 3)).unwrap();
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
            assert!(content.contains("> On disk"), "{content}");
            assert!(content.contains("[q7]"), "{content}");
        }

        assert!(view.handle(key(KeyCode::Char('/'))));
        for ch in ['Q', '7'] {
            assert_eq!(view.handle_filter_key(key(KeyCode::Char(ch))), Some(true));
        }
        assert_eq!(view.handle_filter_key(key(KeyCode::Enter)), Some(true));
        assert_eq!(view.matches.len(), 1);
        assert_eq!(
            view.selected_target().unwrap().branch.as_deref(),
            Some("q7")
        );
        assert!(view.handle(key(KeyCode::Esc)));
        assert_eq!(view.matches.len(), 4);
    }
}
