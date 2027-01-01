# Token Tracking and Cost

How tokensave measures the tokens it saves, and the commands that report savings, cost, and resource use.

## Per-call metrics

When enabled, the `tokensave_metrics` line reports estimated baseline (`before`) and MCP cost (`after`) for the call. The estimate uses the files associated with the result, caps the baseline according to the type of result, and accounts for request, response, and applicable schema overhead.

**Turning the reporting off.** The metrics line, together with a sentence in the MCP `instructions`, asks the agent to report savings to you — which means the model spends *output* tokens narrating a saving tokensave made on *input* tokens. Output tokens are the more expensive kind, so if your agent mentions tokensave on nearly every turn, that narration can offset the win (#356). Set `report_savings` to `false` in `.tokensave/config.json`, or the `TOKENSAVE_REPORT_SAVINGS` environment variable to override it per-run (any value enables it except `0`, `false`, `no`, `off`, or empty). Both the metrics line and the instruction disappear; `tokensave install` likewise stops writing the reporting rule into agent prompt files. Measurement is untouched either way — every call still lands in the savings ledger, so `tokensave gain`, `tokensave list`, `status` and `monitor` keep reporting exactly as before. The default stays `true`.

## Savings ledger

MCP tool calls write an append-only row to `~/.tokensave/global.db` (`savings_ledger` table): the time, the project, the tool name, and the token counts before and after. Inspect with `tokensave gain`:

```bash
tokensave gain                    # current project, last 30 days
tokensave gain --all              # all projects
tokensave gain --history --range 7d
tokensave gain --by-tool          # calls and tokens saved per tool
tokensave gain --json
```

An agent can read the same report through the `tokensave_gain` MCP tool. See [Project lifecycle](MCP-TOOLS.md#project-lifecycle).

`--by-tool` prints one row per tool name for the selected range and project, most-called first. With `--json` each row is an object with `tool`, `calls` and `saved_tokens`. It reads the same ledger as the other views, so it counts the same calls; it cannot be combined with `--history`. The ledger has no session id, so there is no per-session breakdown.

A row is written for each `tools/call` on the served project that its tool handler answers, including calls with a redundant scalar `graph_root`. These calls write no row: `tokensave_more`; calls that select another graph or federate across graphs; calls a server with no default project answers from the client's roots; calls refused before dispatch (an invalid argument, no default project, a branch-drift or strict-mode refusal); and calls whose handler fails. The write is best-effort: if the global database cannot be opened, the row is skipped. The `tokensave_metrics` line and `report_savings` do not affect it.

A successful call can add to the call count while contributing zero savings. A status call has no source-read baseline. A lookup can also lack usable file attribution, or its estimated baseline can be equal to or smaller than the cost of the MCP call. The totals describe estimated input-token savings and can differ from provider usage or billing. Use `gain --by-tool` to identify which tools recorded calls in the selected scope.

Dollar estimates use the existing pricing module (Sonnet input pricing, refreshed daily via LiteLLM).

`tokensave tui gain` shows daily UTC history and the per-tool breakdown from
the same ledger. The defaults are the current project and the last 30 days.
Use `--project PATH` for another project, `--all` for every project, and
`--range today|7d|30d|month|all` to set the initial window. Today and the
calendar month start at midnight UTC. The 7-day and 30-day windows are rolling.

`tokensave tui gain --json` returns the same report without a terminal or the
`tui` build feature. It includes the selected project and cutoff, totals,
up to 366 recorded UTC days and 256 tools, and counts of any omitted rows.
Totals include every tool in the selected scope and range. The history and
tool breakdown read the live ledger separately, so a call recorded during
collection can appear in only one breakdown. A missing ledger is reported by
`ledger_present: false`. Estimates use recorded calls and the per-call
retrieval baseline. Verified A/B savings and provider billing data are
unavailable from this ledger.

<p align="center">
  <img src="../../src/resources/gain-screenshot.png" alt="tokensave gain history output" width="700">
</p>

## Cost observability

```bash
tokensave cost                     # 7-day cost summary (default)
tokensave cost today               # today only
tokensave cost --by-agent          # breakdown by supported agent
tokensave cost --by-model          # breakdown by Claude model
tokensave cost --by-task           # breakdown by task category (coding, debugging, exploration, ...)
tokensave cost --export json       # JSON export to stdout
tokensave cost --export csv        # CSV export to stdout
```

Parses Claude Code session transcripts (`~/.claude/projects/**/*.jsonl`) and prices each API turn with model pricing, reads Pi sessions (`~/.pi/agent/sessions/**/*.jsonl`) using the cost Pi already reports per message, and ingests Factory Droid session settings in credits. It also reads local GitHub Copilot CLI checkpoints from `~/.copilot/session-state/**/events.jsonl`; those checkpoints provide cumulative AIU, not token counts, a USD price, or turn-level data. In `cost --by-agent`, Copilot's human-readable credits are shown as whole AIU, while JSON and CSV keep the exact nano-AIU value. Copilot's date bucket uses the selected checkpoint timestamp, so a later cumulative checkpoint can move the usage into a later range. Malformed JSONL lines or checkpoint records make Copilot coverage partial; valid non-checkpoint events are ignored. Copilot token fields are currently zero; its USD value is `n/a` in the table, `null` in JSON, and blank in CSV. Usage is stored in `~/.tokensave/global.db` for fast aggregate queries. Available turn-level session data is classified into one of 13 task categories. Pricing is refreshed from [LiteLLM](https://github.com/BerriAI/litellm) every 24 hours and falls back to an embedded table when offline.

Claude Code and Pi resume at the last complete line. If a transcript shrinks
below that position, accounting reads it from the beginning. Claude Code
records a digest of each tool-use ID scoped to the project and session, the
issuing message ID and the result size in the local database. This lets a
later scan match a pending call and count each result once. The first change
to a transcript imported by an older version triggers one pass over its
earlier records. For each message, accounting keeps the larger of the old
total and the total reconstructed from distinct tool results. If older
results are missing, new results may leave the displayed total unchanged
until the reconstructed count exceeds the old total.

Codex local rollouts (`~/.codex/sessions/**/rollout-*.jsonl`) provide cumulative
native token totals. Cached input is billed at the cache-read rate; native output
already includes reasoning, so reasoning is not added a second time. USD is an
API-equivalent estimate, not the Codex subscription bill.

AugmentCode sessions (`~/.augment/sessions/<uuid>.json`) provide cumulative
`subAgentCostUsd`. This is real USD for subagents only, not the full session
cost; main-agent usage is not sourceable, so Augment coverage is always partial.
Augment spend appears in `cost --by-agent`, JSON, the monitor, and status/default
cost summaries when in range, but is not assigned to a model or used to infer
token counts. Cached Augment rows are hidden from status and summaries when the
local session source is absent.

Antigravity sessions (`~/.gemini/antigravity{,-cli,-ide}/brain/<conversation-id>/.system_generated/logs/transcript.jsonl`)
provide per-turn measured `input_tokens`, `output_tokens`, `cache_read_tokens`,
model name, and observed tool calls. TokenSave normalizes both default lazy
`call_mcp_tool` invocations (`ServerName: "tokensave"`) and eager
`mcp_tokensave_*` calls to `mcp__tokensave__<tool>`, classifies shell searches
without storing command text, attributes conversations to their repository or
worktree via a read-only lookup of `conversation_summaries.db`, and deduplicates
turns incrementally by `(conversation_id, step_index)`. Because Antigravity
transcripts do not carry billed USD, models absent from the pricing table report
measured tokens with partial coverage and mark USD pricing unavailable rather
than displaying `$0.00`. See [Antigravity benchmark findings](../ANTIGRAVITY-BENCHMARK.md)
for measured adoption and token-usage comparisons.

Legacy Codex snapshots may contain overcounts. A per-row usage revision allows
validated source replay to correct them once, without guessing missing reasoning
counts or deleting history. Older or inconsistent source checkpoints cannot
replace a newer cached snapshot. Missing logs leave the old estimates intact and
coverage partial; those estimates may be overstated, not a known minimum.

Before the first live repair, back up `~/.tokensave/global.db` and quiesce old
`cost`, `status` and `monitor` writers. Ensure normal launchers select the updated
runtime. Do not resume an older accounting writer or roll back the runtime
against the repaired database: restore a matching database backup as part of any
old-runtime rollback. Unrelated graph-only MCP clients need not be terminated.

The `tokensave status` header includes a cost row showing today's spend, 7-day total, and efficiency ratio (tokens saved / total tokens). The `tokensave monitor` TUI shows a live cost panel alongside the savings feed. At the end of each Claude Code session, the `hook_stop` handler prints a one-line receipt to the terminal; in Pi, the installed extension does the same through its `agent_settled` handler.

Task classification categories: Coding, Debugging, Feature Dev, Refactoring, Testing, Exploration, Planning, Delegation, Git Ops, Build/Deploy, Brainstorming, Conversation, General. Classification is deterministic (pattern matching on tool names and Bash commands), requires no LLM calls, and is adapted from [AgentSeal/codeburn](https://github.com/AgentSeal/codeburn).

`tokensave tui cost` opens Usage → Cost with a machine-wide UTC cost and token
trend chart alongside interactive model, agent/coverage, and task breakdowns.
The default window is `7d` (7 UTC calendar days including today). Use
`--range today|7d|30d|lifetime` (`all` is accepted as an alias for `lifetime`),
or press `T` in the TUI to switch windows, `Tab` to move focus across panels,
`/` to filter the focused table (`Esc` clears an active filter), and `R` to
reload local transcripts.

`tokensave tui cost --json` returns the same machine-readable report without a
terminal or the `tui` build feature. It separates API-equivalent `estimated_cost_usd`
(Claude, Codex, priced Antigravity turns) from provider-reported `reported_cost_usd`
(Pi per-message spend and partial Augment subagent USD), preserves Factory Droid
credits and GitHub Copilot nano-AIU in native units without synthetic `$0.00`
figures, bounds visible rows to 256 models and 64 task categories with omitted
counts, and states `billed_spend_available: false` and `task_scope: "claude_turns"`.
When neither `~/.tokensave/global.db` nor any local session directory exists,
the snapshot reports `ledger_present: false` without creating files under `$HOME`.

## Missed opportunities

```bash
tokensave discover                 # last 30 days (default)
tokensave discover --since today   # today, 7d, 30d, month or all
tokensave discover --json          # machine-readable report
tokensave tui discover             # browse the same report
```

For `cost`, `gain`, and `discover`, `month` starts at midnight UTC on the first day of the current calendar month. `30d` covers the preceding 30 days.

`tokensave discover` reads the same Claude Code turns as `tokensave cost` and lists turns that a tokensave query could have answered more cheaply. A turn counts only when every tool it used is navigation: `Read`, `Grep`, `Glob`, or a Bash code search. Turns that also edit files or run other commands are left out, so the figures are a lower bound. The **Addressable** column is the measured size of those tools' results; **Recoverable** claims half of it.

A Bash command counts as a code search when it is a `grep`, `rg`, `ag` or `git grep` for one symbol in code: a bare identifier, `\bname\b`, a declaration such as `fn name` or `class Name`, or `const`/`let`/`var NAME` in a JavaScript or TypeScript file. It may be followed by read-only filters such as `| head`. tokensave classifies the command when it ingests the turn, using the same rules as the Claude Code search hook, and stores only the verdict, never the command text. Pipelines can count as code searches while running unchanged under the search hook.

Bash searches that do not count are listed under **Bash searches not counted** (`excluded_bash_searches` in JSON), one line per reason:

| Reason | Meaning |
|---|---|
| `explicit_opt_out` | The command set `TOKENSAVE_DISABLE_GREP_HOOK` inline |
| `compound_command` | The search was chained with other commands, or piped into one that does more than filter |
| `unsupported_shell_syntax` | Command substitution, redirects or other syntax the classifier does not model |
| `revision_search` | `git grep` with an argument that may name a revision |
| `pattern_too_long` | The pattern is too long for a symbol lookup |
| `non_symbol_pattern` | A regex or text pattern, not one symbol |
| `declaration_outside_js_ts` | `const`/`let`/`var NAME` searched outside a JavaScript or TypeScript file |
| `non_code_target` | The searched paths, globs or type filter are not indexed code |
| `mixed_with_other_tools` | The search qualified, but the same turn used non-navigation tools |

Bash turns ingested by an earlier version were stored without this classification and are not counted. `find` and `cat` navigation is not classified.

## Live monitor

```bash
tokensave tui monitor
tokensave monitor --json
tokensave monitor --json --project my-repo --limit 10
tokensave monitor --json --range 7d
```

With the default `tui` feature, `tokensave monitor` opens the same Monitor view
as `tokensave tui monitor`. The dashboard shows estimated token savings by
project and tool. Use
`Tab` to switch tables, `↑`/`↓`, `PgUp`/`PgDn`, and `Home`/`End` to move,
`S` to toggle name and token sorting, and `Enter` to show the selected project's
tools. `Esc` returns to all tools. Press `/` to filter the focused table by a
case-insensitive name substring. Press `Enter` to apply the filter, submit an
empty filter to clear it, or press `Esc` to cancel editing. Project shares use
the total observed activity. Narrow tables shorten counts (`1.2M`) and show `-`
for a count that does not fit. Press `?` for help, `Ctrl+R` to clear the live
activity totals for this dashboard session, or `Q` or `Ctrl+C` to quit.

Builds without the `tui` feature use the ANSI monitor for `tokensave monitor`.
It shows grouped project and tool totals and the cost panel. Use the arrow or
page keys to scroll, `Ctrl+R` to reset the totals, and `q` or `Ctrl+C` to quit.

The activity feed starts with retained observations from
`~/.tokensave/monitor.mmap` and accumulates observations while the dashboard is
open. Token deltas estimate savings on observed retrievals. For historical
savings and recorded call totals, use `tokensave gain --by-tool`. The cost
cards show USD estimates for today (UTC) and the rolling seven days, along with
lifetime estimated savings from the ledger. The provider panel shows available
coverage, reported Pi and Augment subagent USD, Droid credits, and Copilot AIU
in their original units. Efficiency is unavailable because the savings and
usage sources cover different windows. Local accounting refreshes in the
background every 30 seconds.

Terminals at least 114 columns wide also chart estimated USD and recorded tokens
over time beside provider coverage. The chart uses the range last chosen in
History, starting with today, and refreshes every 30 seconds. A `.` marks a
bucket without a recorded value and `0` a recorded zero. `last bin partial` means
that the final bucket is still in progress. Cards without a value
say `Loading`, `Unavailable` when accounting could not be read, or `No estimate`
when accounting returned none for that window. In a narrower or very short terminal,
press `H` to see the charts. The provider panel also keeps the full width when
half of it would hide a line.

In the Ratatui Monitor, press `H` for historical charts, `T` to cycle Today, 7 days, 30 days and
lifetime, and `Tab` to switch between provider, model, tool and performance
breakdowns. Press `Esc` to return to live activity. Today uses UTC hours.
The 7- and 30-day views include the current UTC calendar day. Lifetime starts
on the UTC day of the earliest recorded turn or savings entry and uses wider
whole-day buckets when needed to stay within 30 points. The chart labels the
first and last bucket boundaries in UTC. `..<` marks an exclusive end, and an
asterisk marks a final bucket shorter than the selected cadence.

Both interactive monitors require a terminal. The explicit `tokensave tui`
commands require the default `tui` feature.
The `--json` mode works in headless builds and pipelines. It collects local
accounting once and writes a single JSON object to stdout. The optional
`--project` matches the activity feed's exact project display name and scopes
both activity tables. The name is a directory basename, so projects with
identical basenames share a row. Accounting totals remain global. The
`--limit` flag caps each table to 1–256 rows (default 20), sorted by estimated
tokens with names breaking ties. For name substring searches in an agent
workflow, filter the returned `projects` or `tools` rows by `name`.

Pass `--range today|7d|30d|lifetime` to include a `history` object with UTC
bucket boundaries, usage, provider and model rows, recorded tool calls, and
global profiling summaries where available. Model and historical tool detail
use the same `--limit` cap and include counts before truncation. History is
machine-wide. The project name filter continues to scope the live activity
tables. Missing measurements are `null`.
The ledger uses zero USD for unpriced turns. A bucket with only those zero
values has no distinguishable cost measurement and reports `null`.

Historical tokens sum the counts recorded by the importers, including cached
reads and writes. The ledger assigns cumulative observations to their recorded
timestamps. A chart point can include a cumulative snapshot rather than usage
measured during that bucket. Claude, Codex and Antigravity USD is estimated from
model pricing. Pi and Augment USD comes from their local reports. History
labels the machine-wide ledger observations and shows historical coverage as
unmeasured. The live provider panel describes coverage for its own windows. Droid credits and Copilot AIU stay in
their original units in the accounting panel. Claude and Codex cached-input
share is cached read tokens divided by recorded uncached input, cache reads and
cache writes. Request-level cache hit rates are unavailable.

Recorded tool calls count entries in the savings ledger. Estimated tokens saved
sum the positive difference between the recorded before and after counts for
each entry. This is a retrieval estimate, and the ledger lacks a matched
baseline for estimating dollars avoided. Performance rows use the retained
global profiler's graph-traversal, full-index and incremental-sync series.
Rows report their sample counts and omit p95 below the profiler's minimum
sample threshold. Repository-local sessions remain in `tokensave profile
report --local`.

| Snapshot field | Meaning |
| --- | --- |
| `schema_version` | Output schema version, currently `1`. |
| `activity_window`, `activity_status` | `retained_ring` and one of `available`, `partial` (older entries overwritten or collection bounds reached), `empty`, or `missing`. |
| `oldest_event_unix_seconds`, `newest_event_unix_seconds` | Timestamps of retained events, including calls with zero estimated savings, or `null` when unavailable. |
| `project_filter`, `estimated_tokens_saved` | Optional filter and summed estimate for its scope, before truncation. |
| `projects`, `tools` | Rows with `name` and `estimated_tokens_saved`. `project_count` and `tool_count` give the row counts before truncation. |
| `accounting` | `today_utc` and `rolling_7_days` windows with Unix second boundaries, estimated USD, reported provider USD, Droid credits, and Copilot nano-AIU. Also includes source coverage, lifetime estimated savings, top model, and efficiency. Unavailable metrics are `null`, including `accounting` when the ledger cannot be opened. |

## Memory diagnostics

```bash
tokensave memory [--clean]
tokensave tui memory
tokensave tui memory --json
```

A machine-wide memory report for every tokensave process (MCP servers, syncs, index runs), via a shared memory-mapped table at `~/.tokensave/memory.mmap`. Each instance self-samples its RSS best-effort at startup, per MCP tool call, and around the sync/resolution phases, so the report shows current and peak RSS **with the phase that produced the peak** — the data needed to attribute high memory use (see #253). Rows are flagged `alive`, `dead` (an OOM-killed process leaves its peak/phase behind as a forensic record), or `orphan` (still running but reparented to init). `--clean` purges dead slots.

`PEAK PHASE` names the highest *sample*, so it is only as precise as the sampling. Incremental sync records, in order: `sync:extract`, `sync:resolve:load_nodes`, `sync:resolve:build_caches`, `sync:resolve:refs`, `sync:variants`, `sync:done`. A full index records `index:extract`, `index:resolve:build_caches`, `index:resolve:refs`, `index:resolve:done`, `index:insert`, `index:done`.

**Each is recorded after the work it names.** They used to be recorded before it, so every sample reported the previous step's RSS under the next step's label — which attributed 73 MiB to the node load that in fact belonged to loading the unresolved references, a step with no sample at all, and pointed a memory investigation at the wrong subsystem for months (#409). If you add a phase, sample after the work, not before it, and add one for any step large enough to hold the peak.

The System → Memory view and its JSON snapshot use the same local telemetry
table and sample live RSS from the OS for recorded PIDs. A row stays visible
when its live RSS is unavailable, including after the process has exited.
The recorded peak is the highest RSS in the stored samples. The dashboard
shows the age of the last stored sample separately from live RSS. Both entry
points read the telemetry without pruning old entries.

`tokensave tui memory --json` exits after one sample. The report contains
`sampled_at` and an array of up to 64 `processes`, ordered by PID. Each row
includes the PID, recorded parent PID, project, command kind, sample count,
graph node count, last and peak phases, and first and last record times.
Timestamps are Unix seconds. `live_rss_bytes`, `last_recorded_rss_bytes`, and
`peak_recorded_rss_bytes` are bytes or null when unavailable. An absent
telemetry table returns an empty array, and a read error goes to stderr.

## Session and lifetime counters

```bash
tokensave current-counter          # show per-project session counter
tokensave reset-counter            # reset the session counter
tokensave status                   # shows project + global lifetime totals + cost
```

`tokensave status` renders the project index stats, language breakdown, cost row (today / 7d / efficiency), and project + worldwide lifetime totals. This example from the 8.0 preview shows the index of a clean clone of this repository with synthetic usage and savings figures. It was captured offline with savings in only one project, so the all-projects and worldwide totals are absent:

<!-- Captured from 2dd4f0dc (8.0.0-rc.7, features medium,tui) with `tokensave status`, 92x42, isolated home, no network, synthetic ledger, one project. -->
<p align="center">
  <img src="../../src/resources/status-screenshot.png" alt="tokensave status output for a demo index: savings, cost, sync times and files per language" width="640">
</p>

## Worldwide counter

All tokensave users contribute to an anonymous aggregate counter. `tokensave status` shows both your project total and the worldwide total. The upload sends only a single number (e.g. `4823`) with no identifying information. Opt out with `tokensave disable-upload-counter`, or for one environment with `TOKENSAVE_TELEMETRY=off` or `DO_NOT_TRACK=1` (see [Turning telemetry off](PRIVACY.md#turning-telemetry-off)).
