//! Persistent navigation and event routing for TokenSave's interactive views.

use std::io::{self, IsTerminal};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};

use crate::Activity;
use crate::monitor::{self, MonitorView};
use crate::terminal::TerminalSession;
use crate::theme::Theme;

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const SECTIONS: [&str; 6] = [
    "Overview",
    "Projects",
    "Usage",
    "Intelligence",
    "System",
    "Settings",
];
const VIEWS: [View; 2] = [View::Overview, View::Monitor];
const FOOTER: &str = "1-6 Sections  [ ] Views  Ctrl+P Commands  ? Help  Q Quit";
const HELP_FOOTER: &str = "Up/Down Scroll  Esc Close";
const HELP_SHORTCUTS: &[&str] = &[
    "1-6  Switch sections",
    "Ctrl+P  Open commands",
    "Q  Quit outside overlays",
    "Ctrl+C  Quit",
];
const MONITOR_SHORTCUTS: &[&str] = &[
    "Tab / Shift+Tab  Switch tables",
    "Up/Down/PgUp/PgDn  Move selection",
    "Home / End  First or last row",
    "Enter  Open selected project",
    "Esc  Return to all projects",
    "S  Sort",
    "/  Filter the focused table",
    "Ctrl+R  Clear session totals",
    "H  Open history",
    "T  Change the history range",
];

/// Interactive views currently available in the shared shell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Overview,
    Monitor,
}

impl View {
    fn section(self) -> usize {
        match self {
            Self::Overview => 0,
            Self::Monitor => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Dashboard",
            Self::Monitor => "Monitor",
        }
    }
}

#[derive(Default)]
enum Overlay {
    #[default]
    None,
    Commands(usize),
    Help(usize),
}

struct Navigation {
    section: usize,
    overlay: Overlay,
}

enum Input {
    Handled,
    PassThrough,
    Quit,
}

impl Navigation {
    fn new(view: View) -> Self {
        Self {
            section: view.section(),
            overlay: Overlay::None,
        }
    }

    fn view(&self) -> Option<View> {
        VIEWS
            .iter()
            .copied()
            .find(|view| view.section() == self.section)
    }

