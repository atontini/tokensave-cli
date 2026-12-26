//! Batched, crash-safe SQLite writer for Claude Code session ingestion.
//!
//! `tokensave-mcp`'s `GlobalDb` owns schema creation, migrations, and channel
//! compatibility for `global.db`, but currently exposes only per-row autocommit
//! writes. Callers open/migrate through `GlobalDb::open_at` first, then hand
//! the same path to [`ClaudeBatchStore`] so each file's turns, accumulated
//! tool-result token deltas, and saved `parse_offsets` cursor commit atomically
//! in batched WAL transactions using reused prepared statements.
//!
//! Follow-up: move batched ingestion into `tokensave-mcp::global_db::GlobalDb`
//! once that crate exposes a batch transaction API (#1353).

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;

use libsql::params;
use libsql::Builder;
use libsql::Connection;
use libsql::Database;
use libsql::Statement;
use libsql::TransactionBehavior;
use libsql::Value;

use crate::accounting::constants::GLOBAL_DB_BUSY_TIMEOUT;
use crate::db::compatibility;
use crate::errors::Result as StoreResult;
use crate::errors::TokenSaveError;
use crate::types::CostTurn;

const SELECT_PARSE_OFFSETS_SQL: &str =
    "SELECT p.file_path, p.byte_offset, p.mtime, c.issuing_turns FROM parse_offsets p \
     LEFT JOIN claude_pending_tool_uses c ON c.file_path = p.file_path \
       AND c.byte_offset = p.byte_offset AND c.mtime = p.mtime";

const SELECT_CURRENT_OFFSET_SQL: &str =
    "SELECT byte_offset, mtime FROM parse_offsets WHERE file_path = ?1";

const CREATE_PENDING_TOOL_USES_SQL: &str =
    "CREATE TABLE IF NOT EXISTS claude_pending_tool_uses (file_path TEXT PRIMARY KEY NOT NULL, \
     byte_offset INTEGER NOT NULL, mtime INTEGER NOT NULL, issuing_turns TEXT NOT NULL)";

const UPSERT_PENDING_TOOL_USES_SQL: &str =
    "INSERT INTO claude_pending_tool_uses (file_path, byte_offset, mtime, issuing_turns) \
     VALUES (?1, ?2, ?3, ?4) ON CONFLICT(file_path) DO UPDATE SET \
     byte_offset = excluded.byte_offset, mtime = excluded.mtime, issuing_turns = excluded.issuing_turns";

const DELETE_PENDING_TOOL_USES_SQL: &str =
    "DELETE FROM claude_pending_tool_uses WHERE file_path = ?1";

const INSERT_TURN_SQL: &str = "INSERT OR IGNORE INTO turns \
     (message_id, project_hash, session_id, model, timestamp, \
      input_tokens, output_tokens, cache_write_tokens, cache_read_tokens, \
      cost_usd, category, tool_names, agent, credits) \
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)";

const ADD_TOOL_RESULT_TOKENS_SQL: &str =
    "UPDATE turns SET tool_result_tokens = tool_result_tokens + ?2 WHERE message_id = ?1";

const UPSERT_PARSE_OFFSET_SQL: &str =
    "INSERT INTO parse_offsets (file_path, byte_offset, mtime) VALUES (?1, ?2, ?3) \
     ON CONFLICT(file_path) DO UPDATE SET byte_offset = ?2, mtime = ?3";

const SET_SYNCHRONOUS_NORMAL_SQL: &str = "PRAGMA synchronous = NORMAL;";

/// Parsed rows and cursor state for a single Claude JSONL file scan.
pub(super) struct PendingFile {
    pub(super) path_str: String,
    pub(super) previous_cursor: Option<(u64, u64)>,
    pub(super) complete_offset: u64,
    pub(super) mtime: u64,
    pub(super) turns: Vec<CostTurn>,
    pub(super) tool_result_deltas: HashMap<String, u64>,
    pub(super) issuing_turns: HashMap<String, String>,
}

pub(super) struct FileCheckpoint {
    pub(super) cursor: (u64, u64),
    pub(super) issuing_turns: HashMap<String, String>,
}

