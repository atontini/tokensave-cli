//! Bridge the CLI's live activity and accounting to the Ratatui frontend.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self as std_mpsc, TryRecvError};
use std::sync::Arc;

use tokensave_tui::{
    AccountingReport, AccountingWindow, Activity, ActivityRow, AppHost, AppOptions, BranchReport,
    CostOptions, CostReport, CoverageState, DoctorSection, GainFilter, GainOptions, GainReport,
    HistoryRange, HistoryReport, IndexChange, MemoryReport, ProjectIndex, ProjectRow, ServerRow,
    SourceCoverage, StatusReport, View,
};
use tokensave_tui::{
    CleanOutcome, CleanPreview, CleanRequest, CleanUpdate, InstallRequest, InstallUpdate,
    QualityRequest, QualityUpdate, ToolRequest, ToolUpdate, VerifyReport, VulnReachabilityReport,
    VulnRequest,
};
use tokio::sync::{mpsc, watch};

use super::constants::ALREADY_RUNNING_MSG;
use super::live::LiveMonitor;
use super::report::{AccountingWindow as LocalWindow, ActivityRow as LocalRow};
use super::MonitorAction;
use crate::accounting::parser::CoverageState as LocalCoverage;
use crate::profile::report_view;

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

/// Background worker for vulnerability reachability checks. A detached thread
/// owns the runtime, so a running OSV request cannot delay TUI exit. Dropping
/// the load cancels it: no further request is sent and its result is discarded.
struct VulnLoad {
    request: VulnRequest,
    cancelled: Arc<AtomicBool>,
    _cancel: tokio::sync::oneshot::Sender<()>,
    receiver: std_mpsc::Receiver<(VulnRequest, crate::errors::Result<VulnReachabilityReport>)>,
}

impl VulnLoad {
    /// The thread holds `online_slot` until its last request has ended, also
    /// when the check was cancelled.
    fn spawn(
        request: VulnRequest,
        project: Option<String>,
        online_slot: Option<Arc<()>>,
    ) -> io::Result<Self> {
        let (cancel, cancel_rx) = tokio::sync::oneshot::channel();
        let (sender, receiver) = std_mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        std::thread::Builder::new()
            .name("tokensave-tui-vuln".to_owned())
            .spawn(move || {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                let runtime = match crate::host_services::cancellable_runtime(&flag) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = sender.send((request, Err(error.into())));
                        return;
                    }
                };
                let outcome = runtime.block_on(async move {
                    tokio::select! {
                        biased;
                        _ = cancel_rx => None,
                        result = crate::vuln_reachability_report::collect_tui(
                            project,
                            request.online,
                        ) => Some(result),
                    }
                });
                if let Some(result) = outcome {
                    let _ = sender.send((request, result));
                }
                // Waits for a request that is still running.
                drop(runtime);
                drop(online_slot);
            })?;
        Ok(Self {
            request,
            cancelled,
            _cancel: cancel,
            receiver,
        })
    }
}

/// A clone of `slot`, unless an earlier one is still in use.
fn free_slot(slot: &Arc<()>) -> Option<Arc<()>> {
    (Arc::strong_count(slot) == 1).then(|| Arc::clone(slot))
}

impl Drop for VulnLoad {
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
    run_app_with_filters(
        view,
        project,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions::default(),
    )
}

/// Run the shell with an initial scope and date filter for Gain.
pub fn run_app_with_gain(view: View, project: Option<&str>, gain: GainFilter) -> io::Result<()> {
    run_app_with_filters(
        view,
        project,
        gain,
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions::default(),
    )
}

/// Run the shell with an initial time range for Cost.
pub fn run_app_with_cost(view: View, cost_range: &'static str) -> io::Result<()> {
    run_app_with_filters(
        view,
        None,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        cost_range,
        ReportOptions::default(),
    )
}

#[derive(Clone, Default)]
struct CleanScope {
    global: bool,
    project: Option<PathBuf>,
    dry_run: bool,
}

#[derive(Default)]
struct ReportOptions {
    clean_scope: CleanScope,
    verify_deep: bool,
    tools_all: bool,
    profile: report_view::Options,
    discover_since: Option<&'static str>,
    vuln_online: bool,
    explore_branch: Option<String>,
    explore_query: Option<String>,
    install_local: bool,
    quality_base: Option<String>,
    quality_target: Option<String>,
    quality_options: crate::quality_diff::QualityOptions,
    bench: BenchSettings,
}

