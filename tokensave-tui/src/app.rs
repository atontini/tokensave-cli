//! Persistent navigation and event routing for TokenSave's interactive views.

use std::io::{self, IsTerminal};
use std::path::Path;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};

use crate::Activity;
use crate::bench::{self, BenchRequest, BenchUpdate, BenchView};
use crate::branches::{BranchReport, BranchesView};
use crate::clean::{CleanRequest, CleanUpdate, CleanView};
use crate::cost::{CostOptions, CostReport, CostView};
use crate::dashboard::Dashboard;
use crate::discover::{self, DiscoverReport, DiscoverView};
use crate::doctor::{DoctorSection, DoctorView};
use crate::explore::{self, ExplorePoll, ExploreRequest, ExploreView};
use crate::gain::{GainFilter, GainOptions, GainReport, GainView};
use crate::install::{self, InstallRequest, InstallUpdate, InstallView};
use crate::memory::{MemoryReport, MemoryView};
use crate::monitor::{self, MonitorView};
use crate::profile_report::{ProfileReport, ProfileView};
use crate::projects::{ProjectIndex, ProjectRow, ProjectsView};
use crate::quality_diff::{self, QualityDiffView, QualityOptions, QualityRequest, QualityUpdate};
use crate::servers::{ServerRow, ServersView};
use crate::status::{StatusReport, StatusView};
use crate::terminal::TerminalSession;
use crate::theme::Theme;
use crate::tools::{ToolRequest, ToolUpdate, ToolView};
use crate::verify::{VerifyReport, VerifyView};
use crate::vuln_reachability::{self, VulnReachabilityReport, VulnReachabilityView, VulnRequest};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const SECTIONS: [&str; 6] = [
    "Overview",
    "Projects",
    "Usage",
    "Intelligence",
    "System",
    "Settings",
];
const VIEWS: [View; 20] = [
    View::Overview,
    View::Status,
    View::Projects,
    View::Branches,
    View::Monitor,
    View::Gain,
    View::Cost,
    View::Discover,
    View::VulnReachability,
    View::Explore,
    View::QualityDiff,
    View::Bench,
    View::Doctor,
    View::Servers,
    View::Memory,
    View::ProfileReport,
    View::Verify,
    View::Tools,
    View::Clean,
    View::Install,
];
const FOOTER: &str = "0 Dashboard  1-6 Sections  [ ] Views  ^P Commands  ? Help  Q Quit";
const HELP_FOOTER: &str = "Up/Down Scroll  Esc Close";
const HELP_SHORTCUTS: &[&str] = &[
    "1-6  Switch sections",
    "0  Open Dashboard",
    "[ / ]  Switch views",
    "Ctrl+P  Open commands",
    "Q  Quit outside overlays",
    "Ctrl+C  Quit",
];
const DASHBOARD_SHORTCUTS: &[&str] = &[
    "Up / Down  Select a view",
    "Home / End  First or last view",
    "Enter  Open selected view",
    "R  Reload the local project inventory",
];
const MONITOR_SHORTCUTS: &[&str] = &[
    "Tab / Shift+Tab  Switch tables",
    "Up/Down/PgUp/PgDn  Move selection",
    "Home / End  First or last row",
    "Enter  Open selected project",
    "Esc  Return to all projects",
    "S  Sort",
    "/  Filter the focused table",
    "Ctrl+R  Clear session totals",
    "H  Open history",
    "T  Change the history range",
];

const STATUS_SHORTCUTS: &[&str] = &[
    "Tab / Shift+Tab  Switch distributions",
    "Up / Down  Scroll distribution",
    "Home / End  First or last row",
    "R  Reload index status",
];

const PROJECTS_SHORTCUTS: &[&str] = &[
    "Up / Down  Select a project or branch index",
    "Home / End  First or last result",
    "/  Search project paths and branch names",
    "Esc  Clear search",
    "Enter  Inspect the selected index in Status",
    "B  Browse the selected project's tracked branches",
    "R  Reload the project registry",
];

const BRANCHES_SHORTCUTS: &[&str] = &[
    "Up / Down  Select a branch index",
    "Home / End  First or last branch",
    "Enter  Inspect the selected index in Status",
    "R  Reload branch metadata",
    "*  Currently checked out branch",
    "+  Default branch",
];

const DOCTOR_SHORTCUTS: &[&str] = &[
    "Up / Down  Select a group or scroll its details",
    "Enter  Open selected diagnostics",
    "Esc  Return to diagnostic groups",
    "R  Rerun read-only diagnostics",
];

const SERVERS_SHORTCUTS: &[&str] = &[
    "Up / Down  Select a server or scroll its details",
    "Home / End  First or last row",
    "Enter  Inspect the selected server",
    "Esc  Return to the server list",
    "R  Refresh the local server inventory",
];

const MEMORY_SHORTCUTS: &[&str] = &[
    "Up / Down  Select a process or scroll its details",
    "Home / End  First or last row",
    "Enter  Inspect the selected process",
    "Esc  Return to the process list",
    "R  Sample memory now",
];

const CLEAN_SHORTCUTS: &[&str] = &[
    "Up / Down  Browse eligible registrations",
    "Space  Mark or unmark a registration",
    "Enter  Review the marked paths",
    "Y  Remove the paths in the confirmation screen",
    "Esc  Cancel confirmation",
    "R  Reload eligibility",
];

const VERIFY_SHORTCUTS: &[&str] = &[
    "Up / Down  Browse findings or scroll details",
    "Enter  Inspect the selected finding",
    "Esc  Cancel a running check or return to findings",
    "D  Switch between quick and deep verification",
    "R  Rerun verification",
];

const TOOL_SHORTCUTS: &[&str] = &[
    "/  Filter the catalog by name or description",
    "Enter  Open a tool, edit a field, or save its value",
    "Delete  Clear the selected field",
    "F5  Run a read-only tool or review a tool that may write",
    "Y  Confirm the tool shown in the review",
    "Esc  Return to the previous screen",
];

const GAIN_SHORTCUTS: &[&str] = &[
    "Tab / Shift+Tab  Switch history and tools",
    "Up / Down  Scroll the selected table",
    "T  Cycle time range",
    "P  Toggle project and all projects",
    "R  Reload the savings ledger",
];

const COST_SHORTCUTS: &[&str] = &[
    "Tab / Shift+Tab  Switch models, agents, and tasks",
    "Up/Down/PgUp/PgDn  Scroll the focused table",
    "/  Filter the focused table",
    "Esc  Clear the active table filter",
    "T  Cycle time range",
    "R  Reload local session costs",
];

