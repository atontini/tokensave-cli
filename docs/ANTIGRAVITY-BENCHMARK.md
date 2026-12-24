# Antigravity Adoption and Session Accounting Benchmark

[Issue #1286](https://github.com/tokensave-dev/tokensave-cli/issues/1286) evaluates real Antigravity workflows using observed tool calls and measured token usage rather than installation status or estimated savings alone.

## Session accounting audit

Antigravity writes per-conversation transcripts to:

- `~/.gemini/antigravity-cli/brain/<conversation-id>/.system_generated/logs/transcript.jsonl` (CLI)
- `~/.gemini/antigravity/brain/<conversation-id>/.system_generated/logs/transcript.jsonl` (App)
- `~/.gemini/antigravity-ide/brain/<conversation-id>/.system_generated/logs/transcript.jsonl` (IDE)

Each `PLANNER_RESPONSE` record provides measured `input_tokens`, `output_tokens`, `cache_read_tokens`, `model`, `created_at`, and `tool_calls`. Workspace attribution (`workspace_uris`) is read strictly read-only (`SQLITE_OPEN_READ_ONLY`) from `<surface>/conversation_summaries.db`.

| Metric / capability | Status | Notes |
| --- | --- | --- |
| Measured input / output / cache-read tokens | Supported | Parsed incrementally per `(conversation_id, step_index)` in `src/accounting/antigravity.rs`. |
| Semantic MCP vs. native search / fallback / error distinction | Supported | Normalizes lazy `call_mcp_tool` (`ServerName: "tokensave"`) and eager `mcp_tokensave_*` to `mcp__tokensave__<tool>`; classifies `run_command` searches without storing raw command text. |
| Repository & worktree attribution | Supported | Reads `workspace_uris` from `conversation_summaries.db` (read-only), preserving distinct worktree paths. |
| Deduplication across re-ingests | Supported | Incremental byte-offset + mtime tracking plus deterministic `antigravity:<conversation_id>:<step_index>` IDs. |
| Billed USD cost | Unsupported | Antigravity transcripts do not report billed USD; unpriced models report measured tokens with `CoverageState::Partial` and explicitly note USD pricing is unavailable. |

## Reproducible benchmark methodology

The benchmark harness in [`scripts/antigravity-bench/bench.py`](../scripts/antigravity-bench/bench.py) compares three matched arms on identical code-navigation tasks from [`scripts/antigravity-bench/tasks.json`](../scripts/antigravity-bench/tasks.json) against the pinned [`scripts/antigravity-bench/fixtures/inventory`](../scripts/antigravity-bench/fixtures/inventory) fixture:

1. **`baseline`**: Unindexed checkout with no `.agents/mcp_config.json`, rules, or hooks.
2. **`tokensave-steering`**: Indexed checkout with `.agents/mcp_config.json` and managed `always_on` rules (`.agents/rules/tokensave.md`), without `hooks.json`.
3. **`tokensave-guardrails`**: Indexed checkout with MCP config, managed rules, and `.agents/hooks.json` (`PreToolUse`).

Trials run in seeded random order (`--seed 1286`), with identical host, Antigravity CLI version, default model, and non-interactive print settings. Raw persisted results ([`scripts/antigravity-bench/results-linux-agy-1.5.25.jsonl`](../scripts/antigravity-bench/results-linux-agy-1.5.25.jsonl)) are strictly redacted: no prompts, file paths, tool arguments, or answer text are written. Telemetry remains disabled.

To reproduce:

```bash
python3 scripts/antigravity-bench/bench.py run \
  --tokensave tokensave \
  --repetitions 2 \
  --seed 1286 \
  --out /tmp/antigravity-bench.jsonl
python3 scripts/antigravity-bench/bench.py report /tmp/antigravity-bench.jsonl
```

## Measured results (Linux x86-64, `agy` 1.5.25, 18 trials)

Environment: Linux x86-64, `agy` 1.5.25, TokenSave `8.0.0-rc.2`, default CLI model, 3 tasks × 2 repetitions × 3 arms = 18 trials. Measured usage comes directly from `agy --output-format stream-json` `result.usage` and is kept strictly separate from estimated output-token sizes (`derived_estimates`).

| Arm | Pass | Semantic MCP (med, min..max) | Schema reads | Native search | Native read | Measured total tokens | Cache read tokens | Wall ms | Billed USD |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `baseline` | 6/6 | 0 (0..0) | 0 (0..0) | 2 (1..2) | 2 (2..3) | 15446 (9847..17384) | 22662 (15347..29890) | 22750 (19872..28260) | Unsupported (`null`) |
| `tokensave-steering` | 6/6 | 6 (4..9) | 4 (4..5) | 0 (0..0) | 0 (0..0) | 14508 (10932..28407) | 50590 (44454..77023) | 35440 (25177..80327) | Unsupported (`null`) |
| `tokensave-guardrails` | 6/6 | 5 (4..10) | 4 (4..5) | 0 (0..0) | 0 (0..0) | 14072 (11354..24065) | 46550 (35822..61832) | 30723 (23977..41279) | Unsupported (`null`) |

## Findings and limitations

1. **High spontaneous adoption under steering**: Across all 12 TokenSave trials (`tokensave-steering` and `tokensave-guardrails`), the model used TokenSave semantic MCP tools exclusively (`4..10` calls/trial) with **0 native searches and 0 native source reads**, achieving 6/6 correctness in every arm.
2. **Lazy MCP schema-discovery overhead dominates on small repositories**: Antigravity CLI lazy-loads MCP tools by default, causing 4–5 `read_file` schema-discovery calls (`~/.gemini/antigravity-cli/mcp/tokensave/*.json`) at session startup. While median uncached `total_tokens` edged down modestly (`15,446` -> `14,508` / `14,072`, with substantial variance `10.9k..28.4k`), median `cache_read_tokens` roughly doubled (`22.7k` -> `50.6k` / `46.6k`) and median wall latency rose (`22.8s` -> `35.4s` / `30.7s`).
3. **No justification for stronger blocking enforcement yet**: Because steering alone produced zero native searches on this workload, stronger hook blocking would not improve adoption and could only increase false-positive friction.
4. **Next measurements before claiming savings**: Repeat this harness on larger multi-file repositories (where reading whole files costs far more than schema discovery) and add an arm configuring `"eager": true` on core TokenSave tools in `mcp_config.json` to test eliminating the 4–5 schema-discovery reads. Windows CLI and Antigravity IDE/App measurements also remain to be captured on those hosts.
