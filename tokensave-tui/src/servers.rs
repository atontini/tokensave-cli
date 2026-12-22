//! Local MCP server inventory and process details.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use time::OffsetDateTime;

use crate::theme::Theme;

mod constants {
    pub(super) const SIDE_BY_SIDE_WIDTH: u16 = 76;
}

/// One verified live entry from the local server registry.
pub struct ServerRow {
    pub pid: u32,
    pub started_at: u64,
    pub project: String,
    pub index: String,
    pub version: String,
}

impl ServerRow {
    fn identity(&self) -> (u32, u64) {
        (self.pid, self.started_at)
    }

    fn start_time(&self) -> String {
        i64::try_from(self.started_at)
            .ok()
            .filter(|&value| value > 0)
            .and_then(|value| OffsetDateTime::from_unix_timestamp(value).ok())
            .map_or_else(
                || "Unknown".to_owned(),
                |time| {
                    format!(
                        "{} {:02}:{:02}:{:02} UTC",
                        time.date(),
                        time.hour(),
                        time.minute(),
                        time.second()
                    )
                },
            )
    }
}

#[derive(Default)]
pub(crate) struct ServersView {
    snapshot: Option<Result<Vec<ServerRow>, String>>,
    selected: usize,
    refresh_identity: Option<(u32, u64)>,
    details_focused: bool,
    details_offset: u16,
}

impl ServersView {
    pub(crate) fn poll(
        &mut self,
        load: &mut impl FnMut() -> Option<Result<Vec<ServerRow>, String>>,
    ) -> bool {
        if self.snapshot.is_some() {
            return false;
        }
        let Some(snapshot) = load() else {
            return false;
        };
        let identity = self.refresh_identity.take();
        if let Some(position) = snapshot.as_ref().ok().and_then(|rows| {
            identity.and_then(|id| rows.iter().position(|row| row.identity() == id))
        }) {
            self.selected = position;
        } else {
            self.selected = 0;
            self.details_focused = false;
            self.details_offset = 0;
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
            let Some(snapshot) = self.snapshot.take() else {
                return false;
            };
            self.refresh_identity = snapshot
                .ok()
                .and_then(|rows| rows.get(self.selected).map(ServerRow::identity));
            return true;
        }
        let Some(Ok(rows)) = &self.snapshot else {
            return false;
        };
        if rows.is_empty() {
            return false;
        }
        if self.details_focused {
            match key.code {
                KeyCode::Esc => {
                    self.details_focused = false;
                    self.details_offset = 0;
                }
                KeyCode::Up => self.details_offset = self.details_offset.saturating_sub(1),
                KeyCode::Down => self.details_offset = self.details_offset.saturating_add(1),
                KeyCode::Home => self.details_offset = 0,
                KeyCode::End => self.details_offset = u16::MAX,
                _ => return false,
            }
        } else {
            let last = rows.len().saturating_sub(1);
            match key.code {
                KeyCode::Enter => self.details_focused = true,
                KeyCode::Up => self.selected = self.selected.saturating_sub(1),
                KeyCode::Down => self.selected = (self.selected + 1).min(last),
                KeyCode::Home => self.selected = 0,
                KeyCode::End => self.selected = last,
                _ => return false,
            }
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let rows = match &self.snapshot {
            Some(Ok(rows)) if !rows.is_empty() => rows,
            snapshot => {
                let message = match snapshot {
                    None => "Loading local MCP servers...".to_owned(),
                    Some(Err(error)) => format!("Server inventory unavailable. R Retry\n{error}"),
                    Some(Ok(_)) => "No local MCP servers registered.\nR Refresh".to_owned(),
                };
                frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), area);
                return;
            }
        };
        let row = &rows[self.selected];
        let [body, footer] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let controls = if self.details_focused {
            "Up/Down  Esc Back  R Refresh"
        } else {
            "Up/Down  Enter Details  R Refresh"
        };
        frame.render_widget(Paragraph::new(controls), footer);

        let (list, detail) = if self.details_focused {
            (Rect::ZERO, body)
        } else if area.width >= constants::SIDE_BY_SIDE_WIDTH {
            let [list, detail] = Layout::horizontal([Constraint::Fill(1); 2]).areas(body);
            (list, detail)
        } else {
            (body, Rect::ZERO)
        };

        if list.height > 0 {
            let height = usize::from(list.height);
            let first = self.selected.saturating_sub(height - 1);
            let lines = rows
                .iter()
                .enumerate()
                .skip(first)
                .take(height)
                .map(|(index, server)| {
                    let project = std::path::Path::new(&server.project)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(&server.project);
                    if index == self.selected {
                        Line::styled(format!("> {}  {project}", server.pid), theme.selected())
                    } else {
                        Line::raw(format!("  {}  {project}", server.pid))
                    }
                })
                .collect::<Vec<_>>();
            frame.render_widget(Paragraph::new(lines), list);
        }

        if detail.height > 0 {
            let paragraph = Paragraph::new(vec![
                Line::styled(
                    format!("PID {}  TokenSave {}", row.pid, row.version),
                    theme.accent(),
                ),
                Line::raw(format!("Project: {}", row.project)),
                Line::raw(format!("Index: {}", row.index)),
                Line::raw(format!("Started: {}", row.start_time())),
            ])
            .wrap(Wrap { trim: true });
            if self.details_focused {
                let max_offset = paragraph
                    .line_count(detail.width)
                    .saturating_sub(usize::from(detail.height));
                self.details_offset = self
                    .details_offset
                    .min(u16::try_from(max_offset).unwrap_or(u16::MAX));
            }
            frame.render_widget(paragraph.scroll((self.details_offset, 0)), detail);
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn server(pid: u32, started_at: u64) -> ServerRow {
        ServerRow {
            pid,
            started_at,
            project: format!("/workspace/project-{pid}"),
            index: format!("/indexes/{pid}/feature.db"),
            version: "8.0.0".into(),
        }
    }

    #[test]
    fn selected_process_details_survive_refresh_until_its_identity_changes() {
        let mut view = ServersView::default();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(view.poll(&mut || Some(Ok(vec![server(12, 100), server(42, 200)]))));
        assert!(view.handle(key(KeyCode::Down)));
        assert!(view.handle(key(KeyCode::Enter)));

        for width in [36, 100] {
            let mut terminal = Terminal::new(TestBackend::new(width, 4)).unwrap();
            terminal
                .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
                .unwrap();
            let display: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(display.contains("PID 42"), "{display}");
            assert!(
                display.contains("Index: /indexes/42/feature.db"),
                "{display}"
            );
        }

        assert!(view.handle(key(KeyCode::Char('r'))));
        assert!(!view.handle(key(KeyCode::Char('r'))));
        assert!(view.poll(&mut || Some(Ok(vec![server(42, 200)]))));
        assert!(view.details_focused);
        assert_eq!(view.selected, 0);

        assert!(view.handle(key(KeyCode::Char('r'))));
        assert!(view.poll(&mut || Some(Ok(vec![server(42, 201)]))));
        assert!(!view.details_focused);
    }
}
