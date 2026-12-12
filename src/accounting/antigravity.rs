//! Google Antigravity session accounting parser (#1286).
//!
//! Discovers Antigravity transcripts across CLI (`~/.gemini/antigravity-cli`),
//! App (`~/.gemini/antigravity`), and IDE (`~/.gemini/antigravity-ide`)
//! directories:
//! `<surface>/brain/<conversation-id>/.system_generated/logs/transcript.jsonl`.
//!
//! Each `PLANNER_RESPONSE` line carries measured `input_tokens`,
//! `cache_read_tokens`, `output_tokens`, `model`, `created_at`, and
//! `tool_calls`. Repository/worktree attribution is read from the surface's
//! `conversation_summaries.db` (opened strictly read-only) when present.
//!
//! Design constraints:
//! - Incremental parsing with byte-offset and mtime tracking in `GlobalDb`,
//!   plus deterministic `antigravity:<conversation_id>:<step_index>` message
//!   IDs so re-runs and resumed sessions never insert duplicate records.
//! - Distinguishes `TokenSave` MCP invocations (both default lazy
//!   `call_mcp_tool` with `ServerName == "tokensave"` and eager
//!   `mcp_tokensave_*`), native searches (`grep_search`, `find_by_name`, and
//!   replaceable `run_command` grep/rg/find), fallback/opt-out searches, and
//!   error steps without persisting raw command text or prompt contents.
//! - Antigravity transcripts do not carry billed USD; when a model is absent
//!   from the embedded pricing table, `cost_usd` stays `0.0` and coverage is
//!   marked [`CoverageState::Partial`] so unsupported USD cost is never
//!   presented as `$0.00`.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::accounting::classifier;
use crate::accounting::constants::{BASH_SEARCH_EXCLUDED_PREFIX, BASH_SEARCH_TOOL};
use crate::accounting::parser::{parse_timestamp, CoverageState, SourceCoverage};
use crate::accounting::pricing;
use crate::global_db::GlobalDb;
use crate::hooks::{classify_bash_search, BashSearchVerdict};
use crate::types::CostTurn;

mod constants {
    pub const AGENT_ID: &str = "antigravity";
    pub const GEMINI_DIR: &str = ".gemini";
    pub const SURFACES: [&str; 3] = ["antigravity-cli", "antigravity", "antigravity-ide"];
    pub const BRAIN_DIR: &str = "brain";
    pub const SYSTEM_GENERATED_DIR: &str = ".system_generated";
    pub const LOGS_DIR: &str = "logs";
    pub const TRANSCRIPT_FILE: &str = "transcript.jsonl";
    pub const SUMMARIES_DB_FILE: &str = "conversation_summaries.db";
    pub const WORKSPACE_QUERY: &str =
        "SELECT conversation_id, workspace_uris FROM conversation_summaries";

    pub const PLANNER_RESPONSE_TYPE: &str = "PLANNER_RESPONSE";
    pub const CALL_MCP_TOOL: &str = "call_mcp_tool";
    pub const TOKENSAVE_SERVER: &str = "tokensave";
    pub const EAGER_TOKENSAVE_PREFIX: &str = "mcp_tokensave_";
    pub const MCP_TOKENSAVE_PREFIX: &str = "mcp__tokensave__";
    pub const RUN_COMMAND_TOOL: &str = "run_command";
    pub const COMMAND_LINE_ARG: &str = "CommandLine";
    pub const SERVER_NAME_ARG: &str = "ServerName";
    pub const TOOL_NAME_ARG: &str = "ToolName";
    pub const DEFAULT_PROJECT_HASH: &str = "antigravity";
    pub const TOOL_ERROR_MARKER: &str = "antigravity:error";
}

/// Summary of one Antigravity transcript ingestion pass.
pub(crate) struct AntigravityIngestResult {
    pub coverage: SourceCoverage,
    pub turns_inserted: u64,
    pub cost_usd: f64,
    pub tokens_consumed: u64,
}

/// Discovered Antigravity transcript paired with its conversation ID and surface root.
struct TranscriptEntry {
    surface_dir: PathBuf,
    conversation_id: String,
    transcript_path: PathBuf,
}