/// Counts of rows and usage committed by a batch transaction.
#[derive(Default)]
pub(super) struct BatchStats {
    pub(super) stale: bool,
    pub(super) inserted: u64,
    pub(super) cost_usd: f64,
    pub(super) tokens_consumed: u64,
}

/// Prepared-statement batched writer targeting an already-migrated `global.db`.
pub(super) struct ClaudeBatchStore {
    conn: Connection,
    _db: Database,
    insert_turn: Statement,
    add_tool_result_tokens: Statement,
    upsert_parse_offset: Statement,
    select_current_offset: Statement,
    upsert_pending_tool_uses: Statement,
    delete_pending_tool_uses: Statement,
}

impl ClaudeBatchStore {
    /// Opens a validated connection to an already-opened/migrated `global.db`.
    ///
    /// Runs `compatibility::preflight_with_busy_timeout` before opening with
    /// libSQL (checking channel origin and WAL sidecar page size) and fails
    /// closed on error.
    pub(super) async fn open(db_path: &Path) -> Result<Self, String> {
        compatibility::preflight_with_busy_timeout(db_path, 0, GLOBAL_DB_BUSY_TIMEOUT)
            .await
            .map_err(|error| format!("global database preflight failed: {error}"))?;

        let db = Builder::new_local(db_path)
            .build()
            .await
            .map_err(|error| format!("could not open global database: {error}"))?;
        let conn = db
            .connect()
            .map_err(|error| format!("could not connect to global database: {error}"))?;
        conn.busy_timeout(GLOBAL_DB_BUSY_TIMEOUT)
            .map_err(|error| format!("could not set busy timeout: {error}"))?;
        // WAL mode persists on the file created by `GlobalDb::open_at`, whereas
        // `synchronous` is per-connection and defaults to FULL.
        conn.execute_batch(SET_SYNCHRONOUS_NORMAL_SQL)
            .await
            .map_err(|error| format!("could not configure synchronous mode: {error}"))?;
        conn.execute(CREATE_PENDING_TOOL_USES_SQL, ())
            .await
            .map_err(|error| format!("could not initialize Claude checkpoints: {error}"))?;

        let insert_turn = conn
            .prepare(INSERT_TURN_SQL)
            .await
            .map_err(|error| format!("could not prepare turn insert: {error}"))?;
        let add_tool_result_tokens = conn
            .prepare(ADD_TOOL_RESULT_TOKENS_SQL)
            .await
            .map_err(|error| format!("could not prepare tool-result update: {error}"))?;
        let upsert_parse_offset = conn
            .prepare(UPSERT_PARSE_OFFSET_SQL)
            .await
            .map_err(|error| format!("could not prepare parse-offset upsert: {error}"))?;
        let select_current_offset = conn
            .prepare(SELECT_CURRENT_OFFSET_SQL)
            .await
            .map_err(|error| format!("could not prepare cursor check: {error}"))?;
        let upsert_pending_tool_uses = conn
            .prepare(UPSERT_PENDING_TOOL_USES_SQL)
            .await
            .map_err(|error| format!("could not prepare pending tool-use upsert: {error}"))?;
        let delete_pending_tool_uses = conn
            .prepare(DELETE_PENDING_TOOL_USES_SQL)
            .await
            .map_err(|error| format!("could not prepare pending tool-use delete: {error}"))?;

        Ok(Self {
            conn,
            _db: db,
            insert_turn,
            add_tool_result_tokens,
            upsert_parse_offset,
            select_current_offset,
            upsert_pending_tool_uses,
            delete_pending_tool_uses,
        })
    }

    /// Loads the cursors and matching pending tool uses for discovered files.
    pub(super) async fn load_offsets(
        &self,
        discovered: &HashSet<&str>,
    ) -> StoreResult<HashMap<String, FileCheckpoint>> {
        let mut offsets = HashMap::with_capacity(discovered.len());
        let mut rows = self.conn.query(SELECT_PARSE_OFFSETS_SQL, ()).await?;
        while let Some(row) = rows.next().await? {
            let Value::Text(path) = row.get_value(0)? else {
                return Err(invalid_checkpoint("the file path must be text"));
            };
            if !discovered.contains(path.as_str()) {
                continue;
            }
            let issuing_turns = match row.get_value(3)? {
                Value::Null => HashMap::new(),
                Value::Text(json) => serde_json::from_str(&json)?,
                _ => return Err(invalid_checkpoint("pending tool uses must be JSON text")),
            };
            offsets.insert(
                path,
                FileCheckpoint {
                    cursor: read_cursor(&row, 1)?,
                    issuing_turns,
                },
            );
        }
        Ok(offsets)
    }

