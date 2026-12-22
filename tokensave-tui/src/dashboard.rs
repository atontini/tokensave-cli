//! Overview of the local index inventory and entry points into the shared shell.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::View;
use crate::projects::InventoryCounts;
use crate::theme::Theme;

mod constants {
    pub(super) const DESCRIPTION_WIDTH: u16 = 64;
    pub(super) const SUMMARY_MIN_HEIGHT: u16 = 3;
}

const DESTINATIONS: &[(View, &str, &str)] = &[
    (
        View::Monitor,
        "Monitor",
        "Live tool activity and usage history",
    ),
    (
        View::Projects,
        "Projects",
        "Search projects and tracked branch indexes",
    ),
    (
        View::Gain,
        "Savings",
        "Daily estimates and per-tool breakdown",
    ),
    (View::Cost, "Costs", "Usage by model, agent, and task"),
    (View::Doctor, "Health", "Read-only installation diagnostics"),
    (View::Status, "Status", "Index freshness and distributions"),
];

/// Label and description of each Overview destination, in display order.
pub fn overview_destinations() -> impl Iterator<Item = (&'static str, &'static str)> {
    DESTINATIONS
        .iter()
        .map(|(_, label, description)| (*label, *description))
}

#[derive(Default)]
pub(crate) struct Dashboard {
    selected: usize,
}

impl Dashboard {
    pub(crate) fn destination(&self) -> View {
        DESTINATIONS[self.selected].0
    }

    pub(crate) fn navigate(&mut self, key: KeyCode) -> bool {
        let last = DESTINATIONS.len() - 1;
        self.selected = match key {
            KeyCode::Up => self.selected.saturating_sub(1),
            KeyCode::Down => (self.selected + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        };
        true
    }

    pub(crate) fn render(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        inventory: Option<Result<InventoryCounts, &str>>,
        theme: Theme,
    ) {
        let [summary, menu, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height >= constants::SUMMARY_MIN_HEIGHT)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);

        let inventory = match inventory {
            None => Line::raw("Loading project inventory..."),
            Some(Err(_)) => Line::styled("Project inventory unavailable", theme.warning()),
            Some(Ok(counts)) if counts.projects == 0 => Line::raw("No projects in local inventory"),
            Some(Ok(counts)) => Line::from(vec![
                Span::styled(format!("Projects {}", counts.projects), theme.accent()),
                Span::raw(" | "),
                Span::styled(
                    format!("Indexes {}/{} on disk", counts.on_disk, counts.indexes),
                    if counts.on_disk < counts.indexes {
                        theme.warning()
                    } else {
                        theme.canvas()
                    },
                ),
            ]),
        };
        frame.render_widget(Paragraph::new(inventory), summary);
        frame.render_widget(Paragraph::new("Up/Down  Enter Open  R Reload"), footer);

        let height = usize::from(menu.height);
        let first = self.selected.saturating_sub(height.saturating_sub(1));
        let wide = area.width >= constants::DESCRIPTION_WIDTH;
        let lines: Vec<_> = DESTINATIONS
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(index, (_, label, description))| {
                let (mark, style) = if index == self.selected {
                    ("> ", theme.selected())
                } else {
                    ("  ", theme.canvas())
                };
                let text = if wide {
                    format!("{mark}{label:<9} {description}")
                } else {
                    format!("{mark}{label}")
                };
                Line::styled(text, style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), menu);
    }
}
