//! Bridge the CLI's live activity and accounting to the Ratatui frontend.

use std::io::{self, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self as std_mpsc, TryRecvError};
use std::sync::Arc;

use tokensave_tui::{
    AccountingReport, AccountingWindow, Activity, ActivityRow, CoverageState, DoctorSection,
    GainFilter, GainOptions, HistoryRange, HistoryReport, SourceCoverage, View,
};
use tokio::sync::{mpsc, watch};

use super::constants::ALREADY_RUNNING_MSG;
use super::live::LiveMonitor;
use super::report::{AccountingWindow as LocalWindow, ActivityRow as LocalRow};
use super::MonitorAction;
use crate::accounting::parser::CoverageState as LocalCoverage;

/// Background OS thread running synchronous read-only Doctor checks outside the
/// Tokio runtime so quitting the TUI never blocks on an in-flight file or Git
/// check during Tokio runtime shutdown.
struct DoctorLoad {
    cancelled: Arc<AtomicBool>,
    receiver: std_mpsc::Receiver<Vec<DoctorSection>>,
}

impl DoctorLoad {
    fn spawn() -> io::Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let (sender, receiver) = std_mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("tokensave-tui-doctor".to_owned())
            .spawn(move || {
                let report = crate::doctor::collect_read_only_cancellable(&worker_cancelled);
                if !worker_cancelled.load(Ordering::Relaxed) {
                    let _ = sender.send(report.into_tui());
                }
            })?;
        Ok(Self {
            cancelled,
            receiver,
        })
    }
}