/// Interactive views currently available in the shared shell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Overview,
    Status,
    Projects,
    Branches,
    Monitor,
    Gain,
    Cost,
    Explore,
    Discover,
    VulnReachability,
    Doctor,
    Servers,
    Memory,
    ProfileReport,
    Verify,
    Tools,
    Clean,
    Install,
    QualityDiff,
    Bench,
}

impl View {
    fn section(self) -> usize {
        match self {
            Self::Overview | Self::Status => 0,
            Self::Projects | Self::Branches => 1,
            Self::Monitor | Self::Gain | Self::Cost => 2,
            Self::Discover
            | Self::VulnReachability
            | Self::Explore
            | Self::QualityDiff
            | Self::Bench => 3,
            Self::Doctor | Self::Servers | Self::Memory | Self::ProfileReport | Self::Verify => 4,
            Self::Clean | Self::Tools | Self::Install => 5,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Dashboard",
            Self::Status => "Status",
            Self::Projects => "List",
            Self::Branches => "Branches",
            Self::Monitor => "Monitor",
            Self::Gain => "Gain",
            Self::Cost => "Cost",
            Self::Explore => "Explore",
            Self::Discover => "Discover",
            Self::VulnReachability => "Vulnerabilities",
            Self::Doctor => "Doctor",
            Self::Servers => "Servers",
            Self::Memory => "Memory",
            Self::ProfileReport => "Profile Report",
            Self::Verify => "Verify",
            Self::Tools => "Tools",
            Self::Clean => "Clean",
            Self::Install => "Install",
            Self::QualityDiff => "Quality Diff",
            Self::Bench => "Bench",
        }
    }
}

/// Initial view and view-specific options for the unified Ratatui shell.
pub struct AppOptions {
    pub initial_view: View,
    pub gain: GainOptions,
    pub cost: CostOptions,
    pub verify_deep: bool,
    pub explore_query: Option<String>,
    pub discover_ranges: &'static [&'static str],
    pub discover_since: &'static str,
    pub vuln_online: bool,
    pub install_local: bool,
    pub quality: QualityOptions,
}

/// What a newly selected index changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexChange {
    Same,
    /// Another index of the same project.
    Branch,
    Project,
}

/// Non-blocking host callbacks polled by the unified Ratatui shell.
pub trait AppHost {
    type Activity: Activity;

