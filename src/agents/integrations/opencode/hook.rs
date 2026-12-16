//! `tokensave hook-opencode-pre-tool-use`: the command the `TokenSave` `OpenCode`
//! plugin (tokensave-plugins `opencode/`) relays native `grep`, `glob` and
//! `bash`/`shell` calls to. An empty `{}` envelope is the plugin's load-time
//! probe and always exits 0.
//!
//! The plugin sends the same `{ tool, args, cwd, session_id }` envelope as the
//! Kilo plugin (Kilo CLI is an `OpenCode` V1 fork), so the decision is
//! delegated unchanged to tokensave-mcp's Kilo evaluator. The only
//! `OpenCode`-specific step is the V2 tool rename `shell` -> `bash`; no
//! classification logic lives here.

use std::io::Read;

use super::constants::{
    HOOK_BLOCK_EXIT_CODE, HOOK_STDIN_LIMIT_BYTES, HOOK_TOOL_KEY, V1_BASH_TOOL, V2_SHELL_TOOL,
};

/// Reads the plugin's event from stdin and returns the exit status: 2 with
/// the reason on stderr blocks the call, 0 lets it through.
pub fn hook_pre_tool_use() -> i32 {
    let mut raw = String::new();
    let read = std::io::stdin()
        .take(HOOK_STDIN_LIMIT_BYTES + 1)
        .read_to_string(&mut raw);
    // An unreadable or oversized event is not the plugin's: fail open.
    if read.is_err() || raw.len() as u64 > HOOK_STDIN_LIMIT_BYTES {
        return 0;
    }
    match evaluate_pre_tool_use(&raw) {
        Some(reason) => {
            eprintln!("{reason}");
            HOOK_BLOCK_EXIT_CODE
        }
        None => 0,
    }
}

/// Decision for one relayed event, using the real process environment.
/// `Some(reason)` blocks; `None` allows, including for malformed input.
pub fn evaluate_pre_tool_use(raw: &str) -> Option<String> {
    let event = normalize_event(raw)?;
    crate::hooks::evaluate_kilo_pre_tool_use(&event)
}

/// Rewrites a V2 `shell` envelope to the `bash` name the shared evaluator
/// reads. Returns `None` for a payload that is not a JSON object.
pub fn normalize_event(raw: &str) -> Option<String> {
    let mut event = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    let object = event.as_object_mut()?;
    if object
        .get(HOOK_TOOL_KEY)
        .and_then(serde_json::Value::as_str)
        == Some(V2_SHELL_TOOL)
    {
        object.insert(
            HOOK_TOOL_KEY.to_string(),
            serde_json::Value::String(V1_BASH_TOOL.to_string()),
        );
    }
    Some(event.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_of(event: &str) -> Option<String> {
        serde_json::from_str::<serde_json::Value>(event)
            .ok()?
            .get(HOOK_TOOL_KEY)?
            .as_str()
            .map(str::to_string)
    }

    #[test]
    fn v2_shell_is_renamed_to_bash() {
        let event = normalize_event(r#"{"tool":"shell","args":{"command":"grep -rn Foo src"}}"#);
        assert_eq!(event.as_deref().and_then(tool_of).as_deref(), Some("bash"));
    }

    #[test]
    fn other_tools_keep_their_name() {
        for tool in ["grep", "glob", "bash", "read"] {
            let raw = format!(r#"{{"tool":"{tool}","args":{{}}}}"#);
            let event = normalize_event(&raw);
            assert_eq!(event.as_deref().and_then(tool_of).as_deref(), Some(tool));
        }
    }

    #[test]
    fn malformed_payloads_fail_open() {
        assert_eq!(normalize_event("not json"), None);
        assert_eq!(normalize_event("[1,2]"), None);
        assert_eq!(evaluate_pre_tool_use("not json"), None);
        // The plugin probes the command with `{}` at load and enables the
        // guard only when it exits 0, so the probe must never block.
        assert_eq!(evaluate_pre_tool_use("{}"), None);
        assert_eq!(
            evaluate_pre_tool_use(r#"{"tool":"read","args":{"path":"a.rs"}}"#),
            None
        );
    }
}
