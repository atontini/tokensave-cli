# TokenSave TUI

An interactive, keyboard-driven terminal user interface for [TokenSave](https://tokensave.dev), built in Rust with [Ratatui](https://ratatui.rs/).

TokenSave TUI aims to provide a unified interface for monitoring, exploring and managing the TokenSave ecosystem directly from the terminal.

## Overview

The TUI complements the existing TokenSave CLI with an interactive experience designed for developers working with AI coding agents, semantic code analysis and local knowledge graphs.

## Planned features

- **Dashboard** — Centralized overview of projects, index health, token savings and system activity.
- **Live monitoring** — Real-time MCP tool calls and agent activity.
- **Token analytics** — Token consumption, savings, costs and efficiency metrics.
- **Project management** — Browse and manage indexed repositories.
- **Code exploration** — Interactive semantic search and knowledge graph navigation.
- **Diagnostics** — Monitor running processes, memory usage and system health.
- **Configuration** — Manage TokenSave settings and agent integrations.
- **Unified navigation** — Tab-based navigation, keyboard shortcuts and consistent visual components.

## Design principles

- **MCP-first** — Reuse shared TokenSave capabilities through the MCP layer.
- **Non-invasive** — Preserve existing CLI commands and automation workflows.
- **Local-first** — Keep processing and project data local wherever possible.
- **Performance-oriented** — Provide a responsive interface with minimal resource overhead.
- **Cross-platform** — Target Linux, macOS and Windows.
- **Consistent design** — Share a unified color palette, typography hierarchy and visual language across the TokenSave ecosystem.

## Usage

The TokenSave CLI loads this crate when built with its default `tui` feature.
Run the interactive dashboard from the CLI.

```sh
tokensave dashboard
tokensave monitor
tokensave tui status
tokensave tui doctor
tokensave tui servers
tokensave tui memory
tokensave tui clean --global
tokensave tui verify
tokensave tui tool
tokensave tui profile report
tokensave tui gain
tokensave tui cost
tokensave tui discover
tokensave tui vuln-reachability
tokensave tui explore
tokensave tui install
tokensave tui quality-diff
tokensave tui bench
tokensave tui list
tokensave tui branch list
```

The dashboard opens at Overview, with a local inventory summary and shortcuts
to the shared views. Use `0` to return to it from another view.

Press `?` for keyboard shortcuts and `q` or `Ctrl+C` to exit. The CLI owns the
activity feed, local accounting, and `tokensave monitor --json` output.
Status reads an existing index and shows its branches, last sync, and language
and node-kind distributions. Use `tokensave tui status --json` for a finite
snapshot.

Doctor groups read-only installation checks and displays suggested commands
alongside the findings. Use `tokensave tui doctor --json` for the same checks in
machine-readable form.

Servers lists live local MCP processes and the project and index each process
holds. Press `R` to refresh or use `tokensave tui servers --json` for the
finite inventory.

Memory refreshes live resident memory for recorded local processes and
preserves the recorded peak and its phase for inspection. Use
`tokensave tui memory --json` for a finite snapshot.

Clean previews stale project registrations. Mark paths with Space and use
Enter to review them before confirming with `Y`. Add `--dry-run` for
preview-only interaction or `--json` for a finite structured preview.

Verify shows the read-only index verification results and suggested actions.
Use `D` for deep verification or `tokensave tui verify --json` for a finite
report.

Tools searches the MCP catalog and builds input fields from each tool's schema.
Press F5 to run a read-only tool or review an invocation that may write. Use
`tokensave tui tool --json` to read the catalog without a terminal.

Profile Report shows cumulative timings, recorded slow counts, latency
percentiles, and bottleneck evidence. Use `tokensave tui profile report --json`
for a finite snapshot.

Gain explores daily UTC history and per-tool breakdowns from the savings ledger,
with project/all-projects and date-range filters. Use `tokensave tui gain --json`
for a finite snapshot.

Cost summarizes machine-wide UTC usage trends and model, agent/coverage, and
task breakdowns from local session transcripts. Use `tokensave tui cost --json`
for a finite snapshot.

Discover ranks recorded navigation turns that a TokenSave query could have served,
with a date-range filter. Use `tokensave tui discover --json` for a finite
snapshot.

Vulnerabilities combines cached OSV advisories with indexed imports and calls.
It stays offline until you ask for an OSV lookup. Use
`tokensave tui vuln-reachability --json` for a finite report.

Explore searches an existing index and browses callers, callees, impact, and
dead-code candidates. Use `tokensave tui explore --json QUERY` for a finite
report.

Install lists the supported agent integrations and shows the files a change
affects before you confirm it. Use `tokensave tui install --json` for a finite
read-only inventory.

Quality Diff compares code quality at two indexed branch tips. Use
`tokensave tui quality-diff --base BRANCH --json` for a finite report.

Bench runs the retrieval benchmark on request and compares runs. Use
`tokensave tui bench --json` for a finite report.

List searches registered project paths and tracked branch indexes. Select an
on-disk index to open it in Status. Use `tokensave tui list --json` for the
finite inventory.

Branches shows the selected project's checkout, default branch, database file
sizes, and recorded sync ages. Press `B` in List to open it for the selected
project, or use `tokensave tui branch list --json` for the finite report.

With TokenSave installed on `PATH`, the `tokensave-tui` executable accepts the
full TokenSave CLI command line. It forwards commands, arguments, and global
flags to `tokensave` and preserves its output and exit status.

```sh
tokensave-tui --help
tokensave-tui status --json
tokensave-tui monitor --json --project example --limit 5
```

## Ecosystem

| Repository | Responsibility |
|---|---|
| [tokensave-cli](https://github.com/tokensave-dev/tokensave-cli) | Command-line interface |
| [tokensave-core](https://github.com/tokensave-dev/tokensave-core) | Semantic code intelligence and graph engine |
| [tokensave-mcp](https://github.com/tokensave-dev/tokensave-mcp) | MCP tools and shared capabilities |
| **tokensave-tui** | Interactive terminal interface |

## Development status

This project is under active design and development. Features, interfaces and architecture may evolve as the TUI is integrated into the TokenSave ecosystem.

## Contributing

Contributions, feedback and feature requests are welcome.

## Links

- [Website](https://tokensave.dev)
- [Documentation](https://docs.tokensave.dev)
- [GitHub organization](https://github.com/tokensave-dev)
