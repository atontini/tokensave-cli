//! Run the retrieval benchmark on request and compare runs of this session.

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph, Wrap};

use crate::display::{format_number, format_token_count};
use crate::theme::Theme;

mod constants {
    pub(super) const DETAIL_PANEL_WIDTH: u16 = 92;
    pub(super) const CAUTIONS: [&str; 3] = [
        "Tokens are estimates (bytes / 4): the returned context against the full files.",
        "This is a retrieval proxy, not an end-to-end A/B evaluation.",
        "Correctness is not measured.",
    ];
}

pub(crate) const SHORTCUTS: &[&str] = &[
    "S  Start the benchmark or run it again",
    "Enter  Start, or inspect the selected query",
    "Up / Down  Select a query or scroll",
    "Home / End  First or last query",
    "Esc  Cancel a running benchmark or go back",
    "R  Reload the query set and forget results",
];

/// What a run would do. The view shows this before any work starts.
pub struct BenchPlan {
    pub project: String,
    pub branch: Option<String>,
    /// The checked-out branch, whose files give the baseline.
    pub checkout: Option<String>,
    pub warning: Option<String>,
    pub query_set: String,
    pub max_nodes: usize,
    pub tasks: Vec<String>,
}

/// One completed query.
pub struct BenchRow {
    pub task: String,
    pub baseline_tokens: u64,
    pub context_tokens: u64,
    pub savings_percent: f64,
    pub files: usize,
    pub nodes: usize,
    /// The baseline was smaller than the context and was raised to match it.
    pub baseline_raised: bool,
    pub unreadable_files: usize,
    pub elapsed: Duration,
}

/// Totals of the queries completed so far.
#[derive(Clone, Copy, Default)]
pub struct BenchTotals {
    pub baseline_tokens: u64,
    pub context_tokens: u64,
    pub mean_savings_percent: f64,
}

pub enum BenchRequest<'a> {
    Plan,
    /// Run exactly what the plan showed.
    Run(&'a BenchPlan),
}

pub enum BenchUpdate {
    Plan(BenchPlan),
    Completed {
        row: BenchRow,
        totals: BenchTotals,
    },
    Finished,
    Failed(String),
    /// The checkout or index no longer matches the plan, so only a reload helps.
    Outdated(String),
}

#[derive(Clone, PartialEq, Eq)]
enum RunState {
    Running,
    Complete,
    Cancelled,
    Failed(String),
}

impl RunState {
    /// Marks a row of a run that is not complete.
    fn suffix(&self) -> &'static str {
        match self {
            Self::Running => " | Running",
            Self::Complete => "",
            Self::Cancelled | Self::Failed(_) => " | PARTIAL",
        }
    }
}

struct Run {
    state: RunState,
    rows: Vec<BenchRow>,
    totals: BenchTotals,
}

#[derive(Default)]
pub(crate) struct BenchView {
    plan: Option<Result<BenchPlan, String>>,
    current: Option<Run>,
    /// The latest earlier run that completed with the same plan.
    previous: Option<Run>,
    selected: usize,
    detail: Option<u16>,
    /// Scroll offset while a message fills the view instead of the rows.
    message: Option<u16>,
    /// Whether the message of a failed run was closed to reach its rows.
    message_closed: bool,
    /// Whether the selected branch is not the one the plan was made for.
    outdated: bool,
    /// Whether a run found that its plan no longer holds.
    stale: bool,
}

impl BenchView {
    /// Drop an unused plan. Results stay until a reload, and are marked while
    /// the selected branch is not the one they came from.
    pub(crate) fn branch_changed(&mut self, selected: Option<&str>) -> bool {
        if let (Some(Ok(plan)), Some(_)) = (&self.plan, &self.current) {
            self.outdated = plan.branch.as_deref() != selected;
            return false;
        }
        self.reload();
        true
    }

