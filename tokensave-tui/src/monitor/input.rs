//! Crossterm event classification for `tokensave monitor`.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MonitorAction {
    Quit,
    Reset,
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    ScrollTop,
    ScrollBottom,
    Redraw,
    FocusNext,
    OpenProject,
    Back,
    Sort,
    Filter,
    History,
    Range,
    Help,
    Noop,
}

/// Translate a Crossterm terminal event into a backend-independent [`MonitorAction`].
///
/// Key-release events are ignored so Windows consoles and terminals using the
/// Kitty keyboard protocol do not trigger each shortcut twice.
pub(crate) fn classify_event(event: &Event) -> MonitorAction {
    match event {
        Event::Key(key) => classify_key_event(*key),
        Event::Resize(_, _) => MonitorAction::Redraw,
        _ => MonitorAction::Noop,
    }
}

fn classify_key_event(key: KeyEvent) -> MonitorAction {
    if key.kind == KeyEventKind::Release {
        return MonitorAction::Noop;
    }

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('c' | 'C') if ctrl => MonitorAction::Quit,
        KeyCode::Char('q' | 'Q') if !ctrl => MonitorAction::Quit,
        KeyCode::Char('r' | 'R') if ctrl => MonitorAction::Reset,
        KeyCode::Tab | KeyCode::BackTab => MonitorAction::FocusNext,
        KeyCode::Enter => MonitorAction::OpenProject,
        KeyCode::Esc => MonitorAction::Back,
        KeyCode::Char('s' | 'S') if !ctrl => MonitorAction::Sort,
        KeyCode::Char('h' | 'H') if !ctrl => MonitorAction::History,
        KeyCode::Char('t' | 'T') if !ctrl => MonitorAction::Range,
        KeyCode::Char('/') if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
            MonitorAction::Filter
        }
        KeyCode::Char('?') => MonitorAction::Help,
        KeyCode::Up => MonitorAction::ScrollUp,
        KeyCode::Down => MonitorAction::ScrollDown,
        KeyCode::PageUp => MonitorAction::PageUp,
        KeyCode::PageDown => MonitorAction::PageDown,
        KeyCode::Home => MonitorAction::ScrollTop,
        KeyCode::End => MonitorAction::ScrollBottom,
        _ => MonitorAction::Noop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_key_release_events_on_windows() {
        let release = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Up,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(classify_event(&release), MonitorAction::Noop);

        let press = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Up,
            KeyModifiers::NONE,
            KeyEventKind::Press,
        ));
        assert_eq!(classify_event(&press), MonitorAction::ScrollUp);
    }

    #[test]
    fn maps_existing_keyboard_shortcuts_and_resize() {
        let ctrl_c = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        let ctrl_r = Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        let pgup = Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        let pgdn = Event::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let down = Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let quit_q = Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        let resize = Event::Resize(100, 30);

        assert_eq!(classify_event(&ctrl_c), MonitorAction::Quit);
        assert_eq!(classify_event(&quit_q), MonitorAction::Quit);
        assert_eq!(classify_event(&ctrl_r), MonitorAction::Reset);
        assert_eq!(classify_event(&pgup), MonitorAction::PageUp);
        assert_eq!(classify_event(&pgdn), MonitorAction::PageDown);
        assert_eq!(classify_event(&down), MonitorAction::ScrollDown);
        assert_eq!(classify_event(&resize), MonitorAction::Redraw);
    }
}
