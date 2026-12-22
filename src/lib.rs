#![deny(clippy::all)]
#![warn(clippy::pedantic)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::missing_panics_doc)]
#![allow(clippy::cast_possible_truncation)]
#![allow(clippy::cast_sign_loss)]
#![allow(clippy::cast_precision_loss)]
#![allow(clippy::cast_possible_wrap)]
#![allow(clippy::too_many_lines)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::struct_excessive_bools)]
#![allow(clippy::similar_names)]
#![allow(clippy::wildcard_imports)]

// Engine modules live in tokensave-core and are re-exported under their
// original paths, so `tokensave::db::…` and `crate::db::…` keep resolving to
// the single engine implementation. `profile` is a local module that
// re-exports the core profiler and adds the CLI-only export and sharing.
pub use tokensave_core::host;

pub mod accounting;
pub mod agents;
pub mod auto_init;
pub mod bench;
pub mod bench_report;
pub mod host_services;
pub use tokensave_core::blame_engine;
pub use tokensave_core::branch;
pub use tokensave_core::branch_meta;
pub mod branches_report;
pub use tokensave_core::cancel;
pub mod caveman;
pub mod clean;
pub mod cloud;
pub use tokensave_core::config;
pub use tokensave_core::context;
pub mod cost_report;
pub use tokensave_core::cpu;
pub use tokensave_core::db;
pub use tokensave_core::db_integrity;
#[doc(hidden)]
pub use tokensave_core::debug_log;
pub use tokensave_core::derive_table;
pub use tokensave_core::diagnose;
pub use tokensave_core::diagnostics;
pub mod discover_report;
pub mod display;
pub mod explore_report;
pub mod install_report;
pub use tokensave_core::docs;
pub mod doctor;
pub use tokensave_core::dotnet;
pub use tokensave_core::edge_audit;
pub use tokensave_core::errors;
pub use tokensave_core::extraction;
pub use tokensave_core::extraction_worker;
pub mod gain_report;
pub use tokensave_core::global_benchmark;
pub use tokensave_core::go_import;
pub use tokensave_core::graph;
pub use tokensave_core::grep_annotate;
pub use tokensave_core::hardware;
pub use tokensave_mcp::global_db;
/// Git hook-triggered syncs: launching one and handing a missed request on (#1337).
pub mod hook_sync;
pub use tokensave_mcp::hooks;
pub mod index_scope;
pub use tokensave_core::integrity;
pub use tokensave_core::language_detection;
pub use tokensave_core::memory;
pub mod memory_report;
pub use tokensave_core::memstats;
pub use tokensave_mcp::mcp;
pub mod monitor;
pub mod profile;
pub use tokensave_core::project_manifest;
pub mod projects_report;
pub mod purge;
pub use tokensave_core::quality_diff;
pub use tokensave_core::redundancy;
pub use tokensave_core::resolution;
pub use tokensave_core::runtime_telemetry;
pub use tokensave_core::search_fallback;
pub use tokensave_core::servers;
pub mod servers_report;
pub use tokensave_core::state_dir;
pub mod status_report;
pub use tokensave_core::sync;
pub use tokensave_core::text;
pub use tokensave_core::tokensave;
pub mod tool_catalog;
pub use tokensave_core::types;
pub mod upgrade;
pub use tokensave_core::user_config;
pub use tokensave_core::worktree;

pub use tokensave_core::verify;
pub mod vuln_reachability_report;
pub use tokensave_mcp::vulnerability;

/// Experimental Graphify file interchange.
pub use tokensave_core::graphify;
/// Experimental, read-only SCIP index comparison (#1100).
pub use tokensave_core::scip;

/// Open Knowledge Format (OKF) bundle validation and export (#858).
pub use tokensave_core::okf;
