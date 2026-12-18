# Engineering

Read with the [repository guidance](../../AGENTS.md). Apply every section relevant to the task. Paths shown in code and commands are relative to the repository root.

## Rust memory safety and soundness review

Apply these checks to changes that involve `unsafe` code, native dependencies
(libSQL, tree-sitter grammars, `memmap2`), platform APIs, concurrency,
filesystem state or callbacks. They add to the memory and resource rules in
CONTRIBUTING.md and do not replace or relax any existing rule.
[docs/MEMORY-SAFETY-AUDIT.md](../MEMORY-SAFETY-AUDIT.md) records the current
inventory and findings (#947). Update it when a change adds, removes or
re-justifies an `unsafe` site.

- **Panic and unwind safety:** Do not assume a safe operation cannot panic.
  While an unsafe invariant holds or state is partially initialized, check
  every `Drop`, `Clone`, comparison, allocation, iterator and callback that
  runs. Unwinding must preserve memory safety and ownership, so use guards or
  rollback where needed. `catch_unwind` is not a substitute for soundness, and
  this rule does not relax any existing restriction on its use.
- **Adversarial trait implementations:** Do not assume a safe implementation
  of `AsRef`, `Borrow`, `Deref`, `Clone`, `Ord` or an iterator trait returns
  stable, consistent or repeatable results, unless that guarantee is
  established. Validate or keep a value before using it as an unchecked index,
  length, pointer or allocation size. A safe API must stay sound when given an
  unusual but safe implementation.
- **OS, process state and FFI:** Do not assume that environment variables,
  signal handlers, file descriptors and handles, paths, mapped memory or other
  process-wide OS state stay unchanged across concurrent activity or native
  calls. At FFI boundaries, check lifetime, ownership, synchronization and the
  platform contract. Library code must not call `std::env::set_var` or
  `remove_var`. Pass a child's environment with `Command::env`. A test that
  mutates the environment needs its own `[[test]]` target. If that target has
  more than one test, it must also hold a lock for the whole duration of the
  change. Call `process::exit` only from the main thread, and never from a
  `Drop` or a thread-local access.
- **Verification and reporting:** For a relevant change, test error and panic
  paths and adversarial inputs. Use supported tools where they apply, such as
  Miri, sanitizers, Clippy and `cargo audit`, and report the actual results
  and limits in the PR. Separate confirmed, reachable defects from speculative
  or non-applicable upstream reports. Do not claim soundness or exploitability
  without evidence.

Background: [Memory Safety Bugs in Rust Standard Library](https://forge-blog.github.io/posts/rust-std-memory-safety/)
(Microsoft FORGE Lab).

## SQL query inventory

Keep [docs/QUERY-REPORT.md](../QUERY-REPORT.md) synchronized with every SQL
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

## Named constants and single sources of truth

These rules apply to new and modified code on every branch (#1069). The
contributor-facing version is in
[CONTRIBUTING.md](../../CONTRIBUTING.md#named-constants).

- Do not scatter magic numbers or meaningful hard-coded strings through new or
  modified code. Give domain-specific values (limits, widths, timeouts, sizes,
  file and directory names, environment-variable keys including Cargo keys
  such as `OUT_DIR`, protocol identifiers, default settings and build
  artifacts) descriptive, appropriately scoped names.
- Declare compile-time values with `const` where practical. Use `static`, lazy
  initialization or runtime configuration only when their semantics require
  it. Reuse one definition, or derive related values from it, instead of
  duplicating literals that must stay synchronized.
- Pass named constants to runtime APIs, for example
  `std::env::var_os(cargo_env::OUT_DIR)`. Compile-time macros such as `env!`,
  `include_str!` and `concat!` require string literals: keep those literals,
  say where the authoritative definition lives in a nearby comment, and do not
  break compilation to remove them. Where practical, pass a full value through
  one key instead (for example `include_str!(env!("TOKENSAVE_BUILD_LOGO_ANSI_PATH"))`),
  and add a test that checks the literal against its definition.
- Put named constants in dedicated `constants.rs` files or modules instead of
  declaring them throughout implementation files. Keep each module compact and
  grouped by feature or domain, place it close to its owner, reuse an existing
  module when one fits, and avoid a catch-all constants file. Expose constants
  only as widely as needed, and do not merge unrelated concepts because their
  values happen to match.
- `build.rs` cannot import crate modules. Its constants live in
  `build/constants.rs`, which `build.rs` includes with `#[path]` and
  `tests/build_constants_test.rs` checks.
- Conventional, self-explanatory literals such as `0` and `1`, and one-off
  values without domain meaning, may stay inline. Avoid needless abstraction.
- **Review checklist:** during each implementation and PR review, search the
  changed code (including build scripts, tests and generated-asset paths) for
  repeated or meaningful literals. Replace them with named constants in the
  appropriate constants module, or record why an inline value is preferable.
  Check that constants modules stay compact and logically grouped.

## Feature toggles belong in configuration

Control a new feature or behavior that users can switch on or off with a
setting in the user configuration (`~/.tokensave/config.toml`, read through
`src/user_config.rs`), not with a new CLI option. Follow the existing
settings such as `auto_init`, `caveman_compatibility` and
`upgrade_prerelease`:

- Give the setting a safe default, usually off for new or riskier behavior,
  and document it in the matching settings table in
  `docs/guide/CLI-REFERENCE.md` and in the guide page for the feature.
- When a single run needs to change it (scripts, CI, tests), add a
  `TOKENSAVE_`-prefixed environment variable that overrides the setting
  through `config::env_bool_override`, and list it under "Setup and
  environment" below.
- Do not add a CLI flag as the only way to turn a feature on. Keep
  existing flags unless a change deliberately removes them.

## Rust style guide (main only)

TokenSave has adopted [Google's Rust Style Guide](https://google.github.io/styleguide/rustguide.html)
for Rust code on `main` (#845). It applies to every new or modified Rust
file in `src/`, `tests/`, `examples/` and `build.rs`. `vendor/`,
the `codegraph/` submodule and generated or vendored grammar sources are
excluded. This section is an intentional difference between the branches. Do
not copy it, the matching CONTRIBUTING.md section or the style cleanup to
`beta` unless a later decision extends the adoption.

This change integrates the rules only. The repository-wide audit and any
cleanup of existing code remain follow-up work tracked by #845; adoption does
not imply that the current codebase has been audited or is fully compliant.

Precedence, highest first:

1. TokenSave's explicitly documented rules: this file, CONTRIBUTING.md
   (including path construction and memory/resource management), the crate
   lint configuration in `src/lib.rs`, and the exceptions listed below.
2. Google's Rust Style Guide.
3. The official [Rust Style Guide](https://doc.rust-lang.org/style-guide/) and
   [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/), as the
   Google guide directs.
4. Default `rustfmt` output from the pinned toolchain.

Guide sections marked `[chrome]`, Chromium, Android or Fuchsia do not apply.
These include small crates, flat file layout, `chromium::import!`, the bans on
`async` and standard-library threads, and the gtest/Fuchsia test frameworks.
TokenSave is application code (a CLI and MCP server), so, following the
guide's "Apply API design rules in context" section, its API-design rules are
strong recommendations rather than binding requirements.

Project-specific exceptions:

- **No `unwrap`/`expect` in library code.** `src/lib.rs` denies
  `clippy::unwrap_used` and `clippy::expect_used`. This overrides the guide's
  "Prefer `expect` over `unwrap`". Use pattern matching, `?`, `let ... else` or
  a typed error instead. Inline library tests inherit these crate lints unless
  explicitly overridden. In separate test crates and the binary entry point,
  where permitted by their lint configuration, prefer `expect` with a message
  that states the invariant.
- **Errors instead of panics.** Library code reports broken invariants through
  `Result` or `Option`, using the guide's option to avoid panics entirely.
- **`catch_unwind` as defense in depth.** `safe_extract` in
  `tokensave-core/src/tokensave/extract.rs` catches extractor panics so that one bad file is
  skipped. Subprocess isolation remains the primary defense. This falls under
  the guide's defense-in-depth exception. Add no other `catch_unwind` use
  unless it has the same justification and is approved in review.
- **Async, threads and `Arc`.** Tokio, `async`/`.await` and worker threads are
  part of the architecture. `Arc` is acceptable for state shared across tasks
  or threads. Justify any other `Rc`/`Arc` use as the guide requires.
- **No `rustfmt.toml`.** The guide's `imports_granularity = Module`,
  `hex_literal_case = Lower` and `format_macro_matchers` options are not
  available on the pinned stable toolchain, and the guide allows them to be
  omitted. `max_width = 100` is already the default. Apply one-module-per-`use`
  and lowercase hex literals by hand in new code.
- **Glob imports (tracked deviation).** `src/lib.rs` allows
  `clippy::wildcard_imports`, and existing code contains glob imports. New
  code must not add glob imports outside the guide's permitted cases: `use
  super::*` in inline modules (such as `mod tests`), `use Enum::*` in code
  focused on that enum, and `pub use submodule::*` re-exports. Existing glob
  imports are handled by the #845 audit, not in unrelated changes.

Exceptions and upstream revisions:

- Every deviation must either be listed above or be justified where it occurs,
  with `#[allow(lint, reason = "...")]` or a nearby comment, and be accepted in
  PR review. Do not deviate silently.
- When Google revises the guide, update this section and CONTRIBUTING.md in a
  dedicated docs PR that names the revision reviewed and any rules that change.
- Keep style-only cleanup behavior-preserving and in separate, reviewable PRs,
  split by module. Do not mix it with functional changes or reformat unrelated
  code in a feature PR.

See [CONTRIBUTING.md](../../CONTRIBUTING.md#rust-coding-style) for which rules tooling
enforces and which need manual review.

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
  [docs/DATABASE-COMPATIBILITY.md](../DATABASE-COMPATIBILITY.md).
