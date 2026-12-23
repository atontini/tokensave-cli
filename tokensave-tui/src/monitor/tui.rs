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
        dirty |= view.refresh(activity, true);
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

    /// Poll the host. History is only requested while the view is `shown`.
    pub(crate) fn refresh(&mut self, activity: &mut impl Activity, shown: bool) -> bool {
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
        if shown
            && (history.open || self.dashboard.trend_visible)
            && self.history_requested.is_none_or(|(range, time)| {
                range != history.range || time.elapsed() >= ACCOUNTING_REFRESH_INTERVAL
            })
        {
            if !activity.request_history(history.range) {
                history.stale = history.report.is_some();
                history.unavailable = true;
            }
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
    use crate::{ActivityRow, HistoricalBucket, HistoricalUsage, HistoryReport};
    use ratatui::backend::TestBackend;

    #[derive(Default)]
    struct Requests {
        ranges: Vec<HistoryRange>,
        result: Option<(HistoryRange, Option<HistoryReport>)>,
        closed: bool,
    }

    fn report(cost: f64) -> HistoryReport {
        HistoryReport {
            start_unix_seconds: 0,
            end_unix_seconds_exclusive: 5_400,
            bucket_seconds: 3_600,
            buckets: vec![
                HistoricalBucket {
                    start_unix_seconds: 0,
                    end_unix_seconds_exclusive: 3_600,
                    usage: HistoricalUsage::default(),
                },
                HistoricalBucket {
                    start_unix_seconds: 3_600,
                    end_unix_seconds_exclusive: 5_400,
                    usage: HistoricalUsage {
                        estimated_cost_usd: Some(cost),
                        ..Default::default()
                    },
                },
            ],
            providers: Vec::new(),
            models: Vec::new(),
            model_count: 0,
            tools: Vec::new(),
            tool_count: 0,
            performance: Vec::new(),
        }
    }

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
            self.ranges.push(range);
            !self.closed
        }
        fn history_update(&mut self) -> Option<(HistoryRange, Option<HistoryReport>)> {
            self.result.take()
        }
    }

    fn screen(view: &mut MonitorView, activity: &mut Requests, width: u16) -> String {
        view.refresh(activity, true);
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), activity, Theme::Monochrome))
            .unwrap();
        view.refresh(activity, true);
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn the_live_chart_requests_its_range_once_and_only_when_shown() {
        let mut view = MonitorView::default();
        let mut activity = Requests::default();
        screen(&mut view, &mut activity, 80);
        assert!(activity.ranges.is_empty());
        screen(&mut view, &mut activity, 120);
        screen(&mut view, &mut activity, 120);
        assert_eq!(activity.ranges, [HistoryRange::Today]);

        // An old result is refreshed, but not while another view is open.
        view.history_requested = Instant::now()
            .checked_sub(ACCOUNTING_REFRESH_INTERVAL)
            .map(|time| (HistoryRange::Today, time));
        assert!(view.history_requested.is_some());
        view.refresh(&mut activity, false);
        assert_eq!(activity.ranges.len(), 1);
        view.refresh(&mut activity, true);
        assert_eq!(activity.ranges, [HistoryRange::Today; 2]);
        activity.ranges.pop();

        // The range chosen in History applies to the live chart.
        view.apply_action(MonitorAction::History, &mut activity);
        view.apply_action(MonitorAction::Range, &mut activity);
        view.apply_action(MonitorAction::Back, &mut activity);
        screen(&mut view, &mut activity, 120);
        assert_eq!(activity.ranges, [HistoryRange::Today, HistoryRange::Week]);
    }

    #[test]
    fn the_live_chart_keeps_old_history_after_a_failure_and_marks_it() {
        let mut view = MonitorView::default();
        let mut activity = Requests::default();
        assert!(screen(&mut view, &mut activity, 120).contains("Loading history"));
        activity.result = Some((HistoryRange::Today, None));
        assert!(screen(&mut view, &mut activity, 120).contains("History unavailable"));
        // A retry does not hide the failure.
        view.history_requested = None;
        assert!(screen(&mut view, &mut activity, 120).contains("History unavailable"));

        // A late result for another range is ignored.
        activity.result = Some((HistoryRange::Week, Some(report(9.0))));
        assert!(!screen(&mut view, &mut activity, 120).contains("$9.00"));

        activity.result = Some((HistoryRange::Today, Some(report(2.5))));
        let live = screen(&mut view, &mut activity, 120);
        assert!(live.contains("Est. USD peak $2.50"), "{live}");
        assert!(live.contains(".#"), "{live}");
        assert!(live.contains("last bin partial"), "{live}");
        assert!(!live.contains("Stale"), "{live}");

        activity.result = Some((HistoryRange::Today, None));
        let failed = screen(&mut view, &mut activity, 120);
        assert!(
            failed.contains("peak $2.50") && failed.contains("Stale"),
            "{failed}"
        );

        // So does a host that no longer accepts requests.
        activity.result = Some((HistoryRange::Today, Some(report(2.5))));
        assert!(!screen(&mut view, &mut activity, 120).contains("Stale"));
        activity.closed = true;
        view.history_requested = None;
        view.refresh(&mut activity, true);
        assert!(screen(&mut view, &mut activity, 120).contains("Stale"));
    }
}
