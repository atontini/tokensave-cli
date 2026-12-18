//! Pure, backend-independent application state for `tokensave monitor`.

use std::collections::BTreeMap;

use super::constants::{
    INITIAL_VIEWPORT_LINES, MAX_RECENT_UPDATES, MAX_TOOLS_PER_PROJECT, MAX_TRACKED_PROJECTS,
    MIN_LOG_LINES, TEMP_DIR_PREFIX,
};
use super::ring::MonitorEntry;

/// User or terminal actions applied to [`MonitorState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorAction {
    /// Exit the monitor cleanly.
    Quit,
    /// Clear accumulated project/tool deltas, recency highlights, and scroll offset.
    Reset,
    /// Scroll one line up toward older/earlier project rows.
    ScrollUp,
    /// Scroll one line down toward the bottom `TOTAL` row.
    ScrollDown,
    /// Scroll up by one viewport page.
    PageUp,
    /// Scroll down by one viewport page.
    PageDown,
    /// Jump to the top of the grouped project list.
    ScrollTop,
    /// Jump back to the bottom (`TOTAL`) of the grouped project list.
    ScrollBottom,
    /// Terminal resized; re-layout and redraw without mutating data.
    Redraw,
    FocusNext,
    OpenProject,
    Back,
    Sort,
    Help,
    /// Event carries no state change.
    Noop,
}

/// Recency highlight rank of a `(project, tool_name)` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecencyRank {
    /// Most recently updated pair (green).
    Latest,
    /// Second most recently updated pair (orange).
    Second,
    /// Third most recently updated pair (yellow).
    Third,
    /// Not among the three most recent distinct pairs.
    None,
}

/// Semantic kind of a formatted row in the grouped monitor log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogRowKind {
    /// Project header: `{project} ({project_total})`.
    ProjectHeader,
    /// Per-tool line: `  {tool_name}  {delta}`.
    ToolTotal,
    /// Grand-total footer row: `TOTAL  {grand_total}`.
    GrandTotal,
}

/// One formatted row ready for rendering in the monitor log viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRow {
    pub kind: LogRowKind,
    pub recency: RecencyRank,
    pub text: String,
}

/// Bounded application state for `tokensave monitor`.
///
/// Aggregates per-project and per-tool token deltas incrementally in a sorted
/// [`BTreeMap`] (bounded by `MAX_TRACKED_PROJECTS` and `MAX_TOOLS_PER_PROJECT`),
/// avoiding unbounded per-event retention across long-running sessions.
#[derive(Debug, Clone)]
pub struct MonitorState {
    pub(super) projects: BTreeMap<String, BTreeMap<String, u64>>,
    recent_updates: Vec<(String, String)>,
    pub(super) incomplete: bool,
    scroll_offset: usize,
    viewport_lines: usize,
}

impl Default for MonitorState {
    fn default() -> Self {
        Self::new()
    }
}

impl MonitorState {
    /// Construct an empty monitor state.
    pub fn new() -> Self {
        Self {
            projects: BTreeMap::new(),
            recent_updates: Vec::with_capacity(MAX_RECENT_UPDATES),
            incomplete: false,
            scroll_offset: 0,
            viewport_lines: INITIAL_VIEWPORT_LINES,
        }
    }

    /// Current distance in rows from the bottom of the grouped log.
    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Current logical viewport height used for page scrolling and clamping.
    pub fn viewport_lines(&self) -> usize {
        self.viewport_lines
    }

    /// Most recent distinct `(project, tool_name)` updates, newest first.
    pub fn recent_updates(&self) -> &[(String, String)] {
        &self.recent_updates
    }

    /// Ingest entries already present in the ring buffer when `monitor` starts.
    pub fn ingest_initial(&mut self, entries: &[MonitorEntry]) {
        for entry in entries {
            if entry.delta > 0 {
                self.record_entry(entry);
            }
        }
    }

    /// Ingest newly observed ring-buffer entries during the live loop.
    ///
    /// Returns `true` when at least one displayable entry was recorded.
    pub fn ingest_live(&mut self, entries: &[MonitorEntry]) -> bool {
        let mut changed = false;
        for entry in entries {
            if self.record_entry(entry) {
                changed = true;
            }
        }
        changed
    }

    fn record_entry(&mut self, entry: &MonitorEntry) -> bool {
        if entry.project.is_empty() || is_temp_dir_name(&entry.project) {
            return false;
        }
        if !self.projects.contains_key(&entry.project)
            && self.projects.len() >= MAX_TRACKED_PROJECTS
        {
            self.incomplete = true;
            return false;
        }
        let tools = self.projects.entry(entry.project.clone()).or_default();
        if !tools.contains_key(&entry.tool_name) && tools.len() >= MAX_TOOLS_PER_PROJECT {
            self.incomplete = true;
            return false;
        }
        let total = tools.entry(entry.tool_name.clone()).or_default();
        *total = total.saturating_add(entry.delta);
        push_recent_update(&mut self.recent_updates, &entry.project, &entry.tool_name);
        true
    }

