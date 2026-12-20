//! Terminal lifecycle shared by the Ratatui entry points.

use std::io::{self, Stdout, Write};
use std::sync::Once;

use crossterm::cursor::{Hide, Show};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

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
pub(crate) struct TerminalSession {
    pub(crate) terminal: Terminal<CrosstermBackend<Stdout>>,
    restored: bool,
}

impl TerminalSession {
    pub(crate) fn enter() -> io::Result<Self> {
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

    pub(crate) fn restore(&mut self) -> io::Result<()> {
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