impl Drop for DoctorLoad {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// Open the shared shell using the CLI's live monitor feed.
pub fn run_app(view: View) -> io::Result<()> {
    run_app_for_project(view, None)
}

/// Open the shared shell with an optional directory for the Status view.
pub fn run_app_for_project(view: View, project: Option<&str>) -> io::Result<()> {
    run_app_with_gain(
        view,
        project,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
    )
}

/// Run the shell with an initial scope and date filter for Gain.
pub fn run_app_with_gain(view: View, project: Option<&str>, gain: GainFilter) -> io::Result<()> {
    // Report a busy feed on direct entry before entering the alternate screen.
    let mut initial_activity =
        if view == View::Monitor && io::stdin().is_terminal() && io::stdout().is_terminal() {
            let Some(feed) = RatatuiActivity::open()? else {
                eprintln!("{ALREADY_RUNNING_MSG}");
                return Ok(());
            };
            Some(feed)
        } else {
            None
        };
    // Dropping `status_load` aborts the async Status query; dropping `doctor_load`
    // flags cancellation on its detached OS thread without blocking shutdown.
    let mut status_load = tokio::task::JoinSet::new();
    let mut doctor_load: Option<DoctorLoad> = None;
    let mut gain_load = tokio::task::JoinSet::new();
    let mut in_flight = None;
    tokensave_tui::run_app(
        view,
        || match initial_activity.take() {
            Some(feed) => Ok(Some(feed)),
            None => RatatuiActivity::open(),
        },
        || {
            if status_load.is_empty() {
                status_load.spawn(crate::status_report::collect(project.map(str::to_owned)));
            }
            status_load.try_join_next().map(|result| match result {
                Ok(Ok(report)) => Ok(report.into()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(format!("Project status task failed: {error}")),
            })
        },
        || poll_doctor_load(&mut doctor_load),
        GainOptions {
            ranges: crate::gain_report::RANGES,
            initial: gain,
        },
        |filter| {
            if in_flight != Some(filter) {
                gain_load = tokio::task::JoinSet::new();
            }
            if gain_load.is_empty() {
                gain_load.spawn(crate::gain_report::collect(
                    project.map(str::to_owned),
                    filter.all,
                    filter.range,
                ));
                in_flight = Some(filter);
            }
            gain_load.try_join_next().map(|result| match result {
                Ok(Ok(report)) => Ok(report.into()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(format!("Savings report task failed: {error}")),
            })
        },
        crate::cancel::is_requested,
    )
}

fn poll_doctor_load(
    doctor_load: &mut Option<DoctorLoad>,
) -> Option<Result<Vec<DoctorSection>, String>> {
    if doctor_load.is_none() {
        match DoctorLoad::spawn() {
            Ok(load) => *doctor_load = Some(load),
            Err(error) => return Some(Err(format!("Doctor task failed: {error}"))),
        }
    }
    let result = match doctor_load.as_ref()?.receiver.try_recv() {
        Ok(sections) => Some(Ok(sections)),
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => {
            Some(Err("Doctor task failed: worker disconnected".to_owned()))
        }
    };
    *doctor_load = None;
    result
}

struct RatatuiActivity {
    live: LiveMonitor,
    history_requests: watch::Sender<Option<HistoryRange>>,
    history_results: mpsc::Receiver<(HistoryRange, Option<HistoryReport>)>,
    history_task: tokio::task::JoinHandle<()>,
}

impl RatatuiActivity {
    fn open() -> io::Result<Option<Self>> {
        let Some(live) = LiveMonitor::open()? else {
            return Ok(None);
        };
        let (history_requests, requests) = watch::channel(None);
        let (results, history_results) = mpsc::channel(1);
        let history_task = tokio::spawn(super::history::live::serve(requests, results));
        Ok(Some(Self {
            live,
            history_requests,
            history_results,
            history_task,
        }))
    }
}

impl Drop for RatatuiActivity {
    fn drop(&mut self) {
        self.history_task.abort();
    }
}

impl Activity for RatatuiActivity {
    fn refresh(&mut self) -> io::Result<bool> {
        self.live.refresh()
    }

    fn incomplete(&self) -> bool {
        self.live.state.incomplete
    }

    fn project_rows(&self) -> Vec<ActivityRow<'_>> {
        self.live
            .state
            .project_rows()
            .into_iter()
            .map(activity_row)
            .collect()
    }

    fn tool_rows(&self, project: Option<&str>) -> Vec<ActivityRow<'_>> {
        self.live
            .state
            .tool_rows(project)
            .into_iter()
            .map(activity_row)
            .collect()
    }

    fn reset(&mut self) {
        self.live.state.apply_action(MonitorAction::Reset);
    }

    fn accounting_update(&mut self) -> Option<Option<AccountingReport>> {
        let cache = self.live.poll_accounting()?;
        Some(cache.report().map(|report| {
            AccountingReport {
                updated_at: report.today_utc.end_unix_seconds,
                today_utc: accounting_window(report.today_utc),
                rolling_7_days: accounting_window(report.rolling_7_days),
                lifetime_estimated_tokens_saved: report.lifetime_estimated_tokens_saved,
                droid_raw_tokens_7_days: report.droid_raw_tokens_7_days,
                top_model_today: report.top_model_today.map(str::to_owned),
                top_model_today_accounted_usd: report.top_model_today_accounted_usd,
                provider_coverage: report
                    .provider_coverage
                    .iter()
                    .map(|source| SourceCoverage {
                        agent: source.agent.to_owned(),
                        state: match source.state {
                            LocalCoverage::Complete => CoverageState::Complete,
                            LocalCoverage::Partial => CoverageState::Partial,
                            LocalCoverage::Absent => CoverageState::Absent,
                        },
                    })
                    .collect(),
            }
        }))
    }

    fn request_history(&mut self, range: HistoryRange) -> bool {
        self.history_requests.send(Some(range)).is_ok()
    }

    fn history_update(&mut self) -> Option<(HistoryRange, Option<HistoryReport>)> {
        self.history_results.try_recv().ok()
    }
}

fn activity_row(row: LocalRow<'_>) -> ActivityRow<'_> {
    ActivityRow {
        name: row.name,
        estimated_tokens_saved: row.estimated_tokens_saved,
    }
}

fn accounting_window(window: LocalWindow) -> AccountingWindow {
    AccountingWindow {
        estimated_cost_usd: window.estimated_cost_usd,
        reported_pi_cost_usd: window.reported_pi_cost_usd,
        reported_augment_subagent_cost_usd: window.reported_augment_subagent_cost_usd,
        droid_credits: window.droid_credits,
        copilot_nano_aiu: window.copilot_nano_aiu,
    }
}