    fn help_shortcuts(&self) -> impl Iterator<Item = &'static str> {
        let contextual = if self.view() == Some(View::Monitor) {
            MONITOR_SHORTCUTS
        } else {
            &[]
        };
        HELP_SHORTCUTS.iter().chain(contextual).copied()
    }

    fn handle(&mut self, key: KeyEvent) -> Input {
        if key.kind == KeyEventKind::Release {
            return Input::Handled;
        }

        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !control && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c' | 'C') if control => return Input::Quit,
            KeyCode::Char('p' | 'P') if control => {
                self.overlay = match self.overlay {
                    Overlay::Commands(_) => Overlay::None,
                    _ => Overlay::Commands(
                        VIEWS
                            .iter()
                            .position(|view| view.section() == self.section)
                            .unwrap_or_default(),
                    ),
                };
                return Input::Handled;
            }
            KeyCode::Char('?') if plain => {
                self.overlay = match self.overlay {
                    Overlay::Help(_) => Overlay::None,
                    _ => Overlay::Help(0),
                };
                return Input::Handled;
            }
            _ => {}
        }

        match &mut self.overlay {
            Overlay::Commands(selected) => match key.code {
                KeyCode::Up => *selected = selected.saturating_sub(1),
                KeyCode::Down => *selected = (*selected + 1).min(VIEWS.len() - 1),
                KeyCode::Enter => {
                    self.section = VIEWS[*selected].section();
                    self.overlay = Overlay::None;
                }
                KeyCode::Esc => self.overlay = Overlay::None,
                _ => {}
            },
            Overlay::Help(first) => match key.code {
                KeyCode::Up => *first = first.saturating_sub(1),
                KeyCode::Down => {
                    let next = *first + 1;
                    self.overlay = Overlay::Help(next.min(self.help_shortcuts().count() - 1));
                }
                KeyCode::Esc => self.overlay = Overlay::None,
                _ => {}
            },
            Overlay::None => match key.code {
                KeyCode::Char('q' | 'Q') if plain => return Input::Quit,
                KeyCode::Char(number @ '1'..='6') if plain => {
                    self.section = (number as u8 - b'1').into();
                }
                // Each available section currently has a single view.
                KeyCode::Char('[' | ']') if plain => {}
                KeyCode::Enter if self.view() == Some(View::Overview) => {
                    self.section = View::Monitor.section();
                }
                _ => return Input::PassThrough,
            },
        }
        Input::Handled
    }

    fn render(&self, frame: &mut Frame<'_>, theme: Theme) -> Option<Rect> {
        let area = frame.area();
        frame.render_widget(Block::default().style(theme.canvas()), area);
        let header_height = area.height.saturating_sub(2).min(3);
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(header_height),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);

        let section = SECTIONS[self.section];
        let tabs = if area.width >= 76 {
            let mut tabs = Vec::new();
            for (index, label) in SECTIONS.iter().enumerate() {
                if index > 0 {
                    tabs.push(Span::raw(" | "));
                }
                tabs.push(if index == self.section {
                    Span::styled(format!("[{label}]"), theme.selected())
                } else {
                    Span::raw(*label)
                });
            }
            Line::from(tabs)
        } else {
            Line::styled(
                format!("[{} {section}]", self.section + 1),
                theme.selected(),
            )
        };
        let subtab = self.view().map_or("Unavailable", View::label);
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(format!("TokenSave / {section} / {subtab}"), theme.accent()),
                tabs,
                Line::styled(format!("[{subtab}]"), theme.selected()),
            ]),
            header,
        );
        let shortcuts = if matches!(self.overlay, Overlay::Help(_)) {
            HELP_FOOTER
        } else if area.width >= 54 {
            FOOTER
        } else {
            "^P Commands  ? Help  Q Quit"
        };
        frame.render_widget(Paragraph::new(shortcuts), footer);

        match self.overlay {
            Overlay::Commands(selected) => {
                let mut lines = vec![Line::styled("Commands", theme.accent())];
                for (index, view) in VIEWS.iter().enumerate() {
                    let label = format!("{} / {}", SECTIONS[view.section()], view.label());
                    lines.push(if index == selected {
                        Line::styled(format!("> {label}"), theme.selected())
                    } else {
                        Line::raw(format!("  {label}"))
                    });
                }
                lines.push(Line::raw("Up/Down Select  Enter Open  Esc Close"));
                frame.render_widget(Paragraph::new(lines), body);
            }
            Overlay::Help(first) => {
                let heading =
                    (body.height > 1).then(|| Line::styled("Keyboard shortcuts", theme.accent()));
                let help: Vec<_> = heading
                    .into_iter()
                    .chain(self.help_shortcuts().skip(first).map(Line::raw))
                    .collect();
                frame.render_widget(Paragraph::new(help).wrap(Wrap { trim: true }), body);
            }
            Overlay::None => match self.view() {
                Some(View::Monitor) => return Some(body),
                Some(View::Overview) => frame.render_widget(
                    Paragraph::new(vec![
                        Line::styled("Dashboard", theme.accent()),
                        Line::raw("Enter  Open the live activity monitor"),
                    ]),
                    body,
                ),
                None => {
                    frame.render_widget(Paragraph::new("No views available in this section."), body)
                }
            },
        }
        None
    }
}