    /// Forget the plan and results, for example after a project change.
    pub(crate) fn reload(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn poll(
        &mut self,
        mut load: impl FnMut(BenchRequest<'_>) -> Option<BenchUpdate>,
    ) -> bool {
        let mut changed = false;
        loop {
            let request = match (&self.plan, &self.current) {
                (None, _) => BenchRequest::Plan,
                (
                    Some(Ok(plan)),
                    Some(Run {
                        state: RunState::Running,
                        ..
                    }),
                ) => BenchRequest::Run(plan),
                _ => return changed,
            };
            let Some(update) = load(request) else {
                return changed;
            };
            changed = true;
            match (update, &mut self.current) {
                (BenchUpdate::Plan(plan), _) => self.plan = Some(Ok(plan)),
                (BenchUpdate::Completed { row, totals }, Some(run)) => {
                    run.rows.push(row);
                    run.totals = totals;
                }
                (BenchUpdate::Finished, Some(run)) => run.state = RunState::Complete,
                (BenchUpdate::Failed(error), Some(run)) => run.state = RunState::Failed(error),
                (BenchUpdate::Outdated(error), Some(run)) => {
                    run.state = RunState::Failed(error);
                    self.stale = true;
                }
                (BenchUpdate::Failed(error), None) => self.plan = Some(Err(error)),
                (_, None) => return changed,
            }
        }
    }

    /// Stop a running benchmark. The host must then drop it.
    pub(crate) fn cancel(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc
            && self.detail.is_none()
            && let Some(run) = &mut self.current
            && run.state == RunState::Running
        {
            run.state = RunState::Cancelled;
            return true;
        }
        false
    }

    fn start(&mut self) -> bool {
        let ready = matches!(&self.plan, Some(Ok(plan)) if !plan.tasks.is_empty());
        let running = matches!(&self.current, Some(run) if run.state == RunState::Running);
        if !ready || running || self.outdated || self.stale {
            return false;
        }
        let finished = self.current.replace(Run {
            state: RunState::Running,
            rows: Vec::new(),
            totals: BenchTotals::default(),
        });
        // A partial run is not a fair reference, so an older complete one stays.
        if let Some(run) = finished.filter(|run| run.state == RunState::Complete) {
            self.previous = Some(run);
        }
        self.selected = 0;
        self.detail = None;
        self.message = None;
        self.message_closed = false;
        true
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || self.plan.is_none()
        {
            return false;
        }
        if let Some(offset) = &mut self.detail {
            match key.code {
                KeyCode::Esc => self.detail = None,
                KeyCode::Up => *offset = offset.saturating_sub(1),
                KeyCode::Down => *offset = offset.saturating_add(1),
                _ => return false,
            }
            return true;
        }
        let rows = self.current.as_ref().map_or(0, |run| run.rows.len());
        let running = matches!(&self.current, Some(run) if run.state == RunState::Running);
        match key.code {
            KeyCode::Char('s' | 'S') if key.kind == KeyEventKind::Press => return self.start(),
            KeyCode::Enter if self.current.is_none() && key.kind == KeyEventKind::Press => {
                return self.start();
            }
            KeyCode::Enter if rows > 0 && self.message.is_none() => self.detail = Some(0),
            KeyCode::Char('r' | 'R') if !running => self.reload(),
            KeyCode::Up | KeyCode::Down if self.message.is_some() => {
                self.message = self.message.map(|offset| match key.code {
                    KeyCode::Up => offset.saturating_sub(1),
                    _ => offset.saturating_add(1),
                });
            }
            KeyCode::Esc if self.message.is_some() && rows > 0 => {
                self.message = None;
                self.message_closed = true;
            }
            KeyCode::Enter | KeyCode::Home | KeyCode::End if self.message.is_some() => {
                return false;
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => self.selected = (self.selected + 1).min(rows.saturating_sub(1)),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = rows.saturating_sub(1),
            _ => return false,
        }
        true
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [body, footer] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let message = self.message.take().unwrap_or_default();
        let plan = match &self.plan {
            None => {
                frame.render_widget(Paragraph::new("Checking the index and query set..."), body);
                return;
            }
            Some(Err(error)) => {
                let mut lines = vec![Line::styled("Benchmark unavailable", theme.warning())];
                lines.extend(error.lines().map(Line::raw));
                self.message = Some(scroll_text(frame, body, lines, message));
                frame.render_widget(Paragraph::new("R Retry  Up/Down Scroll"), footer);
                return;
            }
            Some(Ok(plan)) => plan,
        };
        let Some(run) = &self.current else {
            self.message = Some(scroll_text(frame, body, plan_lines(plan, theme), message));
            let controls = if plan.tasks.is_empty() {
                "R Reload  Up/Down Scroll"
            } else {
                "Enter Start  R Reload  Up/Down Scroll"
            };
            frame.render_widget(Paragraph::new(controls), footer);
            return;
        };

        let controls = match (self.detail, &run.state) {
            (Some(_), _) => "Up/Down Scroll  Esc Back",
            (None, RunState::Running) if run.rows.is_empty() => "Esc Cancel",
            (None, RunState::Running) => "Esc Cancel  Enter Details",
            _ if (self.outdated || self.stale) && run.rows.is_empty() => "R Reload",
            _ if self.outdated || self.stale => "Enter Details  R Reload",
            _ if run.rows.is_empty() => "S Run again  R Reload",
            _ => "Enter Details  S Run again  R Reload",
        };
        frame.render_widget(Paragraph::new(controls), footer);

        let wide = area.width >= constants::DETAIL_PANEL_WIDTH;
        let row = run.rows.get(self.selected);
        let earlier = self
            .previous
            .as_ref()
            .and_then(|previous| previous.rows.get(self.selected));
        if let (Some(offset), Some(row), false) = (self.detail, row, wide) {
            let mut lines = detail_lines(row, earlier, theme);
            // The summary is not on the screen, so say what this row belongs to.
            let origin = format!("{}{}", index_label(plan, self.outdated), run.state.suffix());
            lines.insert(1, Line::raw(origin));
            self.detail = Some(scroll_text(frame, body, lines, offset));
            return;
        }

        let summary = summary_lines(plan, run, self.previous.as_ref(), self.outdated, theme);
        let paragraph = Paragraph::new(summary.clone()).wrap(Wrap { trim: true });
        let height = u16::try_from(paragraph.line_count(body.width)).unwrap_or(u16::MAX);
        let failed = matches!(run.state, RunState::Failed(_));
        if failed
            && !self.message_closed
            && self.detail.is_none()
            && height > body.height.saturating_sub(2)
        {
            // Show the whole error before the rows.
            self.message = Some(scroll_text(frame, body, summary, message));
            let controls = match (run.rows.is_empty(), self.outdated || self.stale) {
                (true, true) => "Up/Down Scroll  R Reload",
                (true, false) => "S Run again  R Reload  Up/Down Scroll",
                (false, true) => "Esc Rows  R Reload  Up/Down Scroll",
                (false, false) => "Esc Rows  S Run again  R Reload  Up/Down Scroll",
            };
            frame.render_widget(Clear, footer);
            frame.render_widget(Paragraph::new(controls), footer);
            return;
        }
        let [header, content] = Layout::vertical([
            Constraint::Length(height.min(body.height.saturating_sub(2).max(1))),
            Constraint::Min(0),
        ])
        .areas(body);
        frame.render_widget(paragraph, header);
        let [list, _, detail] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(if wide { 2 } else { 0 }),
            Constraint::Fill(u16::from(wide)),
        ])
        .areas(content);
        render_rows(
            frame,
            list,
            run,
            self.previous.as_ref(),
            self.selected,
            theme,
        );
        if wide && let Some(row) = row {
            let offset = scroll_text(
                frame,
                detail,
                detail_lines(row, earlier, theme),
                self.detail.unwrap_or_default(),
            );
            self.detail = self.detail.map(|_| offset);
        }
    }
}

fn index_label(plan: &BenchPlan, outdated: bool) -> String {
    format!(
        "Index: {}{}",
        plan.branch.as_deref().unwrap_or("default"),
        if outdated { " (not selected)" } else { "" }
    )
}

fn plan_lines(plan: &BenchPlan, theme: Theme) -> Vec<Line<'_>> {
    let mut lines = vec![Line::styled("Retrieval benchmark", theme.accent())];
    // Before the rest, so that a short terminal shows it.
    if let Some(warning) = &plan.warning {
        lines.push(Line::styled(warning.as_str(), theme.warning()));
    }
    lines.extend([
        Line::raw(format!("Project: {}", plan.project)),
        Line::raw(format!(
            "Index: {}",
            plan.branch.as_deref().unwrap_or("default")
        )),
        Line::raw(format!("Query set: {}", plan.query_set)),
        Line::raw(format!(
            "Queries: {} | Max nodes: {}",
            plan.tasks.len(),
            plan.max_nodes
        )),
    ]);
    lines.push(Line::raw(""));
    lines.push(if plan.tasks.is_empty() {
        Line::styled("The query set is empty.", theme.warning())
    } else {
        Line::raw("Nothing has run yet. Press Enter to start.")
    });
    lines.extend(constants::CAUTIONS.map(Line::raw));
    lines
}

