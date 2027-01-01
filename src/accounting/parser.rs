//! JSONL session parser for Claude Code transcripts.
//!
//! Reads `~/.claude/projects/**/*.jsonl`, extracts assistant turns with
//! model/usage/tool data, and inserts them into the `turns` table via
//! `GlobalDb`. Uses offset tracking for incremental re-parsing.

use std::fs;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::accounting::classifier;
use crate::accounting::constants::{BASH_SEARCH_EXCLUDED_PREFIX, BASH_SEARCH_TOOL, BASH_TOOL};
use crate::accounting::pricing;
use crate::context::read_modes::estimate_tokens;
use crate::global_db::GlobalDb;
use crate::hooks::{classify_bash_search, BashSearchVerdict};
use crate::types::CostTurn;

/// The token stored in `turns.tool_names` for one tool use.
///
/// A `Bash` use that is a code search is tagged with the verdict, so
/// `tokensave discover` can count it, or say why it did not, without the
/// database keeping the command text (#1118). Every other tool is stored
/// as named.
fn stored_tool_name(name: &str, bash_command: Option<&str>) -> String {
    match bash_command.map(classify_bash_search) {
        Some(BashSearchVerdict::Replaceable) => BASH_SEARCH_TOOL.to_string(),
        Some(BashSearchVerdict::Excluded(why)) => {
            format!("{BASH_SEARCH_EXCLUDED_PREFIX}{}", why.as_str())
        }
        Some(BashSearchVerdict::NotSearch) | None => name.to_string(),
    }
}

/// The agent's own tool name for a stored token: `Bash:grep…` is `Bash`.
fn base_tool_name(stored: &str) -> &str {
    if stored.starts_with(BASH_SEARCH_TOOL) {
        BASH_TOOL
    } else {
        stored
    }
}

/// Whether a data source contributes complete, partial, or no coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverageState {
    Complete,
    Partial,
    Absent,
}

/// Coverage summary for one accounting data source.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SourceCoverage {
    pub agent: &'static str,
    pub state: CoverageState,
    pub sessions: u64,
}

/// Find all JSONL session files under `<home>/.claude/projects/`, sorted.
///
/// The boolean indicates whether discovery encountered an I/O error.
pub(crate) fn find_session_files(home: &Path) -> (Vec<PathBuf>, bool) {
    let projects_dir = home.join(".claude").join("projects");
    match fs::metadata(&projects_dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Vec::new(), false);
        }
        Ok(_) | Err(_) => return (Vec::new(), true),
    }

    let mut files = Vec::new();
    let had_errors = collect_jsonl_files(&projects_dir, &mut files, 0);
    files.sort();
    (files, had_errors)
}

/// Recursively collect .jsonl files, with a depth limit to avoid runaway traversal.
fn collect_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>, depth: u8) -> bool {
    if depth > 5 {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    let mut had_errors = false;
    for entry in entries {
        let Ok(entry) = entry else {
            had_errors = true;
            continue;
        };
        let path = entry.path();
        if path.is_dir() {
            had_errors |= collect_jsonl_files(&path, out, depth + 1);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(path);
        }
    }
    had_errors
}

/// Extract project hash and session ID from a JSONL file path.
/// Path pattern: `~/.claude/projects/<project-hash>/<session-id>.jsonl`
/// or `~/.claude/projects/<project-hash>/<session-id>/subagents/<agent>.jsonl`
fn extract_path_parts(path: &Path) -> (String, String) {
    let components: Vec<&str> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();

    // Find "projects" in the path and take the next component as project_hash
    let projects_idx = components.iter().position(|c| *c == "projects");
    let project_hash = projects_idx
        .and_then(|i| components.get(i + 1))
        .unwrap_or(&"unknown")
        .to_string();

    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string();

    (project_hash, session_id)
}

/// Parse a single JSONL line into a `CostTurn`, if it's an assistant message
/// with usage data.
fn parse_line(line: &str, project_hash: &str, session_id: &str) -> Option<(CostTurn, Vec<String>)> {
    let v: Value = serde_json::from_str(line).ok()?;

    // Only process assistant messages
    if v.get("type")?.as_str()? != "assistant" {
        return None;
    }

    let msg = v.get("message")?;
    let message_id = msg.get("id")?.as_str()?;
    let model = msg.get("model")?.as_str()?;

    let usage = msg.get("usage")?;
    let input_tokens = usage.get("input_tokens")?.as_u64().unwrap_or(0);
    let output_tokens = usage.get("output_tokens")?.as_u64().unwrap_or(0);
    let cache_write_tokens = usage
        .get("cache_creation_input_tokens")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let cache_read_tokens = usage
        .get("cache_read_input_tokens")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);

    // Parse timestamp from the outer object (ISO 8601)
    let timestamp = parse_timestamp(v.get("timestamp")?.as_str()?)?;

    // Extract tool names and bash commands for classification
    let content = msg.get("content").and_then(|c| c.as_array());
    let mut tool_names_vec: Vec<String> = Vec::new();
    let mut bash_commands: Vec<String> = Vec::new();
    let mut tool_use_ids: Vec<String> = Vec::new();

    if let Some(blocks) = content {
        for block in blocks {
            if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                if let Some(id) = block.get("id").and_then(|i| i.as_str()) {
                    tool_use_ids.push(id.to_string());
                }
                if let Some(name) = block.get("name").and_then(|n| n.as_str()) {
                    let command = (name == BASH_TOOL)
                        .then(|| {
                            block
                                .get("input")
                                .and_then(|i| i.get("command"))
                                .and_then(|c| c.as_str())
                        })
                        .flatten();
                    tool_names_vec.push(stored_tool_name(name, command));
                    if let Some(cmd) = command {
                        bash_commands.push(cmd.to_string());
                    }
                }
            }
        }
    }

    // Classify on the tool names as the agent spelled them.
    let tool_refs: Vec<&str> = tool_names_vec
        .iter()
        .map(|name| base_tool_name(name))
        .collect();
    let bash_refs: Vec<&str> = bash_commands
        .iter()
        .map(std::string::String::as_str)
        .collect();
    let category = classifier::classify(&tool_refs, &bash_refs);

    // Compute cost
    let cost_usd = pricing::cost_of_turn(
        model,
        input_tokens,
        output_tokens,
        cache_write_tokens,
        cache_read_tokens,
    );

    let turn = CostTurn {
        message_id: message_id.to_string(),
        project_hash: project_hash.to_string(),
        session_id: session_id.to_string(),
        model: model.to_string(),
        timestamp,
        input_tokens,
        output_tokens,
        cache_write_tokens,
        cache_read_tokens,
        cost_usd,
        category: category.as_str().to_string(),
        tool_names: tool_names_vec.join(","),
        agent: "claude".to_string(),
        credits: None,
    };
    Some((turn, tool_use_ids))
}

