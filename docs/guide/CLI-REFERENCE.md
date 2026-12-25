# CLI Reference

Every `tokensave` command at a glance.

Use `tokensave --debug <command>` to emit structured diagnostics on stderr.
Use `--log-level off|error|warn|info|debug|trace` to select a level or
`TOKENSAVE_LOG` to pass a level to an agent-launched process. Set `log_level`
to the same values in `.tokensave/config.json` for a persistent project default.
CLI flags override the environment, which overrides the project setting. See
[Debug diagnostics](TROUBLESHOOTING.md#debug-diagnostics) for capture examples.

`tokensave --version --verbose` adds the source commit, build profile, target
and compiler. A build from a Git checkout reports the checked-out commit; a
crates.io install (`cargo install tokensave`) reports the release commit that
Cargo recorded in the published package, with a `-dirty` suffix if the
package was made from uncommitted changes. When neither is available, as in a
source archive without that record, the commit is `unknown`.

Use `tokensave tool --help` or `tokensave help tool` for the tool subcommand's
help, and `tokensave tool <name> --help` for a specific tool's parameters.
Place global diagnostics flags before the tool name.
Pass the context task as a positional argument, for example
`tokensave tool context "Find the parser tests"`. The `--task` and `--query`
flags also accept the task text.

```bash
tokensave --version                # Print the installed version
tokensave --version --verbose      # Include build metadata
tokensave init [path]              # Initialize a new project (full index); without a path, the git root
                                   # (a no-op inside an existing project)
tokensave init --cpu-usage low     # Initialize with a fixed CPU profile (skip the benchmark)
tokensave config benchmark         # Run or reuse the machine-level hardware benchmark
tokensave config benchmark --show  # Show the saved benchmark and settings (never measures)
tokensave config benchmark --force # Measure this machine again
tokensave config benchmark --reset # Delete the saved benchmark
tokensave tune [path] [--dry-run]  # Re-benchmark, save globally, update a pinned cpu_usage
tokensave sync [path]              # Incremental sync; without a path, auto_init may initialize a new repo
tokensave sync --force [path]      # Force a full re-index
tokensave sync --doctor [path]     # Sync and list added/modified/removed files
tokensave verify [path]            # Read-only index integrity and source-stat checks
tokensave verify [path] --deep --json # Full SQLite checks and bounded source hashing
tokensave integrity-check <db> [--full]  # Bounded read-only SQLite file check of one database
tokensave integrity-check <db> --status  # Show the last saved integrity result
tokensave status [path]            # Show statistics + cost summary
tokensave status [path] --json     # Show statistics (JSON output)
tokensave status --details         # Include node-kind breakdown
tokensave cost [range]             # Token cost summary (default: 7d)
tokensave cost --by-agent          # Cost grouped by supported agent
tokensave cost --by-model          # Cost grouped by model
tokensave cost --by-task           # Cost grouped by task category
tokensave cost --export json|csv   # Export cost data
tokensave explore [--project PATH] [--branch NAME] [QUERY] [--json]  # Browse an existing index
tokensave discover [--since RANGE] [--json]  # Navigation turns a tokensave query could have served (default: 30d)
tokensave gain [--all] [--range R] [--json]   # Tokens saved by MCP calls (default: this project, 30d)
tokensave gain --history           # Tokens saved per day
tokensave gain --by-tool           # Calls and tokens saved per tool
tokensave query <search> [path]    # Search symbols
tokensave grep [--graph=none] COMMAND...   # Run grep, rg or git grep and add index facts to each hit
tokensave files [--filter dir] [--pattern glob] [--json]   # List indexed files
tokensave affected <files...> [--stdin] [--depth N]        # Find affected test files
tokensave install [--agent NAME]   # Configure agent integration
tokensave reinstall                # Refresh settings for all installed agents
tokensave uninstall [--agent NAME] [--local] [--keep-git-hooks] [--dry-run] [--verbose | --quiet]
tokensave purge [--dry-run] [--yes] [--local | --project PATH | --all-projects] [--include-history]   # Uninstall, then delete tokensave's settings, caches and indexes
tokensave wipe --all               # Preview tracked projects and the global database before wiping
tokensave serve [--idle-timeout-secs N] [--watch]   # Start MCP server (N: exit after N idle seconds; --watch: opt-in filesystem watcher)
tokensave servers [--json]         # List running servers and the index each one holds
tokensave dashboard [--json]       # Open the unified dashboard at Overview
tokensave tui [overview|monitor|status|doctor|servers|gain|cost|list|branch]  # Open the Ratatui app or choose a view
tokensave tui status [PATH] [[--branch NAME] --json]  # Inspect an existing index
tokensave tui doctor [--json]            # Inspect installation health
tokensave tui servers [--json]           # Inspect local MCP server processes and indexes
tokensave tui gain [--project PATH | --all] [--range RANGE] [--json]  # Explore recorded savings
tokensave tui cost [--range RANGE] [--json]  # Explore local session costs and usage
tokensave tui discover [--since RANGE] [--json]  # Browse missed navigation opportunities
tokensave tui vuln-reachability [PATH] [--online] [--json]  # Browse advisory reachability, offline by default
tokensave tui explore [--project PATH] [--branch NAME] [QUERY] [--json]  # Browse symbols and relationships in an existing index
tokensave tui install [--local] [--json]  # Review and change agent integrations
tokensave tui quality-diff [--base BRANCH] [--target BRANCH] [--json]  # Compare code quality at two indexed branches
tokensave tui bench [--path PATH] [--queries FILE] [--max-nodes N] [--json]  # Run and compare the retrieval benchmark
tokensave tui list [--json]             # Browse registered projects and tracked branch indexes
tokensave tui branch list [--path PATH] [--json]  # Inspect tracked branch indexes for one project
tokensave monitor                  # Live dashboard for activity across projects
tokensave monitor --json [--project NAME] [--limit N] [--range today|7d|30d|lifetime]
tokensave memory [--clean]         # Per-instance RSS report for all tokensave processes
tokensave upgrade [--source auto|github|crates] [--dry-run] [--standalone] # Upgrade in place or show installer guidance; release candidates need upgrade_prerelease or an interactive yes
tokensave channel [stable|beta]    # Show or switch update channel
tokensave doctor [--agent NAME] [--read-only]  # Check installation health
tokensave doctor --agent antigravity --live-mcp  # Also run a live stdio MCP handshake check
tokensave clean                               # Select stale registrations for the current repository
tokensave clean --global --dry-run            # Preview stale registrations across repositories
tokensave clean --global --project PATH       # Limit cleanup to one registered path
tokensave clean --global --yes                # Remove eligible registrations without prompting
tokensave doctor --caveman [--session-id ID]  # Also check Caveman compatibility; JSON report on stdout
tokensave githooks [on|off] [--local]  # Manage git hooks (--local: this repo only, no core.hooksPath)
tokensave branch add|list|remove|removeall|gc|set-default   # Multi-branch management
tokensave current-counter          # Show per-project token counter
tokensave reset-counter            # Reset per-project token counter
tokensave disable-upload-counter   # Opt out of worldwide counter uploads
tokensave enable-upload-counter    # Re-enable worldwide counter uploads
# TOKENSAVE_TELEMETRY=off or DO_NOT_TRACK=1 turns the counter off for one environment
tokensave state list               # List relocated project state and the project of each
tokensave state prune [--dry-run]  # Delete relocated state whose project directory is gone
tokensave okf validate <dir> [--json] [--strict] [--verbose]  # Check an OKF bundle (v0.3; earlier versions with fallbacks)
tokensave okf export --output <dir> [--project P]  # Export the code index as an OKF bundle (no sync)
tokensave okf import <dir> [--name N] [--replace] [--strict] [--json] [--project P]  # Import a bundle for tokensave_knowledge
tokensave okf list [--json] [--project P]          # List imported bundles
tokensave okf remove <name> [--project P]          # Remove an imported bundle
tokensave scip-compare --index <file.scip> [--rebase-root] [--project P]  # Experimental, read-only
```

`tokensave gain` from a subdirectory reports savings for its initialized project. Use `--all` for savings across projects. `tokensave cost --export` accepts `csv` or `json` and exits with an error for other values. With the default `tui` feature, `tokensave monitor` opens the same dashboard as `tokensave tui monitor`. Builds without that feature use the ANSI dashboard for `tokensave monitor`. `tokensave monitor --json` returns one snapshot in any build. See [the monitor guide](TOKEN-TRACKING.md#live-monitor) for keyboard controls and JSON fields.

`tokensave dashboard`, `tokensave tui`, and `tokensave tui overview` open the
same Overview screen. It shows the local project inventory and how many index
files are on disk for this build's channel. Use the arrow keys and `Enter` to
open Monitor, Projects, Savings, Costs, Health, or Status. Press `R` to reload
the inventory and `0` to return to the dashboard from any view. View filters
and selections are retained within the session.

`tokensave dashboard --json` returns the Overview data in any build: the
`projects`, `indexes`, and `indexes_on_disk` counts, and `destinations` with
each view's `name`, `description`, and finite `command`. The counts come from
the same inventory as `tokensave tui list --json`.

Run `tokensave tui monitor` to open Usage → Monitor or
`tokensave tui status [PATH]` to open Overview → Status directly. Press
`1` for Overview, `2` for Projects, `3` for Usage, `5` for System, `[` or `]`
to switch views within a section, `Ctrl+P` to choose a view, and `?` for
keyboard help. Interactive views require a terminal and a build with the
default `tui` feature enabled.

Status shows the project directory, checkout and index branches, index totals,
last sync, and distributions by language and node kind. Use `Tab` to switch
distributions, the arrow keys to scroll, and `R` to reload. It opens the existing
index read-only. SQLite may create WAL coordination files beside the database.
If the index directory is read-only and those files are absent, Status can fail
to open the index. The commit count uses Git commit timestamps since the last index
update and does not check uncommitted changes. A fallback index or active sync
is shown explicitly.

For scripts and agents, use `tokensave tui status [PATH] --json`. It returns
the graph statistics and distributions plus `project_root`, `checkout_branch`,
`index_branch`, `branch_warning`, `index_sync_in_progress`, and
`commits_since_index_update`. Branch and commit values may be null when
unavailable. Add `--branch NAME` to read that tracked branch's index, as
selecting it in Projects → List does. The checkout stays unchanged, and an
untracked branch is an error. The snapshot works without a terminal or the `tui` feature, and a
missing index returns an error on stderr.

Run `tokensave tui doctor` to open System → Doctor. Use the arrow keys to select
a diagnostic group, `Enter` to open and scroll its findings, `Esc` to go back,
and `R` to rerun the checks. The findings include suggested commands when
available. Doctor uses the same checks as `tokensave doctor --read-only`.
Database maintenance, live MCP handshakes, and network probes are outside this
view's scope.

`tokensave tui doctor --json` returns one report in any build. The report
includes issue and warning counts and diagnostic sections whose checks have
`status` and `message` fields. A completed report exits successfully even when
the checks find issues. If the checks cannot complete, the command prints no
report and exits with an error.

Run `tokensave tui servers` to open System → Servers. Use the arrow keys to
select a local MCP server and `Enter` to inspect its PID, version, project, open
index and start time. Press `Esc` to return to the list and `R` to refresh.
The inventory checks process identity through the local registry. It does not
probe server responsiveness. `tokensave tui servers --json` returns the same
finite report as `tokensave servers --json` in any build. The view and its
snapshot leave stale registry entries in place, and `tokensave servers` prunes
them.

Run `tokensave tui memory` to open System → Memory. The view samples resident
memory for processes in the local telemetry table every two seconds while
active. Use the arrow keys to select a PID, `Enter` to inspect its latest
recorded RSS and peak phase, `Esc` to go back, and `R` to sample immediately.
Use `tokensave tui memory --json` for one read-only snapshot in any build.
[Memory diagnostics and JSON fields](TOKEN-TRACKING.md#memory-diagnostics)

Run `tokensave tui clean` to open Settings → Clean in the current repository.
Pass `--project PATH` for one registered path or `--global` for all stale
registrations. Use the arrow keys to browse, Space to mark paths, Enter to
review the complete list, and `Y` to confirm. Escape cancels the confirmation.
Use `--dry-run` to make the view preview-only. Cleanup removes registry rows
whose state directory is missing.

`tokensave tui clean --global --json` returns the eligible registration paths
in `eligible`, with `project` set to null for global scope. The same snapshot
works with project scope and without the `tui` feature. To remove an explicit
subset, repeat the scope and pass `--select PATH` for each path from the
preview, with `--yes`. The finite result reports `removed` and `skipped`.
Eligibility is checked again before removal. If the registry rejects a
removal, the result also has `failed` and `error`, and the command exits with
an error. Request a new preview to see what remains.

Run `tokensave tui install` to open Settings → Install. It lists every
supported agent, whether it was detected, and whether TokenSave is set up for
it. The view starts in the global scope. Pass `--local` or press `G` to work
on the current directory's project configuration instead.

Nothing is marked at first. Space marks an install, reinstall, or removal, and
`D` shows the files that the integration manages. Enter opens a review of
every marked change with its scope and known paths. Only `Y` applies it, once
every action and the backup warning have been on the screen. When the review has
notes, you must first read to its end. Any key other than Up/Down cancels. If a
listed file of a marked agent, the target of a link or a note changed after the
review, nothing is applied. For OMP, only the profiles shown in the review are
checked, because reading the active one would start OMP.
Installing can save the previous content of a file as `FILE.bak` and replaces an
older backup.

Each change runs `tokensave install` or `tokensave uninstall` for that agent
with its default tool permissions, and reports its own result and messages. A
failure does not stop the remaining agents. Git hooks are not changed. If a
command takes longer than two minutes, the view leaves it running and does not
start the remaining changes. Some agents share a file in a project. In a shared
registration such as `.mcp.json`, a change can remove or replace the TokenSave
content of the other agents, and the review names them. In a shared `AGENTS.md`,
each agent keeps its own rules block. An install and a removal that share a file
cannot be applied together.

`tokensave tui install [--local] --json` prints a read-only inventory that
also works without Ratatui. Each entry in `agents` has `id`, `name`,
`detected`, `installed`, `state`, `supports_local`, `files`, `notes`, and
`install_notes` (what an install changes besides `files`).
`state` is `installed`, `partial`, `unknown`, `not_installed`, or
`unsupported`. A file's `has_tokensave_content` is null when `notes` explains
why it could not be determined, and for files with the label `written by an
install only`, which a removal does not change.

Run `tokensave tui verify [PATH]` to open System → Verify. Use Enter to inspect
a finding and its suggested action, Escape to return, and `R` to rerun.
Escape also cancels a running check.
Press `D` or pass `--deep` for full SQLite integrity and source hash checks.
The view reports incomplete checks and the number of findings beyond the
display limit. Verification is read-only.

`tokensave tui verify [PATH] --json` returns the same finite report as
`tokensave verify [PATH] --json` in any build, with the same `--deep` option.
Exit codes are 0 for no findings, 1 for findings, and 2 for incomplete checks.

Run `tokensave tui tool [--project PATH] [--all]` to open Settings → Tools.
The catalog uses the project's MCP toolset and disabled areas. Pass `--all`
to include enabled deferred areas. Use `/` to filter, Enter to open a tool
or edit a field, Delete to unset an optional field, and F5 to run or review.
Enter string values directly and use JSON for other field types. A tool with
possible write effects runs only after you confirm the request with `Y`. Its
arguments are checked first, and the confirmation shows them as parsed JSON.
Invocation requires an existing project index.

`tokensave tui tool --json` returns the catalog. Add `--name TOOL` for one
tool's schema or `--name TOOL --args '{}'` to run a tool. Pass `--yes` for
an invocation that may write. Both modes use `--project` for graph selection.
The JSON route returns the structured MCP tool result and works in a
headless build.

Run `tokensave tui profile report` to open System → Profile Report. Use Tab
to switch between cumulative time, slow calls, and bottlenecks. Press Enter
to inspect a series or its evidence, `E` to switch engines when available, and
`R` to reload. The report reads recorded profiling buckets and labels
percentiles as histogram bounds and flags tails with low sample counts.

Pass `--local`, `--since WINDOW` (default `24h`), `--engine ENGINE`, or one
of `--mcp`, `--database`, and `--indexing` to set the report scope.
`tokensave tui profile report --json` returns the existing report's
`engines`, `window`, and `min_reliable_samples` fields plus `scope` and
`bottlenecks`. The finite mode works in headless builds.

Run `tokensave tui explore [--project PATH] [--branch NAME] [QUERY]` to open
Intelligence → Explore. `tokensave explore` accepts the same options. Explore
opens an existing read-only index. It uses the project and branch last
selected in Projects or Branches when you open it from the shell.

Press `/` to edit the search query and Enter to submit it. Tab cycles through
Results, Callers, Callees, Impact, and Dead code. Use Up/Down to select a row,
Enter to open details or follow a relationship, and Esc or Backspace to go
back. Press `D` in any list to read the details and the selected row in full.
Press `R` to reload. When a sync changes the index while the view is open,
Explore repeats the search, says so and returns to the open list. If the symbol
of a relationship list no longer exists, it returns to Results. While a sync
runs, a warning says that rows may be incomplete.

The details show indexed complexity, edge provenance, and unresolved call sites
that name the symbol as a candidate. Source previews require matching indexed
content. Dead code lists only non-public functions and methods, without
trait implementations. They are candidates because the graph cannot observe
all dynamic uses.

Pass `--json QUERY` for a finite report that also works without Ratatui. It
contains the served index context, up to 50 search matches, and the top
match's details, direct callers, direct callees, and incoming impact up to
two hops. Relationship lists show up to 50 rows each and indicate row
truncation. The limits apply to the rows shown, so a query for a symbol with
very many relationships can still take longer.

Run `tokensave tui quality-diff [--base BRANCH] [--target BRANCH]` to open
Intelligence → Quality Diff. It compares two tracked branch indexes at their
Git tips without syncing them. Without `--base`, choose the base and then the
target from the tracked branches. The target defaults to `HEAD`.

The header shows both commits, whether the comparison is complete, and the
number of findings per status. `F` changes the status filter, which hides
unchanged findings at first. `/` searches files, symbols, and codes. Enter
shows a finding's values and explanation, `L` the limitations and thresholds,
and `B` returns to the branch choice. A comparison keeps running while another
view is open. Escape or selecting another project cancels it.

`tokensave tui quality-diff --base BRANCH --json` prints the same report as
`tokensave quality-diff --json`, with the same thresholds, `--fail-on`,
`--allow-stale`, and exit codes.
[Branch quality regressions](MULTI-BRANCH.md#branch-quality-regressions)

Run `tokensave tui bench [--path PATH] [--queries FILE] [--max-nodes N]` to
open Intelligence → Bench. It shows the project, query set, and settings, and
starts only when you press Enter or `S`. Completed queries appear as they
finish. The run continues while another view is open. Escape cancels it after
the current query and keeps the finished rows, marked as partial. Selecting
another project cancels the run and clears the results of the session. After
selecting another branch, the results stay, marked `(not selected)`. Press `R`
to load the new branch and clear the results, then Enter to run, or select the
earlier branch again to continue.

`S` runs the same queries again and compares them with the previous complete
run of the session. Runs are not saved. Rows marked `!` have a caveat in their
details: the baseline was raised to the context size, or referenced files
could not be read. The savings are estimates from file sizes. This benchmark
is a retrieval proxy, not an end-to-end evaluation, and does not measure
correctness.

`tokensave tui bench --json` runs once and prints the same report as
`tokensave bench --json`. It needs an existing index, which it opens
read-only. Without `--path`, it also finds the project from a subdirectory.

Run `tokensave tui discover` to open Intelligence → Discover. Browse recorded
Claude Code navigation turns and the TokenSave queries that could have served
them. Tab switches between opportunities and Bash exclusions. Use Up/Down to
select a row, Enter to inspect it, and Esc to return. Press `T` to cycle time
windows and `R` to reload. Use `--since today|7d|30d|month|all` to set the
initial window (default `30d`). Today and the calendar month use UTC.

`tokensave tui discover --json` returns the same report fields as
`tokensave discover --json` and works without Ratatui. Both Discover TUI routes
use previously recorded turns. Run `tokensave discover` to import new local
sessions. The report shows how many replaceable turns have recorded tool-result
sizes and estimates recoverable input tokens from those measured turns.

Run `tokensave tui vuln-reachability [PATH]` to open Intelligence →
Vulnerabilities for an indexed project. The view is offline by default and
combines cached OSV advisory snapshots with indexed imports and calls. Pass
`--online` to query OSV on the first load only. Inside the view, press `O` and
confirm with `Y` to send declared dependency package names and versions to OSV
(any other key cancels; `Y` needs a terminal large enough to show the whole
disclosure), `R` to reload cached data offline, `F` to cycle
verdict filters, `/` to filter by advisory or package, Enter to inspect a
finding, and Esc to cancel a check, leave details, or clear filters. The view
states that `unknown` is not safe and `not reachable` reflects static evidence
only, and distinguishes unavailable advisory data from a snapshot with no
matching advisories. When an OSV refresh fails, it says that the advisories come
from older cached data. A lookup from the view is cached only in the index of
the checked-out branch. If that branch borrows another index, or the project has
no branch tracking, the view shows the result and notes that it was not cached.

`tokensave tui vuln-reachability [PATH] [--online] --json` outputs the same JSON
report as `tokensave vuln-reachability` and works without Ratatui. See
[Dependency advisory reachability](#dependency-advisory-reachability).

Run `tokensave tui gain` to open Usage → Gain. Use `T` to cycle date ranges,
`P` to switch between the selected project and all projects, `Tab` to switch
tables, and `R` to reload. The same filters work with the finite
`tokensave tui gain --json` snapshot. A ledger that cannot be read is an error,
not a report of zero savings. [Savings ledger and Gain options](TOKEN-TRACKING.md#savings-ledger)

Run `tokensave tui cost` to open Usage → Cost. Use `T` to cycle UTC time ranges
(`today`, `7d`, `30d`, `lifetime`), `Tab` to switch between model, agent, and
task breakdowns, `/` to filter the focused table, and `R` to reload. Use
`tokensave tui cost [--range RANGE] --json` (`all` aliases `lifetime`) for a
finite snapshot in any build. [Cost observability and Cost TUI options](TOKEN-TRACKING.md#cost-observability)

Run `tokensave tui list` to browse registered projects and the current indexed
project. The list shows tracked branches and whether their index files are on disk
for this build's channel. Use `/` to search paths and branch names, the arrow keys
to select an index, `Enter` to open it in Status, and `R` to reload. Selecting an
index leaves the Git checkout untouched. Press `2` to return to the list with
the current search and selection.

`tokensave tui list --json` returns one array of rows with `path`, `branch`
(null for projects without tracked branches), and `index_present` in any build.

Run `tokensave tui branch list` to open Projects → Branches for the current
project, or pass `--path` to choose another project. From Projects → List,
press `B` to browse the selected project's branches. `*` marks the checkout
and `+` marks the default branch. The view shows database file sizes and
recorded sync ages. Use the arrow keys to select a branch, `Enter` to inspect
its index in Status, and `R` to reload. A sync in progress is reported for the
project. Switching views leaves Git and the indexes untouched.

`tokensave tui branch list --json` returns a snapshot in any build with the
project root, checkout and default branches, project sync state, and tracked
branches. A branch's `index_bytes` covers its database file. Null means the
size could not be read. `last_sync_unix_seconds` is the recorded UTC timestamp
or null when unavailable. Unreadable branch metadata is an error in the view
and the snapshot, not an empty branch list.

`tokensave wipe --all` uses the displayed global database to look up tracked
projects. After you confirm with `go!`, it wipes those project indexes and
removes that database and its SQLite sidecar files. TokenSave resolves the
home directory from `HOME`, then `USERPROFILE`, then the platform default.

Verbose version output includes the build commit, Cargo build profile, target
triple and Rust compiler version. Values unavailable at build time are shown as
`unknown`; source archives without Git metadata may not contain a commit. This
command does not open or initialize a project database.

See [Open Knowledge Format](OKF.md) for the `okf` commands, their findings, the export layout and imported knowledge.

`scip-compare` is an experimental, read-only prototype. It appears in CLI help and is disabled by default. Set
`"enable_scip": true` in the project’s `.tokensave/config.json` to enable
comparison. A missing setting or `false` disables it. The command reads a
[SCIP](https://github.com/sourcegraph/scip) index from an external indexer,
such as `rust-analyzer scip` or `scip-typescript`, and prints a JSON report that classifies
the graph's edges as confirmed, contradicted or unverifiable. It also lists
the references the graph lacks, as a dry-run import plan. It never writes the
index. It refuses to run while a sync of the same project is in progress,
and holds the sync lock while it runs. An index whose `project_root` names
another directory needs `--rebase-root`. Each document is checked against the
current sources, including a hash comparison when the SCIP index contains
document text. Stale, unindexed or malformed documents are skipped and
counted. See the
[SCIP evaluation](https://github.com/tokensave-dev/tokensave-cli/blob/main/docs/scip/README.md)
for the format mapping, limits, and write-enabled fixture experiment.

## Dependency advisory reachability

Run these commands from an indexed project, or pass its directory as a positional argument.

```bash
tokensave vuln-reachability --online
tokensave vuln-reachability
```

The first command checks [OSV](https://osv.dev/) and caches the result in the
project database for 24 hours. The second uses the current version inventory
and matching cached data, if available, and reports its age. Only package
ecosystems, names and versions are submitted. OSV receives no project paths
or source code.

The report covers declared Cargo, npm, Python and Go dependencies. It uses
versions from supported lockfiles where available. Go declarations and
manifest-only versions are approximate. npm and Python lockfile matches are
also approximate because they are matched by package name across the workspace. Unresolved versions and local or
overridden dependencies contribute to the unresolved count.

- `reachable` includes a direct indexed call from a project symbol to an affected dependency symbol.
- `imported_not_called` means the index contains a matching import with no matching call.
- `not_reachable` means the index contains no matching import for the supplied symbols.
- `unknown` covers missing symbol metadata or insufficient call evidence.

Results describe the local index and the symbol metadata supplied with each
advisory. Dynamic calls and Go receiver methods can require manual review.
Run `tokensave sync` before checking recently edited code.

## Index facts on search output

`tokensave grep COMMAND...` runs a `grep`, `rg` or `git grep` command and adds what the index knows to each hit. The search command runs unchanged: the flags, the regular expression dialect, the result set and the exit code are its own. The command reads the index directly and needs no MCP server.

```console
$ tokensave grep git grep -n add_one
src/lib.rs:4:pub fn add_one(value: i32) -> i32 {<TAB>#ts [defines add_one (function), 4-6]
src/lib.rs:14:        self.total = add_one(self.total);<TAB>#ts [in Counter::bump, 13-15] [calls add_one, src/lib.rs:4-6]
src/lib.rs:19:    counter.total = add_one(-1);<TAB>#ts [in reset, 18-20] [calls add_one, src/lib.rs:4]
```

Each `path:line:` hit keeps its bytes. The facts follow one tab character (`<TAB>` above) and the marker `#ts`. Each fact is in square brackets. The facts follow the conventions of the text results of `tokensave_search`: a line span is `a-b`, and a kind is in parentheses after the name.

| Fact | Meaning |
|---|---|
| `[in X, a-b]` | The innermost symbol that contains the line, and its lines. |
| `[defines X (kind), a-b]` | A symbol starts on the line. The kind is the name that the index uses, for example `function` or `enum_variant`. |
| `[calls X, file:a-b]` | A call on the line, and the definition that the index resolved it to. The first hit on a definition gives its lines. A later hit gives its first line: `[calls X, file:a]`. |
| `[ambiguous name, n candidates: A, B, C]` | A call that the index could not resolve to one definition. |
| `[uses X, file:a-b]`, `[type_of X, file:a-b]` and other edge kinds | A reference that is not a call. The first word is the kind of the edge in the index. The location follows the same rule as for a call. |
| `[stale]` | The file changed after it was indexed: its modification time is later, or its size is different. A stale file gets no other fact, and a definition in a stale file is named with no location. |

A line with no fact is printed as the search command printed it. This applies to comments outside each symbol and to file types that the index does not parse.

What the command changes, and what it does not:

- `-n` is added when the search command has no line-number flag, because the facts need line numbers.
- Output that has no `path:line:` hits is not changed: `-l`, `-c`, `-q`, `--files`, `--json`, `--heading`, NUL-separated output, colored output (`--color=always`) and context lines.
- `--graph=none` runs the search command as written, with no facts and no added `-n`.
- The exit code is the exit code of the search command. A command that is not `grep`, `rg` or `git grep` is refused with exit code 2.
- The index is opened read-only. The command starts no sync and no migration. When the project has no index, the search command runs as written. When the project has an index that the command cannot read, for example one that needs a migration, the search command also runs as written, and one line on standard error gives the reason: `tokensave grep: no index facts: ...`.

Limits:

- The search command gives no match positions. A hit gets a `calls` fact or a fact of a different edge kind only for a name that the search pattern contains as a whole word, and at most three of them. A search for `add_one` reports the call to `add_one` on a hit line and not the other calls on that line. A pattern such as `add_\w+` names no symbol, so its hits get only `in` or `defines`.
- A filter after the command sees the facts: in `tokensave grep rg -n Name | grep -v Test`, the filter also drops a hit whose facts contain `Test`.
- On a branch that has no index of its own, the facts come from the index that the MCP server uses for that branch. Each file is checked against its index entry, so a file that differs is `stale`.
- A line longer than 1 MiB is copied with no facts.

Run `tokensave sync` to bring a stale file up to date.

## Settings for automatic initialization

| Setting | Where | Effect |
|---|---|---|
| `auto_init` | `~/.tokensave/config.toml` | `true` (default): a git repository with no index is initialized by a pathless `sync` (the `post-commit` and `post-merge` hooks) or by `serve`. `false`: run `tokensave init` yourself. |
| `TOKENSAVE_AUTO_INIT` | environment | Overrides `auto_init` for one run. `0`, `false`, `no`, `off` or empty turn it off; any other value turns it on. |

See [Automatic initialization](INDEXING.md#automatic-initialization) for the guards that apply.

## Settings for tool approvals

| Setting | Where | Effect |
|---|---|---|
| `manage_permissions` | `~/.tokensave/config.toml` | `true` (default) adds read-only approvals where supported. Use `--approve-write-tool NAME` for exact write-tool grants or `--reset-tool-approvals` to restore prompts. `false` preserves user-managed approvals. |
| `TOKENSAVE_MANAGE_PERMISSIONS` | environment | Overrides `manage_permissions` for one run. `0`, `false`, `no`, `off` or empty turn it off; any other value turns it on. |

See [Tool approvals](AGENT-INTEGRATIONS.md#tool-approvals) for what each agent gets.

## Settings for Caveman cooperation

| Setting | Where | Effect |
|---|---|---|
| `caveman_compatibility` | `~/.tokensave/config.toml` | `false` (default): the MCP instructions never mention Caveman. `true`: when a Caveman skill is installed for a supported agent, the MCP `initialize` instructions ask the agent to keep tokensave results exact. Read when the MCP server starts a session. |
| `TOKENSAVE_CAVEMAN_COMPATIBILITY` | environment | Overrides `caveman_compatibility` for one run. `0`, `false`, `no`, `off` or empty turn it off; any other value turns it on. |

`tokensave init` reports an installed Caveman skill and, while the setting is off, how to turn it on; it never changes the setting. See [Working alongside Caveman](AGENT-INTEGRATIONS.md#working-alongside-caveman).

## Settings for release candidates

| Setting | Where | Effect |
|---|---|---|
| `upgrade_prerelease` | `~/.tokensave/config.toml` | `false` (default): `tokensave upgrade` installs stable releases and asks before a newer release candidate in interactive runs only. `true`: every `upgrade`, including non-interactive runs, installs the newest release candidate without asking. |
| `TOKENSAVE_UPGRADE_PRERELEASE` | environment | Overrides `upgrade_prerelease` for one run. `0`, `false`, `no`, `off` or empty turn it off; any other value turns it on. |

See [Release candidates](INSTALLATION.md#release-candidates).

## Settings for the listed tools

| Setting | Where | Effect |
|---|---|---|
| `disabled_tool_areas` | `~/.tokensave/config.toml` | Empty (default): no tool area is turned off. A list of area names (`analysis`, `edit`, `git`, `memory`, `navigate`), such as `["memory"]`: the MCP server lists no tool of those areas and `tokensave_more` does not offer them. A call to such a tool does not run and answers that the tool is disabled. Read when the MCP server starts. |

See [MCP tools](MCP-TOOLS.md) for the areas and the toolset setting.

## Settings for the state location

| Setting | Where | Effect |
|---|---|---|
| `state_dir` | `~/.tokensave/config.toml` | Unset (default): each project keeps its state in `.tokensave/` at its root. An absolute path, or one starting with `~`: state lives in `<state_dir>/projects/<name>-<hash>/` and nothing is written inside the repository. Read when a tokensave process starts. |
| `TOKENSAVE_STATE_DIR` | environment | Overrides `state_dir`. Empty selects the default layout. |
| `TOKENSAVE_USER_CONFIG_DIR` | environment | Optional absolute directory for machine configuration files and locks. By default, `config.toml` and `state.toml` live in `.tokensave` under the same home directory as agent setup. TokenSave checks `HOME`, then `USERPROFILE`, then the platform default. |

See [Keeping state outside the repository](INDEXING.md#keeping-state-outside-the-repository) for how existing state is kept and how orphans are reported.

## Settings for the filesystem watcher

| Setting | Where | Effect |
|---|---|---|
| `filesystem_watch_enabled` | `~/.tokensave/config.toml` | `false` (default): `serve` creates no filesystem watcher. `true`: `serve` follows file changes through OS notifications and syncs them. |
| `serve --watch` | command line | Turns the watcher on for one run, whatever `filesystem_watch_enabled` says. |
| `watcher_debounce` | `~/.tokensave/config.toml` | Quiet period before a burst of changes is applied: `"500ms"`, `"2s"` (default), `"1m"`. Clamped to 50 ms – 60 s. Read only when the watcher is on. |

See [Opt-in filesystem watcher](INDEXING.md#opt-in-filesystem-watcher) for scope, bounds and platform limits.

## Settings for periodic integrity checks

| Setting | Where | Effect |
|---|---|---|
| `integrity_interval_secs` | `.tokensave/config.json` | Seconds between read-only database checks run by an idle MCP server. Default `0` (off; checks are opt-in). `86400` checks daily. Restart the server after changing it. |

`tokensave doctor` shows the effective interval and the last result. See
[periodic database integrity checks](../DATABASE-INTEGRITY.md) for scheduling,
outcomes and resource limits.

## Settings for git worktree sharing

| Setting | Where | Effect |
|---|---|---|
| `share_with_worktrees` | `.tokensave/config.json` | `false` (default): linked git worktrees nested inside this checkout do not borrow its index and are treated as uninitialized until they get an index of their own. `true`: linked worktrees with no index of their own may read this checkout's index, with the borrowed-worktree notice on every response (`strict_tree` can still refuse borrowed answers). |

See [Running from subdirectories](INDEXING.md#running-from-subdirectories) for repository and worktree discovery rules.