#[derive(Clone)]
struct BenchSettings {
    queries: Option<String>,
    max_nodes: usize,
}

impl Default for BenchSettings {
    fn default() -> Self {
        Self {
            queries: None,
            max_nodes: crate::bench::BenchOptions::default().max_nodes,
        }
    }
}

/// Open Clean with the scope provided by the CLI.
pub fn run_app_with_clean(global: bool, project: Option<PathBuf>, dry_run: bool) -> io::Result<()> {
    run_app_with_filters(
        View::Clean,
        None,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            clean_scope: CleanScope {
                global,
                project,
                dry_run,
            },
            ..ReportOptions::default()
        },
    )
}

/// Open Verify for the selected project and initial check depth.
pub fn run_app_with_verify(project: Option<&str>, deep: bool) -> io::Result<()> {
    run_app_with_filters(
        View::Verify,
        project,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            verify_deep: deep,
            ..ReportOptions::default()
        },
    )
}

/// Open the tool catalog for the selected project.
pub fn run_app_with_tools(project: Option<&str>, all: bool) -> io::Result<()> {
    run_app_with_filters(
        View::Tools,
        project,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            tools_all: all,
            ..ReportOptions::default()
        },
    )
}

/// Open the profiling report using the selected scope and filters.
pub fn run_app_with_profile(profile: report_view::Options) -> io::Result<()> {
    run_app_with_filters(
        View::ProfileReport,
        None,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            profile,
            ..ReportOptions::default()
        },
    )
}

/// Open Discover for the requested time window.
pub fn run_app_with_discover(since: &str) -> io::Result<()> {
    let discover_since = crate::discover_report::RANGES
        .iter()
        .copied()
        .find(|&range| range == since);
    run_app_with_filters(
        View::Discover,
        None,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            discover_since,
            ..ReportOptions::default()
        },
    )
}

/// Open Vulnerability Reachability for the selected project and initial network mode.
pub fn run_app_with_vuln_reachability(project: Option<&str>, online: bool) -> io::Result<()> {
    run_app_with_filters(
        View::VulnReachability,
        project,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            vuln_online: online,
            ..ReportOptions::default()
        },
    )
}

/// Open Explore with its initial project, branch, and query.
pub fn run_app_with_explore(
    project: Option<&str>,
    branch: Option<String>,
    query: Option<String>,
) -> io::Result<()> {
    run_app_with_filters(
        View::Explore,
        project,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            explore_branch: branch,
            explore_query: query,
            ..ReportOptions::default()
        },
    )
}

/// Open Bench. The benchmark starts only when the user asks for it.
pub fn run_app_with_bench(
    project: Option<&str>,
    queries: Option<String>,
    max_nodes: usize,
) -> io::Result<()> {
    run_app_with_filters(
        View::Bench,
        project,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            bench: BenchSettings { queries, max_nodes },
            ..ReportOptions::default()
        },
    )
}

/// Open Quality Diff. Without a base, the view asks for both branches.
pub fn run_app_with_quality_diff(
    base: Option<String>,
    target: String,
    options: crate::quality_diff::QualityOptions,
) -> io::Result<()> {
    run_app_with_filters(
        View::QualityDiff,
        None,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            quality_base: base,
            quality_target: Some(target),
            quality_options: options,
            ..ReportOptions::default()
        },
    )
}

/// Open Install in the global scope or for the current project.
pub fn run_app_with_install(local: bool) -> io::Result<()> {
    run_app_with_filters(
        View::Install,
        None,
        GainFilter {
            all: false,
            range: crate::gain_report::DEFAULT_RANGE,
        },
        crate::cost_report::DEFAULT_RANGE,
        ReportOptions {
            install_local: local,
            ..ReportOptions::default()
        },
    )
}

