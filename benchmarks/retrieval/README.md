# Retrieval benchmark: context per question, without vs with TokenSave

How much code an agent has to read to get the context for an everyday question about a codebase.

- **Without TokenSave:** the agent finds the files the answer comes from and reads them in full.
- **With TokenSave:** the agent asks the code graph (`tokensave_context`), which returns the relevant symbols and their code.

`tokensave bench` measures both for each question of the shipped default query set ([`../queries/default.toml`](../queries/default.toml)): the baseline is the full content of every file referenced by the returned context. Token counts are TokenSave's own estimate (characters ÷ 4). Published on [tokensave.dev/benchmarks](https://tokensave.dev/benchmarks/).

## Results, 6 December 2026

TokenSave 7.19.1 release binary (`tokensave-v7.19.1-x86_64-linux.tar.gz`, SHA-256 `e3b8343c…80f2ab`), Linux x86-64, 8 CPUs, `cpu_usage=balanced`, at most 20 symbols per answer. Each repository was indexed from scratch 5 times; totals over the 10 questions:

| Repository | Language | Tag | Without TokenSave | With TokenSave | Mean saving per question | Initial index (median) |
|---|---|---|---:|---:|---:|---:|
| [tokensave-cli](https://github.com/tokensave-dev/tokensave-cli) | Rust | `v7.19.1` | 621,074 | 7,727 | 96.0% | 15.2 s |
| [FastAPI](https://github.com/fastapi/fastapi) | Python | `0.165.2` | 835,204 | 9,454 | 98.4% | 22.0 s |
| [ripgrep](https://github.com/BurntSushi/ripgrep) | Rust | `16.0.0` | 643,554 | 6,757 | 98.5% | 2.0 s |
| [Vue core](https://github.com/vuejs/core) | TypeScript | `v3.5.47` | 295,723 | 8,832 | 96.4% | 4.2 s |
| **All four** | | | **2,395,555** | **32,770** | | |

All 5 index builds gave identical results (the range is zero), and so did 5 earlier builds with `cpu_usage=performance`. Per-question numbers, commits and the binary checksum: [`results-2026-12-06/`](results-2026-12-06/) (`summary.json` has the medians and ranges).

**Variance seen once.** One extra build, made in a separate isolated home while the machine was heavily loaded, gave different per-question results for two repositories: tokensave-cli 96.0% → 97.1% mean saving (two questions matched other files) and Vue core 96.4% → 96.3%. On a fixed index the query is deterministic, so the difference comes from the index build; the cause is not confirmed. The script pins `cpu_usage` so runs are comparable; report the range over several builds rather than a single run.

## What this shows, and what it does not

- It measures how much code has to be **read** to assemble the context. Real agents sometimes read only part of a file, so the real difference is smaller.
- It does **not** run an agent or check that the answer is correct. The end-to-end comparison is the agent workflow benchmark ([`docs/AGENT-WORKFLOW-BENCHMARK.md`](../../docs/AGENT-WORKFLOW-BENCHMARK.md)).
- Indexing is a one-off cost per project; the index is then updated incrementally.

## Reproduce

```sh
RUNS=5 benchmarks/retrieval/run.sh /path/to/tokensave /tmp/retrieval-work /tmp/retrieval-results
python3 benchmarks/retrieval/summarize.py /tmp/retrieval-results
```

The script clones each repository at its pinned tag (shallow) and, `RUNS` times, deletes the index, runs `tokensave init` and `tokensave bench --json`, with an isolated `HOME`, `cpu_usage` pinned to `balanced`, telemetry and update checks off. It writes `<repo>-run<N>.json` and `run-info.txt`; `summarize.py` writes `summary.json` and prints the table above. It refuses a non-empty output directory. Needs `git`, `bc` and network access for the clones. On your own project, `tokensave init` followed by `tokensave bench` gives the same measurement.
