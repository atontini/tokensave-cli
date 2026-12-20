//! ANSI monitor used by CLI builds without the Ratatui frontend.

use std::io::{self, IsTerminal, Stdout, Write};

use crossterm::cursor;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};

use super::constants::{ALREADY_RUNNING_MSG, NON_TTY_ERROR_MSG, POLL_INTERVAL};
use super::live::LiveMonitor;
use super::{cost_panel_lines, truncate_to_chars, CostCache, MonitorAction, RecencyRank};
use crate::display::format_number;

struct Screen(Stdout);

impl Screen {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut screen = Self(io::stdout());
        execute!(screen.0, EnterAlternateScreen, cursor::Hide)?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(self.0, cursor::Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

pub(super) fn run() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            NON_TTY_ERROR_MSG,
        ));
    }
    let Some(mut live) = LiveMonitor::open()? else {
        eprintln!("{ALREADY_RUNNING_MSG}");
        return Ok(());
    };

    let mut screen = Screen::enter()?;
    let mut cost = CostCache::new();
    let mut dirty = true;
    while !crate::cancel::is_requested() {
        dirty |= live.refresh().unwrap_or(false);
        if let Some(updated) = live.poll_accounting() {
            if updated.refreshed_at.is_some() || cost.refreshed_at.is_none() {
                cost = updated;
                dirty = true;
            }
        }
        if dirty {
            draw(&mut screen.0, &mut live, &cost)?;
            dirty = false;
        }
        if event::poll(POLL_INTERVAL)? {
            let action = match event::read()? {
                Event::Key(key) => classify_key(key),
                Event::Resize(_, _) => MonitorAction::Redraw,
                _ => MonitorAction::Noop,
            };
            if action == MonitorAction::Quit {
                break;
            }
            dirty |= live.state.apply_action(action);
        }
    }
    Ok(())
}

fn classify_key(key: KeyEvent) -> MonitorAction {
    if key.kind == KeyEventKind::Release {
        return MonitorAction::Noop;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('c' | 'C') if ctrl => MonitorAction::Quit,
        KeyCode::Char('q' | 'Q') if !ctrl => MonitorAction::Quit,
        KeyCode::Char('r' | 'R') if ctrl => MonitorAction::Reset,
        KeyCode::Up => MonitorAction::ScrollUp,
        KeyCode::Down => MonitorAction::ScrollDown,
        KeyCode::PageUp => MonitorAction::PageUp,
        KeyCode::PageDown => MonitorAction::PageDown,
        KeyCode::Home => MonitorAction::ScrollTop,
        KeyCode::End => MonitorAction::ScrollBottom,
        _ => MonitorAction::Noop,
    }
}

fn draw(stdout: &mut Stdout, live: &mut LiveMonitor, cost: &CostCache) -> io::Result<()> {
    let (width, height) = terminal::size().unwrap_or((80, 24));
    let width = usize::from(width);
    let height = usize::from(height);
    let footer = format!(
        "TokenSave Monitor  {} saved tokens",
        format_number(cost.tokens_saved)
    );
    execute!(
        stdout,
        cursor::MoveTo(0, 0),
        terminal::Clear(terminal::ClearType::FromCursorDown)
    )?;
    if height < 5 {
        write!(stdout, "{}", truncate_to_chars(&footer, width))?;
        return stdout.flush();
    }

    let separator = "─".repeat(width);
    let panel = cost.has_activity().then(|| cost_panel_lines(cost));
    let panel_len = panel
        .as_ref()
        .map_or(0, Vec::len)
        .min(height.saturating_sub(6));
    let log_lines = height - 4 - panel_len - usize::from(panel_len > 0);
    if let Some(lines) = panel.filter(|_| panel_len > 0) {
        for line in lines.into_iter().take(panel_len) {
            write_row(stdout, width, "\x1b[36m", &line)?;
        }
        write!(stdout, "{separator}\r\n")?;
    }

    live.state.set_viewport_lines(log_lines);
    let rows = live.state.visible_rows();
    for _ in rows.len()..log_lines {
        write!(stdout, "\r\n")?;
    }
    for row in rows {
        let color = match row.recency {
            RecencyRank::Latest => "\x1b[32m",
            RecencyRank::Second => "\x1b[38;5;208m",
            RecencyRank::Third => "\x1b[33m",
            RecencyRank::None => "",
        };
        write_row(stdout, width, color, &row.text)?;
    }

    write!(stdout, "{separator}\r\n")?;
    write_row(stdout, width, "", &footer)?;
    write_row(
        stdout,
        width,
        "",
        "↑↓/PgUp/PgDn scroll | Ctrl+R reset | Q / Ctrl+C quit",
    )?;
    write!(stdout, "{separator}")?;
    stdout.flush()
}

fn write_row(stdout: &mut Stdout, width: usize, color: &str, text: &str) -> io::Result<()> {
    let text: String = text
        .chars()
        .filter(|ch| !ch.is_control())
        .take(width)
        .collect();
    write!(stdout, "{color}{text}\x1b[0m\r\n")
}
