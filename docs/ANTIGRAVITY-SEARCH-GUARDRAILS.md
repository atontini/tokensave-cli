# Antigravity Search Guardrails and Steering Validation

[Issue #1285](https://github.com/tokensave-dev/tokensave-cli/issues/1285) validates TokenSave-first steering and search guardrails across Antigravity CLI, App, and IDE surfaces.

## Supported interception surfaces

| Surface | Search route | Mechanism | Status |
| --- | --- | --- | --- |
| Antigravity CLI (`agy`), App, IDE | Shell searches via `run_command` (`rg`, `grep`, `git grep`, `find`) | `PreToolUse` hook (`tokensave hook-pre-tool-use-antigravity`) matching `run_command\|grep_search\|find_by_name` | Supported and validated |
| Antigravity App, IDE | Native `grep_search` and `find_by_name` tools | `PreToolUse` hook (`tokensave hook-pre-tool-use-antigravity`) in `tokensave-mcp` normalizing `Query`/`SearchPath`/`Includes` and `Pattern`/`Extensions`/`SearchDirectory` | Supported in `tokensave-mcp` + `hooks.json` matcher |
| Antigravity CLI, App, IDE | Model tool selection | Managed `always_on` rules at `~/.gemini/config/rules/tokensave.md` and `.agents/rules/tokensave.md` | Supported and validated |

## Guardrail safety and fallback rules

- **Legitimate regex and literal searches**: Multi-word literal phrases, regex metacharacters, non-code targets (docs, configs), and revision searches (`git grep ... HEAD~1`) are allowed without interference.
- **Unindexed repositories**: When `cwd` has no `.tokensave/` index, all search routes pass through immediately.
- **Explicit opt-outs and disabled hooks**: `TOKENSAVE_DISABLE_GREP_HOOK=1` (process or inline), `"enabled": false` on the `tokensave` hook entry in `hooks.json`, and explicit user requests in `lastUserInput` (e.g., *"run rg ..."*, *"use grep_search ..."*) allow native search.
- **Conversation-scoped fallback and recovery**: Antigravity's `conversationId` scopes `SearchFallback` one-shot grants when a TokenSave search fails or returns empty results, allowing the agent to recover with a native search without retry loops and re-engaging steering afterwards.

## Unsupported interception surfaces (recorded, no fragile workarounds)

The following Antigravity UI/interactive surfaces do not emit `PreToolUse` hook events and are intentionally **not** intercepted via process wrappers, shell aliases, or binary shims:

- Antigravity CLI interactive `/codesearch` (`/cs`, `/search`) TUI panel.
- Antigravity IDE editor Find-in-Files (`Ctrl+Shift+F` / `Cmd+Shift+F`) and Quick Open UI.
- Opaque shell scripts or user-defined aliases invoked inside `run_command` that hide underlying search invocations.

## Rule alignment with exposed MCP tools

Antigravity lazy-loads MCP servers by default, exposing `call_mcp_tool` (`ServerName: "tokensave"`, `ToolName: "tokensave_<tool>"`) rather than individual tool declarations unless `"eager": true` is configured in `mcp_config.json`. The managed Antigravity rules file explicitly documents both invocation modes, and automated tests verify that every `tokensave_*` tool name referenced in the rules exists in the active MCP tool catalog.
