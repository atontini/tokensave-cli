# TokenSave cli — github guidance

Read with [AGENTS.md](AGENTS.md). All rules below remain mandatory within their scope.

## Issue closure verification and merged-result summaries

Before closing an issue, and only with the explicit permission required above,
the agent MUST:

- Identify the linked pull requests and check their current state on GitHub.
  Distinguish open, closed without merging, and merged PRs; a closed PR is not
  evidence that its changes were merged.
- For each merged PR, post a summary on the issue listing the new improvements.
  Link the PR and merge commit, identify the actual destination branch, and
  record validation results, limitations, and remaining work. Do not infer that
  a release was published merely because a PR merged.
- For open or closed-but-unmerged PRs, state their actual status and do not
  describe their changes as merged or delivered to the destination branch.
  If no related PR exists, record that rather than inventing a merge status.

Perform this verification and publish the applicable summary before closing the
issue. For multiple related PRs, distinguish merged work from pending or
unmerged work. If a PR merges after the issue was closed, update the issue with
the merged improvements and actual destination branch.

## Summaries for related implementations

When a topic spans multiple implementations or related pull requests, the
agent MUST write and maintain a consolidated summary. Include each change's
scope, linked issues/PRs, implementation and merge status, dependencies,
validation results and limitations, and any remaining work. Update the summary
as related changes are added or their status changes, and link it in the final
handoff. Use an existing parent/tracking issue when available; a repository
summary document may hold the detailed record. Do not describe published but
unmerged work as merged, or benchmark candidates as completed implementations.

## Organization-wide GitHub issue label colors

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