/// The tool results carried by one transcript line, as
/// `(tool_use_id, estimated tokens)` pairs.
///
/// A result does not travel with the `tool_use` that asked for it: it arrives
/// in the *following* user message, so the caller keeps the id-to-turn mapping
/// and attributes the size back (#474). Only user messages carry results;
/// every other line yields nothing.
///
/// The size is measured on the result text — the bytes a `Read` or a `Grep`
/// actually put into the conversation, which is the quantity a graph query
/// could have served more cheaply. Content arrives either as a plain string or
/// as a list of blocks, and both forms are measured.
fn parse_tool_results(line: &str) -> Vec<(String, u64)> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    if v.get("type").and_then(|t| t.as_str()) != Some("user") {
        return Vec::new();
    }
    let Some(blocks) = v
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for block in blocks {
        if block.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
            continue;
        }
        let Some(id) = block.get("tool_use_id").and_then(|i| i.as_str()) else {
            continue;
        };
        let tokens = block.get("content").map_or(0, measure_result_content);
        if tokens > 0 {
            out.push((id.to_string(), tokens));
        }
    }
    out
}

/// Estimated tokens of one `tool_result` block's content.
fn measure_result_content(content: &Value) -> u64 {
    match content {
        Value::String(text) => u64::from(estimate_tokens(text)),
        Value::Array(blocks) => blocks
            .iter()
            .map(|block| {
                block
                    .get("text")
                    .and_then(|t| t.as_str())
                    .map_or(0, |text| u64::from(estimate_tokens(text)))
            })
            .sum(),
        _ => 0,
    }
}

