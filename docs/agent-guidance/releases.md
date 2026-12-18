# Releases

Read with the [repository guidance](../../AGENTS.md). Apply every section relevant to the task. Paths shown in code and commands are relative to the repository root.

## Changelog on tokensave.dev

[tokensave.dev/changelog](https://tokensave.dev/changelog/) shows the
latest stable release of the CLI. Update it as part of every stable release
(not release candidates):

- In the same release, open a pull request in
  [tokensave-dev/tokensave-dev.github.io](https://github.com/tokensave-dev/tokensave-dev.github.io)
  that replaces `src/content/changelog/cli.md` with the released version's
  `CHANGELOG.md` section and updates its `version`, `date` and `releaseUrl`
  front matter. Follow the "Changelog" section of that repository's
  `AGENTS.md`.
- Make relative links absolute, pinned to the release tag (for example
  `https://github.com/tokensave-dev/tokensave-cli/blob/v7.19.1/docs/...`).

## Announcing changes

When a change in this repository is worth announcing, make sure it reaches the
blog on [tokensave.dev](https://tokensave.dev/blog/).

**Worth announcing:** a release (stable or release candidate); a new
user-visible feature, command, MCP tool, supported language or agent
integration; a breaking change, deprecation or removal; a security fix; a
notable performance or benchmark result. **Not worth announcing:** refactors,
CI and build changes, dependency bumps, internal tests, typo fixes.

1. **Open an issue in the website repository**,
   [tokensave-dev/tokensave-dev.github.io](https://github.com/tokensave-dev/tokensave-dev.github.io),
   labelled `blog` and titled `Blog post: <topic>`. Check for an existing one
   first (`gh issue list -R tokensave-dev/tokensave-dev.github.io --label blog`) and
   add a comment to it instead of opening a duplicate. In the body, say what
   changed, why it matters to users, the versions involved, whether it is
   released yet, and link the pull requests, releases and docs pages.
2. **If the change affects the technical documentation**, also open an issue in
   [tokensave-dev/tokensave-docs](https://github.com/tokensave-dev/tokensave-docs)
   that lists the pages to update.
3. **Write the blog post**: open a pull request in the website repository that adds
   `src/content/blog/<slug>.md` and closes the issue. Follow the "Blog posts"
   section of that repository's `AGENTS.md`.

Announce only what is merged or released. For work that has not shipped yet,
open the issue now (step 1) and write the post (step 3) when it ships. Open
the issue when you open the pull request for the change, and link the two.