    /// Update the viewport height (for example on terminal resize) and clamp
    /// `scroll_offset` to the new bounds.
    pub fn set_viewport_lines(&mut self, lines: usize) {
        self.viewport_lines = lines.max(MIN_LOG_LINES);
        self.clamp_scroll();
    }

    /// Apply a [`MonitorAction`] to this state.
    ///
    /// Returns `true` if the monitor loop should redraw, or `false` when no
    /// visual state changed. Caller handles [`MonitorAction::Quit`] separately.
    pub fn apply_action(&mut self, action: MonitorAction) -> bool {
        let before_offset = self.scroll_offset;
        match action {
            MonitorAction::Quit
            | MonitorAction::Noop
            | MonitorAction::FocusNext
            | MonitorAction::OpenProject
            | MonitorAction::Back
            | MonitorAction::Sort
            | MonitorAction::Help => return false,
            MonitorAction::Redraw => return true,
            MonitorAction::Reset => {
                let had_state = !self.projects.is_empty()
                    || !self.recent_updates.is_empty()
                    || self.scroll_offset != 0;
                self.projects.clear();
                self.incomplete = false;
                self.recent_updates.clear();
                self.scroll_offset = 0;
                return had_state;
            }
            MonitorAction::ScrollUp => {
                self.scroll_offset = self.scroll_offset.saturating_add(1);
                self.clamp_scroll();
            }
            MonitorAction::ScrollDown => {
                self.scroll_offset = self.scroll_offset.saturating_sub(1);
            }
            MonitorAction::PageUp => {
                let page = self.viewport_lines.max(MIN_LOG_LINES);
                self.scroll_offset = self.scroll_offset.saturating_add(page);
                self.clamp_scroll();
            }
            MonitorAction::PageDown => {
                let page = self.viewport_lines.max(MIN_LOG_LINES);
                self.scroll_offset = self.scroll_offset.saturating_sub(page);
            }
            MonitorAction::ScrollTop => {
                self.scroll_offset = self.max_scroll_offset();
            }
            MonitorAction::ScrollBottom => {
                self.scroll_offset = 0;
            }
        }
        self.scroll_offset != before_offset
    }

    /// Total number of formatted rows in the grouped log (including `TOTAL`).
    pub fn total_row_count(&self) -> usize {
        let mut count = 1; // GrandTotal row is always present.
        for tools in self.projects.values() {
            count += 1 + tools.len();
        }
        count
    }

    fn max_scroll_offset(&self) -> usize {
        self.total_row_count()
            .saturating_sub(self.viewport_lines.max(MIN_LOG_LINES))
    }

    fn clamp_scroll(&mut self) {
        let max_offset = self.max_scroll_offset();
        if self.scroll_offset > max_offset {
            self.scroll_offset = max_offset;
        }
    }

    /// Build all grouped project/tool rows in alphabetical order, ending with `TOTAL`.
    pub fn all_rows(&self) -> Vec<LogRow> {
        let mut rows = Vec::with_capacity(self.total_row_count());
        let mut grand_total: u64 = 0;

        for (project, tools) in &self.projects {
            let mut project_total: u64 = 0;
            for delta in tools.values() {
                project_total = project_total.saturating_add(*delta);
            }
            grand_total = grand_total.saturating_add(project_total);

            rows.push(LogRow {
                kind: LogRowKind::ProjectHeader,
                recency: RecencyRank::None,
                text: format!(
                    "{project} ({})",
                    crate::display::format_number(project_total)
                ),
            });

            for (tool, delta) in tools {
                rows.push(LogRow {
                    kind: LogRowKind::ToolTotal,
                    recency: recency_rank_for(&self.recent_updates, project, tool),
                    text: format!("  {tool}  {}", crate::display::format_number(*delta)),
                });
            }
        }

        rows.push(LogRow {
            kind: LogRowKind::GrandTotal,
            recency: RecencyRank::None,
            text: format!("TOTAL  {}", crate::display::format_number(grand_total)),
        });
        rows
    }

    /// Return the slice of rows visible in the current viewport after clamping
    /// `scroll_offset`.
    pub fn visible_rows(&mut self) -> Vec<LogRow> {
        self.clamp_scroll();
        let all = self.all_rows();
        let viewport = self.viewport_lines.max(MIN_LOG_LINES);
        let end = all.len().saturating_sub(self.scroll_offset);
        let start = end.saturating_sub(viewport);
        all[start..end].to_vec()
    }
}

fn is_temp_dir_name(name: &str) -> bool {
    name.starts_with(TEMP_DIR_PREFIX) && name.len() > TEMP_DIR_PREFIX.len()
}

/// Push a `(project, tool_name)` pair onto the front of the recent-updates list.
/// If the pair is already present, move it to the front without duplicates and
/// retain at most [`MAX_RECENT_UPDATES`] entries.
pub(super) fn push_recent_update(
    recent: &mut Vec<(String, String)>,
    project: &str,
    tool_name: &str,
) {
    recent.retain(|(proj, tool)| !(proj == project && tool == tool_name));
    recent.insert(0, (project.to_string(), tool_name.to_string()));
    recent.truncate(MAX_RECENT_UPDATES);
}