/// Parse an ISO 8601 timestamp to unix epoch seconds.
pub(crate) fn parse_timestamp(ts: &str) -> Option<u64> {
    // Transcripts use ISO 8601 timestamps with optional fractional seconds.
    if ts.len() < 19 {
        return None;
    }
    let year: i64 = ts.get(0..4)?.parse().ok()?;
    let month: u64 = ts.get(5..7)?.parse().ok()?;
    let day: u64 = ts.get(8..10)?.parse().ok()?;
    let hour: u64 = ts.get(11..13)?.parse().ok()?;
    let min: u64 = ts.get(14..16)?.parse().ok()?;
    let sec: u64 = ts.get(17..19)?.parse().ok()?;

    let bytes = ts.as_bytes();
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
        || year < 1970
        || !(1..=12).contains(&month)
        || hour >= 24
        || min >= 60
        || sec >= 60
    {
        return None;
    }

    let month_days = [0u64, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let max_day = month_days[month as usize] + u64::from(month == 2 && is_leap(year));
    if day == 0 || day > max_day {
        return None;
    }

    // Days from epoch using a simple formula (good enough for 2000-2100)
    let mut days: i64 = 0;
    for y in 1970..year {
        days += if is_leap(y) { 366 } else { 365 };
    }
    for m in 1..month {
        days += month_days[m as usize] as i64;
    }
    if month > 2 && is_leap(year) {
        days += 1;
    }
    days += (day as i64) - 1;

    let mut zone = ts.get(19..)?;
    if let Some(fraction) = zone.strip_prefix('.') {
        zone = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if zone.len() == fraction.len() {
            return None;
        }
    }
    let offset = match zone.as_bytes() {
        b"Z" | b"" => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2]
            if [h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit) =>
        {
            let hours = i64::from((h1 - b'0') * 10 + (h2 - b'0'));
            let minutes = i64::from((m1 - b'0') * 10 + (m2 - b'0'));
            if hours >= 24 || minutes >= 60 {
                return None;
            }
            (hours * 3600 + minutes * 60) * if *sign == b'+' { 1 } else { -1 }
        }
        _ => return None,
    };
    let local_seconds = days * 86400 + (hour * 3600 + min * 60 + sec) as i64;
    u64::try_from(local_seconds - offset).ok()
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

/// Stats returned by the `ingest` function.
pub struct IngestStats {
    /// Number of new Claude turns inserted (receipt-only; does not count historical Droid scans).
    pub turns_inserted: u64,
    /// Number of Droid and Copilot turns inserted or updated.
    pub turns_updated: u64,
    /// Total cost of newly-inserted Claude turns.
    pub cost_usd: f64,
    /// Total input + output tokens of newly-inserted Claude turns.
    pub tokens_consumed: u64,
    /// Per-source coverage information.
    pub coverage: Vec<SourceCoverage>,
}

impl IngestStats {
    /// Returns an empty stats value with no coverage information.
    pub fn empty() -> Self {
        Self {
            turns_inserted: 0,
            turns_updated: 0,
            cost_usd: 0.0,
            tokens_consumed: 0,
            coverage: Vec::new(),
        }
    }
}

/// Return the next byte to read, or None for an unchanged session.
/// Second-resolution mtimes can hide both appends and truncations.
pub(super) fn session_resume_offset(
    len: u64,
    mtime: u64,
    prev_offset: u64,
    prev_mtime: u64,
) -> Option<u64> {
    if len < prev_offset {
        return Some(0);
    }
    if mtime == prev_mtime && prev_offset > 0 && len == prev_offset {
        return None;
    }
    if mtime == prev_mtime || (prev_mtime > 0 && mtime > prev_mtime) {
        Some(prev_offset)
    } else {
        Some(0)
    }
}

/// Ingest only Claude Code session files from `home`, skipping any Droid scan.
///
/// Shared by the Claude Stop hook (via [`ingest_claude_only`]) and the full
/// coordinated ingest (via [`ingest_from_home`]).  Keeping this as a private
/// helper avoids duplicating the offset-tracking loop.
async fn ingest_claude_from_home(gdb: &GlobalDb, home: &Path) -> IngestStats {
    let (files, mut had_errors) = find_session_files(home);
    let claude_sessions = files.len() as u64;

    let mut total_inserted = 0u64;
    let mut total_cost = 0.0f64;
    let mut total_tokens = 0u64;

    for file_path in &files {
        let path_str = file_path.to_string_lossy().to_string();

        let Ok(meta) = fs::metadata(file_path) else {
            had_errors = true;
            continue;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());

        let Ok(cursor) = gdb.claude_cursor(&path_str).await else {
            had_errors = true;
            continue;
        };
        let Some(offset) = session_resume_offset(meta.len(), mtime, cursor.offset, cursor.mtime)
        else {
            continue;
        };
        // Backfill older sessions once, only when they change. A pending
        // call or a previously credited result can precede the old cursor.
        let seek_to = if cursor.calls_tracked { offset } else { 0 };

        // A rewind invalidates the old position even if this scan fails.
        // The writer may restore the old length before the next retry.
        if offset == 0
            && cursor.offset > 0
            && gdb.set_claude_cursor(&path_str, 0, mtime).await.is_err()
        {
            had_errors = true;
            continue;
        }

        let (project_hash, session_id) = extract_path_parts(file_path);

        let Ok(f) = fs::File::open(file_path) else {
            had_errors = true;
            continue;
        };
        let mut reader = BufReader::new(f);

        if seek_to > 0 && reader.seek(SeekFrom::Start(seek_to)).is_err() {
            had_errors = true;
            continue;
        }

        let mut line = Vec::new();
        let mut current_offset = seek_to;
        // Offset of the last record that ended in a newline. An unterminated
        // tail is a record still being appended: the stored offset stops
        // before it so the next ingest re-reads it once complete, instead of
        // consuming the fragment and losing the record forever.
        let mut complete_offset = seek_to;
        let mut scan_failed = false;

        'records: loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Err(_) => {
                    had_errors = true;
                    scan_failed = true;
                    break;
                }
                Ok(n) => {
                    current_offset += n as u64;
                    let complete = line.ends_with(b"\n");
                    if complete {
                        complete_offset = current_offset;
                    }
                    let Ok(trimmed) = std::str::from_utf8(&line).map(str::trim) else {
                        had_errors |= complete;
                        continue;
                    };
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some((turn, tool_use_ids)) =
                        parse_line(trimmed, &project_hash, &session_id)
                    {
                        let Ok(inserted) = gdb.record_claude_turn(&turn, &tool_use_ids).await
                        else {
                            had_errors = true;
                            scan_failed = true;
                            break;
                        };
                        if inserted {
                            total_inserted += 1;
                            total_cost += turn.cost_usd;
                            total_tokens += turn.input_tokens + turn.output_tokens;
                        }
                    } else {
                        for (tool_use_id, tokens) in parse_tool_results(trimmed) {
                            if gdb
                                .record_claude_tool_result(
                                    &project_hash,
                                    &session_id,
                                    &tool_use_id,
                                    tokens,
                                )
                                .await
                                .is_err()
                            {
                                had_errors = true;
                                scan_failed = true;
                                break 'records;
                            }
                        }
                    }
                }
            }
        }

        // Failed writes leave the cursor at the start of the scan. Retrying calls and results
        // is safe even if some of this scan's earlier writes committed.
        if !scan_failed
            && gdb
                .set_claude_cursor(&path_str, complete_offset, mtime)
                .await
                .is_err()
        {
            had_errors = true;
        }
    }

    let claude_state = if had_errors {
        CoverageState::Partial
    } else if files.is_empty() {
        CoverageState::Absent
    } else {
        CoverageState::Complete
    };

    IngestStats {
        turns_inserted: total_inserted,
        turns_updated: 0,
        cost_usd: total_cost,
        tokens_consumed: total_tokens,
        coverage: vec![SourceCoverage {
            agent: "claude",
            state: claude_state,
            sessions: claude_sessions,
        }],
    }
}

