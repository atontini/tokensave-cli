//! Ratatui rendering and Crossterm terminal lifecycle for `tokensave monitor`.

use std::io::{self, IsTerminal, Stdout, Write};
use std::sync::Once;

use crossterm::cursor::{Hide, Show};
use crossterm::event;
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use std::time::{Duration, Instant};

use super::dashboard::Dashboard;
use super::input::{MonitorAction, classify_event};
use crate::Activity;

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const ACCOUNTING_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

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

/// Open the Ratatui monitor until the user quits or the host requests cancellation.
///
/// The activity factory runs after the interactive terminal check. Return
/// `None` if another instance owns the feed lock.
pub fn run<A: Activity>(
    init_activity: impl FnOnce() -> io::Result<Option<A>>,
    is_cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "tokensave monitor requires an interactive terminal (TTY); use `tokensave monitor --json` in non-interactive environments",
        ));
    }

    let Some(mut activity) = init_activity()? else {
        eprintln!("Monitor already running.");
        return Ok(());
    };

    let mut session = TerminalSession::enter()?;
    let loop_result = run_event_loop(&mut session.terminal, &mut activity, is_cancelled);
    let restore_result = session.restore();
    loop_result.and(restore_result)
}

fn run_event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    activity: &mut impl Activity,
    is_cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    let mut accounting_report = None;
    let mut accounting_received_at = None;
    let mut dashboard = Dashboard::default();
    let mut dirty = true;

    while !is_cancelled() {
        let refresh = activity.refresh();
        let activity_stale = refresh.is_err();
        if activity_stale != dashboard.activity_stale {
            dashboard.activity_stale = activity_stale;
            dirty = true;
        }
        dirty |= refresh.unwrap_or(false);

        if let Some(updated) = activity.accounting_update() {
            if let Some(report) = updated {
                accounting_report = Some(report);
                accounting_received_at = Some(Instant::now());
            }
            dashboard.accounting_loaded = true;
            dirty = true;
        }
        let cost_stale =
            accounting_received_at.is_some_and(|at| at.elapsed() > ACCOUNTING_REFRESH_INTERVAL);
        if dashboard.accounting_stale != cost_stale {
            dashboard.accounting_stale = cost_stale;
            dirty = true;
        }

        if dirty {
            terminal.draw(|frame| dashboard.render(frame, activity, accounting_report.as_ref()))?;
            dirty = false;
        }

        if event::poll(POLL_INTERVAL)? {
            loop {
                let action = classify_event(&event::read()?);
                if action == MonitorAction::Quit {
                    return Ok(());
                }
                dirty |= dashboard.apply_action(action, activity);
                if !event::poll(std::time::Duration::ZERO)? {
                    break;
                }
            }
        }
    }

    Ok(())
}
