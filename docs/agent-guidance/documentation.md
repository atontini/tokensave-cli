# Documentation

Read with the [repository guidance](../../AGENTS.md). Apply every section relevant to the task. Paths shown in code and commands are relative to the repository root.

## Graphs and diagrams

Every graph and diagram created or updated for repository documentation MUST
use Mermaid. Embed Mermaid source in fenced `mermaid` code blocks in Markdown
so GitHub can render it and contributors can edit it directly.

## Star history

The README star-history chart must always represent
`tokensave-dev/tokensave-cli` (formerly `tokensave-dev/tokensave`), including
on branches and in forks (#1036).
Keep its data source and any associated links tied to that repository; never
replace its history with a fork's stars. Keep chart regeneration restricted to
the upstream repository, and verify the configuration and generated assets
when changing the chart or its workflow. Preserve the daily/manual schedule and
avoid star-triggered runs unless a deliberate change is made (see #265).
The workflow (`.github/workflows/star-history.yml`) runs from `main`,
validates both SVGs and publishes them to the `star-history-assets` branch
only when the star data changed; a failed run leaves the published charts
untouched. Both README versions load the charts from that branch through
`https://raw.githubusercontent.com/tokensave-dev/tokensave-cli/star-history-assets/`.
A manual run with `publish` off renders and validates without publishing.
Keep this shared rule aligned between `main` and `beta`.

## README consistency and installation

Keep `README.md` synchronized between `main` and `beta`. Installation
instructions are the only permitted branch-specific difference in README
content; keep all other content the same.
Record this rule identically in both branches' `AGENTS.md` files.

- On `main`, preserve the stable installation guide: Homebrew
  (`brew install aovestdipaperino/tap/tokensave`), crates.io
  (`cargo install tokensave`), `cargo binstall tokensave`, Windows Scoop
  (add `https://github.com/aovestdipaperino/scoop-bucket` as the `tokensave`
  bucket, then `scoop install tokensave`), and prebuilt binaries from the
  latest release added to `PATH`. Retain the Cargo medium/lite variants and
  the documented release archive table.
- On `beta`, preserve installation directly from the beta branch:
  `cargo install --git https://github.com/tokensave-dev/tokensave-cli.git --branch beta --locked --force`.
  Retain the alternative of cloning `beta` and running
  `cargo build --release --locked` with the pinned toolchain, then adding
  the resulting binary to `PATH`, plus the source-based medium/lite variants.
  Keep the explanation that Homebrew, Scoop, crates.io, cargo-binstall, and
  published release binaries install stable releases; no prebuilt beta
  archives are published. Preserve the schema-migration/full-reindex notice,
  disposable-checkout advice, and link to the main guide for returning
  to stable.
- Preserve these installation differences when merging or synchronizing the
  branches.

## Beta announcement

`README.md` carries no beta announcement. The beta is described in the
"Trying the beta" section of `docs/guide/INSTALLATION.md` on `main`, which
also shows the explicit beta installation command. Keep that section current
with the new release features available on `beta`: when adding or changing
beta features, update its highlights and links, and describe only features
already available on the beta branch. When those features reach a stable
release, revise or remove the section so it continues to describe what is
available in beta beyond stable. Keep the installation instructions accurate
and link to the beta changelog for details.

## Documentation and GitHub Wiki

User documentation is published both as Markdown in `docs/guide/` and as the
[GitHub Wiki](https://github.com/tokensave-dev/tokensave/wiki), and the two
MUST stay aligned. `docs/guide/` is the single source:
`.github/workflows/wiki.yml` regenerates the whole wiki from it with
`scripts/wiki/sync_wiki.py` on every relevant push to `main`. Never edit the
wiki directly, and never copy wiki content back by hand; direct wiki edits are
overwritten.

- Keep `README.md` a concise entry point: what tokensave is, the installation
  guide required above, the quick start, and the documentation table linking
  into `docs/guide/`. Put detailed explanations in the matching guide page.
- When a change adds, removes, or changes user-visible behavior (a command,
  flag, MCP tool, configuration field, environment variable, supported agent,
  language, or default), update the affected `docs/guide/` pages, and the
  README if it mentions the behavior, in the same change. A pull request that
  changes such behavior without the matching documentation update is
  incomplete.
- The rule also covers behavior that reaches users through a dependency
  update, such as a new exact `tokensave-core` or `tokensave-mcp` version.
  Read that release's changelog and document each user-visible change it
  brings (for example a new MCP tool, argument, schema shape or default) in
  the same change as the version update.
- Before finishing, review the diff and the changelog entries for
  user-visible changes. In the pull request description, list the guide pages
  updated, or state that none was needed and why. On `main`, only a change
  to `docs/guide/` regenerates the wiki, so a missed update also leaves the
  wiki out of date.
- Keep one authoritative page per documentation topic. Link to it from the
  README, contributor guidance, and other docs. Keep the installation commands
  consistent between the README and [the installation guide](../guide/INSTALLATION.md),
  as required by the branch-specific installation rules above.
  The README covers common methods. Less common methods, such as installing
  from upstream `main`, belong in the installation guide.
- When moving or replacing documentation, carry over any unique, current
  guidance, update incoming links and indexes, and remove the superseded page
  in the same change. See [the language guide feedback](https://github.com/tokensave-dev/tokensave-cli/pull/1131#issuecomment-7230363454).
- New guide pages use uppercase, hyphenated file names, a single `# Title`
  (the wiki page is named after it), and an entry in both the `wiki-sidebar`
  list in `docs/guide/README.md` and the README documentation table.
- Before finishing, run `python3 scripts/wiki/sync_wiki.py check` and
  `python3 -m unittest discover -s scripts/wiki`, and report the results.
- The wiki describes `main` (stable) only. On `beta`, `docs/guide/` describes
  beta behavior and is not published; keep its page structure the same as on
  `main` so the branches can be synchronized like `README.md`.
- Design notes, evaluations, and reports remain in `docs/` outside
  `docs/guide/` and are not published to the wiki.

See [CONTRIBUTING.md](../../CONTRIBUTING.md#documentation) for the contributor-facing
version of these rules.