/// Ingest Claude, Droid, Copilot and Pi sessions from `home`.
pub(crate) async fn ingest_from_home(gdb: &GlobalDb, home: &Path) -> IngestStats {
    let mut stats = ingest_claude_from_home(gdb, home).await;

    // Droid ingestion from ~/.factory/sessions
    let droid_root = home.join(".factory").join("sessions");
    let droid = crate::accounting::droid::ingest_dir(gdb, &droid_root).await;

    stats.turns_updated = droid.rows_changed;
    stats.coverage.push(droid.coverage);

    let pi = ingest_pi_from_home(gdb, home).await;
    stats.turns_inserted += pi.turns_inserted;
    stats.cost_usd += pi.cost_usd;
    stats.tokens_consumed += pi.tokens_consumed;
    stats.coverage.extend(pi.coverage);
    // Copilot CLI ingestion from ~/.copilot/session-state
    let copilot_root = crate::agents::copilot_cli_dir(home).join("session-state");
    let copilot = crate::accounting::copilot::ingest_dir(gdb, &copilot_root).await;

    stats.turns_updated = stats.turns_updated.saturating_add(copilot.rows_changed);
    stats.coverage.push(copilot.coverage);

    // Codex CLI ingestion from ~/.codex/sessions
    let codex_root = crate::agents::codex_home_dir(home).join("sessions");
    let codex = crate::accounting::codex::ingest_dir(gdb, &codex_root).await;

    stats.turns_updated = stats.turns_updated.saturating_add(codex.rows_changed);
    stats.coverage.push(codex.coverage);

    // AugmentCode (auggie) ingestion from ~/.augment/sessions
    let augment_root = home.join(".augment").join("sessions");
    let augment = crate::accounting::augment::ingest_dir(gdb, &augment_root).await;

    stats.turns_updated = stats.turns_updated.saturating_add(augment.rows_changed);
    stats.coverage.push(augment.coverage);

    // Google Antigravity ingestion from ~/.gemini/antigravity{,-cli,-ide}/brain
    let antigravity = crate::accounting::antigravity::ingest_home(gdb, home).await;
    stats.turns_inserted += antigravity.turns_inserted;
    stats.cost_usd += antigravity.cost_usd;
    stats.tokens_consumed = stats
        .tokens_consumed
        .saturating_add(antigravity.tokens_consumed);
    stats.coverage.push(antigravity.coverage);

    stats
}

/// Ingest Pi sessions from `home/.pi/agent/sessions`.
///
/// Pi stores one JSONL file per session and prices every message itself, so
/// this source contributes its own cost rather than a computed one.
async fn ingest_pi_from_home(gdb: &GlobalDb, home: &Path) -> IngestStats {
    let sessions = home.join(".pi").join("agent").join("sessions");
    let pi = crate::accounting::pi::ingest_dir(gdb, &sessions).await;
    IngestStats {
        turns_inserted: pi.turns_inserted,
        turns_updated: 0,
        cost_usd: pi.cost_usd,
        tokens_consumed: pi.tokens_consumed,
        coverage: vec![pi.coverage],
    }
}

/// Ingest only Claude Code session files, skipping any Droid scan.
///
/// Use this from the Claude Stop hook to keep the hot path free of Droid
/// filesystem and JSON I/O.  The general [`ingest`] function performs the full
/// Claude + Droid scan and is reserved for cost/monitor/status callers.
pub async fn ingest_claude_only(gdb: &GlobalDb) -> IngestStats {
    let Some(home) = crate::agents::home_dir() else {
        return IngestStats::empty();
    };
    ingest_claude_from_home(gdb, &home).await
}

/// Ingest only Pi session files, skipping the Claude and Droid scans.
///
/// Use this from the Pi `agent_settled` hook, which runs once per session end
/// and must not pay for the other sources' filesystem work.
pub async fn ingest_pi_only(gdb: &GlobalDb) -> IngestStats {
    let Some(home) = crate::agents::home_dir() else {
        return IngestStats::empty();
    };
    ingest_pi_from_home(gdb, &home).await
}

/// Whether any supported local agent session directory exists under `home`.
pub(crate) fn has_local_sources(home: &Path) -> bool {
    let gemini = home.join(".gemini");
    [
        home.join(".claude").join("projects"),
        home.join(".factory").join("sessions"),
        home.join(".pi").join("agent").join("sessions"),
        crate::agents::copilot_cli_dir(home).join("session-state"),
        crate::agents::codex_home_dir(home).join("sessions"),
        home.join(".augment").join("sessions"),
        gemini.join("antigravity-cli").join("brain"),
        gemini.join("antigravity").join("brain"),
        gemini.join("antigravity-ide").join("brain"),
    ]
    .into_iter()
    .any(|dir| dir.exists())
}

