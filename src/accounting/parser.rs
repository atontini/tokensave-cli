//! JSONL session parser for Claude Code transcripts.
//!
//! Reads `~/.claude/projects/**/*.jsonl`, extracts assistant turns with
//! model/usage/tool data, and inserts them into the `turns` table via
//! `GlobalDb`. Uses offset tracking for incremental re-parsing.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;
use std::time::UNIX_EPOCH;

use serde::de;
use serde::Deserialize;

use crate::accounting::classifier;
use crate::accounting::claude_store::ClaudeBatchStore;
use crate::accounting::claude_store::PendingFile;
use crate::accounting::constants::BASH_SEARCH_EXCLUDED_PREFIX;
use crate::accounting::constants::BASH_SEARCH_TOOL;
use crate::accounting::constants::BASH_TOOL;
use crate::accounting::constants::CLAUDE_BUDGET_CHECK_LINES;
use crate::accounting::constants::CLAUDE_HOOK_STOP_BUDGET;
use crate::accounting::constants::CLAUDE_READ_BUFFER_BYTES;
use crate::accounting::constants::CLAUDE_TX_BATCH_TURNS;
use crate::accounting::pricing;
use crate::accounting::pricing::ModelPricing;
use crate::context::read_modes::estimate_tokens;
use crate::global_db::GlobalDb;
use crate::hooks::classify_bash_search;
use crate::hooks::BashSearchVerdict;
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
        let is_dir = match entry.file_type() {
            Ok(file_type) if file_type.is_symlink() => path.is_dir(),
            Ok(file_type) => file_type.is_dir(),
            Err(_) => {
                had_errors = true;
                continue;
            }
        };
        if is_dir {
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

/// Result of parsing one Claude Code JSONL transcript line.
enum ParsedLine {
    Assistant {
        turn: Box<CostTurn>,
        tool_use_ids: Vec<String>,
    },
    ToolResults(Vec<(String, u64)>),
    Ignored,
}

/// Optional string field that ignores non-string JSON values without failing.
#[derive(Default)]
struct MaybeStr(Option<String>);

impl<'de> Deserialize<'de> for MaybeStr {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = MaybeStr;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(MaybeStr(Some(value.to_string())))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(MaybeStr(Some(value)))
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeStr(None))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(MaybeStr(None))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(MaybeStr(None))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeStr(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeStr(None))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeStr(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MaybeStr(None))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(MaybeStr(None))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Optional `u64` field distinguishing an absent key from a present non-integer value.
///
/// Matches `usage.get(key)?.as_u64().unwrap_or(0)`: missing returns `Missing`,
/// while `null` or any non-`u64` JSON value returns `Present(0)`.
#[derive(Default)]
enum PresentU64 {
    #[default]
    Missing,
    Present(u64),
}

impl<'de> Deserialize<'de> for PresentU64 {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = PresentU64;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(PresentU64::Present(value))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(PresentU64::Present(0))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(PresentU64::Present(0))
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(PresentU64::Present(0))
            }

            fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(PresentU64::Present(0))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(PresentU64::Present(0))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(PresentU64::Present(0))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(PresentU64::Present(0))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(PresentU64::Present(0))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Optional `u64` field defaulting to `0` when absent or non-`u64`.
#[derive(Default)]
struct MaybeU64(u64);

impl<'de> Deserialize<'de> for MaybeU64 {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = PresentU64::deserialize(deserializer)?;
        Ok(MaybeU64(match value {
            PresentU64::Present(n) => n,
            PresentU64::Missing => 0,
        }))
    }
}

/// Extracts only `input.command` from a `tool_use` input object.
#[derive(Default)]
struct MaybeInputCommand(Option<String>);

impl<'de> Deserialize<'de> for MaybeInputCommand {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = MaybeInputCommand;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeInputCommand(None))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(MaybeInputCommand(None))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(MaybeInputCommand(None))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeInputCommand(None))
            }

            fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(MaybeInputCommand(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeInputCommand(None))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeInputCommand(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MaybeInputCommand(None))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut command = None;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "command" {
                        command = map.next_value::<MaybeStr>()?.0;
                    } else {
                        let _ = map.next_value::<de::IgnoredAny>()?;
                    }
                }
                Ok(MaybeInputCommand(command))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Measures a `tool_result` block's `content` inline without allocating the text.
#[derive(Default)]
struct MaybeResultTokens(u64);

/// Helper for summing `text` fields inside an array of tool-result content blocks.
struct TextBlockTokens(u64);

impl<'de> Deserialize<'de> for TextBlockTokens {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = TextBlockTokens;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(TextBlockTokens(0))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(TextBlockTokens(0))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(TextBlockTokens(0))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(TextBlockTokens(0))
            }

            fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(TextBlockTokens(0))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(TextBlockTokens(0))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(TextBlockTokens(0))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(TextBlockTokens(0))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                struct InlineTokenCount(u64);

                impl<'de> Deserialize<'de> for InlineTokenCount {
                    fn deserialize<D: de::Deserializer<'de>>(
                        deserializer: D,
                    ) -> Result<Self, D::Error> {
                        struct TextVisitor;

                        impl<'de> de::Visitor<'de> for TextVisitor {
                            type Value = InlineTokenCount;

                            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                                formatter.write_str("any JSON value")
                            }

                            fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                                Ok(InlineTokenCount(u64::from(estimate_tokens(text))))
                            }

                            fn visit_bool<E: de::Error>(
                                self,
                                _value: bool,
                            ) -> Result<Self::Value, E> {
                                Ok(InlineTokenCount(0))
                            }

                            fn visit_i64<E: de::Error>(
                                self,
                                _value: i64,
                            ) -> Result<Self::Value, E> {
                                Ok(InlineTokenCount(0))
                            }

                            fn visit_u64<E: de::Error>(
                                self,
                                _value: u64,
                            ) -> Result<Self::Value, E> {
                                Ok(InlineTokenCount(0))
                            }

                            fn visit_f64<E: de::Error>(
                                self,
                                _value: f64,
                            ) -> Result<Self::Value, E> {
                                Ok(InlineTokenCount(0))
                            }

                            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                                Ok(InlineTokenCount(0))
                            }

                            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                                Ok(InlineTokenCount(0))
                            }

                            fn visit_seq<A: de::SeqAccess<'de>>(
                                self,
                                mut seq: A,
                            ) -> Result<Self::Value, A::Error> {
                                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                                Ok(InlineTokenCount(0))
                            }

                            fn visit_map<A: de::MapAccess<'de>>(
                                self,
                                mut map: A,
                            ) -> Result<Self::Value, A::Error> {
                                while map
                                    .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                                    .is_some()
                                {}
                                Ok(InlineTokenCount(0))
                            }
                        }

                        deserializer.deserialize_any(TextVisitor)
                    }
                }

                let mut tokens = 0u64;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "text" {
                        tokens = map.next_value::<InlineTokenCount>()?.0;
                    } else {
                        let _ = map.next_value::<de::IgnoredAny>()?;
                    }
                }
                Ok(TextBlockTokens(tokens))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

