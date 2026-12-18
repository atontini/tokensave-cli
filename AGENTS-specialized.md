# TokenSave cli — specialized guidance

Read with [AGENTS.md](AGENTS.md). All rules below remain mandatory within their scope.

## SQL query inventory

Keep [docs/QUERY-REPORT.md](docs/QUERY-REPORT.md) synchronized with every SQL
query added, changed, moved, or removed in the report's documented scope, in the
same change as the source modification. This includes SQL templates, shared
fragments, dynamic builders, parameter bindings, migrations, triggers, and
database maintenance statements.

Update the affected SQL entries and construction/binding context, source links,
and inventory counts. Add entries for new queries and remove obsolete entries;
keep existing query IDs stable and assign unused IDs to new entries. If query
coverage changes, update the report's scope and limitations. Before finishing,
review the source diff for SQL changes and verify that each is reflected in the
report. Git history records the changes; the report describes the current source.

## Experimental Graphify export (main candidate)

- Optional external-reader validation: `python3 scripts/graphify/run.py --help`.
  Follow `scripts/graphify/README.md` for pinned offline prerequisites and the
  limits of its fixture timings. This command requires the candidate files.

- `tokensave graphify-export` reads one selected indexed source file without
  automatic sync or migrations. Keep its source, field, node, edge, output and
  lock-wait bounds; retain read-only startup and no-clobber publication.
- Run `cargo test --test integration graphify_export_test::` for focused checks.
  See [the pinned contract](docs/graphify/README.md). This candidate guidance is
  branch-specific until the implementation is merged; do not copy commands to
  branches that lack the implementation.

## Periodic integrity checks (main candidate)

- `tokensave integrity-check <database> [--full|--status]` uses a bounded,
  read-only child and never invokes recovery or migrations. Keep child timeout,
  cancellation/reaping, cross-process lock and diagnostic bounds intact.
- MCP checks are opt-in and run only during idle time; `integrity_interval_secs`
  defaults to 0 (disabled), and 86400 is the suggested daily setting. Checks deferred for activity retry after
  `DEFERRED_RETRY_SECS`; every other attempt counts toward the full interval.
  `doctor` reports the interval and last result. See [docs/DATABASE-INTEGRITY.md](docs/DATABASE-INTEGRITY.md).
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
  [the evaluation](docs/scip/README.md). The evaluation also documents
  `scripts/scip/import_preview.py`, which applies the plan only to a fresh
  disposable fixture graph and measures storage and incoming-edge queries.
  This candidate guidance is
  branch-specific until the implementation is merged.

## Database channel compatibility

- Creation origin uses SQLite `application_id` (`0` = legacy/unknown,
  `0x54535354` = stable, `0x54534254` = beta); it is independent of
  `user_version` and must never be silently relabeled on migration or open.
- Validate origin and supported schema before write pragmas or migrations.
  Compatibility refusals must bypass crash recovery and forced rebuilds.
- `compatibility::preflight` also refuses a `-wal` sidecar whose page size
  differs from the database's (`tokensave-core/src/db/wal_guard.rs`, CVE-2026-119375, #940)
  before SQLite opens it. A new code path that opens a database with libSQL
  must call `preflight` or `check_wal_sidecar` first.
- Stable state paths stay unchanged. Prerelease builds use `.tokensave/beta/`
  for project state and the global database. Use `get_tokensave_dir` for
  project paths; global user settings remain shared. See
  [docs/DATABASE-COMPATIBILITY.md](docs/DATABASE-COMPATIBILITY.md).

