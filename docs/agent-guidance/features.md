# Features

Read with the [repository guidance](../../AGENTS.md). Apply every section relevant to the task. Paths shown in code and commands are relative to the repository root.

## Experimental Graphify export (main candidate)

- Optional external-reader validation: `python3 scripts/graphify/run.py --help`.
  Follow `scripts/graphify/README.md` for pinned offline prerequisites and the
  limits of its fixture timings. This command requires the candidate files.

- `tokensave graphify-export` reads one selected indexed source file without
  automatic sync or migrations. Keep its source, field, node, edge, output and
  lock-wait bounds; retain read-only startup and no-clobber publication.
- Run `cargo test --test integration graphify_export_test::` for focused checks.
  See [the pinned contract](../graphify/README.md). This candidate guidance is
  branch-specific until the implementation is merged; do not copy commands to
  branches that lack the implementation.

## Periodic integrity checks (main candidate)

- `tokensave integrity-check <database> [--full|--status]` uses a bounded,
  read-only child and never invokes recovery or migrations. Keep child timeout,
  cancellation/reaping, cross-process lock and diagnostic bounds intact.
- MCP checks are opt-in and run only during idle time; `integrity_interval_secs`
  defaults to 0 (disabled), and 86400 is the suggested daily setting. Checks deferred for activity retry after
  `DEFERRED_RETRY_SECS`; every other attempt counts toward the full interval.
  `doctor` reports the interval and last result. See [docs/DATABASE-INTEGRITY.md](../DATABASE-INTEGRITY.md).
- Focused tests: `cargo test --test integration integrity_test::`.
  This guidance is branch-specific until merged; beta lacks this implementation.

## Experimental SCIP comparison (main candidate)

- `tokensave scip-compare` (#1100) requires `"enable_scip": true` in the project
  configuration and reads the SCIP index and graph read-only:
  no sync, migration or database write. Keep its index, document, string and
  source-size bounds, the per-document freshness checks, and the refusal of a
  foreign `project_root` without `--rebase-root`. It holds the sync lock for
  its whole run, so it never reads a mid-sync graph. Its SQL is listed in
  `docs/QUERY-REPORT.md` (Q0427–Q0431).
- Run `cargo test --lib scip::` and
  `cargo test --test integration scip_compare_test::` for focused checks.
  Regenerate the fixture index with `scripts/scip/regenerate.sh` (needs a
  rust-analyzer with the `scip` subcommand); see
  [the evaluation](../scip/README.md). The evaluation also documents
  `scripts/scip/import_preview.py`, which applies the plan only to a fresh
  disposable fixture graph and measures storage and incoming-edge queries.
  This candidate guidance is
  branch-specific until the implementation is merged.
