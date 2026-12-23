# Benchmarks

How to measure tokensave's retrieval savings and tool performance.

## Reproducible benchmark (`tokensave bench`)

`tokensave bench` runs a fixed query set through `tokensave_context` and reports retrieval savings vs a full-file baseline (mirrors the CCE methodology):

```bash
tokensave bench                                    # ships with 10 default queries
tokensave bench --queries my-queries.toml --json
tokensave bench --max-nodes 5
```

<p align="center">
  <img src="../../src/resources/bench-screenshot.png" alt="tokensave bench output" width="800">
</p>

**Measured on four pinned open-source repositories** (TokenSave 7.19.1, 6 December 2026, 5 index builds each; full method, per-question results and the script in [`benchmarks/retrieval/` in tokensave-benchmarks](https://github.com/tokensave-dev/tokensave-benchmarks/blob/main/benchmarks/retrieval/README.md)):

| Repository | Without TokenSave | With TokenSave | Mean saving per question |
|---|---:|---:|---:|
| tokensave-cli `v7.19.1` (Rust) | 621,074 | 7,727 | 96.0% |
| FastAPI `0.165.2` (Python) | 835,204 | 9,454 | 98.4% |
| ripgrep `16.0.0` (Rust) | 643,554 | 6,757 | 98.5% |
| Vue core `v3.5.47` (TypeScript) | 295,723 | 8,832 | 96.4% |

Totals over the 10 default questions. "Without" is the full content of every file the context comes from; real agents sometimes read only part of a file, and this measurement does not run an agent or check answers (see the end-to-end benchmark below).

To choose when to run the same benchmark and compare runs interactively, open the [Bench view](CLI-REFERENCE.md) with `tokensave tui bench` (8.0 preview).

The default query set targets patterns present in most application codebases (CLIs, daemons, services). Run it on your own project with `tokensave bench` to see your numbers, or write a tailored query file (`--queries my.toml`) for tighter recall.

## Benchmark suite (`tokensave-benchmarks`)

The Criterion micro-benchmarks against large real-world repositories, the database workload harness, the retrieval, MCP footprint and startup scripts, the token-savior comparison and their recorded results live in a separate repository, [tokensave-dev/tokensave-benchmarks](https://github.com/tokensave-dev/tokensave-benchmarks). It builds against `tokensave-core` and `tokensave-mcp` directly, or drives a `tokensave` binary you point it at, so it can compare releases without changing this repository.

See its [README](https://github.com/tokensave-dev/tokensave-benchmarks/blob/main/README.md) for the commands, and [`historical/INDEX.md`](https://github.com/tokensave-dev/tokensave-benchmarks/blob/main/historical/INDEX.md) for the results recorded before 8.0.0. Those historical results measure the releases named in them, not the current architecture.

## MCP test-matrix probe (`scripts/mcp_probe`)

`scripts/mcp_probe/` is a Python harness that drives `tokensave serve` over stdio against a configurable set of real repos and exercises **every read-only MCP tool with 5 query variants per language**, producing a per-tool / per-repo status table. Same harness serves two purposes:

- **Regression sweep.** New language support, new tool, or a refactor — re-run the matrix and any cell that newly errors, times out, or returns empty results stands out as a 🚩.
- **Perf probe.** Per-call timings are logged in TSV; the same fixed corpus of repos doubles as a coarse cross-version comparison. The current `tokensave_inheritance_depth` cycle bug was found by this harness when a single tool on polkadot-sdk timed out at >60 s.

**Layout** — `probe.py` is the driver (id-matched JSON-RPC so a slow tool can't poison subsequent calls), `isolated.py` re-runs a single tool with a fresh server per call (escapes server queueing), `build_matrix.py` reads the TSV and emits markdown, `tools/<lang>.py` modules contribute per-language query sets (Rust shipped; add Python/Go/… by dropping a new module), `repos.toml` lists target repos (override via `$TOKENSAVE_PROBE_REPOS`).

**Quick run:**

```bash
cargo build --release --bin tokensave
python3 scripts/mcp_probe/probe.py
python3 scripts/mcp_probe/build_matrix.py > matrix.md
```

Output cells are `✓ 5/5` (clean), `🐛 e/N` (errors), `⏱ N/N` (timeouts), `∅ E/N` (empty), `🐢 ok/slow` (>10 s calls). Any cell carrying an error or timeout earns a 🚩 in the rightmost column. Per-call detail with the first 100 chars of each error lands in the TSV log for follow-up.

Different from the Criterion benchmarks in `tokensave-benchmarks`, which measure per-iteration latency for a focused tool set on pinned refs, `mcp_probe` exercises every tool with a broader query set on whatever repos you point it at, optimising for breadth of coverage rather than measurement precision.

## End-to-end agent workflow benchmark (`scripts/agent-bench`)

`tokensave bench`, the `tokensave-benchmarks` suite and `mcp_probe` measure TokenSave on its own. `scripts/agent-bench/` measures what TokenSave changes in a real agent task (#948): the same Claude Code agent and model run a fixed task suite with no TokenSave, with the TokenSave MCP server, and with the server plus the rules `tokensave install` writes. Each answer is checked independently (expected identifiers, a test command, unchanged files), so a faster run that gets the answer wrong does not count as a win.

Per trial it records correctness, wall time split into model wait and tool wait, model calls, tool calls, tokens and the agent's cost estimate, repeated retrieval calls, and TokenSave response size. TokenSave-internal MCP and database time comes from the [opt-in profiler](../PROFILING.md). By default the results hold metrics only: no prompts, answers, arguments, paths or source.

```bash
cargo build --release --bin tokensave
python3 scripts/agent-bench/agent_bench.py prepare --work /private/bench --tokensave target/release/tokensave
python3 scripts/agent-bench/agent_bench.py run --work /private/bench --tokensave target/release/tokensave --model <model-id> --repetitions 3 --warmup
python3 scripts/agent-bench/agent_bench.py report --work /private/bench --out report.md
```

`run` makes paid model calls; `--budget` caps each trial. See [`scripts/agent-bench/README.md`](../../scripts/agent-bench/README.md) for the arms, tasks, metrics and limitations, and [the agent workflow benchmark report](../AGENT-WORKFLOW-BENCHMARK.md) for results.
