//! CLI host adapter for the live ring buffer and shared accounting report.

use std::{fs, io};

use tokensave_tui::{HistoryRange, HistoryReport};
use tokio::sync::{mpsc, watch};

use super::constants::COST_REFRESH_INTERVAL;
use super::cost::{collect_cost, CostCache};
use super::report::{AccountingWindow, ActivityRow};
use super::ring::{acquire_monitor_lock, ensure_mmap_at, global_tokensave_dir, MmapReader};
use super::state::{MonitorAction, MonitorState};
use crate::accounting::parser::CoverageState;

pub(super) struct LiveActivity {
    _instance_lock: fs::File,
    reader: MmapReader,
    last_index: u64,
    state: MonitorState,
    accounting: tokio::sync::mpsc::Receiver<CostCache>,
    accounting_task: tokio::task::JoinHandle<()>,
    history_requests: watch::Sender<Option<HistoryRange>>,
    history_results: mpsc::Receiver<(HistoryRange, Option<HistoryReport>)>,
    history_task: tokio::task::JoinHandle<()>,
}

impl LiveActivity {
    pub(super) fn open() -> io::Result<Option<Self>> {
        let dir = global_tokensave_dir().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "cannot resolve home directory")
        })?;
        fs::create_dir_all(&dir)?;
        let Some(instance_lock) = acquire_monitor_lock(&dir)? else {
            return Ok(None);
        };
        ensure_mmap_at(&dir)?;

        let reader = MmapReader::open_at(&dir)?;
        let (initial_entries, last_index) = reader.collect_initial_entries();
        let mut state = MonitorState::new();
        state.incomplete = last_index > reader.capacity() as u64;
        state.ingest_initial(&initial_entries);

        let (sender, accounting) = tokio::sync::mpsc::channel(1);
        let accounting_task = tokio::spawn(async move {
            loop {
                if sender.send(collect_cost().await).await.is_err() {
                    break;
                }
                tokio::time::sleep(COST_REFRESH_INTERVAL).await;
            }
        });
        let (history_requests, requests) = watch::channel(None);
        let (results, history_results) = mpsc::channel(1);
        let history_task = tokio::spawn(super::history::live::serve(requests, results));

        Ok(Some(Self {
            _instance_lock: instance_lock,
            reader,
            last_index,
            state,
            accounting,
            accounting_task,
            history_requests,
            history_results,
            history_task,
        }))
    }

    fn refresh(&mut self) -> io::Result<bool> {
        self.reader.refresh()?;
        let previous = self.last_index;
        let entries = self.reader.collect_new_entries(&mut self.last_index);
        let lost = self.last_index.saturating_sub(previous) > self.reader.capacity() as u64;
        let incomplete = self.state.incomplete;
        self.state.incomplete |= lost;
        Ok(self.state.ingest_live(&entries) || self.state.incomplete != incomplete)
    }

    fn take_accounting(&mut self) -> Option<CostCache> {
        self.accounting.try_recv().ok()
    }
}

impl Drop for LiveActivity {
    fn drop(&mut self) {
        self.accounting_task.abort();
        self.history_task.abort();
    }
}

impl tokensave_tui::Activity for LiveActivity {
    fn refresh(&mut self) -> io::Result<bool> {
        LiveActivity::refresh(self)
    }

    fn incomplete(&self) -> bool {
        self.state.incomplete
    }

    fn project_rows(&self) -> Vec<tokensave_tui::ActivityRow<'_>> {
        self.state
            .project_rows()
            .into_iter()
            .map(Into::into)
            .collect()
    }

    fn tool_rows(&self, project: Option<&str>) -> Vec<tokensave_tui::ActivityRow<'_>> {
        self.state
            .tool_rows(project)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    fn reset(&mut self) {
        self.state.apply_action(MonitorAction::Reset);
    }

    fn accounting_update(&mut self) -> Option<Option<tokensave_tui::AccountingReport>> {
        let cache = self.take_accounting()?;
        Some(cache.report().map(|report| {
            tokensave_tui::AccountingReport {
                updated_at: report.today_utc.end_unix_seconds,
                today_utc: report.today_utc.into(),
                rolling_7_days: report.rolling_7_days.into(),
                lifetime_estimated_tokens_saved: report.lifetime_estimated_tokens_saved,
                provider_coverage: report
                    .provider_coverage
                    .iter()
                    .map(|coverage| tokensave_tui::SourceCoverage {
                        agent: coverage.agent.to_owned(),
                        state: match coverage.state {
                            CoverageState::Complete => tokensave_tui::CoverageState::Complete,
                            CoverageState::Partial => tokensave_tui::CoverageState::Partial,
                            CoverageState::Absent => tokensave_tui::CoverageState::Absent,
                        },
                    })
                    .collect(),
                droid_raw_tokens_7_days: report.droid_raw_tokens_7_days,
                top_model_today: report.top_model_today.map(str::to_owned),
                top_model_today_accounted_usd: report.top_model_today_accounted_usd,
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

impl<'a> From<ActivityRow<'a>> for tokensave_tui::ActivityRow<'a> {
    fn from(row: ActivityRow<'a>) -> Self {
        Self {
            name: row.name,
            estimated_tokens_saved: row.estimated_tokens_saved,
        }
    }
}

impl From<AccountingWindow> for tokensave_tui::AccountingWindow {
    fn from(window: AccountingWindow) -> Self {
        Self {
            estimated_cost_usd: window.estimated_cost_usd,
            reported_pi_cost_usd: window.reported_pi_cost_usd,
            reported_augment_subagent_cost_usd: window.reported_augment_subagent_cost_usd,
            droid_credits: window.droid_credits,
            copilot_nano_aiu: window.copilot_nano_aiu,
        }
    }
}
