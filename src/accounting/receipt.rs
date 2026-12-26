//! Session receipts printed by the `Stop` and Pi `agent_settled` hooks.
//!
//! These stay in the CLI because they ingest agent transcripts through
//! [`crate::accounting`]; the shared hook logic lives in `tokensave-mcp`.

/// `Stop` hook handler: ingests new session data and prints a cost receipt.
///
/// Parses any new JSONL lines from Claude Code sessions, inserts them into
/// the global DB, and prints a one-line summary to stderr showing the
/// session cost, tokens saved, and efficiency ratio.
pub async fn hook_stop() {
    let Some(db_path) = crate::global_db::global_db_path() else {
        return;
    };
    // Let tokensave-mcp's GlobalDb own schema creation, migrations, and channel
    // compatibility checks, then drop it before opening the batched writer.
    let Some(gdb) = crate::global_db::GlobalDb::open_at(&db_path).await else {
        return;
    };
    drop(gdb);

    let stats = crate::accounting::parser::ingest_claude_hook_stop(&db_path).await;
    print_session_receipt(&stats).await;
}

/// Pi `agent_settled` hook handler, called by the installed extension.
///
/// The Pi counterpart of [`hook_stop`]: it ingests only Pi sessions, so the
/// hot path stays free of the Claude and Droid scans, and prints the same
/// receipt. The extension shows stderr to the user, which is why nothing is
/// written to stdout.
pub async fn hook_pi_stop() {
    let Some(gdb) = crate::global_db::GlobalDb::open().await else {
        return;
    };

    let stats = crate::accounting::parser::ingest_pi_only(&gdb).await;
    print_session_receipt(&stats).await;
}

/// Prints the one-line session receipt to stderr for `stats`.
///
/// A run that ingested no new turn prints nothing, so a receipt always
/// describes fresh work.
async fn print_session_receipt(stats: &crate::accounting::IngestStats) {
    if stats.turns_inserted == 0 {
        return;
    }

    // Read tokens saved for efficiency calculation
    let project_path = crate::config::resolve_path_with_discovery(None);
    let tokens_saved = if let Ok(cg) = crate::tokensave::TokenSave::open(&project_path).await {
        cg.get_tokens_saved().await.unwrap_or(0)
    } else {
        0
    };

    let efficiency = if tokens_saved + stats.tokens_consumed > 0 {
        (tokens_saved as f64 / (tokens_saved + stats.tokens_consumed) as f64) * 100.0
    } else {
        0.0
    };

    let saved_str = crate::display::format_token_count(tokens_saved);

    // Print to stderr so it appears in the terminal but doesn't interfere
    // with stdout (which Claude Code may parse).
    if stats.cost_usd >= 0.001 {
        eprintln!(
            "\x1b[36mSession: ${:.2} spent | {saved_str} saved | {efficiency:.0}% efficiency\x1b[0m",
            stats.cost_usd
        );
    }
}