impl<'de> Deserialize<'de> for MaybeResultTokens {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = MaybeResultTokens;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                Ok(MaybeResultTokens(u64::from(estimate_tokens(text))))
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeResultTokens(0))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(MaybeResultTokens(0))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(MaybeResultTokens(0))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeResultTokens(0))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeResultTokens(0))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeResultTokens(0))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut total = 0u64;
                while let Some(block) = seq.next_element::<TextBlockTokens>()? {
                    total += block.0;
                }
                Ok(MaybeResultTokens(total))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(MaybeResultTokens(0))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Default)]
struct RawBlock {
    kind: MaybeStr,
    id: MaybeStr,
    name: MaybeStr,
    input: MaybeInputCommand,
    tool_use_id: MaybeStr,
    content: MaybeResultTokens,
}

#[derive(Default)]
struct MaybeBlock(Option<RawBlock>);

impl<'de> Deserialize<'de> for MaybeBlock {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = MaybeBlock;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeBlock(None))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(MaybeBlock(None))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(MaybeBlock(None))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeBlock(None))
            }

            fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(MaybeBlock(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeBlock(None))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeBlock(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MaybeBlock(None))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut block = RawBlock::default();
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    match key.as_ref() {
                        "type" => block.kind = map.next_value()?,
                        "id" => block.id = map.next_value()?,
                        "name" => block.name = map.next_value()?,
                        "input" => block.input = map.next_value()?,
                        "tool_use_id" => block.tool_use_id = map.next_value()?,
                        "content" => block.content = map.next_value()?,
                        _ => {
                            let _ = map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(MaybeBlock(Some(block)))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Default)]
struct MaybeBlocks(Vec<RawBlock>);

impl<'de> Deserialize<'de> for MaybeBlocks {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = MaybeBlocks;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeBlocks(Vec::new()))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(MaybeBlocks(Vec::new()))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(MaybeBlocks(Vec::new()))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeBlocks(Vec::new()))
            }

            fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(MaybeBlocks(Vec::new()))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeBlocks(Vec::new()))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeBlocks(Vec::new()))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut blocks = Vec::new();
                while let Some(item) = seq.next_element::<MaybeBlock>()? {
                    if let Some(block) = item.0 {
                        blocks.push(block);
                    }
                }
                Ok(MaybeBlocks(blocks))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map
                    .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(MaybeBlocks(Vec::new()))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Default)]
struct RawUsage {
    input: PresentU64,
    output: PresentU64,
    cache_creation: MaybeU64,
    cache_read: MaybeU64,
}

#[derive(Default)]
struct MaybeUsage(Option<RawUsage>);