    /// Open the live monitor feed on first entry to Monitor (`None` if busy).
    fn init_activity(&mut self) -> io::Result<Option<Self::Activity>>;
    /// Poll a pending read-only Status snapshot.
    fn poll_status(&mut self) -> Option<Result<StatusReport, String>>;
    /// Switch the Status target and discard any obsolete load.
    fn select_status_index(&mut self, index: &ProjectIndex) -> IndexChange;
    /// Poll the inventory of registered projects and their branch indexes.
    fn poll_projects(&mut self) -> Option<Result<Vec<ProjectRow>, String>>;
    /// Poll the branch inventory for the selected project, or the initial scope.
    fn poll_branches(&mut self, project: Option<&Path>) -> Option<Result<BranchReport, String>>;
    /// Poll a pending read-only Doctor report.
    fn poll_doctor(&mut self) -> Option<Result<Vec<DoctorSection>, String>>;
    /// Poll the inventory of running local MCP servers.
    fn poll_servers(&mut self) -> Option<Result<Vec<ServerRow>, String>>;
    /// Poll a pending sample of resident memory for recorded local processes.
    fn poll_memory(&mut self) -> Option<Result<MemoryReport, String>>;
    /// Poll a cleanup preview or a previously confirmed selection.
    fn poll_clean(&mut self, request: CleanRequest<'_>) -> Option<Result<CleanUpdate, String>>;
    /// Poll the benchmark plan or the requested run.
    fn poll_bench(&mut self, request: BenchRequest<'_>) -> Option<BenchUpdate>;
    /// Stop a running benchmark.
    fn cancel_bench(&mut self);
    /// Poll the tracked branches or a comparison of two branch tips.
    fn poll_quality_diff(
        &mut self,
        request: QualityRequest<'_>,
    ) -> Option<Result<QualityUpdate, String>>;
    /// Stop a pending comparison.
    fn cancel_quality_diff(&mut self);
    /// Poll the agent inventory or previously confirmed integration changes.
    fn poll_install(
        &mut self,
        request: InstallRequest<'_>,
    ) -> Option<Result<InstallUpdate, String>>;
    /// Poll a pending index verification.
    fn poll_verify(&mut self, deep: bool) -> Option<Result<VerifyReport, String>>;
    /// Stop a pending index verification.
    fn cancel_verify(&mut self);
    /// Poll the current Explore request. Results carry their original generation.
    /// Reads after a search report [`ExploreFailure::IndexChanged`] when the
    /// index no longer has `revision`.
    ///
    /// [`ExploreFailure::IndexChanged`]: crate::ExploreFailure::IndexChanged
    fn poll_explore(
        &mut self,
        generation: u64,
        request: ExploreRequest,
        revision: Option<&str>,
    ) -> ExplorePoll;
    /// Poll the missed navigation opportunities for the selected range.
    fn poll_discover(&mut self, since: &'static str) -> Option<Result<DiscoverReport, String>>;
    /// Poll dependency vulnerability reachability for the active request.
    fn poll_vuln_reachability(
        &mut self,
        request: VulnRequest,
    ) -> Option<(VulnRequest, Result<VulnReachabilityReport, String>)>;
    /// Cancel an in-flight vulnerability reachability check.
    fn cancel_vuln_reachability(&mut self);
    /// Poll the recorded profiling report.
    fn poll_profile(&mut self) -> Option<Result<ProfileReport, String>>;
    /// Poll the catalog or an explicit tool invocation.
    fn poll_tools(&mut self, request: ToolRequest<'_>) -> Option<Result<ToolUpdate, String>>;
    /// Cancel an in-flight read-only tool invocation.
    fn cancel_tool_read(&mut self);
    /// Poll a pending Gain report for the active filter.
    fn poll_gain(&mut self, filter: GainFilter) -> Option<Result<GainReport, String>>;
    /// Poll a pending Cost report for the active time range.
    fn poll_cost(&mut self, range: &'static str) -> Option<Result<CostReport, String>>;
    /// Whether external cancellation (`SIGINT`/`SIGTERM`) was requested.
    fn is_cancelled(&self) -> bool;
}

#[derive(Default)]
enum Overlay {
    #[default]
    None,
    Commands(usize),
    Help(usize),
}

struct Navigation {
    section: usize,
    section_views: [Option<View>; SECTIONS.len()],
    overlay: Overlay,
    dashboard: Dashboard,
}

enum Input {
    Handled,
    PassThrough,
    Quit,
}

impl Navigation {
    fn new(view: View) -> Self {
        let mut navigation = Self {
            section: view.section(),
            section_views: std::array::from_fn(|section| {
                VIEWS.into_iter().find(|view| view.section() == section)
            }),
            overlay: Overlay::None,
            dashboard: Dashboard::default(),
        };
        navigation.open(view);
        navigation
    }

    fn view(&self) -> Option<View> {
        self.section_views[self.section]
    }

    fn monitor_is_shown(&self) -> bool {
        self.view() == Some(View::Monitor) && matches!(self.overlay, Overlay::None)
    }

    fn open(&mut self, view: View) {
        self.section = view.section();
        self.section_views[self.section] = Some(view);
    }

    fn cycle(&mut self, backwards: bool) {
        let Some(current) = self.view() else { return };
        let mut views = VIEWS
            .into_iter()
            .filter(|view| view.section() == self.section);
        let next = if backwards {
            views
                .clone()
                .rev()
                .skip_while(|view| *view != current)
                .nth(1)
                .or_else(|| views.next_back())
        } else {
            views
                .clone()
                .skip_while(|view| *view != current)
                .nth(1)
                .or_else(|| views.next())
        };
        if let Some(view) = next {
            self.open(view);
        }
    }

    fn help_shortcuts(&self) -> impl Iterator<Item = &'static str> {
        let contextual = match self.view() {
            Some(View::Overview) => DASHBOARD_SHORTCUTS,
            Some(View::Monitor) => MONITOR_SHORTCUTS,
            Some(View::Status) => STATUS_SHORTCUTS,
            Some(View::Projects) => PROJECTS_SHORTCUTS,
            Some(View::Branches) => BRANCHES_SHORTCUTS,
            Some(View::Doctor) => DOCTOR_SHORTCUTS,
            Some(View::Servers) => SERVERS_SHORTCUTS,
            Some(View::Memory) => MEMORY_SHORTCUTS,
            Some(View::ProfileReport) => &[
                "Tab  Switch cumulative time, slow calls, and bottlenecks",
                "E  Switch engines when more than one has data",
                "Enter  Inspect the selected operation or finding",
                "Up / Down  Browse rows or scroll details",
                "Esc  Return to the list",
                "R  Reload profiling data",
            ],
            Some(View::Verify) => VERIFY_SHORTCUTS,
            Some(View::Tools) => TOOL_SHORTCUTS,
            Some(View::Clean) => CLEAN_SHORTCUTS,
            Some(View::Install) => install::SHORTCUTS,
            Some(View::QualityDiff) => quality_diff::SHORTCUTS,
            Some(View::Bench) => bench::SHORTCUTS,
            Some(View::Gain) => GAIN_SHORTCUTS,
            Some(View::Cost) => COST_SHORTCUTS,
            Some(View::Discover) => discover::SHORTCUTS,
            Some(View::VulnReachability) => vuln_reachability::SHORTCUTS,
            Some(View::Explore) => explore::SHORTCUTS,
            _ => &[],
        };
        HELP_SHORTCUTS.iter().chain(contextual).copied()
    }

    fn handle(&mut self, key: KeyEvent) -> Input {
        if key.kind == KeyEventKind::Release {
            return Input::Handled;
        }

        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !control && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c' | 'C') if control => return Input::Quit,
            KeyCode::Char('p' | 'P') if control => {
                self.overlay = match self.overlay {
                    Overlay::Commands(_) => Overlay::None,
                    _ => Overlay::Commands(
                        VIEWS
                            .iter()
                            .position(|view| Some(*view) == self.view())
                            .unwrap_or_default(),
                    ),
                };
                return Input::Handled;
            }
            KeyCode::Char('?') if plain => {
                self.overlay = match self.overlay {
                    Overlay::Help(_) => Overlay::None,
                    _ => Overlay::Help(0),
                };
                return Input::Handled;
            }
            _ => {}
        }

        match &mut self.overlay {
            Overlay::Commands(selected) => match key.code {
                KeyCode::Up => *selected = selected.saturating_sub(1),
                KeyCode::Down => *selected = (*selected + 1).min(VIEWS.len() - 1),
                KeyCode::Enter => {
                    let view = VIEWS[*selected];
                    self.open(view);
                    self.overlay = Overlay::None;
                }
                KeyCode::Esc => self.overlay = Overlay::None,
                _ => {}
            },
            Overlay::Help(first) => match key.code {
                KeyCode::Up => *first = first.saturating_sub(1),
                KeyCode::Down => {
                    let next = *first + 1;
                    self.overlay = Overlay::Help(next.min(self.help_shortcuts().count() - 1));
                }
                KeyCode::Esc => self.overlay = Overlay::None,
                _ => {}
            },
            Overlay::None => match key.code {
                KeyCode::Char('q' | 'Q') if plain => return Input::Quit,
                KeyCode::Char('0') if plain => self.open(View::Overview),
                KeyCode::Char(number @ '1'..='6') if plain => {
                    self.section = (number as u8 - b'1').into();
                }
                KeyCode::Char('[') if plain => self.cycle(true),
                KeyCode::Char(']') if plain => self.cycle(false),
                KeyCode::Enter if plain && self.view() == Some(View::Overview) => {
                    self.open(self.dashboard.destination());
                }
                code if plain
                    && self.view() == Some(View::Overview)
                    && self.dashboard.navigate(code) => {}
                _ => return Input::PassThrough,
            },
        }
        Input::Handled
    }

    fn render(&self, frame: &mut Frame<'_>, theme: Theme) -> Option<Rect> {
        let area = frame.area();
        frame.render_widget(Block::default().style(theme.canvas()), area);
        let header_height = area.height.saturating_sub(2).min(3);
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(header_height),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);

        let section = SECTIONS[self.section];
        let tabs = if area.width >= 76 {
            let mut tabs = Vec::new();
            for (index, label) in SECTIONS.iter().enumerate() {
                if index > 0 {
                    tabs.push(Span::raw(" | "));
                }
                tabs.push(if index == self.section {
                    Span::styled(format!("[{label}]"), theme.selected())
                } else {
                    Span::raw(*label)
                });
            }
            Line::from(tabs)
        } else {
            Line::styled(
                format!("[{} {section}]", self.section + 1),
                theme.selected(),
            )
        };
        let subtab = self.view().map_or("Unavailable", View::label);
        let mut subtabs = Vec::new();
        for view in VIEWS
            .into_iter()
            .filter(|view| view.section() == self.section)
        {
            if !subtabs.is_empty() {
                subtabs.push(Span::raw(" | "));
            }
            subtabs.push(if self.view() == Some(view) {
                Span::styled(format!("[{}]", view.label()), theme.selected())
            } else {
                Span::raw(view.label())
            });
        }
        if subtabs.is_empty() {
            subtabs.push(Span::raw(subtab));
        }
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(format!("TokenSave / {section} / {subtab}"), theme.accent()),
                tabs,
                Line::from(subtabs),
            ]),
            header,
        );
        let shortcuts = if matches!(self.overlay, Overlay::Help(_)) {
            HELP_FOOTER
        } else if usize::from(area.width) >= FOOTER.len() {
            FOOTER
        } else {
            "0 Home  ^P Commands  ? Help  Q Quit"
        };
        frame.render_widget(Paragraph::new(shortcuts), footer);

