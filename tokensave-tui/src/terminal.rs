//! Terminal lifecycle shared by the Ratatui entry points.

use std::io::{self, Stdout, Write};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

static PANIC_HOOK_ONCE: Once = Once::new();
// The panic hook runs before the session is dropped. Only one cleanup path
// should pop the flags, since another pop could change the caller's mode.
static KEYBOARD_ENHANCEMENT_PUSHED: AtomicBool = AtomicBool::new(false);

/// Restore the terminal before delegating to the previous panic hook.
fn ensure_panic_restore_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = restore_terminal(&mut io::stdout());
            previous(info);
        }));
    });
}

fn restore_terminal(out: &mut impl Write) -> io::Result<()> {
    let keyboard_result = if KEYBOARD_ENHANCEMENT_PUSHED.swap(false, Ordering::Relaxed) {
        execute!(out, PopKeyboardEnhancementFlags)
    } else {
        Ok(())
    };
    let screen_result = execute!(out, Show, LeaveAlternateScreen);
    let raw_result = terminal::disable_raw_mode();
    keyboard_result.and(screen_result).and(raw_result)
}

/// RAII session managing raw mode, the alternate screen, and keyboard enhancement.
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
            let _ = restore_terminal(&mut stdout);
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        let terminal = match Terminal::new(backend) {
            Ok(terminal) => terminal,
            Err(err) => {
                let _ = restore_terminal(&mut io::stdout());
                return Err(err);
            }
        };
        let mut session = Self {
            terminal,
            restored: false,
        };
        // Probe before reading input. Unsupported terminals and probe errors,
        // including a timeout, use ordinary keyboard input.
        if terminal::supports_keyboard_enhancement().unwrap_or(false) {
            execute!(
                session.terminal.backend_mut(),
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )?;
            KEYBOARD_ENHANCEMENT_PUSHED.store(true, Ordering::Relaxed);
        }
        Ok(session)
    }

    pub(crate) fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        self.restored = true;
        restore_terminal(self.terminal.backend_mut())
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}