/// Discover Antigravity `transcript.jsonl` files across all known surfaces under `home`.
///
/// Symlinks are not followed. Returns `(entries, had_errors)` sorted deterministically.
fn find_transcripts(home: &Path) -> (Vec<TranscriptEntry>, bool) {
    let gemini = home.join(constants::GEMINI_DIR);
    let mut entries = Vec::new();
    let mut had_errors = false;

    for surface in constants::SURFACES {
        let surface_dir = gemini.join(surface);
        let brain_dir = surface_dir.join(constants::BRAIN_DIR);
        match fs::symlink_metadata(&brain_dir) {
            Ok(meta) if meta.is_dir() => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(_) | Err(_) => {
                had_errors = true;
                continue;
            }
        }
        let Ok(read_dir) = fs::read_dir(&brain_dir) else {
            had_errors = true;
            continue;
        };
        for item in read_dir {
            let Ok(item) = item else {
                had_errors = true;
                continue;
            };
            let Ok(file_type) = item.file_type() else {
                had_errors = true;
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let conversation_id = item.file_name().to_string_lossy().into_owned();
            let transcript_path = item
                .path()
                .join(constants::SYSTEM_GENERATED_DIR)
                .join(constants::LOGS_DIR)
                .join(constants::TRANSCRIPT_FILE);
            match fs::symlink_metadata(&transcript_path) {
                Ok(meta) if meta.is_file() => entries.push(TranscriptEntry {
                    surface_dir: surface_dir.clone(),
                    conversation_id,
                    transcript_path,
                }),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Ok(_) | Err(_) => had_errors = true,
            }
        }
    }

    entries.sort_by(|a, b| a.transcript_path.cmp(&b.transcript_path));
    (entries, had_errors)
}

/// Read `conversation_id -> workspace_hash` from `<surface>/conversation_summaries.db`
/// strictly read-only. Missing or unreadable databases degrade gracefully.
async fn load_workspace_map(surface_dir: &Path) -> HashMap<String, String> {
    let db_path = surface_dir.join(constants::SUMMARIES_DB_FILE);
    if !db_path.is_file() {
        return HashMap::new();
    }
    let Ok(db) = libsql::Builder::new_local(&db_path)
        .flags(libsql::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .build()
        .await
    else {
        return HashMap::new();
    };
    let Ok(conn) = db.connect() else {
        return HashMap::new();
    };
    let Ok(mut rows) = conn.query(constants::WORKSPACE_QUERY, ()).await else {
        return HashMap::new();
    };

    let mut map = HashMap::new();
    while let Ok(Some(row)) = rows.next().await {
        let Ok(conv_id) = row.get::<String>(0) else {
            continue;
        };
        let Ok(raw_uris) = row.get::<String>(1) else {
            continue;
        };
        if let Some(project_hash) = project_hash_from_workspace_uris(&raw_uris) {
            map.insert(conv_id, project_hash);
        }
    }
    map
}

/// Convert Antigravity's `workspace_uris` JSON array (e.g.
/// `["file:///home/user/repo"]`) into a deterministic project/worktree key.
fn project_hash_from_workspace_uris(raw_uris: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(raw_uris).ok()?;
    let first = parsed.as_array()?.iter().find_map(Value::as_str)?;
    let path_str = decode_file_uri(first)?;
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(normalize_project_key(trimmed))
}

fn decode_file_uri(uri: &str) -> Option<String> {
    let stripped = uri.strip_prefix("file://").unwrap_or(uri);
    let stripped = stripped.strip_prefix("localhost").unwrap_or(stripped);
    let bytes = stripped.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn normalize_project_key(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        constants::DEFAULT_PROJECT_HASH.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Normalize an Antigravity tool call into `(stored_name, classifier_name, bash_cmd)`.
///
/// - Lazy `call_mcp_tool` targeting `tokensave` and eager `mcp_tokensave_*`
///   normalize to `mcp__tokensave__<tool>` so semantic adoption is directly
///   comparable across agents.
/// - `run_command` classifies shell searches via [`classify_bash_search`]
///   without storing raw command text.
fn normalize_tool_call(tc: &Value) -> Option<(String, Option<&'static str>, Option<String>)> {
    let name = tc.get("name").and_then(Value::as_str)?;
    let args = tc
        .get("args")
        .or_else(|| tc.get("arguments"))
        .and_then(Value::as_object);

    if name == constants::CALL_MCP_TOOL {
        let server = args
            .and_then(|a| a.get(constants::SERVER_NAME_ARG))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let tool = args
            .and_then(|a| a.get(constants::TOOL_NAME_ARG))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let stored = if server == constants::TOKENSAVE_SERVER {
            format!("{}{tool}", constants::MCP_TOKENSAVE_PREFIX)
        } else {
            format!("mcp__{server}__{tool}")
        };
        return Some((stored, None, None));
    }

    if let Some(tool) = name.strip_prefix(constants::EAGER_TOKENSAVE_PREFIX) {
        return Some((
            format!("{}{tool}", constants::MCP_TOKENSAVE_PREFIX),
            None,
            None,
        ));
    }

    if name == constants::RUN_COMMAND_TOOL {
        let cmd = args
            .and_then(|a| a.get(constants::COMMAND_LINE_ARG))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let stored = match cmd.as_deref().map(classify_bash_search) {
            Some(BashSearchVerdict::Replaceable) => BASH_SEARCH_TOOL.to_string(),
            Some(BashSearchVerdict::Excluded(why)) => {
                format!("{BASH_SEARCH_EXCLUDED_PREFIX}{}", why.as_str())
            }
            Some(BashSearchVerdict::NotSearch) | None => name.to_string(),
        };
        return Some((stored, Some("Bash"), cmd));
    }

    let cls = match name {
        "grep_search" => Some("Grep"),
        "find_by_name" | "list_dir" => Some("Glob"),
        "read_file" | "view_file" => Some("Read"),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" => Some("Edit"),
        "write_file" | "write_to_file" => Some("Write"),
        "invoke_subagent" => Some("Agent"),
        _ => None,
    };
    Some((name.to_string(), cls, None))
}

fn status_is_error(status: Option<&str>) -> bool {
    status.is_some_and(|s| {
        let upper = s.to_ascii_uppercase();
        upper.contains("ERROR") || upper.contains("FAIL")
    })
}

/// Parse one Antigravity `transcript.jsonl` line into `(CostTurn, unpriced_model)`.
pub(crate) fn parse_line(
    line: &str,
    project_hash: &str,
    session_id: &str,
) -> Option<(CostTurn, bool)> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type").and_then(Value::as_str)? != constants::PLANNER_RESPONSE_TYPE {
        return None;
    }

    let step_index = v.get("step_index").and_then(Value::as_u64)?;
    let input_tokens = v.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let output_tokens = v.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cache_read_tokens = v
        .get("cache_read_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write_tokens = v
        .get("cache_write_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    if input_tokens == 0 && output_tokens == 0 && cache_read_tokens == 0 && cache_write_tokens == 0
    {
        return None;
    }

    let timestamp = v
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(parse_timestamp)?;
    let model = v
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    let mut stored_tools: Vec<String> = Vec::new();
    let mut classified_tools: Vec<&str> = Vec::new();
    let mut bash_commands: Vec<String> = Vec::new();

    if let Some(calls) = v.get("tool_calls").and_then(Value::as_array) {
        for tc in calls {
            if let Some((stored, cls, bash_cmd)) = normalize_tool_call(tc) {
                stored_tools.push(stored);
                if let Some(c) = cls {
                    classified_tools.push(c);
                }
                if let Some(cmd) = bash_cmd {
                    bash_commands.push(cmd);
                }
            }
        }
    }
    if status_is_error(v.get("status").and_then(Value::as_str)) {
        stored_tools.push(constants::TOOL_ERROR_MARKER.to_string());
    }

    // Pass normalized TokenSave MCP names to the classifier too so MCP-only
    // exploration turns classify under exploration/code rather than unknown.
    let mcp_refs: Vec<&str> = stored_tools
        .iter()
        .filter(|t| t.starts_with(constants::MCP_TOKENSAVE_PREFIX))
        .map(String::as_str)
        .collect();
    classified_tools.extend(mcp_refs);
    let bash_refs: Vec<&str> = bash_commands.iter().map(String::as_str).collect();
    let category = classifier::classify(&classified_tools, &bash_refs);

    let cost_usd = pricing::cost_of_turn(
        &model,
        input_tokens,
        output_tokens,
        cache_write_tokens,
        cache_read_tokens,
    );
    let unpriced = !pricing::is_priced(&model);

    let turn = CostTurn {
        message_id: format!("{}:{session_id}:{step_index}", constants::AGENT_ID),
        project_hash: project_hash.to_string(),
        session_id: session_id.to_string(),
        model,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cost_usd,
        category: category.as_str().to_string(),
        tool_names: stored_tools.join(","),
        timestamp,
        agent: constants::AGENT_ID.to_string(),
        credits: None,
    };
    Some((turn, unpriced))
}

/// Incrementally ingest all Antigravity transcripts under `home` into `gdb`.
pub(crate) async fn ingest_home(gdb: &GlobalDb, home: &Path) -> AntigravityIngestResult {
    let (entries, mut had_errors) = find_transcripts(home);
    let sessions = entries.len() as u64;
    if entries.is_empty() {
        let state = if had_errors {
            CoverageState::Partial
        } else {
            CoverageState::Absent
        };
        return AntigravityIngestResult {
            coverage: SourceCoverage {
                agent: constants::AGENT_ID,
                state,
                sessions: 0,
            },
            turns_inserted: 0,
            cost_usd: 0.0,
            tokens_consumed: 0,
        };
    }

    let mut workspace_maps: HashMap<PathBuf, HashMap<String, String>> = HashMap::new();
    let mut turns_inserted: u64 = 0;
    let mut total_cost = 0.0;
    let mut total_tokens: u64 = 0;
    let mut had_unpriced = false;

    for entry in &entries {
        if !workspace_maps.contains_key(&entry.surface_dir) {
            let map = load_workspace_map(&entry.surface_dir).await;
            workspace_maps.insert(entry.surface_dir.clone(), map);
        }
        let project_hash = workspace_maps
            .get(&entry.surface_dir)
            .and_then(|m| m.get(&entry.conversation_id))
            .map_or(constants::DEFAULT_PROJECT_HASH, String::as_str);

        let path_str = entry.transcript_path.to_string_lossy().to_string();
        let Ok(meta) = fs::metadata(&entry.transcript_path) else {
            had_errors = true;
            continue;
        };
        let file_len = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());

        let (prev_offset, prev_mtime) = gdb.get_parse_offset(&path_str).await.unwrap_or((0, 0));
        if mtime == prev_mtime && file_len == prev_offset {
            continue;
        }
        let seek_to = if prev_offset <= file_len && (mtime == prev_mtime || prev_mtime > 0) {
            prev_offset
        } else {
            0
        };

        let Ok(file) = fs::File::open(&entry.transcript_path) else {
            had_errors = true;
            continue;
        };
        let mut reader = BufReader::new(file);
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
        let mut read_failed = false;

        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Err(_) => {
                    had_errors = true;
                    read_failed = true;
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
                    if serde_json::from_str::<Value>(trimmed).is_err() {
                        // An unterminated tail is mid-write, not malformed:
                        // it is retried on the next ingest and must not mark
                        // the source Partial forever.
                        if complete {
                            had_errors = true;
                        }
                        continue;
                    }
                    if let Some((turn, unpriced)) =
                        parse_line(trimmed, project_hash, &entry.conversation_id)
                    {
                        had_unpriced |= unpriced;
                        let turn_cost = turn.cost_usd;
                        let turn_tokens = turn.input_tokens.saturating_add(turn.output_tokens);
                        if gdb.insert_turn(&turn).await {
                            turns_inserted += 1;
                            total_cost += turn_cost;
                            total_tokens = total_tokens.saturating_add(turn_tokens);
                        }
                    }
                }
            }
        }

        if !read_failed {
            gdb.set_parse_offset(&path_str, complete_offset, mtime)
                .await;
        }
    }

    let state = if had_errors || had_unpriced {
        CoverageState::Partial
    } else {
        CoverageState::Complete
    };

    AntigravityIngestResult {
        coverage: SourceCoverage {
            agent: constants::AGENT_ID,
            state,
            sessions,
        },
        turns_inserted,
        cost_usd: total_cost,
        tokens_consumed: total_tokens,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    async fn open_test_db(tmp: &TempDir) -> GlobalDb {
        let db_path = tmp.path().join(".tokensave").join("global.db");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        GlobalDb::open_at(&db_path).await.unwrap()
    }

    async fn seed_summaries_db(surface_dir: &Path, rows: &[(&str, &str)]) {
        fs::create_dir_all(surface_dir).unwrap();
        let db_path = surface_dir.join(constants::SUMMARIES_DB_FILE);
        let db = libsql::Builder::new_local(&db_path).build().await.unwrap();
        let conn = db.connect().unwrap();
        conn.execute(
            "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, workspace_uris TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        for (id, uris) in rows {
            conn.execute(
                "INSERT INTO conversation_summaries (conversation_id, workspace_uris) VALUES (?1, ?2)",
                libsql::params![*id, *uris],
            )
            .await
            .unwrap();
        }
    }

    #[test]
    fn parses_lazy_mcp_eager_mcp_native_search_and_fallback_events() {
        let lazy_mcp = r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-06T15:11:16Z","model":"gemini-4-neon-high","input_tokens":14976,"cache_read_tokens":10000,"output_tokens":230,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"tokensave","ToolName":"tokensave_callees","Arguments":{"symbol":"total_for_order"}}}]}"#;
        let (turn, unpriced) = parse_line(lazy_mcp, "/repo/a", "conv-1").unwrap();
        assert_eq!(turn.message_id, "antigravity:conv-1:1");
        assert_eq!(turn.agent, "antigravity");
        assert_eq!(turn.project_hash, "/repo/a");
        assert_eq!(turn.input_tokens, 14976);
        assert_eq!(turn.cache_read_tokens, 10000);
        assert_eq!(turn.output_tokens, 230);
        assert_eq!(turn.tool_names, "mcp__tokensave__tokensave_callees");
        assert!(unpriced, "unlisted preview model must be marked unpriced");

        let eager_and_native = r#"{"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-06T15:12:00Z","model":"gemini-4-neon-high","input_tokens":2000,"cache_read_tokens":0,"output_tokens":100,"tool_calls":[{"name":"mcp_tokensave_tokensave_context","args":{}},{"name":"run_command","args":{"CommandLine":"rg -n total_for_order orders.py"}},{"name":"run_command","args":{"CommandLine":"TOKENSAVE_DISABLE_GREP_HOOK=1 rg total_for_order orders.py"}},{"name":"grep_search","args":{"Query":"total_for_order"}}]}"#;
        let (turn2, _) = parse_line(eager_and_native, "/repo/a", "conv-1").unwrap();
        assert_eq!(
            turn2.tool_names,
            format!(
                "mcp__tokensave__tokensave_context,{BASH_SEARCH_TOOL},{BASH_SEARCH_EXCLUDED_PREFIX}explicit_opt_out,grep_search"
            )
        );
        assert!(
            !turn2.tool_names.contains("total_for_order"),
            "raw command arguments must never be stored in tool_names"
        );

        let errored = r#"{"step_index":3,"type":"PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_ERROR","created_at":"2026-12-06T15:13:00Z","model":"gemini-4-neon-high","input_tokens":500,"cache_read_tokens":0,"output_tokens":20,"tool_calls":[]}"#;
        let (turn3, _) = parse_line(errored, "/repo/a", "conv-1").unwrap();
        assert_eq!(turn3.tool_names, "antigravity:error");
    }

    #[test]
    fn cost_passes_cache_counters_in_the_declared_order() {
        // Regression: the cache counters were swapped at the call site, so any
        // priced model with differing cache_read/cache_write rates was costed
        // wrong (cache-read volume billed at the cache-write rate and back).
        let line = r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-06T15:11:16Z","model":"claude-sonnet-4","input_tokens":10,"cache_read_tokens":100000,"cache_write_tokens":50000,"output_tokens":20,"tool_calls":[]}"#;
        let (turn, unpriced) = parse_line(line, "/repo/a", "conv-1").unwrap();
        assert!(!unpriced, "claude-sonnet-4 must be priced offline");
        let expected = pricing::cost_of_turn("claude-sonnet-4", 10, 20, 50_000, 100_000);
        assert!(
            (turn.cost_usd - expected).abs() < f64::EPSILON,
            "cost {} must equal the declared cache_write/cache_read order {}",
            turn.cost_usd,
            expected
        );
        // Guard against a symmetric swap hiding in cost_of_turn itself:
        // cache writes are billed higher than cache reads, so charging the
        // larger counter as a write must cost more.
        let swapped = pricing::cost_of_turn("claude-sonnet-4", 10, 20, 100_000, 50_000);
        assert!(swapped > expected);
    }

    #[test]
    fn decodes_workspace_uris_preserving_distinct_worktrees() {
        assert_eq!(
            project_hash_from_workspace_uris(r#"["file:///home/dev/my%20repo/wt-a"]"#).as_deref(),
            Some("/home/dev/my repo/wt-a")
        );
        assert_ne!(
            project_hash_from_workspace_uris(r#"["file:///home/dev/repo/wt-a"]"#),
            project_hash_from_workspace_uris(r#"["file:///home/dev/repo/wt-b"]"#)
        );
    }

    #[tokio::test]
    async fn ingest_attributes_worktrees_and_avoids_duplicate_records() {
        let home_tmp = TempDir::new().unwrap();
        let db_tmp = TempDir::new().unwrap();
        let gdb = open_test_db(&db_tmp).await;

        let cli_dir = home_tmp.path().join(".gemini").join("antigravity-cli");
        seed_summaries_db(
            &cli_dir,
            &[("conv-wt1", r#"["file:///repos/project-wt1"]"#)],
        )
        .await;

        let transcript = cli_dir
            .join("brain")
            .join("conv-wt1")
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let line1 = r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-06T15:11:16Z","model":"gemini-4-neon-high","input_tokens":1000,"cache_read_tokens":400,"output_tokens":120,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"tokensave","ToolName":"tokensave_callees"}}]}"#;
        fs::write(&transcript, format!("{line1}\n")).unwrap();

        let first = ingest_home(&gdb, home_tmp.path()).await;
        assert_eq!(first.turns_inserted, 1);
        assert_eq!(first.tokens_consumed, 1120);
        assert_eq!(first.coverage.agent, "antigravity");
        assert_eq!(first.coverage.sessions, 1);
        // Unpriced preview model keeps coverage Partial so unsupported USD is explicit.
        assert_eq!(first.coverage.state, CoverageState::Partial);

        // Second ingest without changes must not duplicate records.
        let second = ingest_home(&gdb, home_tmp.path()).await;
        assert_eq!(second.turns_inserted, 0);

        // Appending a second step ingests only the new turn incrementally.
        let line2 = r#"{"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-06T15:11:30Z","model":"gemini-4-neon-high","input_tokens":500,"cache_read_tokens":800,"output_tokens":80,"tool_calls":[{"name":"run_command","args":{"CommandLine":"rg foo src/lib.rs"}}]}"#;
        let path = transcript.to_str().unwrap();
        let offset = gdb.get_parse_offset(path).await.unwrap().0;
        let half = &line2[..line2.len() / 2];
        fs::write(&transcript, format!("{line1}\n{half}")).unwrap();
        let mtime = transcript.metadata().unwrap().modified().unwrap();
        gdb.set_parse_offset(
            path,
            offset,
            mtime
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )
        .await;
        let incomplete = ingest_home(&gdb, home_tmp.path()).await;
        assert_eq!(incomplete.turns_inserted, 0);
        assert_eq!(incomplete.coverage.state, CoverageState::Complete);
        assert_eq!(gdb.get_parse_offset(path).await.unwrap().0, offset);
        fs::write(&transcript, format!("{line1}\n{line2}")).unwrap();
        fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let third = ingest_home(&gdb, home_tmp.path()).await;
        assert_eq!(third.turns_inserted, 1);
        assert_eq!(third.tokens_consumed, 580);
        assert_eq!(ingest_home(&gdb, home_tmp.path()).await.turns_inserted, 0);
        fs::write(&transcript, format!("{line1}\n{line2}\n")).unwrap();
        assert_eq!(ingest_home(&gdb, home_tmp.path()).await.turns_inserted, 0);
        assert_eq!(
            gdb.get_parse_offset(path).await.unwrap().0,
            transcript.metadata().unwrap().len()
        );

        let by_agent = gdb.cost_by_agent_since(0).await;
        let agy = by_agent
            .iter()
            .find(|a| a.agent == "antigravity")
            .expect("antigravity agent summary");
        assert_eq!(agy.turns, 2);
        assert_eq!(agy.input_tokens, 1500);
        assert_eq!(agy.output_tokens, 200);
        assert_eq!(agy.cache_read_tokens, 1200);
    }
}
