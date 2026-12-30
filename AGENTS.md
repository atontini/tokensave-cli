# AGENTS.md

This file provides guidance to the agent when working with code in this repository.

## Task-specific guidance

Before planning or editing, read the files that match the task. For work
that spans multiple rows, read every applicable file. Before editing agent
guidance, inspect all the topic files. All files are local to this checkout.

- [Issue label policy](#organization-wide-github-issue-label-colors) for creating or labeling issues.
- [Documentation](docs/agent-guidance/documentation.md) for Documentation, README, wiki, diagrams, or beta announcements.
- [Engineering](docs/agent-guidance/engineering.md) for Rust design or review, configuration, SQL, database compatibility, or safety.
- [Development](docs/agent-guidance/development.md) for Implementation, local setup, architecture, testing, or diagnosing runtime and CI behavior.
- [Features](docs/agent-guidance/features.md) for Graphify export, periodic integrity checks, or SCIP comparison.
- [Github](docs/agent-guidance/github.md) for Issue, pull request, merge status, or handoff work.
- [Releases](docs/agent-guidance/releases.md) for Versioning, publishing, changelogs, or announcements.

## Assistant-specific entry points

`AGENTS.md` is the entry point for agent guidance. Assistants that do not read
it by default load it through thin pointer files: `CLAUDE.md` (Claude Code,
via `@AGENTS.md`), `GEMINI.md` (Gemini CLI), `.github/copilot-instructions.md`
(GitHub Copilot) and `.cursor/rules/agents.mdc` (Cursor). Keep those files as
pointers only: put guidance in this file or the applicable topic file. Keep the
same pointer files on `main` and `beta`.

## Fork-specific branch workflow

- Create new work branches in the user's fork rather than in the upstream
  repository. This rule applies to every fork. Use a work branch instead of
  working directly on `main`, unless the user explicitly requests a direct
  commit.
- Push every modification to the user's fork, never to a branch in a
  `tokensave-dev` repository. This includes new work, follow-up commits and
  fixes to an existing pull request whose branch lives in `tokensave-dev`:
  push the fix to a branch in the fork and open a pull request from there (or
  a pull request against the original branch), instead of pushing to the
  `tokensave-dev` branch. The only exception is an explicit request for a
  direct upstream push, described below.
- When the user explicitly requests a direct upstream push, push the intended
  commit to the requested branch in `tokensave-dev/tokensave`. Use a
  fast-forward push and skip the fork and pull request workflow.
- Name branches `<type>/<short-description>`, using the same Conventional
  Commits types as commit messages (for example `feat/dart-annotations`,
  `fix/utf16-sync`, `refactor/resolver-lookup`, `ci/release-workflow`). Keep
  the description descriptive, lowercase, and hyphenated, and do not include
  the number of any issue or pull request associated with the work. Refer to
  issues and pull requests in commit messages and PR descriptions instead.
- Write commit messages and PR titles using
  [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`,
  `fix:`, `docs:`, `ci:`, `refactor:`, `test:`, `chore:`, with an optional
  scope such as `fix(db):`), as described in
  [CONTRIBUTING.md](CONTRIBUTING.md#commit-messages).

## Plugin work and repository scope

- Do not create plugin-specific issues or pull requests in this repository, or
  implement, package, publish, or maintain standalone agent plugins here.
- Keep plugin-specific work in its designated repository. If the destination
  is unknown or inaccessible, ask the maintainer instead of opening an issue,
  pull request, or implementation branch here.
- Keep core TokenSave agent integrations, MCP support, shared hooks, and CLI
  compatibility work here when they are part of the core application. Split
  mixed tasks at the repository boundary.
- Do not disclose non-public repository names, URLs, or internal tracking
  references in public issues, pull requests, comments, commits, or documentation.

## Engine work belongs in tokensave-core

The code intelligence engine moves to
[tokensave-core](https://github.com/tokensave-dev/tokensave-core), which this
CLI consumes as an exact crates.io dependency (#1312, PR #1318). Implement new
features, bug fixes and regression tests for engine elements in
tokensave-core, not in this repository. Engine elements are:

- language extraction, extractors, tree-sitter grammars and vendored grammars;
- cross-file reference resolution;
- the database layer: connection, schema, migrations, channel compatibility,
  WAL guard and query methods;
- graph algorithms and queries, context assembly and ranking;
- indexing, incremental sync, watch scoping and state-directory resolution;
- grep annotation lookups and the Open Knowledge Format engine;
- the `TokenSave` facade and the engine API and host contract.

Rules:

- Do not add, copy or patch engine logic here, even as a temporary
  workaround. Fix it in tokensave-core and consume the fix through a new core
  release. Use core's public API from this repository.
- This repository owns the CLI commands, agent integrations, git hooks,
  accounting, upgrades, telemetry, packaging and releases. The MCP server
  moves to tokensave-mcp (see below). Engine changes that these need start
  in tokensave-core.
- For a change that crosses the boundary, land the core change with its
  tests first, publish the core crate, then update the exact version and
  lockfile here with the CLI integration tests. Open one pull request per
  repository and link them to each other.
- Track an issue that covers both repositories in this repository only. The
  tokensave-cli issue is the single source of truth for the change's scope,
  status, linked pull requests and summaries. Do not open a duplicate issue in
  tokensave-core; reference this one from the core pull request as
  `Refs tokensave-dev/tokensave-cli#N`. tokensave-core's `AGENTS.md` carries
  the same rule.
- Follow the fork workflow in both repositories. When it is unclear which
  repository a change belongs to, ask the maintainer before implementing it.

### Work on tokensave-core from its own checkout

When a task moves to tokensave-core and TokenSave is installed, move the
agent session to a local tokensave-core checkout before exploring or editing
engine code, so TokenSave keeps serving the graph of the code being changed.
The MCP server, hooks and freshness checks of a session started here cover
this repository only, so engine code read from here comes from a stale or
missing index.

- Start or switch the session in the tokensave-core checkout (for example, a
  new agent session opened in that directory, or the agent's own worktree or
  project-switching feature). Clone the contributor's fork of tokensave-core
  if no checkout exists.
- If the checkout has no index yet, initialize it with `tokensave init` there
  before relying on TokenSave tools.
- If the session cannot move, pass the checkout's absolute path as
  `graph_root` to the TokenSave tools instead, and say that the index of the
  other project is not kept fresh by this session's hooks.
- Return to this repository for the CLI side of a change that crosses the
  boundary. tokensave-core's `AGENTS.md` carries the reverse rule.

## MCP and shared host work belongs in tokensave-mcp

The MCP server and the host layer shared with the agent plugins move to
[tokensave-mcp](https://github.com/tokensave-dev/tokensave-mcp), which this
CLI consumes as an exact crates.io dependency, as it does tokensave-core. The
native agent plugins in `tokensave-plugins` consume the same crate.
Implement new features, bug fixes and regression tests for these elements in
tokensave-mcp, not in this repository:

- the MCP server: stdio transport, protocol handling, tool definitions and
  handlers, `roots/list` project selection, the opt-in filesystem watcher and
  other server-side session behavior;
- agent hook decisions: search guidance, the native-search fallback and its
  grants, and the per-agent hook responses;
- the cross-project registry and savings ledger (`~/.tokensave/global.db`);
- the dependency vulnerability reachability report;
- the `HostServices` contract through which that layer reaches the network
  or CLI-only features.

Rules:

- The layering is one-way: tokensave-core, then tokensave-mcp, then this
  CLI. Engine logic needed by the MCP layer still belongs in tokensave-core
  (see above). Do not add, copy or patch MCP or hook logic here, even as a
  temporary workaround: fix it in tokensave-mcp and consume the fix through
  a new release. Use tokensave-mcp's public API from this repository.
- This repository keeps the `serve` command and its configuration, the
  installation of agent integrations and their rules, permissions and hook
  registration, git hooks, session receipts, and the `HostServices`
  implementation: telemetry, release checks, online OSV lookups, the
  `tokensave monitor` feed and Caveman detection. tokensave-mcp must stay
  usable without that implementation: with no host services installed, it
  makes no network access.
- tokensave-mcp must not depend on this crate or assume that the CLI is its
  only host. Expose what a host needs through its public API or the
  `HostServices` contract and implement the host side here.
- For a change that crosses the boundary, land the tokensave-mcp change with
  its tests first, publish the crate, then update the exact version and
  lockfile here with the CLI integration tests. A change that also needs the
  engine lands in tokensave-core first. Open one pull request per repository
  and link them to each other. To develop the repositories together, point
  the dependency at a sibling checkout with a `[patch.crates-io]`, committed
  only temporarily in an unmerged pull request.
- Track an issue that covers more than one repository in this repository
  only, as for tokensave-core. Reference it from the tokensave-mcp pull
  request as `Refs tokensave-dev/tokensave-cli#N` and do not open a duplicate
  issue there. tokensave-mcp's `AGENTS.md` carries the same rule.
- Follow the fork workflow in every repository involved. When it is unclear
  whether a change belongs here, in tokensave-mcp or in tokensave-core, ask
  the maintainer before implementing it.

### Work on tokensave-mcp from its own checkout

Apply the [tokensave-core checkout rules](#work-on-tokensave-core-from-its-own-checkout)
to tokensave-mcp: move the agent session to a local tokensave-mcp checkout
(the contributor's fork) before exploring or editing MCP or hook code,
initialize its index with `tokensave init` if needed, or pass the checkout's
absolute path as `graph_root` and say that its index is not kept fresh by this
session's hooks. Return to this repository for the CLI side of the change.
tokensave-mcp's `AGENTS.md` carries the reverse rule.

## Ratatui work belongs in tokensave-tui

- Follow the [TUI roadmap](https://github.com/tokensave-dev/tokensave-cli/issues/1444)
  and the acceptance criteria for the specific view. Put Ratatui rendering,
  terminal lifecycle, navigation, input and reusable widgets in the independent
  `tokensave-tui` library crate in this workspace.
- Keep the `tokensave` executable responsible for command dispatch and host
  adapters. Keep workspace dependencies one-way from the CLI to the TUI.
  Evaluate shared capabilities in MCP first and reuse typed core/MCP reports
  and CLI host services. Keep terminal dependencies out of core and MCP.
- Preserve the default-enabled optional `tui` feature, existing command
  defaults and machine-readable outputs. Explicit TUI requests need a usable
  terminal. Maintain finite structured report modes in headless builds.
- Use the shared shell and semantic theme. Provide responsive layouts,
  discoverable keys, visible focus and monochrome/ASCII equivalents for
  essential information. Keep view state during navigation and identify
  unavailable views explicitly.
- Label estimates, time ranges, coverage and missing data in reports. Use
  synthetic fixtures and sanitized captures. Test key routing, narrow and
  wide rendering, terminal restoration and CLI behavior with and without
  `tui` as applicable to the change.

### Website screenshots

Keep the [Screenshots page](https://tokensave.dev/screenshots/) aligned with
the current Ratatui CLI. When a CLI change adds, removes, or materially changes
a Ratatui view, its invocation, or its key interactions, open and link a companion
pull request in [the website repository](https://github.com/tokensave-dev/tokensave-dev.github.io).
Add, update, or remove the affected gallery entries, including the captures,
accessible descriptions, commands, shortcuts, and documentation links.

Capture the actual interface from an identified CLI revision with reproducible,
sanitized demo data. State the version or preview status and coordinate
publication with the CLI change. Check the gallery's coverage and version labels
when a preview becomes part of a stable release.

## MCP-first command development

Before adding a command or capability, or substantially changing one, you
MUST decide which parts other hosts should be able to use through MCP.
Record the decision in the issue or pull request.

1. Check the shared APIs and existing MCP tools and resources first. A
   report might need only a new view of existing data. For example, share
   the verification result, but keep terminal key bindings in the CLI.
2. Put engine and domain logic in `tokensave-core`. Shared orchestration,
   tools and resources belong in `tokensave-mcp`. Adapters can call shared
   APIs directly. A local command need not start an MCP server. Keep MCP
   independent of the CLI and of individual plugins.
3. For a new MCP tool or resource, document who can invoke or read it,
   what data it can return, what state it can change, and where those limits
   are enforced. Enforce access when the tool is called or the resource is
   read, including when discovery is deferred. Describe the user choices
   required and keep privileged operations under the user's control.
   Consider a resource for data or deferred discovery for a specialized
   tool before expanding the default tool list.
4. Keep functionality in a single adapter only when it is specific to that
   host or unsuitable for MCP. Explain why in the issue or pull request.
   Examples include installing an integration, replacing an executable and
   changing a host's local configuration.

Check the existing MCP work before proposing a new interface.
See [project lifecycle](https://github.com/tokensave-dev/tokensave-mcp/issues/40),
[verification](https://github.com/tokensave-dev/tokensave-mcp/issues/41),
[cost reports](https://github.com/tokensave-dev/tokensave-mcp/issues/42),
[branches](https://github.com/tokensave-dev/tokensave-mcp/issues/43),
[resources](https://github.com/tokensave-dev/tokensave-mcp/issues/44),
[knowledge bundles](https://github.com/tokensave-dev/tokensave-mcp/issues/45)
and [SCIP comparison](https://github.com/tokensave-dev/tokensave-mcp/issues/46).

## Keeping agent guidance current

Treat `AGENTS.md` on the original repository's `main` branch
(`tokensave-dev/tokensave`) as the baseline for shared repository guidance.
Before changing this file or preparing a branch for merge, compare it with the
latest upstream `main` version and incorporate missing shared instructions.
Preserve branch-specific instructions and intentional differences; do not
blindly replace the file. If upstream cannot be checked, disclose that limit.

Update this file in the same change whenever build/test commands, architecture,
tooling, contributor policies, or release workflows make its guidance outdated.
Keep shared rules synchronized between `main` and `beta`, and verify the
instructions against the affected branch's files before committing. Report any
remaining differences and why they are needed in the handoff.

## Contributing

Follow [CONTRIBUTING.md](CONTRIBUTING.md) when changing this repository, including
its mandatory [memory and resource management requirements](CONTRIBUTING.md#memory-and-resource-management).
Use the resource review checklist for resource-sensitive changes and report the
checks actually performed, their results, and any limitations in the pull request.

Follow the [GitHub issue lifecycle rules](CONTRIBUTING.md#github-issue-lifecycle):
create issues for identified bugs and enhancements, link PRs with "Refs #N" (never
"Fixes #N" / "Closes #N"), and never close an issue (including via `gh issue close`)
without explicit permission — issue closure is left to the repository maintainer.

Follow the [issue author credit rules](CONTRIBUTING.md#crediting-issue-authors):
when a PR implements an issue someone else proposed or substantially specified, add
a `Co-authored-by:` trailer with their GitHub noreply address for each such person,
and name them in the PR description.

## Build, lint, and test

Follow the mandatory [filesystem path construction rule](CONTRIBUTING.md#filesystem-path-construction):
use one component per `Path`/`PathBuf` `join` or `push` call for hard-coded
relative filesystem paths, as in PR #738. Preserve external path inputs,
portable string formats, and documented path-syntax test fixtures.

**Mandatory compiler-warning remediation:** When running tests, builds or
Clippy, inspect compiler warnings and resolve actionable warnings in
repository-owned code before completing the task. Remove unused imports,
unnecessary mutable bindings and genuinely unused code when safe. For other
warnings, fix the underlying cause rather than blindly deleting code. Do not
suppress warnings merely to obtain a clean build. Preserve behavior, rerun the
affected tests and verify the warnings are gone. If a warning cannot safely be
resolved or originates from an external dependency, document it explicitly.

- Toolchain is pinned by `rust-toolchain.toml` (Rust 1.100.1, clippy + rustfmt).
- `cargo build` builds the default `full` + `tui` feature set (50+ languages plus the Ratatui `tokensave monitor` TUI). For fast dev cycles, use `cargo build --no-default-features --features lite` for the Crossterm ANSI monitor (or `medium`, adding `,tui` to exercise the workspace Ratatui frontend).
- CI tests the CLI with `cargo test -p tokensave --locked --features test-transport` on Linux, Windows and macOS. Separately, it checks, strictly Clippys (`-D warnings`) and tests `tokensave-tui` on all three platforms. On Windows set `RUST_MIN_STACK=8388608` (CI does this; async-heavy tests overflow the 1 MB MSVC default).
- CLI feature-tier checks run on Linux: `cargo test -p tokensave --locked --no-default-features --features lite`, `cargo test -p tokensave --locked --no-default-features --features lite,tui --test integration monitor_test::`, `cargo check -p tokensave --all-targets --locked --no-default-features --features medium`, and `cargo check -p tokensave --all-targets --locked --no-default-features --features full`.
- `cargo clippy -p tokensave --all-targets --locked` (CI runs it with `continue-on-error: true`); TUI Clippy is strict and required.
- `cargo fmt --all -- --check`.
- RustSec advisories: `cargo audit` (install with `cargo install cargo-audit --locked`) from the repository root. `.cargo/audit.toml` sets the policy and lists ignored advisories, each with a written rationale and tracking issue. `.github/workflows/advisories.yml` audits `main` and `beta` daily. `CI OK` also requires the audit when `Cargo.lock`, `Cargo.toml`, or the audit configuration changes on `main`. Run it locally when a change adds or upgrades dependencies, and report new findings in the PR.
- Pi extension prompt/relay tests: `node --experimental-strip-types --test tests/pi_extension_test.mjs` (Node 22.6+ with TypeScript stripping support; separate from Cargo tests; run by the `Pi extension and Kilo plugin` CI job).
- Kilo guardrail plugin relay tests: `node --experimental-strip-types --test tests/kilo_plugin_test.mjs` (Node 22.6+; the relay cases use a fake POSIX `tokensave` script and are skipped on Windows; run by the same CI job).
- Documentation checks: `python3 scripts/wiki/sync_wiki.py check` (links, anchors, wiki sidebar) and `python3 -m unittest discover -s scripts/wiki`; preview the wiki with `python3 scripts/wiki/sync_wiki.py build --out /tmp/tokensave-wiki`. Run by `.github/workflows/wiki.yml`, separate from Cargo tests.
- Windows Cargo upgrade tests: after building the `tokensave` binary, set `TOKENSAVE_TEST_EXE` to its path and run `python tests/windows_cargo_upgrade_test.py`. The tests use disposable install roots and a local Cargo fixture.
- `src/lib.rs` denies `clippy::all`, `clippy::unwrap_used`, and `clippy::expect_used`, and warns on `clippy::pedantic` — avoid `unwrap()`/`expect()` in library code.
- Language-specific tests: `cargo test --test integration rust_extraction_test::`; single test: `cargo test test_find_stale_files`; filter: `cargo test sync`. Lite-only local loop: `cargo test-lite`.
- Integration tests live in `tests/` (one file per module/language) but compile into a single binary, `tests/integration.rs` (`autotests = false`): a new test file must be added there as a `mod`. Files that mutate env vars or the `cancel` flag are separate `[[test]]` targets in `Cargo.toml` instead. Helpers are shared via `crate::common` (`tests/common/mod.rs`); fixtures are in `tests/fixtures/`. See CONTRIBUTING.md "Test layout".
- Optional local runner (#984): `scripts/dev-build <cargo subcommand> [args]` uses Blaze on Linux/macOS when it is installed and usable, and Cargo otherwise (Windows: always Cargo); `--cargo` or `TOKENSAVE_BUILD_RUNNER=cargo` forces Cargo. It is local only: never add Blaze to CI, releases or required tooling, and validate with plain `cargo` before a PR. Runner tests: `python3 -B -m unittest discover -s scripts/blaze-bench -p 'test_*.py'` (POSIX, not in CI). Keep the runner's `[env]` export in step with `.cargo/config.toml`; the tests compare them. Details: `docs/BLAZE-EVALUATION.md`.

### Non-standard test/bench harnesses

- Cargo vs Blaze local benchmark (#984): `python3 scripts/blaze-bench/blaze_bench.py --source <repo> --rev <commit> --work <dir> --output <json> --markdown <md>`. Linux/WSL only; needs Cargo, Blaze and a C compiler. See `scripts/blaze-bench/README.md`; results in `docs/BLAZE-EVALUATION.md`.

- Grammar ASan evaluation (#958): `python3 -B scripts/grammar-asan/run.py --output /tmp/grammar-asan-new` on Linux GNU with the pinned nightly and Clang/compiler-rt. Runner tests: `python3 -B -m unittest discover -s scripts/grammar-asan -v`. See `scripts/grammar-asan/README.md` for instrumentation controls, bounds and evidence. This direct-parser audit complements the extraction-path harness proposed in PR #1005 and adds no CI workflow. Do not describe an incomplete run as a clean sanitizer result.
- Graphify coexistence evaluation (#791): `python3 scripts/graphify_probe.py --graphify /path/to/pinned/graphify --benchmark-repo "$PWD" --output /tmp/graphify-results.json`. Requires Linux, GNU time, git, both CLIs, and the Graphify revision in `docs/GRAPHIFY-EVALUATION.md`. Uses disposable copies; does not install assistant integrations. The evaluation records limits and outstanding checks.
- Pi real-session regressions: `node scripts/pi-tests/run.mjs /path/to/prepared/pi`; see `scripts/pi-tests/README.md` for the pinned Pi prerequisites and offline scope.
- End-to-end agent benchmark (#948): `tokensave-bench agent` in [tokensave-benchmarks](https://github.com/tokensave-dev/tokensave-benchmarks). Change and run it there: `agent run` makes paid model calls, `agent plan` does not. The first results and decision report are in `docs/AGENT-WORKFLOW-BENCHMARK.md`.
- Caveman benchmark harness (#797, draft PR #800): `python3 -m unittest discover -s scripts/caveman_bench -p 'test_*.py'` (synthetic provider responses only; Python 3.11+ and POSIX; CI `Caveman benchmark harness` job). The optional metered agent and manifest builder are `scripts/caveman_bench/anthropic_driver.py` and `configure_anthropic.py`; see `scripts/caveman_bench/README.md`. Never describe test results as paid trials or stock-agent activation evidence; paid runs need explicit model/pricing configuration and operator-provided credentials.
- Resolver precision harness (#921): `python3 scripts/resolver-precision/resolver_precision.py --tokensave /path/to/tokensave --output /tmp/result.json --markdown /tmp/result.md`; see `scripts/resolver-precision/README.md`. Requires the pinned rust-analyzer, TypeScript/tsserver wrapper and Pyright versions. Once installed it runs offline against content-addressed fixtures. Matching tests: `python3 -m unittest discover -s scripts/resolver-precision`. Baseline: `docs/RESOLVER-PRECISION-BASELINE.md`.
- Conditional Pi read-routing assessment: `python3 scripts/pi-eval/assess_reads.py --help`; see `scripts/pi-eval/READ-ROUTING.md`. This read-only assessment never enables interception; real-model traces and independent review are prerequisites for any later enforcement.
- Tree-sitter grammar AddressSanitizer evaluation (#958): `python3 scripts/grammar-sanitizer/grammar_sanitizer.py --work-dir /private/dir --output /private/result.json`; see `scripts/grammar-sanitizer/README.md`. Requires Linux, the pinned nightly and a private work directory outside every checkout. It is manual and informational; the `workflow_dispatch` workflow is never part of normal CI. Preserve the JSON and logs, report resource costs and limitations, and open separate issues for confirmed native crashes with sensitive inputs removed.
- Pi real-model routing evaluation: `python3 scripts/pi-eval/run.py --help`; see `scripts/pi-eval/README.md` for the pinned Pi 1.4.0 environment, provider prerequisites, paid-run scope and evidence limits. Offline runner checks: `python3 -m unittest discover -s tests/pi-eval -p 'test_*.py' -v` and `node --test tests/pi-eval/observer_test.mjs`. These checks do not establish model behavior.

- Criterion benchmarks, the database workload harness, the retrieval, MCP footprint and startup scripts, the token-savior comparison and their recorded results live in [tokensave-benchmarks](https://github.com/tokensave-dev/tokensave-benchmarks) (moved in #1371). Change and run them there; this repository keeps `tokensave bench` and its default query set (`src/resources/default-bench-queries.toml`).
- MCP test-matrix probe: `cargo build --release --bin tokensave && python3 scripts/mcp_probe/probe.py && python3 scripts/mcp_probe/build_matrix.py > matrix.md`. `scripts/mcp_probe/repos.toml` lists target repos (override with `TOKENSAVE_PROBE_REPOS`).
- `tokensave bench` is a separate CLI benchmark (fixed query set, retrieval-savings report).
- MCP footprint baseline (#917): measured with `benchmarks/mcp_footprint.py` in [tokensave-benchmarks](https://github.com/tokensave-dev/tokensave-benchmarks). Results feed `docs/MCP-FOOTPRINT-BASELINE.md`; when a change moves the default `tools/list` or `initialize` instructions size, update that report and `DEFAULT_FOOTPRINT_BYTES` in tokensave-mcp together, with a reason in the PR.

<!-- BEGIN tokensave-org agent policy -->

## TokenSave organization policies

Keep these policies locally available in each participating repository.
Apply repository-specific rules alongside these shared rules. When both
cover the same operation, follow the stricter rule. If they cannot both be
followed, ask the maintainer to resolve the conflict before acting.

### Repository ownership

- The engine and its public API belong in `tokensave-core`. The shared MCP
  server and hook behavior belong in `tokensave-mcp`. The CLI and standalone
  integrations belong in `tokensave-cli` and `tokensave-plugins`, respectively.
- Benchmarks and recorded measurements belong in `tokensave-benchmarks`.
  Follow the repository's rules for cross-repository issues, releases, and
  upstream dependencies.

### Contribution workflow

- Keep changes focused, use Conventional Commits, and follow the destination
  repository's branch, pull request, and release rules.
- Review existing issues and changes before opening new ones. Record relevant
  checks and their results in the pull request.

### Organization-wide pull request reviews

When asked to review pull requests across `tokensave-dev`, enumerate open
pull requests in every repository in the organization and apply any filters
the requester specified. Submit reviews through GitHub's built-in pull
request review feature.

Submit each GitHub pull request review using an authorized session for the
requester's GitHub account. Before submission, verify that GitHub reports the
requester's login for the credentials that will submit the review. With GitHub
CLI, check `gh api user --jq .login` using the same credentials and host.

If the requester's login is unknown or an authorized session for that account
is unavailable, provide the review findings privately to the requester and
leave the GitHub review unsubmitted. Never submit the review under a bot,
GitHub App, or another person's account as a fallback.

### Organization-wide GitHub issue label colors

When creating, applying or maintaining issue labels in any `tokensave-dev`
repository, use the same label names and colors throughout the organization.

| Canonical label | Color (hex) | Meaning |
| --- | --- | --- |
| `P0-critical` | `#8B0000` | Critical, release-blocking or urgent |
| `P1-high` | `#B60205` | High priority |
| `P2-medium` | `#FBCA04` | Medium priority |
| `P3-low` | `#0E8A16` | Low priority |
| `pending-verification` | `#BFD4F2` | Awaiting reporter feedback or reproduction |

- Apply one canonical priority label to each open issue based on evidence,
  impact and urgency. Keep type and topic labels (such as `bug`,
  `enhancement`, `performance`, `database` and `testing`) separate.
- Check existing label names and hex colors before applying or creating them.
  If a shared label is missing, create it with its standardized color instead
  of allowing GitHub to create a gray label implicitly. If its color differs,
  correct the existing label in place; preserve descriptions and assignments.
- Treat `P0` and `priority: medium` as legacy names: if present, use the matching
  P0 and P2 colors respectively. Prefer the canonical names for new work.
- For other shared labels, match the existing `tokensave-cli` label of the
  same name. Preserve repository-specific labels, existing issue status and
  unrelated metadata. Never delete or rename labels solely to change a color.
- If the integration cannot edit label definitions, report the discrepancy
  and request an authorized GitHub CLI/API or UI action rather than marking it
  as fixed.

<!-- END tokensave-org agent policy -->
