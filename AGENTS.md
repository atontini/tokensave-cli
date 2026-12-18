# AGENTS.md

This file provides guidance to the agent when working with code in this repository.

## Assistant-specific entry points

`AGENTS.md` is the single source of agent guidance. Assistants that do not read
it by default load it through thin pointer files: `CLAUDE.md` (Claude Code,
via `@AGENTS.md`), `GEMINI.md` (Gemini CLI), `.github/copilot-instructions.md`
(GitHub Copilot) and `.cursor/rules/agents.mdc` (Cursor). Keep those files as
pointers only: never add rules to them, and put every change here. Keep the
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


## Task-specific guidance (mandatory when applicable)

Before planning or editing, read every applicable file below in full. These are normative continuations of AGENTS.md; do not rely on automatic discovery. For any code change read engineering, testing and architecture guidance. Before changing agent guidance inspect all these files. Paths remain relative to the repository root.

- [AGENTS-documentation.md](AGENTS-documentation.md): Graphs and diagrams; Star history; README consistency and installation; Beta announcement; Documentation and GitHub Wiki.
- [AGENTS-engineering.md](AGENTS-engineering.md): Rust memory safety and soundness review; Named constants and single sources of truth; Feature toggles belong in configuration; Rust style guide (main only).
- [AGENTS-github.md](AGENTS-github.md): Issue closure verification and merged-result summaries; Summaries for related implementations; Organization-wide GitHub issue label colors.
- [AGENTS-specialized.md](AGENTS-specialized.md): SQL query inventory; Experimental Graphify export (main candidate); Periodic integrity checks (main candidate); Experimental SCIP comparison (main candidate); Database channel compatibility.
- [AGENTS-testing.md](AGENTS-testing.md): Build, lint, and test; Setup and environment; Gotchas and workflow quirks.
- [AGENTS-architecture.md](AGENTS-architecture.md): Architecture.
- [AGENTS-releases.md](AGENTS-releases.md): Changelog on tokensave.dev; Announcing changes.
