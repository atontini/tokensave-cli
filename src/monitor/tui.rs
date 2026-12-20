//! Ratatui rendering and Crossterm terminal lifecycle for `tokensave monitor`.

use std::io::{self, IsTerminal, Stdout, Write};
use std::sync::Once;

use crossterm::cursor::{Hide, Show};
use crossterm::event;
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use super::activity::LiveActivity;
use super::constants::{ALREADY_RUNNING_MSG, NON_TTY_ERROR_MSG, POLL_INTERVAL};
use super::cost::CostCache;
use super::dashboard::Dashboard;
use super::input::classify_event;
use super::state::MonitorAction;

static PANIC_HOOK_ONCE: Once = Once::new();

/// Install a process-once panic hook wrapper that restores terminal raw mode and
/// leaves the alternate screen before delegating to the previous panic hook.
fn ensure_panic_restore_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let mut stdout = io::stdout();
            let _ = execute!(stdout, Show, LeaveAlternateScreen);
            let _ = stdout.flush();
            let _ = terminal::disable_raw_mode();
            previous(info);
        }));
    });
}

/// RAII terminal session managing Crossterm raw mode and the alternate screen.
struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    restored: bool,
}

impl TerminalSession {
    fn enter() -> io::Result<Self> {
        ensure_panic_restore_hook();
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen, Hide) {
            let _ = execute!(stdout, Show, LeaveAlternateScreen);
            let _ = terminal::disable_raw_mode();
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(Self {
                terminal,
                restored: false,
            }),
            Err(err) => {
                let mut cleanup_out = io::stdout();
                let _ = execute!(cleanup_out, Show, LeaveAlternateScreen);
                let _ = terminal::disable_raw_mode();
                Err(err)
            }
        }
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        self.restored = true;
        let screen_res = execute!(self.terminal.backend_mut(), Show, LeaveAlternateScreen);
        let flush_res = self.terminal.backend_mut().flush();
        let raw_res = terminal::disable_raw_mode();
        screen_res.and(flush_res).and(raw_res)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Run the interactive Ratatui `tokensave monitor` loop until `Ctrl+C`, `q`,
/// or a cooperative cancellation signal arrives.
pub(super) fn run_interactive() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            NON_TTY_ERROR_MSG,
        ));
    }

    let Some(mut activity) = LiveActivity::open()? else {
        eprintln!("{ALREADY_RUNNING_MSG}");
        return Ok(());
    };

    let mut session = TerminalSession::enter()?;
    let loop_result = run_event_loop(&mut session.terminal, &mut activity);
    let restore_result = session.restore();

    loop_result.and(restore_result)
}

fn run_event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    activity: &mut LiveActivity,
) -> io::Result<()> {
    let mut cost_cache = CostCache::new();
    let mut dashboard = Dashboard::default();
    let mut dirty = true;

    while !crate::cancel::is_requested() {
        let refresh = activity.refresh();
        let activity_stale = refresh.is_err();
        if activity_stale != dashboard.activity_stale {
            dashboard.activity_stale = activity_stale;
            dirty = true;
        }
        dirty |= refresh.unwrap_or(false);

        if let Some(updated) = activity.take_accounting() {
            if updated.refreshed_at.is_some() || cost_cache.refreshed_at.is_none() {
                cost_cache = updated;
            }
            dashboard.accounting_loaded = true;
            dirty = true;
        }
        let cost_stale = cost_cache.refreshed_at.is_some() && cost_cache.is_stale();
        if dashboard.accounting_stale != cost_stale {
            dashboard.accounting_stale = cost_stale;
            dirty = true;
        }

        if dirty {
            terminal.draw(|frame| dashboard.render(frame, &activity.state, &cost_cache))?;
            dirty = false;
        }

        if event::poll(POLL_INTERVAL)? {
            loop {
                let action = classify_event(&event::read()?);
                if action == MonitorAction::Quit {
                    return Ok(());
                }
                dirty |= dashboard.apply_action(action, &mut activity.state);
                if !event::poll(std::time::Duration::ZERO)? {
                    break;
                }
            }
        }
    }

    Ok(())
}