fn summary_lines<'a>(
    plan: &'a BenchPlan,
    run: &'a Run,
    previous: Option<&Run>,
    outdated: bool,
    theme: Theme,
) -> Vec<Line<'a>> {
    let progress = format!(
        "{} | {}/{} queries",
        index_label(plan, outdated),
        run.rows.len(),
        plan.tasks.len()
    );
    let mut lines = vec![match &run.state {
        RunState::Running => Line::styled(format!("Running | {progress}"), theme.accent()),
        RunState::Complete => Line::styled(format!("Complete | {progress}"), theme.success()),
        RunState::Cancelled => {
            Line::styled(format!("PARTIAL | Cancelled | {progress}"), theme.warning())
        }
        RunState::Failed(error) => Line::styled(
            format!("PARTIAL | Failed | {progress} | {error}"),
            theme.error(),
        ),
    }];
    // Before the totals it qualifies, so that a short terminal shows it.
    if let Some(warning) = &plan.warning {
        lines.push(Line::styled(warning.as_str(), theme.warning()));
    }
    if !run.rows.is_empty() {
        let elapsed: Duration = run.rows.iter().map(|row| row.elapsed).sum();
        lines.push(Line::raw(format!(
            "Mean savings {:.1}% | {} -> {} est. tokens | {} on this machine",
            run.totals.mean_savings_percent,
            format_token_count(run.totals.baseline_tokens),
            format_token_count(run.totals.context_tokens),
            format_elapsed(elapsed)
        )));
        lines.push(Line::raw(match (previous, &run.state) {
            (Some(previous), RunState::Complete) => format!(
                "Against the previous run: savings {}, context {} tokens",
                points(run.totals.mean_savings_percent - previous.totals.mean_savings_percent),
                signed(run.totals.context_tokens, previous.totals.context_tokens)
            ),
            (Some(_), _) => "Totals are compared once all queries complete.".to_owned(),
            (None, _) => "No earlier complete run in this session.".to_owned(),
        }));
    }
    lines.push(Line::raw(
        "Retrieval proxy, not an A/B evaluation. Correctness is not measured.",
    ));
    lines
}

