# TokenSave cli — architecture guidance

Read with [AGENTS.md](AGENTS.md). All rules below remain mandatory within their scope.

## Architecture

The code intelligence engine lives in [tokensave-core](https://github.com/tokensave-dev/tokensave-core).
The CLI uses an exact crates.io version and re-exports the engine at existing
paths such as `tokensave::db`. Put new features, bug fixes, engine logic and
their regression tests in core by default. Change core first and update the
CLI dependency or integration as needed. This repository owns the CLI, MCP
transport, agent integrations, hooks, accounting, upgrades, telemetry and
packaging. Cross-repository changes need core tests and any corresponding CLI
integration tests. See [the integration guide](docs/TOKENSAVE-CORE.md).

- `src/main.rs` is the CLI + MCP entry point; `src/lib.rs` is the crate root (module declarations + lint config); `tokensave-core/src/tokensave/mod.rs` is the `TokenSave` facade that orchestrates indexing/querying/syncing.
- `tokensave-core/src/extraction/` — one extractor per language, registered behind feature flags (`lite` always compiled; `medium`; `full` default; `lang-*` flags).
- `tokensave-core/src/db/` — SQLite persistence: connection, sequential migrations (`PRAGMA user_version`), query methods.
- `tokensave-core/src/resolution/` — cross-file reference resolution (resolver, touched-set tracking, variants).
- `tokensave-core/src/graph/` — higher-level algorithms: traversal, queries, SCC/cycles, imports, health.
- `tokensave-core/src/context/` — AI-ready context assembly (builder, formatter, ranking, read modes).
- `tokensave-mcp` ([tokensave-dev/tokensave-mcp](https://github.com/tokensave-dev/tokensave-mcp), sibling checkout `../tokensave-mcp`) — the crate shared with the agent plugins in `tokensave-plugins`: the MCP server (`src/mcp/`), agent hook decisions (`src/hooks.rs`), the cross-project registry (`src/global_db.rs`) and the vulnerability report (`src/vulnerability/`). The CLI re-exports them under their old paths (`tokensave::mcp`, …). Network access and CLI-only features (telemetry, release checks, online OSV lookups, the monitor feed, Caveman detection) go through `host_services::HostServices`, implemented by `src/host_services.rs` and installed by `main`; without it the shared layer is offline. Versioned independently and pinned exactly; it must be on crates.io before the CLI is published. To develop both together, point the dependency at the sibling checkout with a local `[patch]`. Session receipts for the `Stop` hooks stay in `src/accounting/receipt.rs`.
- `tokensave-mcp/src/mcp/` — stdio JSON-RPC server, tool definitions, handlers, transport. `mcp/roots.rs`: with no default project, a call without `graph_root` sends `roots/list` to the client during the call and answers from the project containing its roots (for MCP proxies; never cached, never sent outside a call).
- `src/agents/` — agent integrations (Claude, Codex, Cursor, etc.) and git hooks.
- `tokensave-core/src/okf/` — Open Knowledge Format v0.3 (#858, #1060; earlier versions read with the §12.1 fallbacks): bounded bundle reader, conformance validator, shared consumer rules (`consumer.rs`: version read modes, bundle metadata, lifecycle, attestation; `trust.rs`: trust tiers, freshness), read-only index export, and import into project state (`okf/<name>/`, no schema change) searched by the `tokensave_knowledge` MCP tool (`tokensave okf validate|export|import|list|remove`); official sample bundles per OKF version in `tests/fixtures/okf/official/v0.2/` and `v0.3/`, a reconstructed Graphify bundle in `tests/fixtures/okf/graphify/`; see `docs/guide/OKF.md`.
- `src/purge/` — `tokensave purge` (#1055): plan-first, ownership-checked deletion of tokensave-owned global and project state (only entries named in `purge/constants.rs`; links never followed), and `provenance.rs`, which detects the installer of the running executable for the binary-removal reminder and `--version --verbose`. The CLI side is `src/purge_command.rs`; integration cleanup is shared with `uninstall` through `agents::uninstall_agents`.
- `src/caveman.rs` — opt-in, read-only Caveman discovery and the extra MCP `initialize` paragraph (#797); see `docs/CAVEMAN-COMPATIBILITY.md`.
- `tokensave-core/src/grep_annotate/` — `tokensave grep` (#688): argument classification for `grep`, `rg` and `git grep`, hit parsing, and read-only index lookups that add `#ts` facts to each `path:line:` hit; the runner is `src/grep_command.rs`. It is dispatched before startup maintenance, runs the named search binary unchanged, and must not sync, migrate or write. Focused checks: `cargo test --test integration grep_annotate_test::` and `cargo test --lib grep_annotate`; see `docs/guide/CLI-REFERENCE.md`.
- `tokensave-core/src/sync.rs` — incremental sync (content hashing, stale/new/removed detection).
- `src/bench.rs` — `tokensave bench` harness.
- `build.rs` generates the ANSI logo and records build metadata; its named values are in `build/constants.rs`. The vendored grammars (WGSL, ActionScript, GDScript) moved to `tokensave-core`, whose `build.rs` compiles them when their (forwarded) language feature is enabled.