fn run_app_with_filters(
    view: View,
    project: Option<&str>,
    gain: GainFilter,
    cost_range: &'static str,
    report_options: ReportOptions,
) -> io::Result<()> {
    // Report a busy feed on direct entry before entering the alternate screen.
    let initial_activity =
        if view == View::Monitor && io::stdin().is_terminal() && io::stdout().is_terminal() {
            let Some(feed) = RatatuiActivity::open()? else {
                eprintln!("{ALREADY_RUNNING_MSG}");
                return Ok(());
            };
            Some(feed)
        } else {
            None
        };
    let options = AppOptions {
        initial_view: view,
        gain: GainOptions {
            ranges: crate::gain_report::RANGES,
            initial: gain,
        },
        cost: CostOptions {
            ranges: crate::cost_report::RANGES,
            initial_range: cost_range,
        },
        verify_deep: report_options.verify_deep,
        explore_query: report_options.explore_query,
        discover_ranges: crate::discover_report::RANGES,
        discover_since: report_options
            .discover_since
            .unwrap_or(crate::discover_report::DEFAULT_RANGE),
        vuln_online: report_options.vuln_online,
        install_local: report_options.install_local,
        quality: tokensave_tui::QualityOptions {
            base: report_options.quality_base,
            target: report_options.quality_target,
            settings: super::quality_diff::describe(&report_options.quality_options),
        },
    };
    let mut host = RatatuiHost {
        project: project.map(str::to_owned),
        initial_activity,
        status_load: tokio::task::JoinSet::new(),
        status_index: None,
        projects_load: tokio::task::JoinSet::new(),
        branches_load: tokio::task::JoinSet::new(),
        branches_project: None,
        doctor_load: None,
        servers_load: tokio::task::JoinSet::new(),
        memory_load: tokio::task::JoinSet::new(),
        clean_scope: report_options.clean_scope,
        clean_load: tokio::task::JoinSet::new(),
        install_load: tokio::task::JoinSet::new(),
        quality_options: report_options.quality_options,
        bench_settings: report_options.bench,
        bench_load: None,
        quality_load: tokio::task::JoinSet::new(),
        install_running: std::sync::Arc::default(),
        verify_load: tokio::task::JoinSet::new(),
        tools_all: report_options.tools_all,
        profile_options: report_options.profile,
        profile_load: tokio::task::JoinSet::new(),
        discover_load: tokio::task::JoinSet::new(),
        vuln_load: None,
        explore_branch: report_options.explore_branch,
        explore_load: tokio::task::JoinSet::new(),
        explore_generation: 0,
        explore_slot: Arc::default(),
        vuln_online_slot: Arc::default(),
        tool_load: tokio::task::JoinSet::new(),
        gain_load: tokio::task::JoinSet::new(),
        gain_in_flight: None,
        cost_load: tokio::task::JoinSet::new(),
        cost_in_flight: None,
    };
    tokensave_tui::run_app(options, &mut host)
}

/// Owns at most one in-flight background task per report view. Dropping the
/// host aborts the async report tasks and signals the Doctor worker to stop.
struct RatatuiHost {
    project: Option<String>,
    initial_activity: Option<RatatuiActivity>,
    status_load: tokio::task::JoinSet<crate::errors::Result<crate::status_report::StatusReport>>,
    status_index: Option<ProjectIndex>,
    projects_load:
        tokio::task::JoinSet<crate::errors::Result<Vec<crate::projects_report::ProjectRow>>>,
    branches_load: tokio::task::JoinSet<crate::errors::Result<BranchReport>>,
    branches_project: Option<PathBuf>,
    doctor_load: Option<DoctorLoad>,
    servers_load: tokio::task::JoinSet<io::Result<Vec<ServerRow>>>,
    memory_load: tokio::task::JoinSet<io::Result<crate::memory_report::MemoryReport>>,
    clean_scope: CleanScope,
    clean_load: tokio::task::JoinSet<crate::errors::Result<CleanUpdate>>,
    install_load: tokio::task::JoinSet<crate::errors::Result<InstallUpdate>>,
    quality_options: crate::quality_diff::QualityOptions,
    quality_load: tokio::task::JoinSet<crate::errors::Result<QualityUpdate>>,
    bench_settings: BenchSettings,
    bench_load: Option<crate::bench_report::presentation::Load>,
    install_running: std::sync::Arc<tokio::sync::Mutex<()>>,
    verify_load: tokio::task::JoinSet<io::Result<VerifyReport>>,
    tools_all: bool,
    profile_options: report_view::Options,
    profile_load: tokio::task::JoinSet<crate::errors::Result<tokensave_tui::ProfileReport>>,
    discover_load: tokio::task::JoinSet<crate::errors::Result<tokensave_tui::DiscoverReport>>,
    vuln_load: Option<VulnLoad>,
    explore_branch: Option<String>,
    explore_load:
        tokio::task::JoinSet<Result<tokensave_tui::ExploreUpdate, tokensave_tui::ExploreFailure>>,
    explore_generation: u64,
    /// Cloned by the one Explore read that may run at a time.
    explore_slot: Arc<()>,
    /// Cloned by the one online check that may run at a time.
    vuln_online_slot: Arc<()>,
    tool_load: tokio::task::JoinSet<crate::errors::Result<ToolUpdate>>,
    gain_load: tokio::task::JoinSet<crate::errors::Result<crate::gain_report::GainReport>>,
    gain_in_flight: Option<GainFilter>,
    cost_load: tokio::task::JoinSet<crate::errors::Result<crate::cost_report::CostReport>>,
    cost_in_flight: Option<&'static str>,
}