        match self.overlay {
            Overlay::Commands(selected) => {
                let height = usize::from(body.height).saturating_sub(2).max(1);
                let first = selected.saturating_add(1).saturating_sub(height);
                let mut lines = Vec::new();
                if body.height > 1 {
                    lines.push(Line::styled("Commands", theme.accent()));
                }
                for (index, view) in VIEWS.iter().enumerate().skip(first).take(height) {
                    let label = format!("{} / {}", SECTIONS[view.section()], view.label());
                    lines.push(if index == selected {
                        Line::styled(format!("> {label}"), theme.selected())
                    } else {
                        Line::raw(format!("  {label}"))
                    });
                }
                lines.push(Line::raw("Up/Down Select  Enter Open  Esc Close"));
                frame.render_widget(Paragraph::new(lines), body);
            }
            Overlay::Help(first) => {
                let heading =
                    (body.height > 1).then(|| Line::styled("Keyboard shortcuts", theme.accent()));
                let help: Vec<_> = heading
                    .into_iter()
                    .chain(self.help_shortcuts().skip(first).map(Line::raw))
                    .collect();
                frame.render_widget(Paragraph::new(help).wrap(Wrap { trim: true }), body);
            }
            Overlay::None => {
                if self.view().is_some() {
                    return Some(body);
                }
                frame.render_widget(Paragraph::new("No views available in this section."), body);
            }
        }
        None
    }
}