/// Open the unified shell. The host activity feed is started on first entry to
/// Monitor and refreshed for the rest of the session, including on other views.
/// A busy feed returns `None`.
pub fn run_app<A: Activity>(
    initial_view: View,
    mut init_activity: impl FnMut() -> io::Result<Option<A>>,
    is_cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "tokensave tui requires an interactive terminal (TTY); use `tokensave monitor --json` for a non-interactive snapshot",
        ));
    }
    let mut session = TerminalSession::enter()?;
    let theme = Theme::detect();
    let mut navigation = Navigation::new(initial_view);
    let mut monitor = MonitorView::default();
    let mut activity = None;
    let mut monitor_error = None;
    let mut dirty = true;

    while !is_cancelled() {
        let on_monitor = navigation.view() == Some(View::Monitor);
        if on_monitor && activity.is_none() && monitor_error.is_none() {
            match init_activity() {
                Ok(Some(feed)) => activity = Some(feed),
                Ok(None) => monitor_error = Some("Monitor already running.".to_owned()),
                Err(error) => monitor_error = Some(error.to_string()),
            }
        }
        if let Some(feed) = &mut activity {
            let changed = monitor.refresh(feed);
            dirty |= changed && on_monitor && matches!(navigation.overlay, Overlay::None);
        }

        if dirty {
            session.terminal.draw(|frame| {
                if let Some(content) = navigation.render(frame, theme) {
                    if let Some(feed) = &activity {
                        monitor.render(frame, content, feed, theme);
                    } else if let Some(error) = &monitor_error {
                        frame.render_widget(
                            Paragraph::new(format!("{error}\nEnter  Retry"))
                                .wrap(Wrap { trim: true }),
                            content,
                        );
                    }
                }
            })?;
            dirty = false;
        }

        if !event::poll(POLL_INTERVAL)? {
            continue;
        }
        let event = event::read()?;
        match event {
            Event::Resize(..) => dirty = true,
            Event::Key(key)
                if navigation.view() == Some(View::Monitor)
                    && let Some(changed) = monitor.handle_filter_key(key) =>
            {
                dirty |= changed;
            }
            Event::Key(key) => match navigation.handle(key) {
                Input::Quit => break,
                Input::Handled => dirty = true,
                Input::PassThrough if navigation.view() == Some(View::Monitor) => {
                    if let Some(feed) = &mut activity {
                        dirty |= monitor.apply_action(monitor::classify_event(&event), feed);
                    } else if key.code == KeyCode::Enter {
                        monitor_error = None;
                        dirty = true;
                    }
                }
                Input::PassThrough => {}
            },
            _ => {}
        }
    }

    session.restore()
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};

    use super::{Input, Navigation, Theme, View};

    #[test]
    fn direct_monitor_entry_and_palette_navigation_keep_keys_in_context() {
        let mut nav = Navigation::new(View::Monitor);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(nav.view(), Some(View::Monitor));
        assert!(matches!(nav.handle(key(KeyCode::Tab)), Input::PassThrough));

        nav.handle(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        nav.handle(key(KeyCode::Up));
        assert!(matches!(
            nav.handle(key(KeyCode::Char('q'))),
            Input::Handled
        ));
        assert_eq!(nav.view(), Some(View::Monitor));
        nav.handle(key(KeyCode::Enter));
        assert_eq!(nav.view(), Some(View::Overview));

        nav.handle(key(KeyCode::Char('2')));
        assert_eq!(nav.view(), None);
        nav.handle(KeyEvent::new_with_kind(
            KeyCode::Char('3'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(nav.view(), None);
        nav.handle(key(KeyCode::Char('3')));
        assert_eq!(nav.view(), Some(View::Monitor));
        assert!(matches!(nav.handle(key(KeyCode::Char('q'))), Input::Quit));
    }

    #[test]
    fn monitor_route_is_visible_at_compact_and_wide_dimensions() {
        for (width, height) in [(36, 12), (80, 24), (120, 40), (200, 50)] {
            let navigation = Navigation::new(View::Monitor);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    let content = navigation.render(frame, Theme::Monochrome);
                    assert!(content.is_some_and(|area| !area.is_empty()));
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
            assert!(
                text.contains("TokenSave / Usage / Monitor"),
                "{width}x{height}"
            );
            assert!(text.contains("Q Quit"), "{width}x{height}");
            assert!(text.contains("[Monitor]"), "{width}x{height}");
            assert!(
                buffer
                    .content()
                    .iter()
                    .any(|cell| cell.modifier.contains(Modifier::REVERSED))
            );
            assert!(
                buffer
                    .content()
                    .iter()
                    .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset)
            );
        }
    }

    #[test]
    fn compact_monitor_help_scrolls_and_reopens_at_the_top() {
        let mut nav = Navigation::new(View::Monitor);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut terminal = Terminal::new(TestBackend::new(36, 12)).unwrap();
        let mut render_help = |nav: &Navigation| {
            terminal
                .draw(|frame| assert!(nav.render(frame, Theme::Monochrome).is_none()))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };

        nav.handle(key(KeyCode::Char('?')));
        let initial = render_help(&nav);
        assert!(initial.contains("Up/Down Scroll"));
        assert!(initial.contains("Switch sections"));
        assert!(!initial.contains("Clear session totals"));

        for _ in 0..5 {
            assert!(matches!(nav.handle(key(KeyCode::Down)), Input::Handled));
        }
        let scrolled = render_help(&nav);
        assert!(!scrolled.contains("Switch sections"));
        assert!(scrolled.contains("Filter the focused table"));
        assert!(scrolled.contains("Clear session totals"));
        for _ in 0..5 {
            nav.handle(key(KeyCode::Up));
        }
        assert_eq!(render_help(&nav), initial);

        nav.handle(key(KeyCode::Down));
        nav.handle(key(KeyCode::Esc));
        nav.handle(key(KeyCode::Char('?')));
        assert_eq!(render_help(&nav), initial);
    }

    #[test]
    fn selection_uses_the_canonical_palette() {
        assert_eq!(Theme::TrueColor.canvas().bg, Some(Color::Rgb(16, 20, 24)));
        assert_eq!(
            Theme::TrueColor.selected().fg,
            Some(Color::Rgb(103, 213, 232))
        );
        assert_eq!(Theme::TrueColor.selected().bg, Some(Color::Rgb(41, 52, 60)));
        assert_eq!(Theme::Ansi256.selected().bg, Some(Color::Indexed(237)));
        assert_eq!(Theme::Ansi16.canvas().bg, None);
        assert!(
            Theme::Ansi16
                .selected()
                .add_modifier
                .contains(Modifier::REVERSED)
        );
    }
}