impl RatatuiHost {
    /// The project whose branches Quality Diff compares.
    fn quality_root(&self) -> PathBuf {
        self.status_index.as_ref().map_or_else(
            || crate::config::resolve_path_with_discovery(self.project.clone()),
            |index| index.path.clone(),
        )
    }
}

/// Whether a newly selected index belongs to the project already open.
fn index_change(previous: &Path, selected: &Path) -> IndexChange {
    let same_project = previous == selected
        || matches!(
            (previous.canonicalize(), selected.canonicalize()),
            (Ok(previous), Ok(selected)) if previous == selected
        );
    if same_project {
        IndexChange::Branch
    } else {
        IndexChange::Project
    }
}

impl AppHost for RatatuiHost {
    type Activity = RatatuiActivity;

    fn init_activity(&mut self) -> io::Result<Option<Self::Activity>> {
        match self.initial_activity.take() {
            Some(feed) => Ok(Some(feed)),
            None => RatatuiActivity::open(),
        }
    }

    fn poll_status(&mut self) -> Option<Result<StatusReport, String>> {
        if self.status_load.is_empty() {
            let project = self.project.clone();
            let index = self.status_index.clone();
            self.status_load.spawn(async move {
                if let Some(index) = index {
                    crate::status_report::collect_index(&index.path, index.branch.as_deref()).await
                } else {
                    crate::status_report::collect(project).await
                }
            });
        }
        self.status_load.try_join_next().map(|result| match result {
            Ok(Ok(report)) => Ok(report.into()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(format!("Project status task failed: {error}")),
        })
    }

    fn select_status_index(&mut self, index: &ProjectIndex) -> IndexChange {
        if self.status_index.as_ref() == Some(index) {
            return IndexChange::Same;
        }
        let previous = self.quality_root();
        self.status_load = tokio::task::JoinSet::new();
        self.status_index = Some(index.clone());
        index_change(&previous, &index.path)
    }

    fn poll_projects(&mut self) -> Option<Result<Vec<ProjectRow>, String>> {
        if self.projects_load.is_empty() {
            self.projects_load.spawn(crate::projects_report::collect());
        }
        self.projects_load
            .try_join_next()
            .map(|result| match result {
                Ok(Ok(rows)) => Ok(rows.into_iter().map(Into::into).collect()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(format!("Projects task failed: {error}")),
            })
    }

    fn poll_branches(&mut self, project: Option<&Path>) -> Option<Result<BranchReport, String>> {
        if self.branches_project.as_deref() != project {
            self.branches_load = tokio::task::JoinSet::new();
            self.branches_project = project.map(Path::to_path_buf);
        }
        if self.branches_load.is_empty() {
            let selected = self.branches_project.clone();
            let initial = self.project.clone();
            self.branches_load.spawn(async move {
                let root =
                    selected.unwrap_or_else(|| crate::config::resolve_path_with_discovery(initial));
                Ok(crate::branches_report::collect_project(&root)?.into_tui(root))
            });
        }
        self.branches_load
            .try_join_next()
            .map(|result| match result {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(format!("Branch inventory task failed: {error}")),
            })
    }

    fn poll_doctor(&mut self) -> Option<Result<Vec<DoctorSection>, String>> {
        poll_doctor_load(&mut self.doctor_load)
    }

    fn poll_servers(&mut self) -> Option<Result<Vec<ServerRow>, String>> {
        if self.servers_load.is_empty() {
            self.servers_load.spawn_blocking(|| {
                Ok(crate::servers_report::collect()?
                    .into_iter()
                    .map(|entry| ServerRow {
                        pid: entry.pid,
                        started_at: entry.started_at,
                        project: entry.project_path,
                        index: entry.db_path,
                        version: entry.version,
                    })
                    .collect())
            });
        }
        self.servers_load
            .try_join_next()
            .map(|result| match result {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(format!("Server inventory task failed: {error}")),
            })
    }

    fn poll_memory(&mut self) -> Option<Result<MemoryReport, String>> {
        if self.memory_load.is_empty() {
            self.memory_load
                .spawn_blocking(crate::memory_report::collect);
        }
        self.memory_load.try_join_next().map(|result| match result {
            Ok(Ok(report)) => Ok(report.into()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(format!("Memory sampling task failed: {error}")),
        })
    }

    fn poll_clean(&mut self, request: CleanRequest<'_>) -> Option<Result<CleanUpdate, String>> {
        if self.clean_load.is_empty() {
            match request {
                CleanRequest::Preview => {
                    let scope = self.clean_scope.clone();
                    self.clean_load.spawn(async move {
                        let report =
                            crate::clean::preview(scope.global, scope.project.as_deref()).await?;
                        Ok(CleanUpdate::Preview(CleanPreview {
                            project: report.project,
                            eligible: report.eligible,
                            dry_run: scope.dry_run,
                        }))
                    });
                }
                CleanRequest::Apply(paths) if !self.clean_scope.dry_run => {
                    let paths = paths.to_vec();
                    self.clean_load.spawn(async move {
                        let report = crate::clean::apply_selection(&paths).await?.into_result()?;
                        Ok(CleanUpdate::Applied(CleanOutcome {
                            removed: report.removed,
                            skipped: report.skipped,
                        }))
                    });
                }
                CleanRequest::Apply(_) => return Some(Err("Dry run is active.".to_owned())),
            }
        }
        self.clean_load.try_join_next().map(|result| match result {
            Ok(result) => result.map_err(|error| error.to_string()),
            Err(error) => Err(format!("Cleanup task failed: {error}")),
        })
    }

    fn poll_bench(
        &mut self,
        request: tokensave_tui::BenchRequest<'_>,
    ) -> Option<tokensave_tui::BenchUpdate> {
        use crate::bench_report::presentation::{Load, Selection};
        use tokensave_tui::{BenchRequest, BenchUpdate};

        if self.bench_load.is_none() {
            let (root, branch) = self.status_index.as_ref().map_or_else(
                || {
                    (
                        crate::config::resolve_path_with_discovery(self.project.clone()),
                        None,
                    )
                },
                |index| (index.path.clone(), index.branch.clone()),
            );
            let selection = Selection {
                root,
                branch,
                queries: self.bench_settings.queries.clone(),
                max_nodes: self.bench_settings.max_nodes,
            };
            self.bench_load = Some(match request {
                BenchRequest::Plan => Load::plan(selection),
                BenchRequest::Run(plan) => Load::run(selection, plan),
            });
        }
        let update = self.bench_load.as_ref()?.poll();
        if update
            .as_ref()
            .is_some_and(|update| !matches!(update, BenchUpdate::Completed { .. }))
        {
            self.bench_load = None;
        }
        update
    }

    fn cancel_bench(&mut self) {
        self.bench_load = None;
    }

    fn poll_quality_diff(
        &mut self,
        request: QualityRequest<'_>,
    ) -> Option<Result<QualityUpdate, String>> {
        if self.quality_load.is_empty() {
            let root = self.quality_root();
            match request {
                QualityRequest::Branches => {
                    self.quality_load.spawn_blocking(move || {
                        let branches = crate::branches_report::collect_project(&root)?;
                        Ok(QualityUpdate::Branches {
                            project: root.display().to_string(),
                            branches: branches.into_quality(),
                        })
                    });
                }
                QualityRequest::Compare { base, target } => {
                    let base = base.to_owned();
                    let target = target.to_owned();
                    let options = self.quality_options.clone();
                    self.quality_load.spawn(async move {
                        super::quality_diff::collect(&root, &base, &target, &options)
                            .await
                            .map(QualityUpdate::Report)
                    });
                }
            }
        }
        self.quality_load
            .try_join_next()
            .map(|result| match result {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(format!("Quality comparison task failed: {error}")),
            })
    }

    fn cancel_quality_diff(&mut self) {
        // Dropping the task kills the comparison's child process.
        self.quality_load = tokio::task::JoinSet::new();
    }

    // Install only changes scope after a load has finished, so a completed
    // result always belongs to the current request.
    fn poll_install(
        &mut self,
        request: InstallRequest<'_>,
    ) -> Option<Result<InstallUpdate, String>> {
        use crate::install_report::presentation;

        if self.install_load.is_empty() {
            match request {
                InstallRequest::Inventory { local } => {
                    self.install_load.spawn_blocking(move || {
                        presentation::inventory(local).map(InstallUpdate::Inventory)
                    });
                }
                InstallRequest::Apply { project, changes } => {
                    let project = project.map(Path::to_owned);
                    let changes = changes.to_vec();
                    let running = std::sync::Arc::clone(&self.install_running);
                    self.install_load.spawn(async move {
                        let executable = std::env::current_exe()?;
                        let results =
                            presentation::apply(&executable, project.as_deref(), changes, &running)
                                .await;
                        Ok(InstallUpdate::Applied(results))
                    });
                }
            }
        }
        self.install_load
            .try_join_next()
            .map(|result| match result {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(format!("Agent integration task failed: {error}")),
            })
    }

    fn poll_verify(&mut self, deep: bool) -> Option<Result<VerifyReport, String>> {
        if self.verify_load.is_empty() {
            self.verify_load
                .spawn(super::verify::collect(self.project.clone(), deep));
        }
        self.verify_load.try_join_next().map(|result| match result {
            Ok(result) => result.map_err(|error| error.to_string()),
            Err(error) => Err(format!("Verification task failed: {error}")),
        })
    }

    fn cancel_verify(&mut self) {
        // Dropping the task kills the verification child process.
        self.verify_load = tokio::task::JoinSet::new();
    }

    fn poll_tools(&mut self, request: ToolRequest<'_>) -> Option<Result<ToolUpdate, String>> {
        if self.tool_load.is_empty() {
            let project = self.project.clone();
            let all = self.tools_all;
            match request {
                ToolRequest::Catalog => {
                    self.tool_load.spawn(async move {
                        Ok(ToolUpdate::Catalog(
                            crate::tool_catalog::collect(project, all)?.view(),
                        ))
                    });
                }
                ToolRequest::Validate { name, values } => {
                    let name = name.to_owned();
                    let values = values.to_vec();
                    self.tool_load.spawn(async move {
                        let catalog = crate::tool_catalog::collect(project, all)?;
                        Ok(ToolUpdate::Validated(catalog.preview_form(&name, &values)?))
                    });
                }
                ToolRequest::Run {
                    name,
                    values,
                    confirmed,
                } => {
                    let name = name.to_owned();
                    let values = values.to_vec();
                    self.tool_load.spawn(async move {
                        let catalog = crate::tool_catalog::collect(project, all)?;
                        let output = catalog.invoke_form(&name, &values, confirmed).await?;
                        Ok(ToolUpdate::Result(output))
                    });
                }
            }
        }
        self.tool_load.try_join_next().map(|result| match result {
            Ok(result) => result.map_err(|error| error.to_string()),
            Err(error) => Err(format!("Tool task failed: {error}")),
        })
    }

    fn cancel_tool_read(&mut self) {
        self.tool_load = tokio::task::JoinSet::new();
    }

    fn poll_explore(
        &mut self,
        generation: u64,
        request: tokensave_tui::ExploreRequest,
        revision: Option<&str>,
    ) -> tokensave_tui::ExplorePoll {
        if self.explore_generation != generation {
            // Discard an obsolete read. Database calls do not yield, so one
            // that has started still runs to its end.
            self.explore_load = tokio::task::JoinSet::new();
        }
        if self.explore_load.is_empty() {
            // Wait for it, so that fast key presses cannot pile up reads.
            let slot = free_slot(&self.explore_slot)?;
            let index = self.status_index.clone();
            let project = self.project.clone();
            let branch = self.explore_branch.clone();
            let revision = revision.map(str::to_owned);
            self.explore_generation = generation;
            self.explore_load.spawn(async move {
                let _slot = slot;
                let (root, branch) = index.map_or_else(
                    || (crate::config::resolve_path_with_discovery(project), branch),
                    |index| (index.path, index.branch),
                );
                crate::explore_report::presentation::collect(
                    &root,
                    branch.as_deref(),
                    revision.as_deref(),
                    request,
                )
                .await
            });
        }
        self.explore_load.try_join_next().map(|result| {
            let result = result.unwrap_or_else(|error| {
                Err(tokensave_tui::ExploreFailure::Error(format!(
                    "Explore report task failed: {error}"
                )))
            });
            (self.explore_generation, result)
        })
    }

    fn poll_discover(
        &mut self,
        since: &'static str,
    ) -> Option<Result<tokensave_tui::DiscoverReport, String>> {
        if self.discover_load.is_empty() {
            self.discover_load
                .spawn(crate::discover_report::collect_tui(since));
        }
        self.discover_load
            .try_join_next()
            .map(|result| match result {
                Ok(report) => report.map_err(|error| error.to_string()),
                Err(error) => Err(format!("Discover report task failed: {error}")),
            })
    }

    fn poll_vuln_reachability(
        &mut self,
        request: VulnRequest,
    ) -> Option<(VulnRequest, Result<VulnReachabilityReport, String>)> {
        if self
            .vuln_load
            .as_ref()
            .is_some_and(|load| load.request != request)
        {
            self.vuln_load = None;
        }
        if self.vuln_load.is_none() {
            let slot = if request.online {
                // Wait for a cancelled check without starting another thread.
                Some(free_slot(&self.vuln_online_slot)?)
            } else {
                None
            };
            match VulnLoad::spawn(request, self.project.clone(), slot) {
                Ok(load) => self.vuln_load = Some(load),
                Err(error) => {
                    return Some((
                        request,
                        Err(format!("Vulnerability reachability task failed: {error}")),
                    ));
                }
            }
        }
        let result = match self.vuln_load.as_ref()?.receiver.try_recv() {
            Ok((completed, outcome)) => {
                Some((completed, outcome.map_err(|error| error.to_string())))
            }
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Some((
                request,
                Err("Vulnerability reachability task failed: worker disconnected".to_owned()),
            )),
        };
        self.vuln_load = None;
        result
    }

    fn cancel_vuln_reachability(&mut self) {
        self.vuln_load = None;
    }

    fn poll_profile(&mut self) -> Option<Result<tokensave_tui::ProfileReport, String>> {
        if self.profile_load.is_empty() {
            let options = self.profile_options.clone();
            self.profile_load
                .spawn_blocking(move || report_view::collect_tui(&options));
        }
        self.profile_load
            .try_join_next()
            .map(|result| match result {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(format!("Profile report task failed: {error}")),
            })
    }

    fn poll_gain(&mut self, filter: GainFilter) -> Option<Result<GainReport, String>> {
        if self.gain_in_flight != Some(filter) {
            self.gain_load = tokio::task::JoinSet::new();
        }
        if self.gain_load.is_empty() {
            self.gain_load.spawn(crate::gain_report::collect(
                self.project.clone(),
                filter.all,
                filter.range,
            ));
            self.gain_in_flight = Some(filter);
        }
        self.gain_load.try_join_next().map(|result| match result {
            Ok(Ok(report)) => Ok(report.into()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(format!("Savings report task failed: {error}")),
        })
    }

    fn poll_cost(&mut self, range: &'static str) -> Option<Result<CostReport, String>> {
        if self.cost_in_flight != Some(range) {
            self.cost_load = tokio::task::JoinSet::new();
        }
        if self.cost_load.is_empty() {
            self.cost_load.spawn(crate::cost_report::collect(range));
            self.cost_in_flight = Some(range);
        }
        self.cost_load.try_join_next().map(|result| match result {
            Ok(Ok(report)) => Ok(report.into()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(format!("Cost report task failed: {error}")),
        })
    }

    fn is_cancelled(&self) -> bool {
        crate::cancel::is_requested()
    }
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_another_project_counts_as_a_project_change() {
        let directory = tempfile::tempdir().unwrap();
        let (first, second) = (directory.path().join("a"), directory.path().join("b"));
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        assert_eq!(index_change(&first, &first), IndexChange::Branch);
        let respelled = second.join("..").join("a");
        assert_eq!(index_change(&first, &respelled), IndexChange::Branch);
        assert_eq!(index_change(&first, &second), IndexChange::Project);
        let missing = directory.path().join("missing");
        assert_eq!(index_change(&first, &missing), IndexChange::Project);
    }

    #[test]
    fn retries_wait_until_a_cancelled_online_check_has_ended() {
        let slot = Arc::default();
        let running = free_slot(&slot);
        assert!(running.is_some());
        for _ in 0..3 {
            assert!(free_slot(&slot).is_none());
        }
        drop(running);
        assert!(free_slot(&slot).is_some());
    }
}