/// Ingest all session files from every supported agent into the global DB.
/// Uses offset tracking to only parse new lines since the last run.
pub async fn ingest(gdb: &GlobalDb) -> IngestStats {
    let Some(home) = crate::agents::home_dir() else {
        return IngestStats::empty();
    };
    ingest_from_home(gdb, &home).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(super) mod tests {
    use super::*;
    use tempfile::TempDir;

    async fn open_test_db(tmp: &TempDir) -> GlobalDb {
        let db_path = tmp.path().join(".tokensave").join("global.db");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        GlobalDb::open_at(&db_path).await.unwrap()
    }

    /// Simulate a database write failure while keeping cursor updates available.
    pub(in crate::accounting) async fn fail_turn_inserts(tmp: &TempDir, fail: bool) {
        let path = tmp.path().join(".tokensave").join("global.db");
        crate::db::compatibility::preflight(&path, 0).await.unwrap();
        let db = libsql::Builder::new_local(path).build().await.unwrap();
        let conn = db.connect().unwrap();
        let sql = if fail {
            "CREATE TRIGGER fail_turn BEFORE INSERT ON turns
             BEGIN SELECT RAISE(ABORT, 'test'); END;"
        } else {
            "DROP TRIGGER fail_turn"
        };
        conn.execute_batch(sql).await.unwrap();
    }

    /// `ingest_claude_from_home` must not populate Droid coverage or `turns_updated`.
    #[tokio::test]
    async fn claude_only_ingest_has_no_droid_coverage() {
        let home_tmp = TempDir::new().unwrap();
        let db_tmp = TempDir::new().unwrap();
        let gdb = open_test_db(&db_tmp).await;

        let stats = ingest_claude_from_home(&gdb, home_tmp.path()).await;

        assert_eq!(
            stats.turns_updated, 0,
            "claude-only must not update Droid rows"
        );
        assert!(
            !stats.coverage.iter().any(|c| c.agent == "droid"),
            "claude-only must not include droid coverage"
        );
        assert_eq!(
            stats.coverage.len(),
            1,
            "exactly one coverage entry (claude)"
        );
        assert_eq!(stats.coverage[0].agent, "claude");
    }

    const READ_CALL: &str = r#"{"type":"assistant","timestamp":"2026-04-14T10:32:15Z","message":{"id":"msg_first","model":"claude-sonnet-4","usage":{"input_tokens":10,"output_tokens":20},"content":[{"type":"tool_use","id":"call","name":"Read","input":{}}]}}"#;
    const READ_RESULT: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"abcdefgh"}]}}"#;

    fn claude_session(root: &Path) -> PathBuf {
        let dir = root.join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        dir.join("session.jsonl")
    }

    #[tokio::test]
    async fn claude_retries_failed_rewind_after_regrowth() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let gdb = open_test_db(&db).await;
        let root = home.path();
        let file = claude_session(root);
        let path = file.to_str().unwrap();
        fs::write(&file, format!("{READ_CALL}\n{READ_RESULT}\n")).unwrap();
        let modified = file.metadata().unwrap().modified().unwrap();
        assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
        let call = READ_CALL
            .replace("msg_first", "msg_other")
            .replace("call", "next");
        let result = READ_RESULT.replace("call", "next");
        fail_turn_inserts(&db, true).await;
        fs::write(&file, format!("{call}\n")).unwrap();
        let stats = ingest_claude_from_home(&gdb, root).await;
        assert_eq!(stats.coverage[0].state, CoverageState::Partial);
        assert_eq!(gdb.claude_cursor(path).await.unwrap().offset, 0);

        fail_turn_inserts(&db, false).await;
        fs::write(&file, format!("{call}\n{result}\n")).unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        for expected in [1, 0] {
            assert_eq!(
                ingest_claude_from_home(&gdb, root).await.turns_inserted,
                expected
            );
            assert_eq!(
                gdb.nav_turns_since(0)
                    .await
                    .iter()
                    .map(|(_, tokens)| tokens)
                    .sum::<u64>(),
                4
            );
        }
    }

    #[tokio::test]
    async fn claude_backfills_legacy_calls_on_the_first_append() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let gdb = open_test_db(&db).await;
        let root = home.path();
        let file = claude_session(root);
        let path = file.to_str().unwrap();
        let pair = format!("{READ_CALL}\n{READ_RESULT}\n");
        fs::write(&file, &pair).unwrap();
        let mtime = file
            .metadata()
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let (turn, _) = parse_line(READ_CALL, "repo", "session").unwrap();
        assert!(gdb.insert_turn(&turn).await);
        assert!(gdb.add_tool_result_tokens(&turn.message_id, 2).await);
        gdb.set_parse_offset(path, pair.len() as u64, mtime).await;
        ingest_claude_from_home(&gdb, root).await;
        assert!(!gdb.claude_cursor(path).await.unwrap().calls_tracked);

        fs::write(&file, format!("{pair}{}", pair.replace("call", "second"))).unwrap();
        assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
        assert!(gdb.claude_cursor(path).await.unwrap().calls_tracked);
        assert_eq!(gdb.nav_turns_since(0).await[0].1, 4);
    }

    #[tokio::test]
    async fn claude_rewinds_an_older_replacement_after_progress_only() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let gdb = open_test_db(&db).await;
        let root = home.path();
        let file = claude_session(root);
        fs::write(&file, "{\"type\":\"progress\"}\n").unwrap();
        let modified = file.metadata().unwrap().modified().unwrap();
        assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
        fs::write(&file, format!("{READ_CALL}\n{READ_RESULT}\n")).unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified - std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
        assert_eq!(gdb.nav_turns_since(0).await[0].1, 2);
    }

    #[tokio::test]
    async fn claude_replay_with_new_message_before_old_tail() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let gdb = open_test_db(&db).await;
        let root = home.path();
        let file = claude_session(root);
        let old = format!("{READ_CALL}\n{READ_RESULT}\n");
        fs::write(&file, old.repeat(2)).unwrap();
        assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
        let new = READ_CALL
            .replace("msg_first", "msg_new")
            .replace("call", "new_call");
        fs::write(&file, format!("{new}\n{READ_CALL}")).unwrap();
        assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
        fs::write(&file, format!("{new}\n{old}")).unwrap();
        assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
        let rows = gdb.nav_turns_since(0).await;
        assert_eq!(rows.iter().map(|(_, tokens)| tokens).sum::<u64>(), 2);
    }

    #[tokio::test]
    async fn claude_accepts_a_distinct_call_after_restore_and_a_later_result() {
        use std::io::Write;

        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let root = home.path();
        let file = claude_session(root);
        let pair = format!("{READ_CALL}\n{READ_RESULT}\n");
        let call = READ_CALL.replace("call", "second");
        let result = READ_RESULT.replace("call", "second");
        for contents in [pair.as_str(), "", pair.as_str()] {
            fs::write(&file, contents).unwrap();
            let gdb = open_test_db(&db).await;
            ingest_claude_from_home(&gdb, root).await;
            assert_eq!(gdb.nav_turns_since(0).await[0].1, 2);
        }
        let mut writer = fs::File::options().append(true).open(&file).unwrap();
        for (line, expected) in [(&call, 2), (&result, 4), (&call, 4), (&result, 4)] {
            writeln!(writer, "{line}").unwrap();
            let gdb = open_test_db(&db).await;
            assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
            assert_eq!(gdb.nav_turns_since(0).await[0].1, expected);
        }
    }

    #[tokio::test]
    async fn claude_credits_a_retried_tool_call_once() {
        for prefix in ["", "{}\n"] {
            let home = TempDir::new().unwrap();
            let db = TempDir::new().unwrap();
            let gdb = open_test_db(&db).await;
            let root = home.path();
            let file = claude_session(root);
            let path = file.to_str().unwrap();
            fs::write(&file, format!("{prefix}{READ_CALL}")).unwrap();
            assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
            assert_eq!(
                gdb.get_parse_offset(path).await.unwrap().0,
                prefix.len() as u64
            );

            let completed = format!("{prefix}{READ_CALL}\n{READ_RESULT}\n");
            fs::write(&file, &completed).unwrap();
            for _ in 0..2 {
                assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
                assert_eq!(gdb.nav_turns_since(0).await[0].1, 2);
                assert_eq!(
                    gdb.get_parse_offset(path).await.unwrap().0,
                    completed.len() as u64
                );
            }

            // Stopping a restore at a record boundary, inside the call, or
            // just before its newline must not make the result new again.
            for tail in ["", "{", READ_CALL] {
                fs::write(&file, format!("{prefix}{tail}")).unwrap();
                for _ in 0..2 {
                    assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
                }
                assert_eq!(
                    gdb.get_parse_offset(path).await.unwrap().0,
                    prefix.len() as u64
                );
                fs::write(&file, &completed).unwrap();
                assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
                assert_eq!(gdb.nav_turns_since(0).await[0].1, 2);
            }
        }
    }

    #[tokio::test]
    async fn claude_credits_split_calls_after_progress_on_append() {
        use std::io::Write;

        let progress = r#"{"type":"progress"}"#;
        let call = READ_CALL.replace("call", "second");
        let result = READ_RESULT.replace("call", "second");
        for split in [0, progress.len()] {
            let home = TempDir::new().unwrap();
            let db = TempDir::new().unwrap();
            let gdb = open_test_db(&db).await;
            let root = home.path();
            let file = claude_session(root);
            let (before, after) = progress.split_at(split);
            fs::write(&file, format!("{READ_CALL}\n{READ_RESULT}\n{before}")).unwrap();
            assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
            assert_eq!(gdb.nav_turns_since(0).await[0].1, 2);

            let mut writer = fs::File::options().append(true).open(&file).unwrap();
            writeln!(writer, "{after}\n{call}\n{result}").unwrap();
            for _ in 0..2 {
                assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
                assert_eq!(gdb.nav_turns_since(0).await[0].1, 4);
            }
        }
    }

    #[tokio::test]
    async fn ingest_recovers_from_truncated_sessions() {
        for advance in [0, 10] {
            let home = TempDir::new().unwrap();
            let db = TempDir::new().unwrap();
            let gdb = open_test_db(&db).await;
            let root = home.path();
            let file = claude_session(root);
            let first = READ_CALL;
            let result = READ_RESULT;
            // Claude can split distinct calls from one message across records.
            // Repeating a completed call must not charge its result again.
            let second = first.replace("call", "second");
            let second_result = result.replace("call", "second");
            let replay =
                format!("{first}\n{second}\n{result}\n{second_result}\n{first}\n{result}\n");
            let expected_tokens = 2 * u64::from(estimate_tokens("abcdefgh"));
            let next = first
                .replace("msg_first", "msg_next")
                .replace("call", "next_call");
            fs::write(&file, format!("{replay}{first}\n{first}\n")).unwrap();
            let path = file.to_str().unwrap();
            assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
            assert_eq!(gdb.nav_turns_since(0).await[0].1, expected_tokens);
            let (offset, mtime) = gdb.get_parse_offset(path).await.unwrap();
            let shorter = format!("{replay}{next}\n");
            assert!((shorter.len() as u64) < offset);
            fs::write(&file, &shorter).unwrap();
            let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime + advance);
            let writer = fs::File::options().write(true).open(&file).unwrap();
            writer.set_modified(modified).unwrap();
            assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 1);
            assert_eq!(
                gdb.get_parse_offset(path).await,
                Some((shorter.len() as u64, mtime + advance))
            );
            assert_eq!(
                gdb.nav_turns_since(0)
                    .await
                    .iter()
                    .map(|(_, tokens)| tokens)
                    .sum::<u64>(),
                expected_tokens
            );
            writer.set_len(0).unwrap();
            writer.set_modified(modified).unwrap();
            assert_eq!(ingest_claude_from_home(&gdb, root).await.turns_inserted, 0);
            assert_eq!(gdb.get_parse_offset(path).await.unwrap().0, 0);
        }
    }

    #[tokio::test]
    async fn claude_retries_incomplete_tail_with_unchanged_mtime() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let gdb = open_test_db(&db).await;
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");
        let path = file.to_str().unwrap();
        let first = r#"{"type":"assistant","timestamp":"2026-04-14T10:32:15Z","message":{"id":"msg_first","model":"claude-sonnet-4","usage":{"input_tokens":10,"output_tokens":20},"content":[]}}"#;
        let next = first.replace("msg_first", "msg_next");
        // A malformed complete record advances the offset, including when
        // the next record ends midway through a UTF-8 character.
        let prefix = format!("{first}\n{{invalid}}\n");
        let next = next.replace("msg_next", "msg_🦀");
        let split = next.find('🦀').unwrap() + 1;
        let mut partial = prefix.as_bytes().to_vec();
        partial.extend_from_slice(&next.as_bytes()[..split]);
        fs::write(&file, partial).unwrap();

        let initial = ingest_claude_from_home(&gdb, home.path()).await;
        assert_eq!(initial.turns_inserted, 1);
        assert_eq!(initial.coverage[0].state, CoverageState::Complete);
        assert_eq!(
            gdb.get_parse_offset(path).await.unwrap().0,
            prefix.len() as u64
        );
        let mtime = file.metadata().unwrap().modified().unwrap();
        fs::write(&file, format!("{prefix}{next}")).unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        assert_eq!(
            ingest_claude_from_home(&gdb, home.path())
                .await
                .turns_inserted,
            1
        );
        assert_eq!(
            ingest_claude_from_home(&gdb, home.path())
                .await
                .turns_inserted,
            0
        );
        fs::write(&file, format!("{prefix}{next}\n")).unwrap();
        assert_eq!(
            ingest_claude_from_home(&gdb, home.path())
                .await
                .turns_inserted,
            0
        );
        assert_eq!(
            gdb.get_parse_offset(path).await.unwrap().0,
            file.metadata().unwrap().len()
        );
    }

    /// #1118: a transcript with declaration-prefixed Bash greps, other
    /// eligible and ineligible searches, and a build command goes through the
    /// real ingest path; `discover` counts the eligible searches and names a
    /// reason for each search it leaves out.
    #[tokio::test]
    async fn bash_search_transcript_feeds_discover() {
        use crate::accounting::discover::{analyze, ExclusionReason, NavBucket};
        use crate::hooks::BashSearchExclusion as Why;

        const FIXTURE: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discover/bash_search_transcript.jsonl"
        ));
        let home_tmp = TempDir::new().unwrap();
        let db_tmp = TempDir::new().unwrap();
        let session_dir = home_tmp
            .path()
            .join(".claude")
            .join("projects")
            .join("proj");
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(session_dir.join("sess.jsonl"), FIXTURE).unwrap();
        let gdb = open_test_db(&db_tmp).await;

        let stats = ingest_claude_from_home(&gdb, home_tmp.path()).await;
        assert_eq!(stats.turns_inserted, 10);

        let rows = gdb.nav_turns_since(0).await;
        let stored: Vec<&str> = rows.iter().map(|(names, _)| names.as_str()).collect();
        assert!(stored.contains(&"Bash"), "a build stays plain Bash");
        assert!(
            !stored.iter().any(|names| names.contains("grep -")),
            "command text must never be stored: {stored:?}"
        );

        let report = analyze(&rows);
        assert_eq!(report.total_turns, 10);
        assert_eq!(report.buckets.len(), 1);
        let bash = &report.buckets[0];
        assert_eq!(bash.bucket, NavBucket::BashGrep);
        // const in a .js file, `fn` definition in a directory, piped to head.
        assert_eq!(bash.turns, 3);
        let sized = |chars: usize| u64::from(estimate_tokens(&"x".repeat(chars)));
        assert_eq!(
            bash.addressable_input_tokens,
            sized(400) + sized(800) + sized(200)
        );
        assert_eq!(
            report.exclusions,
            vec![
                (ExclusionReason::Command(Why::ExplicitOptOut), 1),
                (ExclusionReason::Command(Why::CompoundCommand), 1),
                (ExclusionReason::Command(Why::NonSymbolPattern), 1),
                (ExclusionReason::Command(Why::DeclarationOutsideJsTs), 1),
                (ExclusionReason::Command(Why::NonCodeTarget), 1),
                (ExclusionReason::MixedWithOtherTools, 1),
            ]
        );
    }

    #[test]
    fn test_parse_timestamp() {
        // 2026-01-01T00:00:00Z
        let ts = parse_timestamp("2026-01-01T00:00:00.000Z");
        assert!(ts.is_some());
        let epoch = ts.unwrap();
        // 2026-01-01 = 56 years from 1970, roughly 20454 days
        assert!(epoch > 1_700_000_000);
        assert!(epoch < 1_800_000_000);
    }

    #[test]
    fn invalid_timestamp_components_return_none() {
        assert_eq!(parse_timestamp("2026-14-01T00:00:00Z"), None);
        assert_eq!(parse_timestamp("2026-02-30T00:00:00Z"), None);
        assert_eq!(parse_timestamp("2026-01-01T24:00:00Z"), None);
        assert_eq!(parse_timestamp("2026-01-01T00:60:00Z"), None);
        assert_eq!(parse_timestamp("1969-12-31T23:59:59Z"), None);
        assert_eq!(parse_timestamp("2026/01/01 00:00:00Z"), None);
    }

    #[test]
    fn timestamp_offsets_preserve_the_utc_instant() {
        let expected = parse_timestamp("2026-01-01T00:15:00Z").unwrap();
        assert_eq!(
            parse_timestamp("2026-01-01T05:45:00.123+05:30"),
            Some(expected)
        );
        assert_eq!(parse_timestamp("2025-12-31T20:45:00-03:30"), Some(expected));
        assert_eq!(parse_timestamp("1970-01-01T00:00:00+00:01"), None);
        assert_eq!(parse_timestamp("2026-01-01T00:15:00+24:00"), None);
        assert_eq!(parse_timestamp("2026-01-01T00:15:00-01:60"), None);
        assert_eq!(parse_timestamp("2026-01-01T00:15:00.Z"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn claude_file_read_error_marks_coverage_partial() {
        let home_tmp = TempDir::new().unwrap();
        let db_tmp = TempDir::new().unwrap();
        let projects = home_tmp
            .path()
            .join(".claude")
            .join("projects")
            .join("project");
        std::fs::create_dir_all(&projects).unwrap();
        std::os::unix::fs::symlink(
            projects.join("missing-target"),
            projects.join("broken.jsonl"),
        )
        .unwrap();
        let gdb = open_test_db(&db_tmp).await;

        let stats = ingest_claude_from_home(&gdb, home_tmp.path()).await;

        assert_eq!(stats.coverage[0].state, CoverageState::Partial);
        assert_eq!(stats.coverage[0].sessions, 1);
    }

    #[test]
    fn test_parse_timestamp_invalid() {
        assert!(parse_timestamp("bad").is_none());
        assert!(parse_timestamp("").is_none());
    }

    #[test]
    fn test_extract_path_parts() {
        let path =
            PathBuf::from("/Users/test/.claude/projects/-Users-test-Code/abc123-session.jsonl");
        let (project, session) = extract_path_parts(&path);
        assert_eq!(project, "-Users-test-Code");
        assert_eq!(session, "abc123-session");
    }

    #[test]
    fn test_parse_line_assistant() {
        let line = r#"{"type":"assistant","message":{"id":"msg_01abc","model":"claude-opus-4-6","role":"assistant","usage":{"input_tokens":1000,"output_tokens":200,"cache_creation_input_tokens":500,"cache_read_input_tokens":800},"content":[{"type":"tool_use","name":"Edit","input":{"file_path":"test.rs"}}]},"timestamp":"2026-04-14T10:00:00.000Z"}"#;
        let turn = parse_line(line, "proj", "sess");
        assert!(turn.is_some());
        let (t, _tool_use_ids) = turn.unwrap();
        assert_eq!(t.message_id, "msg_01abc");
        assert_eq!(t.model, "claude-opus-4-6");
        assert_eq!(t.input_tokens, 1000);
        assert_eq!(t.output_tokens, 200);
        assert_eq!(t.cache_write_tokens, 500);
        assert_eq!(t.cache_read_tokens, 800);
        assert_eq!(t.category, "coding");
        assert_eq!(t.tool_names, "Edit");
        assert!(t.cost_usd > 0.0);
    }

    #[test]
    fn test_parse_line_user_skipped() {
        let line = r#"{"type":"user","message":{"content":"hello"},"timestamp":"2026-04-14T10:00:00.000Z"}"#;
        assert!(parse_line(line, "proj", "sess").is_none());
    }

    #[test]
    fn test_parse_line_malformed() {
        assert!(parse_line("not json at all", "proj", "sess").is_none());
        assert!(parse_line("{}", "proj", "sess").is_none());
    }

    /// The ids a turn issued come back with it, since the results that will
    /// be attributed to it are identified by nothing else (#474).
    #[test]
    fn assistant_turn_reports_the_tool_calls_it_issued() {
        let line = r#"{"type":"assistant","message":{"id":"msg_01abc","model":"claude-opus-4-6","role":"assistant","usage":{"input_tokens":3,"output_tokens":200},"content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}},{"type":"tool_use","id":"toolu_2","name":"Grep","input":{}}]},"timestamp":"2026-04-14T10:00:00.000Z"}"#;
        let (turn, ids) = parse_line(line, "proj", "sess").unwrap();
        assert_eq!(turn.tool_names, "Read,Grep");
        assert_eq!(ids, ["toolu_1", "toolu_2"]);
    }

    /// A result block is sized by its text, whether the content is a plain
    /// string or a list of blocks.
    #[test]
    fn tool_results_are_measured_by_their_text() {
        let string_form = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"0123456789012345678901234567890123456789"}]}}"#;
        let results = parse_tool_results(string_form);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "toolu_1");
        assert_eq!(results[0].1, 10, "40 characters at ~4 per token");

        let block_form = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2","content":[{"type":"text","text":"01234567"},{"type":"text","text":"89AB"}]}]}}"#;
        let results = parse_tool_results(block_form);
        assert_eq!(results, [("toolu_2".to_string(), 3)]);
    }

    /// Everything that is not a tool result contributes nothing — an ordinary
    /// user message most of all, which is text the user typed rather than
    /// anything a tool injected.
    #[test]
    fn only_tool_results_are_measured() {
        let typed = r#"{"type":"user","message":{"content":"a long message the user typed out"}}"#;
        assert!(parse_tool_results(typed).is_empty());

        let assistant =
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hello"}]}}"#;
        assert!(parse_tool_results(assistant).is_empty());

        assert!(parse_tool_results("not json").is_empty());
        assert!(parse_tool_results("{}").is_empty());
    }
}