    /// Commits a batch of parsed files atomically inside one `IMMEDIATE` transaction.
    ///
    /// For every file in `batch`, all of its turns, accumulated tool-result
    /// token deltas, and updated `parse_offsets` cursor either commit together
    /// or roll back together, preventing double-counted tool-result tokens on
    /// interruption or retry.
    pub(super) async fn commit_batch(&self, batch: &[PendingFile]) -> StoreResult<BatchStats> {
        if batch.is_empty() {
            return Ok(BatchStats::default());
        }

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = self.apply_batch(batch).await;
        match result {
            Ok(stats) => {
                tx.commit().await?;
                Ok(stats)
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    async fn apply_batch(&self, batch: &[PendingFile]) -> StoreResult<BatchStats> {
        let mut stats = BatchStats::default();
        for file in batch {
            self.select_current_offset.reset();
            let mut rows = self
                .select_current_offset
                .query(params![file.path_str.as_str()])
                .await?;
            let current = rows
                .next()
                .await?
                .map(|row| read_cursor(&row, 0))
                .transpose()?;
            drop(rows);
            if current != file.previous_cursor {
                // Another writer advanced the cursor after this scan started.
                // The next ingest can retry from the committed checkpoint.
                stats.stale = true;
                continue;
            }
            for turn in &file.turns {
                self.insert_turn.reset();
                let changed = self
                    .insert_turn
                    .execute(params![
                        turn.message_id.as_str(),
                        turn.project_hash.as_str(),
                        turn.session_id.as_str(),
                        turn.model.as_str(),
                        turn.timestamp as i64,
                        turn.input_tokens as i64,
                        turn.output_tokens as i64,
                        turn.cache_write_tokens as i64,
                        turn.cache_read_tokens as i64,
                        turn.cost_usd,
                        turn.category.as_str(),
                        turn.tool_names.as_str(),
                        turn.agent.as_str(),
                        turn.credits.map(|credits| credits as i64),
                    ])
                    .await?;
                if changed > 0 {
                    stats.inserted += 1;
                    stats.cost_usd += turn.cost_usd;
                    stats.tokens_consumed += turn.input_tokens + turn.output_tokens;
                }
            }

            for (message_id, tokens) in &file.tool_result_deltas {
                if *tokens == 0 {
                    continue;
                }
                self.add_tool_result_tokens.reset();
                self.add_tool_result_tokens
                    .execute(params![message_id.as_str(), *tokens as i64])
                    .await?;
            }

            self.upsert_parse_offset.reset();
            self.upsert_parse_offset
                .execute(params![
                    file.path_str.as_str(),
                    file.complete_offset as i64,
                    file.mtime as i64,
                ])
                .await?;

            if file.issuing_turns.is_empty() {
                self.delete_pending_tool_uses.reset();
                self.delete_pending_tool_uses
                    .execute(params![file.path_str.as_str()])
                    .await?;
            } else {
                let issuing_turns = serde_json::to_string(&file.issuing_turns)?;
                self.upsert_pending_tool_uses.reset();
                self.upsert_pending_tool_uses
                    .execute(params![
                        file.path_str.as_str(),
                        file.complete_offset as i64,
                        file.mtime as i64,
                        issuing_turns,
                    ])
                    .await?;
            }
        }
        Ok(stats)
    }
}

fn read_cursor(row: &libsql::Row, offset_column: i32) -> StoreResult<(u64, u64)> {
    match (
        row.get_value(offset_column)?,
        row.get_value(offset_column + 1)?,
    ) {
        (Value::Integer(offset), Value::Integer(mtime)) if offset >= 0 && mtime >= 0 => {
            Ok((offset as u64, mtime as u64))
        }
        _ => Err(invalid_checkpoint(
            "offset and mtime must be nonnegative integers",
        )),
    }
}

fn invalid_checkpoint(message: &str) -> TokenSaveError {
    TokenSaveError::Database {
        message: message.to_string(),
        operation: "read Claude checkpoint".to_string(),
    }
}