/// Open the unified shell. The host activity feed is started on first entry to
/// Monitor and refreshed for the rest of the session, including on other views.
/// A busy feed returns `None`.
/// The report loaders are polled while their view is active and waiting
/// for a snapshot. They return `None` until the snapshot or error is available.
pub fn run_app(options: AppOptions, host: &mut impl AppHost) -> io::Result<()> {
    let initial_view = options.initial_view;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        let snapshot = match initial_view {
            View::Status => "tokensave tui status --json",
            View::Overview => "tokensave dashboard --json",
            View::Projects => "tokensave tui list --json",
            View::Branches => "tokensave tui branch list --json",
            View::Doctor => "tokensave tui doctor --json",
            View::Servers => "tokensave tui servers --json",
            View::Memory => "tokensave tui memory --json",
            View::Discover => "tokensave tui discover --json",
            View::VulnReachability => "tokensave tui vuln-reachability --json",
            View::Explore => "tokensave tui explore --json QUERY",
            View::ProfileReport => "tokensave tui profile report --json",
            View::Verify => "tokensave tui verify --json",
            View::Tools => "tokensave tui tool --json",
            View::Clean => "tokensave tui clean --json",
            View::Install => "tokensave tui install --json",
            View::QualityDiff => "tokensave tui quality-diff --base BRANCH --json",
            View::Bench => "tokensave tui bench --json",
            View::Gain => "tokensave tui gain --json",
            View::Cost => "tokensave tui cost --json",
            _ => "tokensave monitor --json",
        };
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "tokensave tui requires an interactive terminal (TTY); use `{snapshot}` for a non-interactive snapshot"
            ),
        ));
    }
    let mut session = TerminalSession::enter()?;
    let theme = Theme::detect();
    let mut navigation = Navigation::new(initial_view);
    let mut monitor = MonitorView::default();
    let mut activity = None;
    let mut monitor_error = None;
    let mut status = StatusView::default();
    let mut projects = ProjectsView::default();
    let mut branches = BranchesView::default();
    let mut doctor = DoctorView::default();
    let mut servers = ServersView::default();
    let mut memory = MemoryView::default();
    let mut profile = ProfileView::default();
    let mut explore = ExploreView::new(options.explore_query);
    let mut discover = DiscoverView::new(options.discover_ranges, options.discover_since);
    let mut vuln = VulnReachabilityView::new(options.vuln_online);
    let mut clean = CleanView::default();
    let mut install = InstallView::new(options.install_local);
    let mut quality = QualityDiffView::new(options.quality);
    let mut bench = BenchView::default();
    let mut verify = VerifyView::new(options.verify_deep);
    let mut tools = ToolView::default();
    let mut gain = GainView::new(options.gain);
    let mut cost = CostView::new(options.cost);
    let mut dirty = true;

    while !host.is_cancelled()
        || clean.is_applying()
        || tools.is_committing()
        || install.is_applying()
    {
        if navigation.view() == Some(View::Status) {
            dirty |= status.poll(&mut || host.poll_status());
        }
        if matches!(navigation.view(), Some(View::Overview | View::Projects)) {
            dirty |= projects.poll(&mut || host.poll_projects());
        }
        if navigation.view() == Some(View::Branches) {
            dirty |= branches.poll(&mut |project| host.poll_branches(project));
        }
        if navigation.view() == Some(View::Doctor) {
            dirty |= doctor.poll(&mut || host.poll_doctor());
        }
        if navigation.view() == Some(View::Servers) {
            dirty |= servers.poll(&mut || host.poll_servers());
        }
        if navigation.view() == Some(View::Memory) {
            dirty |= memory.poll(Instant::now(), &mut || host.poll_memory());
        }
        if navigation.view() == Some(View::Explore) {
            dirty |= explore.poll(|generation, request, revision| {
                host.poll_explore(generation, request, revision)
            });
        }
        if navigation.view() == Some(View::Discover) {
            dirty |= discover.poll(|since| host.poll_discover(since));
        }
        if navigation.view() == Some(View::VulnReachability) {
            dirty |= vuln.poll(|request| host.poll_vuln_reachability(request));
        } else if vuln.leave() {
            host.cancel_vuln_reachability();
        }
        if navigation.view() == Some(View::ProfileReport) {
            dirty |= profile.poll(|| host.poll_profile());
        }
        if navigation.view() == Some(View::Clean) {
            dirty |= clean.poll(|request| host.poll_clean(request));
        }
        if navigation.view() == Some(View::Install) {
            dirty |= install.poll(|request| host.poll_install(request));
        }
        if navigation.view() == Some(View::QualityDiff) {
            dirty |= quality.poll(|request| host.poll_quality_diff(request));
        }
        if navigation.view() == Some(View::Bench) {
            dirty |= bench.poll(|request| host.poll_bench(request));
        }
        if navigation.view() == Some(View::Verify) {
            dirty |= verify.poll(|deep| host.poll_verify(deep));
        }
        if navigation.view() == Some(View::Tools) {
            dirty |= tools.poll(|request| host.poll_tools(request));
        }
        if navigation.view() == Some(View::Gain) {
            dirty |= gain.poll(&mut |filter| host.poll_gain(filter));
        }
        if navigation.view() == Some(View::Cost) {
            dirty |= cost.poll(&mut |range| host.poll_cost(range));
        }
        let on_monitor = navigation.view() == Some(View::Monitor);
        if on_monitor && activity.is_none() && monitor_error.is_none() {
            match host.init_activity() {
                Ok(Some(feed)) => activity = Some(feed),
                Ok(None) => monitor_error = Some("Monitor already running.".to_owned()),
                Err(error) => monitor_error = Some(error.to_string()),
            }
        }
        if let Some(feed) = &mut activity {
            let shown = navigation.monitor_is_shown();
            dirty |= monitor.refresh(feed, shown) && shown;
        }

        if dirty {
            session.terminal.draw(|frame| {
                if let Some(content) = navigation.render(frame, theme) {
                    if navigation.view() == Some(View::Overview) {
                        navigation.dashboard.render(
                            frame,
                            content,
                            projects.inventory_counts(),
                            theme,
                        );
                    } else if navigation.view() == Some(View::Status) {
                        status.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Projects) {
                        projects.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Branches) {
                        branches.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Doctor) {
                        doctor.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Servers) {
                        servers.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Memory) {
                        memory.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Explore) {
                        explore.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Discover) {
                        discover.render(frame, content, theme);
                    } else if navigation.view() == Some(View::VulnReachability) {
                        vuln.render(frame, content, theme);
                    } else if navigation.view() == Some(View::ProfileReport) {
                        profile.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Clean) {
                        clean.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Install) {
                        install.render(frame, content, theme);
                    } else if navigation.view() == Some(View::QualityDiff) {
                        quality.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Bench) {
                        bench.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Verify) {
                        verify.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Tools) {
                        tools.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Gain) {
                        gain.render(frame, content, theme);
                    } else if navigation.view() == Some(View::Cost) {
                        cost.render(frame, content, theme);
                    } else if let Some(feed) = &activity {
                        monitor.render(frame, content, feed, theme);
                    } else if let Some(error) = &monitor_error {
                        frame.render_widget(
                            Paragraph::new(format!("{error}\nEnter  Retry"))
                                .wrap(Wrap { trim: true }),
                            content,
                        );
                    }
                }
            })?;
            dirty = false;
        }

        if !event::poll(POLL_INTERVAL)? {
            continue;
        }
        let event = event::read()?;
        match event {
            Event::Resize(..) => dirty = true,
            Event::Key(key) if navigation.view() == Some(View::Clean) && clean.is_modal() => {
                dirty |= clean.handle(key);
            }
            Event::Key(key)
                if navigation.view() == Some(View::QualityDiff)
                    && quality.captures_keys()
                    && !(key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c' | 'C'))) =>
            {
                dirty |= quality.handle(key);
            }
            Event::Key(key) if navigation.view() == Some(View::Install) && install.is_modal() => {
                dirty |= install.handle(key);
            }
            Event::Key(key) if navigation.view() == Some(View::Tools) && tools.captures_keys() => {
                if tools.cancel_read(key) {
                    host.cancel_tool_read();
                    dirty = true;
                } else {
                    dirty |= tools.handle(key);
                }
            }
            Event::Key(key)
                if navigation.view() == Some(View::VulnReachability)
                    && vuln.captures_keys()
                    && !(key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c' | 'C'))) =>
            {
                dirty |= vuln.handle(key);
            }
            Event::Key(key)
                if navigation.view() == Some(View::Monitor)
                    && let Some(changed) = monitor.handle_filter_key(key) =>
            {
                dirty |= changed;
            }
            Event::Key(key)
                if navigation.view() == Some(View::Projects)
                    && let Some(changed) = projects.handle_filter_key(key) =>
            {
                dirty |= changed;
            }
            Event::Key(key)
                if navigation.view() == Some(View::Cost)
                    && let Some(changed) = cost.handle_filter_key(key) =>
            {
                dirty |= changed;
            }
            Event::Key(key)
                if navigation.view() == Some(View::Explore)
                    && matches!(navigation.overlay, Overlay::None)
                    && let Some(changed) = explore.handle_query_key(key) =>
            {
                dirty |= changed;
            }
            Event::Key(key) => match navigation.handle(key) {
                Input::Quit => break,
                Input::Handled => dirty = true,
                Input::PassThrough if navigation.view() == Some(View::Monitor) => {
                    if let Some(feed) = &mut activity {
                        dirty |= monitor.apply_action(monitor::classify_event(&event), feed);
                    } else if key.code == KeyCode::Enter {
                        monitor_error = None;
                        dirty = true;
                    }
                }
                Input::PassThrough if navigation.view() == Some(View::Status) => {
                    dirty |= status.handle(key);
                }
                Input::PassThrough
                    if navigation.view() == Some(View::Overview)
                        && matches!(key.code, KeyCode::Char('r' | 'R'))
                        && !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    dirty |= projects.reload();
                }
                Input::PassThrough
                    if matches!(navigation.view(), Some(View::Projects | View::Branches))
                        && key.code == KeyCode::Enter
                        && !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    let index = if navigation.view() == Some(View::Branches) {
                        branches.selected_target()
                    } else {
                        projects.selected_target().cloned()
                    };
                    if let Some(index) = index {
                        let change = host.select_status_index(&index);
                        if change != IndexChange::Same {
                            status = StatusView::for_selected_index();
                            explore.reload();
                        }
                        // A comparison names its own branches.
                        if change == IndexChange::Project {
                            quality.project_changed();
                            host.cancel_quality_diff();
                            bench.reload();
                            host.cancel_bench();
                        } else if change == IndexChange::Branch
                            && bench.branch_changed(index.branch.as_deref())
                        {
                            host.cancel_bench();
                        }
                        navigation.open(View::Status);
                        dirty = true;
                    }
                }
                Input::PassThrough if navigation.view() == Some(View::Projects) => {
                    if matches!(key.code, KeyCode::Char('b' | 'B'))
                        && !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && let Some(project) = projects.selected_project()
                    {
                        branches.set_project(project);
                        navigation.open(View::Branches);
                        dirty = true;
                    } else {
                        dirty |= projects.handle(key);
                    }
                }
                Input::PassThrough if navigation.view() == Some(View::Branches) => {
                    dirty |= branches.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Doctor) => {
                    dirty |= doctor.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Servers) => {
                    dirty |= servers.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Memory) => {
                    dirty |= memory.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Explore) => {
                    dirty |= explore.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Discover) => {
                    dirty |= discover.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::VulnReachability) => {
                    if vuln.cancel(key) {
                        host.cancel_vuln_reachability();
                        dirty = true;
                    } else {
                        dirty |= vuln.handle(key);
                    }
                }
                Input::PassThrough if navigation.view() == Some(View::ProfileReport) => {
                    dirty |= profile.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Clean) => {
                    dirty |= clean.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Bench) => {
                    if bench.cancel(key) {
                        host.cancel_bench();
                        dirty = true;
                    } else {
                        dirty |= bench.handle(key);
                    }
                }
                Input::PassThrough if navigation.view() == Some(View::QualityDiff) => {
                    if quality.cancel(key) {
                        host.cancel_quality_diff();
                        dirty = true;
                    } else {
                        dirty |= quality.handle(key);
                    }
                }
                Input::PassThrough if navigation.view() == Some(View::Install) => {
                    dirty |= install.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Verify) => {
                    if verify.cancel(key) {
                        host.cancel_verify();
                        dirty = true;
                    } else {
                        dirty |= verify.handle(key);
                    }
                }
                Input::PassThrough if navigation.view() == Some(View::Tools) => {
                    dirty |= tools.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Gain) => {
                    dirty |= gain.handle(key);
                }
                Input::PassThrough if navigation.view() == Some(View::Cost) => {
                    dirty |= cost.handle(key);
                }
                Input::PassThrough => {}
            },
            _ => {}
        }
    }

    session.restore()
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};

    use super::{HELP_SHORTCUTS, Input, Navigation, Theme, View};
    use crate::projects::InventoryCounts;
    use crate::vuln_reachability::VulnReachabilityView;

    #[test]
    fn dashboard_routes_to_shared_views_and_retains_its_selection() {
        let mut nav = Navigation::new(View::Overview);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        for (index, destination) in [
            View::Monitor,
            View::Projects,
            View::Gain,
            View::Cost,
            View::Doctor,
            View::Status,
        ]
        .into_iter()
        .enumerate()
        {
            if index != 0 {
                nav.handle(key(KeyCode::Down));
            }
            nav.handle(key(KeyCode::Enter));
            assert_eq!(nav.view(), Some(destination));
            nav.handle(key(KeyCode::Char('0')));
            assert_eq!(nav.view(), Some(View::Overview));
            assert_eq!(nav.dashboard.destination(), destination);
        }
    }

    #[test]
    fn dashboard_renders_inventory_and_selected_view_in_compact_and_wide_shells() {
        let mut nav = Navigation::new(View::Overview);
        nav.handle(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        for (width, height) in [(36, 8), (100, 25)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut draw = |inventory| {
                terminal
                    .draw(|frame| {
                        if let Some(area) = nav.render(frame, Theme::Monochrome) {
                            nav.dashboard
                                .render(frame, area, inventory, Theme::Monochrome);
                        }
                    })
                    .unwrap();
                terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>()
            };
            let snapshot = draw(Some(Ok(InventoryCounts {
                projects: 2,
                indexes: 4,
                on_disk: 3,
            })));
            assert!(
                snapshot.contains("Projects 2 | Indexes 3/4 on disk"),
                "{snapshot}"
            );
            assert!(snapshot.contains("> Status"), "{snapshot}");
            if width == 100 {
                assert!(
                    snapshot.contains("Read-only installation diagnostics"),
                    "{snapshot}"
                );
            }
            let unavailable = draw(Some(Err("fixture error")));
            assert!(
                unavailable.contains("Project inventory unavailable"),
                "{unavailable}"
            );
            assert!(unavailable.contains("> Status"), "{unavailable}");
        }
    }

    #[test]
    fn direct_monitor_entry_and_palette_navigation_keep_keys_in_context() {
        let mut nav = Navigation::new(View::Monitor);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(nav.view(), Some(View::Monitor));
        assert!(matches!(nav.handle(key(KeyCode::Tab)), Input::PassThrough));

        nav.handle(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        nav.handle(key(KeyCode::Up));
        nav.handle(key(KeyCode::Up));
        nav.handle(key(KeyCode::Up));
        nav.handle(key(KeyCode::Up));
        assert!(matches!(
            nav.handle(key(KeyCode::Char('q'))),
            Input::Handled
        ));
        assert_eq!(nav.view(), Some(View::Monitor));
        nav.handle(key(KeyCode::Enter));
        assert_eq!(nav.view(), Some(View::Overview));

        nav.handle(key(KeyCode::Char('2')));
        assert_eq!(nav.view(), Some(View::Projects));
        nav.handle(KeyEvent::new_with_kind(
            KeyCode::Char('3'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(nav.view(), Some(View::Projects));
        nav.handle(key(KeyCode::Char('3')));
        assert_eq!(nav.view(), Some(View::Monitor));
        assert!(matches!(nav.handle(key(KeyCode::Char('q'))), Input::Quit));
    }

    #[test]
    fn status_is_a_direct_route_and_is_remembered_in_overview() {
        let mut nav = Navigation::new(View::Status);
        let press =
            |nav: &mut Navigation, code| nav.handle(KeyEvent::new(code, KeyModifiers::NONE));
        assert_eq!(nav.view(), Some(View::Status));
        press(&mut nav, KeyCode::Char('['));
        assert_eq!(nav.view(), Some(View::Overview));
        press(&mut nav, KeyCode::Char(']'));
        press(&mut nav, KeyCode::Char('3'));
        assert_eq!(nav.view(), Some(View::Monitor));
        press(&mut nav, KeyCode::Char('1'));
        assert_eq!(nav.view(), Some(View::Status));
    }

    #[test]
    fn doctor_is_available_from_system_and_owns_its_detail_keys() {
        let mut nav = Navigation::new(View::Overview);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        nav.handle(key(KeyCode::Char('5')));
        assert_eq!(nav.view(), Some(View::Doctor));
        assert!(matches!(
            nav.handle(key(KeyCode::Enter)),
            Input::PassThrough
        ));
        assert!(matches!(nav.handle(key(KeyCode::Esc)), Input::PassThrough));
        nav.handle(key(KeyCode::Char('1')));
        assert_eq!(nav.view(), Some(View::Overview));
    }

    #[test]
    fn explore_is_available_in_intelligence_and_routes_browser_keys() {
        let mut nav = Navigation::new(View::VulnReachability);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(matches!(
            nav.handle(key(KeyCode::Char(']'))),
            Input::Handled
        ));
        assert_eq!(nav.view(), Some(View::Explore));
        assert!(
            nav.help_shortcuts()
                .any(|shortcut| shortcut.contains("Edit query"))
        );
        for code in [
            KeyCode::Char('/'),
            KeyCode::Tab,
            KeyCode::Enter,
            KeyCode::Backspace,
        ] {
            assert!(matches!(nav.handle(key(code)), Input::PassThrough));
        }
    }

    #[test]
    fn memory_is_available_from_system_and_keeps_its_subtab() {
        let mut nav = Navigation::new(View::Servers);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        nav.handle(key(KeyCode::Char(']')));
        assert_eq!(nav.view(), Some(View::Memory));
        nav.handle(key(KeyCode::Char('3')));
        nav.handle(key(KeyCode::Char('5')));
        assert_eq!(nav.view(), Some(View::Memory));
        assert!(
            nav.help_shortcuts()
                .any(|shortcut| shortcut == "R  Sample memory now")
        );
    }

    #[test]
    fn discover_keeps_its_totals_in_short_shells() {
        use crate::discover::{DiscoverOpportunity, DiscoverReport, DiscoverView};

        let nav = Navigation::new(View::Discover);
        let mut view = DiscoverView::new(&["month"], "month");
        assert!(view.poll(|_| {
            Some(Ok(DiscoverReport {
                examined: 20_000,
                replaceable: 45_600,
                measured: 12_300,
                addressable: 246_800_000,
                recoverable: 123_400_000,
                recoverable_fraction: 0.5,
                opportunities: vec![DiscoverOpportunity {
                    tool: "Read",
                    suggestion: "read",
                    turns: 45_600,
                    measured: 12_300,
                    addressable: 246_800_000,
                    recoverable: 123_400_000,
                }],
                exclusions: Vec::new(),
            }))
        }));
        for (width, height) in [(36, 8), (36, 9), (80, 24), (100, 30), (120, 40), (160, 50)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    if let Some(area) = nav.render(frame, Theme::Monochrome) {
                        view.render(frame, area, Theme::Monochrome);
                    }
                })
                .unwrap();
            let screen = terminal.backend().to_string();
            assert!(screen.contains("> Read"), "{screen}");
            if height < 10 {
                assert!(
                    screen.contains("month 12.3k/45.6k sized ~123.4M est."),
                    "{screen}"
                );
            } else {
                assert!(screen.contains("12300/45600 measured"), "{screen}");
            }
        }
    }

    #[test]
    fn short_shells_keep_a_finding_and_its_evidence_on_screen() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let nav = Navigation::new(View::VulnReachability);
        let mut view = VulnReachabilityView::new(false);
        let mut report = crate::vuln_reachability::tests::sample_report(false);
        report.borrowed_index = Some("main".to_owned());
        assert!(view.poll(|request| Some((request, Ok(report)))));
        let render = |view: &mut VulnReachabilityView, height| {
            let mut terminal = Terminal::new(TestBackend::new(36, height)).unwrap();
            terminal
                .draw(|frame| {
                    if let Some(area) = nav.render(frame, Theme::Monochrome) {
                        view.render(frame, area, Theme::Monochrome);
                    }
                })
                .unwrap();
            terminal.backend().to_string()
        };
        for filtered in [false, true] {
            if filtered {
                assert!(view.handle(key(KeyCode::Char('f'))));
            }
            for height in [8, 9, 10] {
                let list = render(&mut view, height);
                assert!(list.contains("> DEMO-001"), "{height}\n{list}");
                assert!(list.contains("NOT THIS BRANCH"), "{height}\n{list}");
                assert!(view.handle(key(KeyCode::Enter)));
                let details = render(&mut view, height);
                assert!(
                    details.contains("Advisory: DEMO-001"),
                    "{height}\n{details}"
                );
                assert!(view.handle(key(KeyCode::Esc)));
            }
        }
    }

    #[test]
    fn doctor_remains_browsable_in_short_shell_at_36x8() {
        use crate::doctor::{CheckStatus, DoctorCheck, DoctorSection, DoctorView};

        let nav = Navigation::new(View::Doctor);
        let mut doctor = DoctorView::default();
        let mut report = Some(Ok(vec![
            DoctorSection {
                title: "Current project".into(),
                checks: vec![DoctorCheck {
                    status: CheckStatus::Passed,
                    message: "Index found".into(),
                }],
            },
            DoctorSection {
                title: "Agent integrations".into(),
                checks: vec![DoctorCheck {
                    status: CheckStatus::Warning,
                    message: format!(
                        "Agent settings need attention.\n{}Run tokensave install",
                        "Configuration detail\n".repeat(12)
                    ),
                }],
            },
        ]));
        assert!(doctor.poll(&mut || report.take()));

        let mut terminal = Terminal::new(TestBackend::new(36, 8)).unwrap();
        let mut render_shell = |doctor: &mut DoctorView| {
            terminal
                .draw(|frame| {
                    let content = nav
                        .render(frame, Theme::Monochrome)
                        .expect("Doctor content area");
                    doctor.render(frame, content, Theme::Monochrome);
                })
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };

        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let groups = render_shell(&mut doctor);
        assert!(groups.contains("> Pass Current project"), "{groups}");
        assert!(groups.contains("Warn Agent integrations"), "{groups}");

        assert!(doctor.handle(key(KeyCode::Down)));
        assert!(doctor.handle(key(KeyCode::Enter)));
        let details = render_shell(&mut doctor);
        assert!(
            details.contains("Agent settings need attention."),
            "{details}"
        );

        assert!(doctor.handle(key(KeyCode::End)));
        let scrolled = render_shell(&mut doctor);
        assert!(scrolled.contains("Run tokensave install"), "{scrolled}");

        assert!(doctor.handle(key(KeyCode::Esc)));
        let back = render_shell(&mut doctor);
        assert!(back.contains("> Warn Agent integrations"), "{back}");
    }

    #[test]
    fn gain_and_cost_cycle_in_usage_and_keep_their_subtab() {
        let mut nav = Navigation::new(View::Monitor);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        nav.handle(key(KeyCode::Char(']')));
        assert_eq!(nav.view(), Some(View::Gain));
        nav.handle(key(KeyCode::Char(']')));
        assert_eq!(nav.view(), Some(View::Cost));
        assert!(matches!(nav.handle(key(KeyCode::Tab)), Input::PassThrough));
        nav.handle(key(KeyCode::Char('1')));
        nav.handle(key(KeyCode::Char('3')));
        assert_eq!(nav.view(), Some(View::Cost));
        nav.handle(key(KeyCode::Char(']')));
        assert_eq!(nav.view(), Some(View::Monitor));
    }

    #[test]
    fn monitor_refresh_visibility_follows_the_selected_view_and_overlays() {
        let mut navigation = Navigation::new(View::Monitor);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(navigation.monitor_is_shown());
        navigation.handle(key(KeyCode::Char('?')));
        assert!(!navigation.monitor_is_shown());
        navigation.handle(key(KeyCode::Esc));
        assert!(navigation.monitor_is_shown());
        navigation.handle(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        assert!(!navigation.monitor_is_shown());
        navigation.handle(key(KeyCode::Esc));
        assert!(navigation.monitor_is_shown());
        navigation.handle(key(KeyCode::Char(']')));
        assert_eq!(navigation.view(), Some(View::Gain));
        assert!(!navigation.monitor_is_shown());
    }

    #[test]
    fn monitor_route_is_visible_at_compact_and_wide_dimensions() {
        for (width, height) in [(36, 12), (80, 24), (120, 40), (200, 50)] {
            let navigation = Navigation::new(View::Monitor);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    let content = navigation.render(frame, Theme::Monochrome);
                    assert!(content.is_some_and(|area| !area.is_empty()));
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
            assert!(
                text.contains("TokenSave / Usage / Monitor"),
                "{width}x{height}"
            );
            assert!(text.contains("Q Quit"), "{width}x{height}");
            assert!(text.contains("[Monitor]"), "{width}x{height}");
            assert!(
                buffer
                    .content()
                    .iter()
                    .any(|cell| cell.modifier.contains(Modifier::REVERSED))
            );
            assert!(
                buffer
                    .content()
                    .iter()
                    .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset)
            );
        }
    }

    #[test]
    fn compact_monitor_help_scrolls_and_reopens_at_the_top() {
        let mut nav = Navigation::new(View::Monitor);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut terminal = Terminal::new(TestBackend::new(36, 12)).unwrap();
        let mut render_help = |nav: &Navigation| {
            terminal
                .draw(|frame| assert!(nav.render(frame, Theme::Monochrome).is_none()))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };

        nav.handle(key(KeyCode::Char('?')));
        let initial = render_help(&nav);
        assert!(initial.contains("Up/Down Scroll"));
        assert!(initial.contains("Switch sections"));
        assert!(!initial.contains("Clear session totals"));

        let scroll_steps = HELP_SHORTCUTS.len() + 1;
        for _ in 0..scroll_steps {
            assert!(matches!(nav.handle(key(KeyCode::Down)), Input::Handled));
        }
        let scrolled = render_help(&nav);
        assert!(!scrolled.contains("Switch sections"));
        assert!(scrolled.contains("Filter the focused table"));
        assert!(scrolled.contains("Clear session totals"));
        for _ in 0..scroll_steps {
            nav.handle(key(KeyCode::Up));
        }
        assert_eq!(render_help(&nav), initial);

        nav.handle(key(KeyCode::Down));
        nav.handle(key(KeyCode::Esc));
        nav.handle(key(KeyCode::Char('?')));
        assert_eq!(render_help(&nav), initial);
    }

    #[test]
    fn selection_uses_the_canonical_palette() {
        assert_eq!(Theme::TrueColor.canvas().bg, Some(Color::Rgb(16, 20, 24)));
        assert_eq!(
            Theme::TrueColor.selected().fg,
            Some(Color::Rgb(103, 213, 232))
        );
        assert_eq!(Theme::TrueColor.selected().bg, Some(Color::Rgb(41, 52, 60)));
        assert_eq!(Theme::Ansi256.selected().bg, Some(Color::Indexed(237)));
        assert_eq!(Theme::Ansi16.canvas().bg, None);
        assert!(
            Theme::Ansi16
                .selected()
                .add_modifier
                .contains(Modifier::REVERSED)
        );
    }

    #[test]
    fn quality_diff_cycles_in_intelligence_and_exposes_shortcuts() {
        let mut nav = Navigation::new(View::Explore);
        nav.handle(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
        assert_eq!(nav.view(), Some(View::QualityDiff));
        assert!(
            nav.help_shortcuts()
                .any(|shortcut| shortcut.contains("limitations and settings"))
        );
        nav.handle(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
        assert_eq!(nav.view(), Some(View::Bench));
        assert!(
            nav.help_shortcuts()
                .any(|shortcut| shortcut.contains("Start the benchmark"))
        );
    }

    #[test]
    fn install_cycles_in_settings_and_exposes_shortcuts() {
        let mut nav = Navigation::new(View::Clean);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        nav.handle(key(KeyCode::Char(']')));
        assert_eq!(nav.view(), Some(View::Install));
        assert!(
            nav.help_shortcuts()
                .any(|shortcut| shortcut.contains("Review the marked changes"))
        );
        nav.handle(key(KeyCode::Char('1')));
        nav.handle(key(KeyCode::Char('6')));
        assert_eq!(nav.view(), Some(View::Install));
    }

    #[test]
    fn vulnerabilities_cycles_in_intelligence_and_exposes_shortcuts() {
        let mut nav = Navigation::new(View::Discover);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        nav.handle(key(KeyCode::Char(']')));
        assert_eq!(nav.view(), Some(View::VulnReachability));
        assert!(
            nav.help_shortcuts()
                .any(|shortcut| shortcut.contains("OSV online"))
        );
        nav.handle(key(KeyCode::Char('1')));
        nav.handle(key(KeyCode::Char('4')));
        assert_eq!(nav.view(), Some(View::VulnReachability));

        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal
            .draw(|frame| {
                let area = nav.render(frame, Theme::Monochrome);
                assert!(area.is_some());
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("TokenSave / Intelligence / Vulnerabilities"));
        assert!(text.contains("[Vulnerabilities]"));
    }
}
