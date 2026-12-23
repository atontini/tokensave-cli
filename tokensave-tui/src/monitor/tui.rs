//! Ratatui rendering and Crossterm terminal lifecycle for `tokensave monitor`.

use crossterm::event::{self, Event, KeyEvent};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, IsTerminal, Stdout};

use std::time::{Duration, Instant};

use super::dashboard::Dashboard;
use super::input::{MonitorAction, classify_event};
use crate::terminal::TerminalSession;
use crate::theme::Theme;
use crate::{AccountingReport, Activity, HistoryRange};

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
    let theme = Theme::detect();
    let mut dirty = true;

    while !is_cancelled() {
        dirty |= view.refresh(activity);
        if dirty {
            terminal.draw(|frame| view.render(frame, frame.area(), activity, theme))?;
            dirty = false;
        }

        if event::poll(POLL_INTERVAL)? {
            loop {
                let event = event::read()?;
                let filter_input = match event {
                    Event::Key(key) => view.handle_filter_key(key),
                    _ => None,
                };
                if let Some(changed) = filter_input {
                    dirty |= changed;
                } else {
                    let action = classify_event(&event);
                    if action == MonitorAction::Quit {
                        return Ok(());
                    }
                    dirty |= view.apply_action(action, activity);
                }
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
    accounting_received_at: Option<Instant>,
    history_requested: Option<(HistoryRange, Instant)>,
}

impl MonitorView {
    pub(crate) fn handle_filter_key(&mut self, key: KeyEvent) -> Option<bool> {
        self.dashboard.handle_filter_key(key)
    }

    pub(crate) fn refresh(&mut self, activity: &mut impl Activity) -> bool {
        let refresh = activity.refresh();
        let stale = refresh.is_err();
        let mut dirty = self.dashboard.activity_stale != stale || refresh.unwrap_or(false);
        self.dashboard.activity_stale = stale;

        if let Some(updated) = activity.accounting_update() {
            if let Some(report) = updated {
                self.report = Some(report);
                self.accounting_received_at = Some(Instant::now());
            }
            self.dashboard.accounting_loaded = true;
            dirty = true;
        }

        let cost_stale = self
            .accounting_received_at
            .is_some_and(|at| at.elapsed() > ACCOUNTING_REFRESH_INTERVAL);
        dirty |= self.dashboard.accounting_stale != cost_stale;
        self.dashboard.accounting_stale = cost_stale;
        let history = &mut self.dashboard.history;
        if let Some((range, report)) = activity.history_update()
            && range == history.range
        {
            if let Some(report) = report {
                history.report = Some(report);
                history.stale = false;
                history.unavailable = false;
            } else {
                history.stale = history.report.is_some();
                history.unavailable = true;
            }
            dirty = true;
        }
        if (history.open || self.dashboard.trend_visible)
            && self.history_requested.is_none_or(|(range, time)| {
                range != history.range || time.elapsed() >= ACCOUNTING_REFRESH_INTERVAL
            })
        {
            history.unavailable = !activity.request_history(history.range);
            self.history_requested = Some((history.range, Instant::now()));
            dirty = true;
        }
        dirty
    }

    pub(crate) fn render(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        activity: &impl Activity,
        theme: Theme,
    ) {
        self.dashboard
            .render(frame, area, activity, self.report.as_ref(), theme);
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
    use crate::{ActivityRow, HistoryReport};
    use ratatui::backend::TestBackend;

    #[derive(Default)]
    struct Requests(Vec<HistoryRange>);

    impl Activity for Requests {
        fn refresh(&mut self) -> io::Result<bool> {
            Ok(false)
        }
        fn incomplete(&self) -> bool {
            false
        }
        fn project_rows(&self) -> Vec<ActivityRow<'_>> {
            Vec::new()
        }
        fn tool_rows(&self, _project: Option<&str>) -> Vec<ActivityRow<'_>> {
            Vec::new()
        }
        fn reset(&mut self) {}
        fn accounting_update(&mut self) -> Option<Option<AccountingReport>> {
            None
        }
        fn request_history(&mut self, range: HistoryRange) -> bool {
            self.0.push(range);
            true
        }
        fn history_update(&mut self) -> Option<(HistoryRange, Option<HistoryReport>)> {
            None
        }
    }

    #[test]
    fn the_live_chart_requests_its_range_once_and_only_when_shown() {
        let mut view = MonitorView::default();
        let mut activity = Requests::default();
        let frame = |view: &mut MonitorView, activity: &mut Requests, width| {
            view.refresh(activity);
            Terminal::new(TestBackend::new(width, 24))
                .unwrap()
                .draw(|frame| view.render(frame, frame.area(), activity, Theme::Monochrome))
                .unwrap();
            view.refresh(activity);
        };
        frame(&mut view, &mut activity, 80);
        assert!(activity.0.is_empty());
        frame(&mut view, &mut activity, 120);
        frame(&mut view, &mut activity, 120);
        assert_eq!(activity.0, [HistoryRange::Today]);

        // The range chosen in History applies to the live chart.
        view.apply_action(MonitorAction::History, &mut activity);
        view.apply_action(MonitorAction::Range, &mut activity);
        view.apply_action(MonitorAction::Back, &mut activity);
        frame(&mut view, &mut activity, 120);
        assert_eq!(activity.0, [HistoryRange::Today, HistoryRange::Week]);
    }
}