/// Determine the recency rank for `(project, tool_name)`.
pub(super) fn recency_rank_for(
    recent: &[(String, String)],
    project: &str,
    tool_name: &str,
) -> RecencyRank {
    match recent
        .iter()
        .position(|(proj, tool)| proj == project && tool == tool_name)
    {
        Some(0) => RecencyRank::Latest,
        Some(1) => RecencyRank::Second,
        Some(2) => RecencyRank::Third,
        _ => RecencyRank::None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn sample_entry(project: &str, tool: &str, delta: u64) -> MonitorEntry {
        MonitorEntry {
            prefix: "tokensave".to_string(),
            project: project.to_string(),
            tool_name: tool.to_string(),
            delta,
            before: delta * 2,
            timestamp: 1_700_000_000,
        }
    }

    #[test]
    fn push_recent_update_keeps_three_most_recent() {
        let mut recent: Vec<(String, String)> = Vec::new();
        push_recent_update(&mut recent, "proj", "tool_a");
        push_recent_update(&mut recent, "proj", "tool_b");
        push_recent_update(&mut recent, "proj", "tool_c");
        push_recent_update(&mut recent, "proj", "tool_d");
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].1, "tool_d");
        assert_eq!(recent[1].1, "tool_c");
        assert_eq!(recent[2].1, "tool_b");
    }

    #[test]
    fn push_recent_update_dedups_and_bumps_to_front() {
        let mut recent: Vec<(String, String)> = Vec::new();
        push_recent_update(&mut recent, "proj", "tool_a");
        push_recent_update(&mut recent, "proj", "tool_b");
        push_recent_update(&mut recent, "proj", "tool_a");
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].1, "tool_a");
        assert_eq!(recent[1].1, "tool_b");
    }

    #[test]
    fn update_color_for_returns_three_colors_by_position() {
        let recent = vec![
            ("p".to_string(), "newest".to_string()),
            ("p".to_string(), "mid".to_string()),
            ("p".to_string(), "oldest".to_string()),
        ];
        assert_eq!(
            recency_rank_for(&recent, "p", "newest"),
            RecencyRank::Latest
        );
        assert_eq!(recency_rank_for(&recent, "p", "mid"), RecencyRank::Second);
        assert_eq!(recency_rank_for(&recent, "p", "oldest"), RecencyRank::Third);
        assert_eq!(recency_rank_for(&recent, "p", "other"), RecencyRank::None);
        assert_eq!(
            recency_rank_for(&recent, "other_proj", "newest"),
            RecencyRank::None
        );
    }

    #[test]
    fn state_filters_temp_and_empty_projects_and_sorts_alphabetically() {
        let mut state = MonitorState::new();
        state.ingest_live(&[
            sample_entry("zeta", "tokensave_search", 1_200),
            sample_entry(".tmpabcd", "tokensave_context", 9_999),
            sample_entry("", "tokensave_context", 500),
            sample_entry("alpha", "tokensave_read", 300),
            sample_entry("alpha", "tokensave_context", 700),
            sample_entry("alpha", "tokensave_read", 200),
        ]);

        let rows = state.all_rows();
        let texts: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "alpha (1,200)",
                "  tokensave_context  700",
                "  tokensave_read  500",
                "zeta (1,200)",
                "  tokensave_search  1,200",
                "TOTAL  2,400",
            ]
        );
        // Temp and empty entries must not pollute the 3-slot recency list.
        assert_eq!(state.recent_updates().len(), 3);
        assert!(state
            .recent_updates()
            .iter()
            .all(|(proj, _)| !proj.starts_with(".tmp") && !proj.is_empty()));
    }

    #[test]
    fn state_scrolling_and_reset_clamp_cleanly() {
        let mut state = MonitorState::new();
        for idx in 0..10 {
            state.ingest_live(&[sample_entry(
                &format!("proj-{idx:02}"),
                "tokensave_search",
                100,
            )]);
        }
        // 10 projects * 2 rows + 1 TOTAL = 21 rows.
        assert_eq!(state.total_row_count(), 21);
        state.set_viewport_lines(5);

        assert!(state.apply_action(MonitorAction::ScrollUp));
        assert_eq!(state.scroll_offset(), 1);

        assert!(state.apply_action(MonitorAction::PageUp));
        assert_eq!(state.scroll_offset(), 6);

        // Clamps at max_offset = 21 - 5 = 16.
        for _ in 0..10 {
            state.apply_action(MonitorAction::PageUp);
        }
        assert_eq!(state.scroll_offset(), 16);

        // Growing viewport clamps existing scroll_offset down.
        state.set_viewport_lines(18);
        assert_eq!(state.scroll_offset(), 3);

        assert!(state.apply_action(MonitorAction::Reset));
        assert_eq!(state.scroll_offset(), 0);
        assert_eq!(state.total_row_count(), 1);
        assert_eq!(state.all_rows()[0].text, "TOTAL  0");
    }
}