impl<'de> Deserialize<'de> for MaybeUsage {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = MaybeUsage;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeUsage(None))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(MaybeUsage(None))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(MaybeUsage(None))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeUsage(None))
            }

            fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(MaybeUsage(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeUsage(None))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeUsage(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MaybeUsage(None))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut usage = RawUsage::default();
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    match key.as_ref() {
                        "input_tokens" => usage.input = map.next_value()?,
                        "output_tokens" => usage.output = map.next_value()?,
                        "cache_creation_input_tokens" => {
                            usage.cache_creation = map.next_value()?;
                        }
                        "cache_read_input_tokens" => {
                            usage.cache_read = map.next_value()?;
                        }
                        _ => {
                            let _ = map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(MaybeUsage(Some(usage)))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Default)]
struct RawMessage {
    id: MaybeStr,
    model: MaybeStr,
    usage: MaybeUsage,
    content: MaybeBlocks,
}

#[derive(Default)]
struct MaybeMessage(Option<RawMessage>);

impl<'de> Deserialize<'de> for MaybeMessage {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = MaybeMessage;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
                Ok(MaybeMessage(None))
            }

            fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
                Ok(MaybeMessage(None))
            }

            fn visit_u64<E: de::Error>(self, _value: u64) -> Result<Self::Value, E> {
                Ok(MaybeMessage(None))
            }

            fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
                Ok(MaybeMessage(None))
            }

            fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
                Ok(MaybeMessage(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeMessage(None))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeMessage(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MaybeMessage(None))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut msg = RawMessage::default();
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    match key.as_ref() {
                        "id" => msg.id = map.next_value()?,
                        "model" => msg.model = map.next_value()?,
                        "usage" => msg.usage = map.next_value()?,
                        "content" => msg.content = map.next_value()?,
                        _ => {
                            let _ = map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(MaybeMessage(Some(msg)))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Deserialize)]
struct RawLine {
    #[serde(rename = "type", default)]
    kind: MaybeStr,
    #[serde(default)]
    timestamp: MaybeStr,
    #[serde(default)]
    message: MaybeMessage,
}

/// Fast pre-filter that skips lines which cannot possibly match an assistant
/// message (or a `tool_result` block when `want_tool_results` is true).
///
/// Any line containing `\u` falls through to the JSON parser so escaped type
/// strings like `\u0061ssistant` are still decoded accurately.
fn line_may_match(line: &str, want_tool_results: bool) -> bool {
    if line.contains("\\u") || line.contains("assistant") {
        return true;
    }
    want_tool_results && line.contains("tool_result")
}

/// Computes turn cost using a per-ingest cache of model pricing lookups.
fn cached_cost_of_turn(
    pricing_cache: &mut HashMap<String, Option<&'static ModelPricing>>,
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cache_write_tokens: u64,
    cache_read_tokens: u64,
) -> f64 {
    let entry = if let Some(cached) = pricing_cache.get(model) {
        *cached
    } else {
        let resolved = pricing::lookup(model);
        pricing_cache.insert(model.to_string(), resolved);
        resolved
    };
    entry.map_or(0.0, |p| {
        pricing::cost_with_pricing(
            p,
            input_tokens,
            output_tokens,
            cache_write_tokens,
            cache_read_tokens,
        )
    })
}

/// Parses a JSONL line in one pass without building a `serde_json::Value` tree.
fn parse_transcript_line(
    line: &str,
    project_hash: &str,
    session_id: &str,
    want_tool_results: bool,
    pricing_cache: &mut HashMap<String, Option<&'static ModelPricing>>,
) -> ParsedLine {
    if !line_may_match(line, want_tool_results) {
        return ParsedLine::Ignored;
    }
    let Ok(raw) = serde_json::from_str::<RawLine>(line) else {
        return ParsedLine::Ignored;
    };
    match raw.kind.0.as_deref() {
        Some("assistant") => {
            let Some(msg) = raw.message.0 else {
                return ParsedLine::Ignored;
            };
            let Some(message_id) = msg.id.0 else {
                return ParsedLine::Ignored;
            };
            let Some(model) = msg.model.0 else {
                return ParsedLine::Ignored;
            };
            let Some(usage) = msg.usage.0 else {
                return ParsedLine::Ignored;
            };
            let PresentU64::Present(input_tokens) = usage.input else {
                return ParsedLine::Ignored;
            };
            let PresentU64::Present(output_tokens) = usage.output else {
                return ParsedLine::Ignored;
            };
            let cache_write_tokens = usage.cache_creation.0;
            let cache_read_tokens = usage.cache_read.0;
            let Some(timestamp_str) = raw.timestamp.0 else {
                return ParsedLine::Ignored;
            };
            let Some(timestamp) = parse_timestamp(&timestamp_str) else {
                return ParsedLine::Ignored;
            };

            let mut tool_names_vec: Vec<String> = Vec::new();
            let mut bash_commands: Vec<String> = Vec::new();
            let mut tool_use_ids: Vec<String> = Vec::new();

            for block in msg.content.0 {
                if block.kind.0.as_deref() != Some("tool_use") {
                    continue;
                }
                if let Some(id) = block.id.0 {
                    tool_use_ids.push(id);
                }
                if let Some(name) = block.name.0 {
                    let command = (name == BASH_TOOL).then_some(block.input.0).flatten();
                    tool_names_vec.push(stored_tool_name(&name, command.as_deref()));
                    if let Some(cmd) = command {
                        bash_commands.push(cmd);
                    }
                }
            }

            let tool_refs: Vec<&str> = tool_names_vec
                .iter()
                .map(|name| base_tool_name(name))
                .collect();
            let bash_refs: Vec<&str> = bash_commands
                .iter()
                .map(std::string::String::as_str)
                .collect();
            let category = classifier::classify(&tool_refs, &bash_refs);

            let cost_usd = cached_cost_of_turn(
                pricing_cache,
                &model,
                input_tokens,
                output_tokens,
                cache_write_tokens,
                cache_read_tokens,
            );

            let turn = CostTurn {
                message_id,
                project_hash: project_hash.to_string(),
                session_id: session_id.to_string(),
                model,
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
            ParsedLine::Assistant {
                turn: Box::new(turn),
                tool_use_ids,
            }
        }
        Some("user") if want_tool_results => {
            let Some(msg) = raw.message.0 else {
                return ParsedLine::Ignored;
            };
            let mut out = Vec::new();
            for block in msg.content.0 {
                if block.kind.0.as_deref() != Some("tool_result") {
                    continue;
                }
                let Some(id) = block.tool_use_id.0 else {
                    continue;
                };
                let tokens = block.content.0;
                if tokens > 0 {
                    out.push((id, tokens));
                }
            }
            if out.is_empty() {
                ParsedLine::Ignored
            } else {
                ParsedLine::ToolResults(out)
            }
        }
        _ => ParsedLine::Ignored,
    }
}

/// Parse a single JSONL line into a `CostTurn`, if it's an assistant message
/// with usage data.
#[cfg(test)]
fn parse_line(line: &str, project_hash: &str, session_id: &str) -> Option<(CostTurn, Vec<String>)> {
    let mut pricing_cache = HashMap::new();
    match parse_transcript_line(line, project_hash, session_id, false, &mut pricing_cache) {
        ParsedLine::Assistant { turn, tool_use_ids } => Some((*turn, tool_use_ids)),
        ParsedLine::ToolResults(_) | ParsedLine::Ignored => None,
    }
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
#[cfg(test)]
fn parse_tool_results(line: &str) -> Vec<(String, u64)> {
    let mut pricing_cache = HashMap::new();
    match parse_transcript_line(line, "", "", true, &mut pricing_cache) {
        ParsedLine::ToolResults(results) => results,
        ParsedLine::Assistant { .. } | ParsedLine::Ignored => Vec::new(),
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

/// Discovered Claude JSONL file paired with its metadata snapshot.
struct SessionFile {
    path: PathBuf,
    path_str: String,
    mtime: u64,
    len: u64,
}

/// Write backend used during Claude session ingestion.
enum ClaudeBackend<'a> {
    Batch(&'a ClaudeBatchStore),
    GlobalDb(&'a GlobalDb),
}

/// Flush pending parsed files through `store`, updating totals only after commit.
async fn flush_claude_batch(
    store: &ClaudeBatchStore,
    pending_batch: &mut Vec<PendingFile>,
    pending_turns: &mut usize,
    total_inserted: &mut u64,
    total_cost: &mut f64,
    total_tokens: &mut u64,
    had_errors: &mut bool,
) {
    if pending_batch.is_empty() {
        return;
    }
    match store.commit_batch(pending_batch).await {
        Ok(stats) => {
            *total_inserted += stats.inserted;
            *total_cost += stats.cost_usd;
            *total_tokens += stats.tokens_consumed;
            *had_errors |= stats.stale;
        }
        Err(error) => {
            eprintln!("[tokensave] failed to commit Claude accounting batch: {error}");
            *had_errors = true;
        }
    }
    pending_batch.clear();
    *pending_turns = 0;
}

/// Persists a single completed file through the per-row `GlobalDb` API fallback.
async fn write_file_via_global_db(
    gdb: &GlobalDb,
    file: PendingFile,
    total_inserted: &mut u64,
    total_cost: &mut f64,
    total_tokens: &mut u64,
) {
    for turn in &file.turns {
        let turn_cost = turn.cost_usd;
        let turn_tokens = turn.input_tokens + turn.output_tokens;
        if gdb.insert_turn(turn).await {
            *total_inserted += 1;
            *total_cost += turn_cost;
            *total_tokens += turn_tokens;
        }
    }
    for (message_id, tokens) in &file.tool_result_deltas {
        if *tokens > 0 {
            gdb.add_tool_result_tokens(message_id, *tokens).await;
        }
    }
    gdb.set_parse_offset(&file.path_str, file.complete_offset, file.mtime)
        .await;
}

/// Collect metadata once per discovered JSONL file, optionally newest-first.
fn collect_session_files_with_meta(
    home: &Path,
    newest_first: bool,
) -> (Vec<SessionFile>, u64, bool) {
    let (files, mut had_errors) = find_session_files(home);
    let total_sessions = files.len() as u64;
    let mut session_files = Vec::with_capacity(files.len());
    for file_path in files {
        let Ok(meta) = fs::metadata(&file_path) else {
            had_errors = true;
            continue;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let path_str = file_path.to_string_lossy().into_owned();
        session_files.push(SessionFile {
            path: file_path,
            path_str,
            mtime,
            len: meta.len(),
        });
    }
    if newest_first {
        session_files.sort_by(|a, b| {
            Reverse(a.mtime)
                .cmp(&Reverse(b.mtime))
                .then_with(|| a.path.cmp(&b.path))
        });
    }
    (session_files, total_sessions, had_errors)
}

/// Ingest only Claude Code session files from `home`, skipping any Droid scan.
///
/// With `budget`, handle newest files first and check the deadline at file and
/// record boundaries after making forward progress. Discovery and database I/O
/// can take additional time.
async fn ingest_claude_with_backend(
    backend: ClaudeBackend<'_>,
    home: &Path,
    budget: Option<Duration>,
) -> IngestStats {
    let newest_first = budget.is_some();
    let deadline = budget.map(|limit| Instant::now() + limit);
    let (session_files, claude_sessions, mut had_errors) =
        collect_session_files_with_meta(home, newest_first);

    let mut preloaded_offsets = match backend {
        ClaudeBackend::Batch(store) => {
            let discovered: HashSet<&str> = session_files
                .iter()
                .map(|file| file.path_str.as_str())
                .collect();
            match store.load_offsets(&discovered).await {
                Ok(offsets) => Some(offsets),
                Err(error) => {
                    eprintln!("[tokensave] failed to read Claude parse offsets: {error}");
                    return IngestStats {
                        coverage: vec![SourceCoverage {
                            agent: "claude",
                            state: CoverageState::Partial,
                            sessions: claude_sessions,
                        }],
                        ..IngestStats::empty()
                    };
                }
            }
        }
        ClaudeBackend::GlobalDb(_) => None,
    };

    let mut total_inserted = 0u64;
    let mut total_cost = 0.0f64;
    let mut total_tokens = 0u64;
    let mut pricing_cache: HashMap<String, Option<&'static ModelPricing>> = HashMap::new();
    let mut pending_batch: Vec<PendingFile> = Vec::new();
    let mut pending_turns = 0usize;
    let mut line = Vec::new();
    let mut made_progress = false;
    let mut deferred = false;

    for file in &session_files {
        if deadline.is_some_and(|limit| Instant::now() >= limit) && made_progress {
            deferred = true;
            break;
        }

        let (prev_entry, saved_issuing_turns) = match (&backend, &mut preloaded_offsets) {
            (_, Some(offsets)) => offsets.remove(&file.path_str).map_or_else(
                || (None, HashMap::new()),
                |saved| (Some(saved.cursor), saved.issuing_turns),
            ),
            (ClaudeBackend::GlobalDb(gdb), None) => {
                (gdb.get_parse_offset(&file.path_str).await, HashMap::new())
            }
            (ClaudeBackend::Batch(_), None) => (None, HashMap::new()),
        };
        let has_prev_offset = prev_entry.is_some();
        let (prev_offset, prev_mtime) = prev_entry.unwrap_or((0, 0));

        if matches!(backend, ClaudeBackend::Batch(_))
            && prev_offset > 0
            && (file.len < prev_offset || file.mtime < prev_mtime)
        {
            // Replaying the prefix can add already-counted result tokens again.
            // Leave this cursor in place and report incomplete coverage.
            had_errors = true;
            continue;
        }

        // mtimes have one-second granularity: an append landing in the same
        // second as the previous ingest does not change the stored mtime, so
        // also require that the file has not grown past the stored offset.
        // Without the length check that final second's records would be
        // skipped forever.
        if file.mtime == prev_mtime && prev_offset > 0 && file.len == prev_offset {
            continue;
        }

        let seek_to = if file.len >= prev_offset && file.mtime >= prev_mtime {
            prev_offset
        } else {
            0
        };

        let (project_hash, session_id) = extract_path_parts(&file.path);

        let Ok(handle) = fs::File::open(&file.path) else {
            had_errors = true;
            continue;
        };
        let mut reader = BufReader::with_capacity(CLAUDE_READ_BUFFER_BYTES, handle);

        if seek_to > 0 && reader.seek(SeekFrom::Start(seek_to)).is_err() {
            had_errors = true;
            continue;
        }

        // `tool_use_id` -> the message that issued it, so a result found in a
        // later line can be attributed back (#474). Per session file, and
        // entries are removed as they are consumed, so it holds only the calls
        // still awaiting a result.
        let mut issuing_turn = if seek_to > 0 {
            saved_issuing_turns
        } else {
            HashMap::new()
        };
        let mut turns: Vec<CostTurn> = Vec::new();
        let mut tool_result_deltas: HashMap<String, u64> = HashMap::new();

        let mut current_offset = seek_to;
        // Offset of the last record that ended in a newline. An unterminated
        // tail is a record still being appended: the stored offset stops
        // before it so the next ingest re-reads it once complete, instead of
        // consuming the fragment and losing the record forever.
        let mut complete_offset = seek_to;
        let mut read_failed = false;
        let mut lines_since_check = 0usize;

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
                    } else if matches!(backend, ClaudeBackend::Batch(_)) {
                        // A trailing record, even valid JSON, waits for its newline
                        // so its deltas can be committed with the cursor.
                        break;
                    }
                    if let Ok(trimmed) = std::str::from_utf8(&line).map(str::trim) {
                        if !trimmed.is_empty() {
                            match parse_transcript_line(
                                trimmed,
                                &project_hash,
                                &session_id,
                                !issuing_turn.is_empty(),
                                &mut pricing_cache,
                            ) {
                                ParsedLine::Assistant { turn, tool_use_ids } => {
                                    // Remember which turn issued each tool call, so the
                                    // result blocks in a later user message can be sized
                                    // and added back to it (#474).
                                    for id in tool_use_ids {
                                        issuing_turn.insert(id, turn.message_id.clone());
                                    }
                                    turns.push(*turn);
                                }
                                ParsedLine::ToolResults(results) => {
                                    for (tool_use_id, tokens) in results {
                                        if let Some(message_id) = issuing_turn.remove(&tool_use_id)
                                        {
                                            *tool_result_deltas.entry(message_id).or_insert(0) +=
                                                tokens;
                                        }
                                    }
                                }
                                ParsedLine::Ignored => {}
                            }
                        }
                    } else {
                        had_errors |= complete;
                    }

                    lines_since_check += 1;
                    if lines_since_check >= CLAUDE_BUDGET_CHECK_LINES {
                        lines_since_check = 0;
                        if deadline.is_some_and(|limit| Instant::now() >= limit)
                            && complete_offset > seek_to
                        {
                            deferred = true;
                            break;
                        }
                    }
                }
            }
        }

        if read_failed {
            continue;
        }

        if complete_offset > seek_to || !turns.is_empty() || file.mtime != prev_mtime {
            made_progress = true;
        }

        let file_changed = !has_prev_offset
            || file.mtime != prev_mtime
            || complete_offset != prev_offset
            || !turns.is_empty()
            || !tool_result_deltas.is_empty();
        if file_changed {
            let pending = PendingFile {
                path_str: file.path_str.clone(),
                previous_cursor: prev_entry,
                complete_offset,
                mtime: file.mtime,
                turns,
                tool_result_deltas,
                issuing_turns: issuing_turn,
            };
            match backend {
                ClaudeBackend::Batch(store) => {
                    pending_turns += pending.turns.len();
                    pending_batch.push(pending);
                    if pending_turns >= CLAUDE_TX_BATCH_TURNS {
                        flush_claude_batch(
                            store,
                            &mut pending_batch,
                            &mut pending_turns,
                            &mut total_inserted,
                            &mut total_cost,
                            &mut total_tokens,
                            &mut had_errors,
                        )
                        .await;
                    }
                }
                ClaudeBackend::GlobalDb(gdb) => {
                    write_file_via_global_db(
                        gdb,
                        pending,
                        &mut total_inserted,
                        &mut total_cost,
                        &mut total_tokens,
                    )
                    .await;
                }
            }
        }

        if deferred {
            break;
        }
    }

    if let ClaudeBackend::Batch(store) = backend {
        flush_claude_batch(
            store,
            &mut pending_batch,
            &mut pending_turns,
            &mut total_inserted,
            &mut total_cost,
            &mut total_tokens,
            &mut had_errors,
        )
        .await;
    }

    let claude_state = if had_errors || deferred {
        CoverageState::Partial
    } else if claude_sessions == 0 {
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

/// Ingest Claude sessions with the same checkpoints as Stop for file-backed databases.
async fn ingest_claude_from_home(gdb: &GlobalDb, home: &Path) -> IngestStats {
    if let Some(db_path) = gdb.database_path() {
        ingest_claude_from_home_at(db_path, home, None).await
    } else {
        // An in-memory database cannot share checkpoints with another connection.
        ingest_claude_with_backend(ClaudeBackend::GlobalDb(gdb), home, None).await
    }
}

/// Ingest Claude Code session files from `home` into `db_path` using batched
/// transactions, checking `budget` during the Stop hook's scan.
async fn ingest_claude_from_home_at(
    db_path: &Path,
    home: &Path,
    budget: Option<Duration>,
) -> IngestStats {
    let store = match ClaudeBatchStore::open(db_path).await {
        Ok(store) => store,
        Err(error) => {
            eprintln!("[tokensave] {error}");
            return IngestStats {
                turns_inserted: 0,
                turns_updated: 0,
                cost_usd: 0.0,
                tokens_consumed: 0,
                coverage: vec![SourceCoverage {
                    agent: "claude",
                    state: CoverageState::Partial,
                    sessions: 0,
                }],
            };
        }
    };
    ingest_claude_with_backend(ClaudeBackend::Batch(&store), home, budget).await
}

/// Ingest Claude, Droid, Copilot and Pi sessions from `home`.
pub(crate) async fn ingest_from_home(gdb: &GlobalDb, home: &Path) -> IngestStats {
    let claude = ingest_claude_from_home(gdb, home).await;
    ingest_non_claude_from_home(gdb, home, claude).await
}

/// Ingest all session sources from `home`, using batched transactions at `db_path`
/// for the Claude scan without truncating historical sessions.
pub(crate) async fn ingest_from_home_at(
    gdb: &GlobalDb,
    db_path: &Path,
    home: &Path,
) -> IngestStats {
    let claude = ingest_claude_from_home_at(db_path, home, None).await;
    ingest_non_claude_from_home(gdb, home, claude).await
}

async fn ingest_non_claude_from_home(
    gdb: &GlobalDb,
    home: &Path,
    mut stats: IngestStats,
) -> IngestStats {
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
/// File-backed handles use the same atomic checkpoints as the CLI Stop hook.
pub async fn ingest_claude_only(gdb: &GlobalDb) -> IngestStats {
    let Some(home) = crate::agents::home_dir() else {
        return IngestStats::empty();
    };
    ingest_claude_from_home(gdb, &home).await
}

/// Ingest Claude Code session files for `tokensave hook-stop` using batched
/// transactions and a cooperative scan deadline, newest sessions first.
pub(crate) async fn ingest_claude_hook_stop(db_path: &Path) -> IngestStats {
    let Some(home) = crate::agents::home_dir() else {
        return IngestStats::empty();
    };
    ingest_claude_from_home_at(db_path, &home, Some(CLAUDE_HOOK_STOP_BUDGET)).await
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
///
/// File-backed handles keep pending tool uses with the cursor, including when
/// sharing the database with the CLI Stop hook.
pub async fn ingest(gdb: &GlobalDb) -> IngestStats {
    let Some(home) = crate::agents::home_dir() else {
        return IngestStats::empty();
    };
    ingest_from_home(gdb, &home).await
}

/// Like [`ingest`], but writes Claude Code turns through batched transactions
/// at `db_path` (which must already have been opened/migrated via `GlobalDb`).
pub async fn ingest_at(gdb: &GlobalDb, db_path: &Path) -> IngestStats {
    let Some(home) = crate::agents::home_dir() else {
        return IngestStats::empty();
    };
    ingest_from_home_at(gdb, db_path, &home).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    async fn open_test_db(tmp: &TempDir) -> GlobalDb {
        let db_path = tmp.path().join(".tokensave").join("global.db");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        GlobalDb::open_at(&db_path).await.unwrap()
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
            0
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
            1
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

    #[test]
    fn parser_handles_escapes_null_usage_and_non_object_blocks() {
        let escaped = r#"{"type":"\u0061ssistant","timestamp":"2026-04-14T10:00:00Z","message":{"id":"msg_esc","model":"claude-sonnet-4","usage":{"input_tokens":null,"output_tokens":5},"content":[42,{"type":"tool_use","id":"toolu_b","name":"Bash","input":{"\u0063ommand":"cargo test"}}]}}"#;
        let (turn, ids) = parse_line(escaped, "proj", "sess").unwrap();
        assert_eq!(turn.message_id, "msg_esc");
        assert_eq!(turn.input_tokens, 0);
        assert_eq!(turn.output_tokens, 5);
        assert_eq!(turn.tool_names, "Bash");
        assert_eq!(ids, ["toolu_b"]);

        let missing_input = r#"{"type":"assistant","timestamp":"2026-04-14T10:00:00Z","message":{"id":"msg_miss","model":"claude-sonnet-4","usage":{"output_tokens":5}}}"#;
        assert!(parse_line(missing_input, "proj", "sess").is_none());

        let weird_user = r#"{"type":"user","timestamp":123,"message":{"content":[99,{"type":"tool_result","tool_use_id":"toolu_ok","content":[{"text":42},{"text":"01234567"}]}]}}"#;
        assert_eq!(
            parse_tool_results(weird_user),
            [("toolu_ok".to_string(), 2)]
        );
    }

    #[tokio::test]
    async fn batched_ingest_handles_partial_tail_append_and_streaming_duplicates() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join(".tokensave").join("global.db");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");

        // Two streaming assistant lines sharing `msg_dup` plus a user message
        // carrying results for both tool calls, followed by an incomplete tail.
        let part1 = r#"{"type":"assistant","timestamp":"2026-04-14T10:00:00Z","message":{"id":"msg_dup","model":"claude-sonnet-4","usage":{"input_tokens":10,"output_tokens":20},"content":[{"type":"tool_use","id":"t1","name":"Read","input":{}}]}}"#;
        let part2 = r#"{"type":"assistant","timestamp":"2026-04-14T10:00:01Z","message":{"id":"msg_dup","model":"claude-sonnet-4","usage":{"input_tokens":10,"output_tokens":20},"content":[{"type":"tool_use","id":"t2","name":"Grep","input":{}}]}}"#;
        let result = r#"{"type":"user","timestamp":"2026-04-14T10:00:02Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"01234567890123456789"},{"type":"tool_result","tool_use_id":"t2","content":"012345678901"}]}}"#;
        let tail = r#"{"type":"assistant","timestamp":"2026-04-14T10:00:03Z","message":{"id":"msg_tail","model":"claude-sonnet-4","usage":{"input_tokens":7,"output_tokens":3},"content":[]}}"#;
        let split = tail.len() / 2;
        fs::write(
            &file,
            format!("{part1}\n{part2}\n{result}\n{}", &tail[..split]),
        )
        .unwrap();
        let mtime = file.metadata().unwrap().modified().unwrap();

        let first = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(first.turns_inserted, 1);
        assert_eq!(first.coverage[0].state, CoverageState::Complete);
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 8)]);

        // Completing the tail with the same mtime ingests only the new turn.
        fs::write(&file, format!("{part1}\n{part2}\n{result}\n{tail}\n")).unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let second = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(second.turns_inserted, 1);
        assert_eq!(gdb.total_tokens_since(0).await, Some(40));

        // Re-running with nothing new inserts zero duplicates.
        let third = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(third.turns_inserted, 0);
        assert_eq!(gdb.total_tokens_since(0).await, Some(40));
    }

    #[tokio::test]
    async fn budgeted_ingest_prioritizes_newest_and_catches_up_without_duplicates() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join(".tokensave").join("global.db");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();

        // Name the newest file alphabetically last to verify mtime ordering.
        let files = [
            ("a_oldest.jsonl", 1_700_000_010u64, "msg_old"),
            ("m_middle.jsonl", 1_700_000_020u64, "msg_mid"),
            ("z_newest.jsonl", 1_700_000_030u64, "msg_new"),
        ];
        for (name, mtime_secs, msg_id) in files {
            let path = dir.join(name);
            let line = format!(
                r#"{{"type":"assistant","timestamp":"2026-04-14T10:00:00Z","message":{{"id":"{msg_id}","model":"claude-sonnet-4","usage":{{"input_tokens":11,"output_tokens":7}},"content":[]}}}}"#
            );
            fs::write(&path, format!("{line}\n")).unwrap();
            let modified = UNIX_EPOCH + Duration::from_secs(mtime_secs);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        }

        let first = ingest_claude_from_home_at(&db_path, home.path(), Some(Duration::ZERO)).await;
        assert_eq!(first.turns_inserted, 1);
        assert_eq!(first.coverage[0].state, CoverageState::Partial);
        let newest_path = dir.join("z_newest.jsonl");
        let oldest_path = dir.join("a_oldest.jsonl");
        assert!(gdb
            .get_parse_offset(newest_path.to_str().unwrap())
            .await
            .is_some());
        assert!(gdb
            .get_parse_offset(oldest_path.to_str().unwrap())
            .await
            .is_none());

        let second = ingest_claude_from_home_at(&db_path, home.path(), Some(Duration::ZERO)).await;
        assert_eq!(second.turns_inserted, 1);
        assert_eq!(second.coverage[0].state, CoverageState::Partial);

        let third = ingest_claude_from_home_at(&db_path, home.path(), Some(Duration::ZERO)).await;
        assert_eq!(third.turns_inserted, 1);
        assert_eq!(third.coverage[0].state, CoverageState::Complete);
        assert_eq!(gdb.total_tokens_since(0).await, Some(54));

        let fourth = ingest_claude_from_home_at(&db_path, home.path(), Some(Duration::ZERO)).await;
        assert_eq!(fourth.turns_inserted, 0);
        assert_eq!(fourth.coverage[0].state, CoverageState::Complete);
        assert_eq!(gdb.total_tokens_since(0).await, Some(54));
    }

    #[tokio::test]
    async fn budgeted_ingest_pauses_mid_file_on_newline_and_resumes_cleanly() {
        use std::fmt::Write as _;

        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join(".tokensave").join("global.db");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("large.jsonl");

        let total_lines = CLAUDE_BUDGET_CHECK_LINES + 50;
        let mut content = String::new();
        for idx in 0..total_lines {
            let _ = writeln!(
                content,
                r#"{{"type":"assistant","timestamp":"2026-04-14T10:00:00Z","message":{{"id":"msg_{idx}","model":"claude-sonnet-4","usage":{{"input_tokens":5,"output_tokens":3}},"content":[]}}}}"#
            );
        }
        fs::write(&file, &content).unwrap();

        let first = ingest_claude_from_home_at(&db_path, home.path(), Some(Duration::ZERO)).await;
        assert_eq!(first.turns_inserted, CLAUDE_BUDGET_CHECK_LINES as u64);
        assert_eq!(first.coverage[0].state, CoverageState::Partial);

        let second = ingest_claude_from_home_at(&db_path, home.path(), Some(Duration::ZERO)).await;
        assert_eq!(second.turns_inserted, 50);
        assert_eq!(second.coverage[0].state, CoverageState::Complete);
        assert_eq!(
            gdb.total_tokens_since(0).await,
            Some((total_lines * 8) as u64)
        );
    }

    const CHECKPOINT_ASSISTANT: &str = r#"{"type":"assistant","timestamp":"2026-04-14T10:00:00Z","message":{"id":"msg_checkpoint","model":"claude-sonnet-4","usage":{"input_tokens":5,"output_tokens":3},"content":[{"type":"tool_use","id":"checkpoint_use","name":"Read","input":{}}]}}"#;
    const CHECKPOINT_RESULT: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"checkpoint_use","content":"01234567890123456789"}]}}"#;

    #[tokio::test]
    async fn deadline_and_unterminated_result_preserve_tool_attribution() {
        use std::io::Write as _;

        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");
        let padding = "{}\n".repeat(CLAUDE_BUDGET_CHECK_LINES - 1);
        fs::write(
            &file,
            format!("{CHECKPOINT_ASSISTANT}\n{padding}{CHECKPOINT_RESULT}"),
        )
        .unwrap();

        let first = ingest_claude_from_home_at(&db_path, home.path(), Some(Duration::ZERO)).await;
        assert_eq!(first.turns_inserted, 1);
        assert_eq!(first.coverage[0].state, CoverageState::Partial);
        for _ in 0..2 {
            ingest_claude_from_home_at(&db_path, home.path(), None).await;
            assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 0)]);
        }

        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"\n")
            .unwrap();
        for _ in 0..2 {
            ingest_claude_from_home_at(&db_path, home.path(), None).await;
            assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 5)]);
        }
    }

    #[tokio::test]
    async fn stale_batch_cannot_replay_deltas_or_regress_the_cursor() {
        let db = TempDir::new().unwrap();
        let db_path = db.path().join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let first = ClaudeBatchStore::open(&db_path).await.unwrap();
        let second = ClaudeBatchStore::open(&db_path).await.unwrap();
        let path = "fixture.jsonl";
        let (turn, _) = parse_line(CHECKPOINT_ASSISTANT, "repo", "fixture").unwrap();
        assert!(gdb.insert_turn(&turn).await);
        let cursor = (10, 20);
        gdb.set_parse_offset(path, cursor.0, cursor.1).await;

        let file = |complete_offset| PendingFile {
            path_str: path.to_string(),
            previous_cursor: Some(cursor),
            complete_offset,
            mtime: cursor.1,
            turns: Vec::new(),
            tool_result_deltas: HashMap::from([(turn.message_id.clone(), 5)]),
            issuing_turns: HashMap::new(),
        };
        let committed = first.commit_batch(&[file(40)]).await.unwrap();
        assert!(!committed.stale);
        let stale = second.commit_batch(&[file(30)]).await.unwrap();
        assert!(stale.stale);
        assert_eq!(gdb.get_parse_offset(path).await, Some((40, cursor.1)));
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 5)]);
    }

    #[tokio::test]
    async fn invalid_cursor_load_marks_coverage_partial_without_replay() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");
        fs::write(
            &file,
            format!("{CHECKPOINT_ASSISTANT}\n{CHECKPOINT_RESULT}\n"),
        )
        .unwrap();
        let first = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(first.turns_inserted, 1);
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 5)]);

        let raw = libsql::Builder::new_local(&db_path).build().await.unwrap();
        let connection = raw.connect().unwrap();
        let changed = connection
            .execute(
                "UPDATE parse_offsets SET byte_offset = 'invalid' WHERE file_path = ?1",
                libsql::params![file.to_str().unwrap()],
            )
            .await
            .unwrap();
        assert_eq!(changed, 1, "corrupt the persisted cursor for the fixture");
        let retry = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(retry.coverage[0].state, CoverageState::Partial);
        assert_eq!(retry.turns_inserted, 0);
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 5)]);
    }

    #[tokio::test]
    async fn a_batched_scan_does_not_replay_a_rewound_transcript() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");
        let path = file.to_str().unwrap();
        let prefix = format!("{CHECKPOINT_ASSISTANT}\n{CHECKPOINT_RESULT}\n");
        fs::write(&file, format!("{prefix}{{}}\n")).unwrap();
        ingest_claude_from_home_at(&db_path, home.path(), None).await;
        let original_cursor = gdb.get_parse_offset(path).await.unwrap();
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 5)]);

        fs::write(&file, prefix).unwrap();
        let stats = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(stats.coverage[0].state, CoverageState::Partial);
        assert_eq!(gdb.get_parse_offset(path).await, Some(original_cursor));
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 5)]);
    }

    #[tokio::test]
    async fn full_ingest_preserves_pending_tool_uses_between_stop_calls() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join("custom-global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");
        let path = file.to_str().unwrap();

        let initial = format!("{CHECKPOINT_ASSISTANT}\n");
        fs::write(&file, &initial).unwrap();
        let stop =
            ingest_claude_from_home_at(&db_path, home.path(), Some(CLAUDE_HOOK_STOP_BUDGET)).await;
        assert_eq!(stop.turns_inserted, 1);

        let advanced = format!("{initial}{{}}\n");
        fs::write(&file, &advanced).unwrap();
        let full = ingest_from_home(&gdb, home.path()).await;
        assert_eq!(full.coverage[0].state, CoverageState::Complete);
        assert_eq!(
            gdb.get_parse_offset(path).await.unwrap().0,
            advanced.len() as u64
        );

        fs::write(&file, format!("{advanced}{CHECKPOINT_RESULT}\n")).unwrap();
        let stop =
            ingest_claude_from_home_at(&db_path, home.path(), Some(CLAUDE_HOOK_STOP_BUDGET)).await;
        assert_eq!(stop.coverage[0].state, CoverageState::Complete);
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_owned(), 5)]);

        ingest_claude_from_home(&gdb, home.path()).await;
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_owned(), 5)]);
    }

    #[tokio::test]
    async fn pending_tool_uses_do_not_follow_an_independently_moved_cursor() {
        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join("global.db");
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let dir = home.path().join(".claude").join("projects").join("repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");
        let path = file.to_str().unwrap();
        let initial = format!("{CHECKPOINT_ASSISTANT}\n");
        fs::write(&file, &initial).unwrap();
        ingest_claude_from_home_at(&db_path, home.path(), None).await;
        let (_, mtime) = gdb.get_parse_offset(path).await.unwrap();

        let prefix = format!("{initial}{{}}\n");
        gdb.set_parse_offset(path, prefix.len() as u64, mtime).await;
        let replacement = format!("{prefix}{CHECKPOINT_RESULT}\n");
        fs::write(&file, &replacement).unwrap();
        let stats = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(stats.coverage[0].state, CoverageState::Complete);
        assert_eq!(
            gdb.get_parse_offset(path).await.unwrap().0,
            replacement.len() as u64
        );
        assert_eq!(gdb.nav_turns_since(0).await, [("Read".to_string(), 0)]);
    }

    #[tokio::test]
    async fn batched_ingest_matches_exact_counts_for_300_sessions_60000_answers() {
        use std::fmt::Write as _;

        let home = TempDir::new().unwrap();
        let db = TempDir::new().unwrap();
        let db_path = db.path().join(".tokensave").join("global.db");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let gdb = GlobalDb::open_at(&db_path).await.unwrap();
        let projects_dir = home.path().join(".claude").join("projects");

        for proj in 0..10u64 {
            let pdir = projects_dir.join(format!("proj-{proj:02}"));
            fs::create_dir_all(&pdir).unwrap();
            for sess in 0..30u64 {
                let mut payload = String::with_capacity(200 * 140);
                for answer in 0..200u64 {
                    let id = (proj * 30 + sess) * 200 + answer;
                    let _ = writeln!(
                        payload,
                        r#"{{"type":"assistant","timestamp":"2026-04-14T10:00:00Z","message":{{"id":"msg_{id}","model":"claude-sonnet-4","usage":{{"input_tokens":10,"output_tokens":5}},"content":[]}}}}"#
                    );
                }
                fs::write(pdir.join(format!("sess-{sess:02}.jsonl")), payload).unwrap();
            }
        }

        let first = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(first.turns_inserted, 60_000);
        assert_eq!(first.coverage[0].state, CoverageState::Complete);
        assert_eq!(first.coverage[0].sessions, 300);
        assert_eq!(gdb.total_tokens_since(0).await, Some(900_000));

        let second = ingest_claude_from_home_at(&db_path, home.path(), None).await;
        assert_eq!(second.turns_inserted, 0);
        assert_eq!(second.coverage[0].state, CoverageState::Complete);
        assert_eq!(gdb.total_tokens_since(0).await, Some(900_000));
    }
}
