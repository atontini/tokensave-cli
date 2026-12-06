# Canonical accessibility model: design review

Status: **proposal under review, not approved for implementation** (#1310).
This note evaluates the nine-token accessibility model proposed in #1310. It
records the open decisions and a possible delivery plan. It changes no
schema, API or stored value. Until the maintainer approves a design, no
migration, `Accessibility` type or MCP field may be added.

## Problem

Every node stores `visibility` with four Rust-shaped values: `public`,
`pub_crate`, `pub_super` and `private`. Access control in the supported
languages has two independent axes:

- **container reach**: type, file, package, module or world;
- **inheritance reach**: none, or subclasses.

A four-step ladder cannot represent both. Each extractor collapses the
incomparable cases differently. For example, `protected` is stored as
`pub_super`, `pub_crate` or `private` depending on the language, and C#
`protected internal` and `internal protected` get different values. The
proposal in #1310 lists the wrong results this produces, with examples
across C#, VB.NET, Java, PHP, Swift and TypeScript.

The values are consumed in both repositories:

| Consumer | Repository | Use |
|---|---|---|
| Resolver candidate filtering (`resolver.rs`: foreign `Private` candidates dropped, `Pub` preferred) | core | call and reference resolution |
| Context ranking (`context/ranking.rs`) | core | result order |
| Node, edge, search and graph queries (`db/queries/*`, `graph/*`) | core | filters and output |
| Analysis handlers: dead code, doc coverage, module API, redundancy | CLI | `visibility = 'public'` as the API surface |
| MCP tool output (`info.rs`, `graph.rs`, `analysis.rs`) | CLI | the `visibility` field |

## Proposal summary

- Add a nine-token `Accessibility` enum (`public`, `protected_internal`,
  `internal`, `protected_package`, `package`, `protected`,
  `private_protected`, `file`, `private`) in a new nullable
  `nodes.accessibility` column. `NULL` means unknown or not applicable.
- Keep `visibility` as a projection derived from `accessibility`, so existing
  queries and ranking keep working.
- Record the **declared** accessibility, not the effective one.
- Treat the protected family as API surface in dead code, doc coverage and
  module API.
- Add the column with a migration and a schema bump, which forces a full
  reindex.

## Review findings

### 1. The reach order is missing one edge

Under the proposal's own definitions, `internal` (module) contains `package`.
So `protected_internal` (module ∪ subclasses) contains `protected_package`
(package ∪ subclasses). The proposal's diagram puts both directly under
`public` as siblings. The order with that edge, reduced to direct edges, is:

```mermaid
graph TD
    PUB[public] --> PI[protected_internal]
    PI --> INT[internal]
    PI --> PP[protected_package]
    INT --> PKG[package]
    INT --> PRP[private_protected]
    PP --> PKG
    PP --> PROT[protected]
    PROT --> PRP
    PKG --> FILE[file]
    PRP --> PRIV[private]
    FILE --> PRIV
```

This matters only if code compares tokens, for example a future "visible
from X" query. The implementation should define the order in one place and
test it, including that `internal` and `protected` stay incomparable.

### 2. The schema bump forces a full reindex

The existing migration path forces a full reindex when the schema version
changes. 8.0.0 keeps schema 19, so upgrading from 7.19.1 does not reindex.
This was checked with a real 7.19.1 index opened by an 8.0.0 build.
[TOKENSAVE-VERSIONING.md](../TOKENSAVE-VERSIONING.md) ties a forced reindex
to a major release. The model therefore needs one of these:

- a later major release (9.0.0);
- an explicit exception to the versioning policy;
- a lazy fill without a forced reindex (see decision D3).

Shipping it in 8.0.0 is out of scope: the design is not approved, and 8.0.0
is in release-candidate stabilization.

Older builds refuse a newer schema version without rebuilding
(`tokensave-core` `db/compatibility.rs`), as the proposal assumes, so an old
binary never reads new data with old rules.

### 3. Declared and effective accessibility

The proposal records declared accessibility. The API metrics need effective
accessibility: a `public` member of an `internal` C# class is not public API.
Today's metrics have the same gap, but the change of definition is the right
time to decide it. Options:

- store only the declared token and compute the effective one in analysis
  queries by walking `parent_id`;
- store both.

Storing only the declared token keeps extraction simple. Its cost is a
recursive query in the analysis paths that need the effective value.

### 4. Rules that are not per-file

Extraction runs per file, in isolated worker processes. Two of the proposed
C# rules depend on other files:

- "the modifier declared on any part of a `partial` type applies to all
  parts" needs the cross-file partial-type linking, which is still open in
  #1310;
- "explicit interface implementation, refined to the interface token when
  resolved" changes a node attribute during resolution.

For a first version, both should stay per-file: take the part's own modifier
or the language default, and give explicit implementations `public`. Any
refinement would move into resolution later, with its own tests.

### 5. What counts as API surface

The proposal makes `protected` and `protected_package` API surface. That is
correct for extensible types. It overcounts members of `sealed` (C#) or
`final` (Java, Kotlin default) classes, which nothing can subclass.
Decision D4 covers whether analysis tools account for sealing.

### 6. Changes for languages that are not buggy today

The legacy projection keeps most stored strings. Some languages change in
ways that are fixes but still move metrics:

- Java package-private: `private` → `pub_super`;
- C# top-level types: `private` → `pub_crate`;
- VB.NET members without a modifier: `private` → `public`;
- Swift default `internal`: `public` → `pub_crate`.

The Swift change also affects the resolver: Swift candidates that are now
`pub_crate` stay eligible across files, where `private` would be dropped.
Each language change needs before/after numbers on a real repository in
the PR, and a CHANGELOG entry, as the proposal says.

### 7. MCP output size

Adding an `accessibility` field to every node in JSON output grows responses.
The MCP footprint baseline
([MCP-FOOTPRINT-BASELINE.md](MCP-FOOTPRINT-BASELINE.md)) must be re-measured.
Text output could print the token only where it differs from the legacy
value.

## Decisions requested from the maintainer

| ID | Decision | Options | Suggested |
|---|---|---|---|
| D1 | Adopt the nine-token model | yes; fix mappings within four values only; defer | adopt, with the order fixed as in finding 1 |
| D2 | Release vehicle | 9.0.0; a minor with a policy exception | 9.0.0 |
| D3 | Filling existing indexes | forced reindex through a schema bump; lazy fill as files change, with `NULL` read as legacy | forced reindex, consistent with the policy |
| D4 | API surface | the protected family always counts; only when the type can be subclassed | count it when the type is not sealed or final |
| D5 | Declared or effective storage | declared only; both | declared only, effective computed in analysis |
| D6 | Cross-file C# rules (partial, explicit interface) | in v1; later | later, after partial-type linking |
| D7 | Rollout | all languages at once; C#/VB.NET/Java first, others as follow-ups | staged, starting with the .NET languages |

## Delivery plan if approved

Each step is one pull request per repository. Core lands first, following
the repository-boundary rules in [AGENTS.md](../AGENTS.md).

1. **Core: type and order.** `Accessibility` enum with `as_str`/`parse`,
   the order from finding 1, `coarse()` and `is_api_surface()`. Unit tests:
   the order, round-tripping, and the projection table.
2. **Core: schema.** A migration adds the nullable column. Schema bump,
   [QUERY-REPORT.md](QUERY-REPORT.md) updated in the CLI. Node reads and
   writes carry the field, and `NULL` reads as "use `visibility`".
3. **Core: extractors, staged by language.** Each language gets table-driven
   fixtures covering every row of its mapping, and an invariant test that
   `visibility == accessibility.coarse()` for every extracted node.
4. **CLI: consumers.** The analysis handlers read `accessibility` with the
   `NULL` fallback. The MCP output gains the field. Re-measure the footprint
   and update the docs in `docs/guide/`.
5. **Validation.** Before/after counts for dead code, doc coverage and module
   API on one real repository per changed language. Resolver precision
   checked with the harness in
   [RESOLVER-PRECISION-BASELINE.md](RESOLVER-PRECISION-BASELINE.md).

## Out of scope

- Any change to `visibility` values before D1 and D2 are decided.
- Grammar upgrades for C# 14 `extension` and C# 15 `union`/`closed`, which
  depend on the external grammar bundle (#1310).
- Effective accessibility in ranking.