fn render_rows(
    frame: &mut Frame<'_>,
    area: Rect,
    run: &Run,
    previous: Option<&Run>,
    selected: usize,
    theme: Theme,
) {
    if run.rows.is_empty() {
        let text = if run.state == RunState::Running {
            "Waiting for the first query..."
        } else {
            "No query completed."
        };
        frame.render_widget(Paragraph::new(text), area);
        return;
    }
    let height = usize::from(area.height);
    let first = selected.saturating_sub(height.saturating_sub(1));
    let lines: Vec<_> = run
        .rows
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(index, row)| {
            let delta = previous
                .and_then(|previous| previous.rows.get(index))
                .map_or_else(String::new, |earlier| {
                    format!(" ({:+.1})", row.savings_percent - earlier.savings_percent)
                });
            let caution = if row.baseline_raised || row.unreadable_files > 0 {
                "!"
            } else {
                " "
            };
            let text = format!(
                "{caution}{:>5.1}%{delta}  {}",
                row.savings_percent, row.task
            );
            if index == selected {
                Line::styled(format!("> {text}"), theme.selected())
            } else {
                Line::raw(format!("  {text}"))
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn detail_lines<'a>(row: &'a BenchRow, earlier: Option<&BenchRow>, theme: Theme) -> Vec<Line<'a>> {
    let mut lines = vec![
        Line::styled(row.task.as_str(), theme.accent()),
        Line::raw(""),
        Line::raw(format!("Savings: {:.1}%", row.savings_percent)),
        Line::raw(format!(
            "Baseline: {} est. tokens",
            format_number(row.baseline_tokens)
        )),
        Line::raw(format!(
            "Context: {} est. tokens",
            format_number(row.context_tokens)
        )),
        Line::raw(format!("Files: {} | Nodes: {}", row.files, row.nodes)),
        Line::raw(format!(
            "Elapsed on this machine: {}",
            format_elapsed(row.elapsed)
        )),
    ];
    if row.baseline_raised {
        lines.push(Line::styled(
            "! The files were smaller than the context, so the baseline was raised to match it.",
            theme.warning(),
        ));
    }
    if row.unreadable_files > 0 {
        lines.push(Line::styled(
            format!(
                "! Referenced files that could not be read and count as zero: {}",
                row.unreadable_files
            ),
            theme.warning(),
        ));
    }
    if let Some(earlier) = earlier {
        lines.push(Line::raw(""));
        lines.push(Line::styled("Against the previous run", theme.accent()));
        lines.push(Line::raw(format!(
            "Savings: {}",
            points(row.savings_percent - earlier.savings_percent)
        )));
        lines.push(Line::raw(format!(
            "Baseline: {} | Context: {} tokens",
            signed(row.baseline_tokens, earlier.baseline_tokens),
            signed(row.context_tokens, earlier.context_tokens)
        )));
    }
    lines
}

fn points(change: f64) -> String {
    format!("{change:+.1} points")
}

fn signed(now: u64, before: u64) -> String {
    let sign = if now < before { "-" } else { "+" };
    format!("{sign}{}", format_number(now.abs_diff(before)))
}

fn format_elapsed(elapsed: Duration) -> String {
    if elapsed < Duration::from_secs(1) {
        format!("{} ms", elapsed.as_millis())
    } else {
        format!("{:.1} s", elapsed.as_secs_f64())
    }
}

fn scroll_text(frame: &mut Frame<'_>, area: Rect, lines: Vec<Line<'_>>, offset: u16) -> u16 {
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let last = text
        .line_count(area.width)
        .saturating_sub(usize::from(area.height));
    let offset = offset.min(u16::try_from(last).unwrap_or(u16::MAX));
    frame.render_widget(text.scroll((offset, 0)), area);
    offset
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn plan(tasks: &[&str]) -> BenchUpdate {
        BenchUpdate::Plan(BenchPlan {
            project: "/demo/project".to_owned(),
            branch: Some("main".to_owned()),
            checkout: Some("main".to_owned()),
            warning: None,
            query_set: "Built-in default set".to_owned(),
            max_nodes: 20,
            tasks: tasks.iter().map(|&task| task.to_owned()).collect(),
        })
    }

    fn completed(task: &str, context_tokens: u64) -> BenchUpdate {
        let savings_percent = 100.0 - context_tokens as f64 / 10.0;
        BenchUpdate::Completed {
            row: BenchRow {
                task: task.to_owned(),
                baseline_tokens: 1000,
                context_tokens,
                savings_percent,
                files: 3,
                nodes: 9,
                baseline_raised: context_tokens == 1000,
                unreadable_files: 0,
                elapsed: Duration::from_millis(12),
            },
            totals: BenchTotals {
                baseline_tokens: 1000,
                context_tokens,
                mean_savings_percent: savings_percent,
            },
        }
    }

    fn ready() -> BenchView {
        let mut view = BenchView::default();
        let mut updates = vec![plan(&["find a", "find b"])];
        assert!(view.poll(|request| {
            assert!(matches!(request, BenchRequest::Plan));
            updates.pop()
        }));
        view
    }

    fn deliver(view: &mut BenchView, updates: Vec<BenchUpdate>) {
        let mut updates = updates.into_iter();
        assert!(view.poll(|request| {
            assert!(
                matches!(request, BenchRequest::Run(plan) if plan.tasks == ["find a", "find b"])
            );
            updates.next()
        }));
        assert!(updates.next().is_none());
    }

    fn press(view: &mut BenchView, code: KeyCode) -> bool {
        view.handle(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn screen(view: &mut BenchView, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(usize::from(width))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>() + "\n")
            .collect()
    }

    #[test]
    fn nothing_runs_until_it_is_requested() {
        let mut view = ready();
        assert!(!view.poll(|_| panic!("opening the view must not start work")));
        let text = screen(&mut view, 80, 14);
        for expected in [
            "Project: /demo/project",
            "Queries: 2 | Max nodes: 20",
            "Nothing has run yet",
            "Correctness is not measured",
        ] {
            assert!(text.contains(expected), "{expected}\n{text}");
        }
        press(&mut view, KeyCode::Down);
        assert!(!view.poll(|_| panic!("moving must not start work")));
        assert!(press(&mut view, KeyCode::Enter));
        assert!(!view.poll(|_| None));
        assert!(!press(&mut view, KeyCode::Char('s')));

        let mut empty = BenchView::default();
        let mut updates = vec![plan(&[])];
        empty.poll(|_| updates.pop());
        assert!(!press(&mut empty, KeyCode::Enter));
        assert!(screen(&mut empty, 80, 14).contains("query set is empty"));
    }

    #[test]
    fn short_terminals_can_scroll_to_every_warning_and_error() {
        fn scroll(view: &mut BenchView) -> String {
            let mut seen = screen(view, 36, 4);
            for _ in 0..30 {
                assert!(press(view, KeyCode::Down));
                seen += &screen(view, 36, 4);
            }
            seen
        }
        let mut view = BenchView::default();
        let mut updates = vec![plan(&["find a", "find b"])];
        if let BenchUpdate::Plan(plan) = &mut updates[0] {
            plan.warning = Some("Index and files differ".to_owned());
        }
        view.poll(|_| updates.pop());
        assert!(screen(&mut view, 36, 4).contains("Index and files differ"));
        assert!(scroll(&mut view).contains("Correctness is not measured"));

        press(&mut view, KeyCode::Char('s'));
        let error = "the database could not be read because of a long reason END";
        deliver(
            &mut view,
            vec![
                completed("find a", 300),
                BenchUpdate::Failed(error.to_owned()),
            ],
        );
        screen(&mut view, 36, 4);
        assert!(scroll(&mut view).contains("END"));
        // The rows come back before one can be opened.
        assert!(!press(&mut view, KeyCode::Enter));
        assert!(press(&mut view, KeyCode::Esc));
        let rows = screen(&mut view, 36, 4);
        assert!(
            rows.contains("find a") && rows.contains("PARTIAL"),
            "{rows}"
        );
        assert!(press(&mut view, KeyCode::Enter));
        assert!(screen(&mut view, 36, 4).contains("find a"));
    }

    #[test]
    fn another_branch_replaces_only_an_unused_plan() {
        let mut view = ready();
        assert!(view.branch_changed(Some("feature")));
        assert!(view.plan.is_none());
        let mut view = ready();
        press(&mut view, KeyCode::Char('s'));
        deliver(&mut view, vec![completed("find a", 300)]);
        assert!(screen(&mut view, 80, 14).contains("Index: main | 1/"));
        assert!(!view.branch_changed(Some("feature")));
        deliver(&mut view, vec![BenchUpdate::Finished]);
        for height in [4, 14] {
            let results = screen(&mut view, 80, height);
            assert!(results.contains("Index: main (not selected)"), "{results}");
            assert!(results.contains("find a"), "{results}");
            assert!(!results.contains("S Run again"), "{results}");
        }
        press(&mut view, KeyCode::Enter);
        let detail = screen(&mut view, 80, 14);
        assert!(detail.contains("Index: main (not selected)"), "{detail}");
        press(&mut view, KeyCode::Esc);
        // Selecting the branch of the results explicitly, or again, clears it.
        assert!(!view.branch_changed(Some("main")));
        let results = screen(&mut view, 80, 14);
        assert!(!results.contains("not selected"), "{results}");
        assert!(results.contains("S Run again"), "{results}");
        assert!(!view.branch_changed(Some("feature")));
        assert!(!press(&mut view, KeyCode::Char('s')));
        assert!(press(&mut view, KeyCode::Char('r')));
        assert!(!view.outdated);
    }

    #[test]
    fn an_index_without_branches_stays_selected() {
        let mut view = ready();
        if let Some(Ok(plan)) = &mut view.plan {
            plan.branch = None;
        }
        press(&mut view, KeyCode::Char('s'));
        deliver(
            &mut view,
            vec![completed("find a", 300), BenchUpdate::Finished],
        );
        assert!(!view.branch_changed(None));
        assert!(screen(&mut view, 80, 14).contains("Index: default | "));
    }

    #[test]
    fn a_failed_run_offers_another_run_beside_a_long_error() {
        for rows in [0, 1] {
            let mut view = ready();
            press(&mut view, KeyCode::Char('s'));
            let mut updates = vec![completed("find a", 300)];
            updates.truncate(rows);
            updates.push(BenchUpdate::Failed("a long reason ".repeat(20)));
            deliver(&mut view, updates);
            let failed = screen(&mut view, 60, 4);
            assert!(failed.contains("S Run again"), "{failed}");
            assert_eq!(failed.contains("Esc Rows"), rows > 0, "{failed}");
            assert!(press(&mut view, KeyCode::Char('s')));
            assert!(screen(&mut view, 60, 4).contains("Running"));
        }
    }

    #[test]
    fn a_run_whose_plan_no_longer_holds_offers_only_a_reload() {
        let mut view = ready();
        press(&mut view, KeyCode::Char('s'));
        deliver(
            &mut view,
            vec![
                completed("find a", 300),
                BenchUpdate::Outdated("The checkout changed.".to_owned()),
            ],
        );
        let screen = screen(&mut view, 80, 14);
        assert!(screen.contains("The checkout changed."), "{screen}");
        assert!(!screen.contains("S Run again"), "{screen}");
        assert!(!press(&mut view, KeyCode::Char('s')));
        assert_eq!(view.current.as_ref().map(|run| run.rows.len()), Some(1));
        press(&mut view, KeyCode::Char('r'));
        assert!(!view.stale);
    }

    #[test]
    fn partial_runs_keep_rows_and_never_become_the_reference() {
        let mut view = ready();
        press(&mut view, KeyCode::Char('s'));
        deliver(
            &mut view,
            vec![
                completed("find a", 200),
                completed("find b", 1000),
                BenchUpdate::Finished,
            ],
        );
        let first = screen(&mut view, 120, 14);
        for expected in [
            "Complete | Index: main | 2/2 queries",
            "80.0%  find a",
            "!  0.0%  find b",
            "No earlier complete run",
        ] {
            assert!(first.contains(expected), "{expected}\n{first}");
        }

        press(&mut view, KeyCode::Char('s'));
        deliver(&mut view, vec![completed("find a", 100)]);
        assert!(screen(&mut view, 80, 12).contains("Running | Index: main | 1/2 queries"));
        assert!(view.cancel(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!view.poll(|_| panic!("a cancelled run must not continue")));
        let partial = screen(&mut view, 80, 12);
        assert!(
            partial.contains("PARTIAL | Cancelled | Index: main | 1/2 queries"),
            "{partial}"
        );
        assert!(partial.contains("90.0% (+10.0)  find a"), "{partial}");
        assert!(partial.contains("compared once all"), "{partial}");

        press(&mut view, KeyCode::Char('s'));
        deliver(
            &mut view,
            vec![
                completed("find a", 300),
                BenchUpdate::Failed("database closed".to_owned()),
            ],
        );
        let failed = screen(&mut view, 80, 12);
        assert!(
            failed.contains("PARTIAL | Failed | Index: main | 1/2"),
            "{failed}"
        );
        assert!(failed.contains("database closed"), "{failed}");
        assert!(failed.contains("70.0% (-10.0)  find a"), "{failed}");
    }

    #[test]
    fn complete_runs_are_compared_and_details_fit_both_layouts() {
        let mut view = ready();
        for context in [1000, 900] {
            press(&mut view, KeyCode::Char('s'));
            deliver(
                &mut view,
                vec![
                    completed("find a", 500),
                    completed("find b", context),
                    BenchUpdate::Finished,
                ],
            );
        }
        let wide = screen(&mut view, 120, 16);
        assert!(
            wide.contains("savings +10.0 points, context -100 tokens"),
            "{wide}"
        );
        press(&mut view, KeyCode::End);
        press(&mut view, KeyCode::Enter);
        let details = screen(&mut view, 40, 16);
        for expected in [
            "find b",
            "Context: 900 est. tokens",
            "Elapsed on this machine: 12 ms",
            "Savings: +10.0 points",
            "Context: -100",
        ] {
            assert!(details.contains(expected), "{expected}\n{details}");
        }
        for size in [(1, 1), (10, 2), (36, 3), (120, 4)] {
            screen(&mut view, size.0, size.1);
        }
        press(&mut view, KeyCode::Esc);
        press(&mut view, KeyCode::Char('r'));
        let mut updates = vec![BenchUpdate::Failed("run tokensave init".to_owned())];
        assert!(view.poll(|request| {
            assert!(matches!(request, BenchRequest::Plan));
            updates.pop()
        }));
        assert!(screen(&mut view, 60, 6).contains("run tokensave init"));
        assert!(!press(&mut view, KeyCode::Enter));
    }
}
