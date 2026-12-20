//! Ratatui rendering and Crossterm terminal lifecycle for `tokensave monitor`.

use crossterm::event;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, IsTerminal, Stdout};

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::dashboard::Dashboard;
use super::input::{MonitorAction, classify_event};
use crate::terminal::TerminalSession;
use crate::{AccountingReport, Activity};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const ACCOUNTING_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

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
    let mut view = MonitorView::default();
    let mut dirty = true;

    while !is_cancelled() {
        dirty |= view.refresh(activity);
        if dirty {
            terminal.draw(|frame| view.render(frame, frame.area(), activity))?;
            dirty = false;
        }

        if event::poll(POLL_INTERVAL)? {
            loop {
                let action = classify_event(&event::read()?);
                if action == MonitorAction::Quit {
                    return Ok(());
                }
                dirty |= view.apply_action(action, activity);
                if !event::poll(std::time::Duration::ZERO)? {
                    break;
                }
            }
        }
    }

    Ok(())
}

/// Live presentation state retained while the user visits another tab.
#[derive(Default)]
pub(crate) struct MonitorView {
    dashboard: Dashboard,
    report: Option<AccountingReport>,
}

impl MonitorView {
    pub(crate) fn refresh(&mut self, activity: &mut impl Activity) -> bool {
        let refresh = activity.refresh();
        let stale = refresh.is_err();
        let mut dirty = self.dashboard.activity_stale != stale || refresh.unwrap_or(false);
        self.dashboard.activity_stale = stale;

        if let Some(updated) = activity.accounting_update() {
            if let Some(report) = updated {
                self.report = Some(report);
            }
            self.dashboard.accounting_loaded = true;
            dirty = true;
        }

        let cost_stale = self.report.as_ref().is_some_and(|report| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .saturating_sub(Duration::from_secs(report.updated_at))
                > ACCOUNTING_REFRESH_INTERVAL
        });
        dirty |= self.dashboard.accounting_stale != cost_stale;
        self.dashboard.accounting_stale = cost_stale;
        dirty
    }

    pub(crate) fn render(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        activity: &impl Activity,
    ) {
        self.dashboard
            .render(frame, area, activity, self.report.as_ref());
    }

    pub(crate) fn apply_action(
        &mut self,
        action: MonitorAction,
        activity: &mut impl Activity,
    ) -> bool {
        self.dashboard.apply_action(action, activity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ActivityRow;

    struct AccountingFeed(Option<AccountingReport>);

    impl Activity for AccountingFeed {
        fn refresh(&mut self) -> io::Result<bool> {
            Ok(false)
        }

        fn incomplete(&self) -> bool {
            false
        }

        fn project_rows(&self) -> Vec<ActivityRow<'_>> {
            Vec::new()
        }

        fn tool_rows(&self, _: Option<&str>) -> Vec<ActivityRow<'_>> {
            Vec::new()
        }

        fn reset(&mut self) {}

        fn accounting_update(&mut self) -> Option<Option<AccountingReport>> {
            self.0.take().map(Some)
        }
    }

    #[test]
    fn old_accounting_is_stale_on_arrival_and_fresh_report_clears_it() {
        let mut view = MonitorView::default();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut feed = AccountingFeed(Some(AccountingReport {
            updated_at: now - 60,
            ..AccountingReport::default()
        }));
        assert!(view.refresh(&mut feed));
        assert!(view.dashboard.accounting_stale);

        feed.0 = Some(AccountingReport {
            updated_at: now,
            ..AccountingReport::default()
        });
        assert!(view.refresh(&mut feed));
        assert!(!view.dashboard.accounting_stale);
    }
}
