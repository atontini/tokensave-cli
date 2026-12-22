use std::fs;
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tempfile::TempDir;
use tokensave::global_db::GlobalDb;
use tokensave::types::CostTurn;

mod constants {
    pub(super) const SECONDS_PER_DAY: u64 = 86_400;
    pub(super) const COPILOT_NANO_AIU: u64 = 900_000_000_000;
    pub(super) const AUGMENT_SUBAGENT_USD: &str = "1.25";
    pub(super) const FUTURE_PRICING_EPOCH: u64 = 4_102_444_800;
}

fn cost_command(home: &TempDir) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tokensave"));
    command
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
        .env("TOKENSAVE_UPDATE_CHECK", "off")
        .env_remove("CODEX_HOME")
        .env_remove("COPILOT_HOME")
        .stdin(Stdio::null());
    command
}

fn run_cost(home: &TempDir, args: &[&str]) -> Output {
    cost_command(home)
        .args(args)
        .output()
        .expect("run tokensave cost command")
}

fn tui_cost_json(home: &TempDir, args: &[&str]) -> Value {
    let output = cost_command(home)
        .args(["tui", "cost"])
        .args(args)
        .arg("--json")
        .output()
        .expect("run tokensave tui cost --json");
    assert!(
        output.status.success(),
        "tui cost {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("valid JSON cost report")
}

#[test]
fn tui_cost_without_ledger_or_sources_leaves_home_empty() {
    let home = TempDir::new().expect("temp home");
    let report = tui_cost_json(&home, &[]);
    assert_eq!(report["range"], "7d");
    assert_eq!(report["ledger_present"], false);
    assert_eq!(report["billed_spend_available"], false);
    assert_eq!(report["buckets"].as_array().expect("buckets").len(), 7);
    assert_eq!(report["by_model"], serde_json::json!([]));
    assert_eq!(report["by_task"], serde_json::json!([]));
    assert!(report["by_agent"]
        .as_array()
        .expect("by_agent")
        .iter()
        .all(|row| row["coverage"] == "absent" && row["estimated_cost_usd"].is_null()));
    assert_eq!(
        fs::read_dir(home.path()).expect("read home").count(),
        0,
        "empty home should remain untouched when neither ledger nor local sessions exist"
    );

    let interactive = run_cost(&home, &["tui", "cost"]);
    assert_eq!(interactive.status.code(), Some(1));
    assert!(interactive.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&interactive.stderr);
    assert!(stderr.contains("tokensave tui cost --json"), "{stderr}");
    assert_eq!(fs::read_dir(home.path()).expect("read home").count(), 0);
}

#[tokio::test]
async fn tui_cost_separates_estimated_reported_and_credits_across_ranges() {
    let home = TempDir::new().expect("temp home");
    let ts_dir = tokensave::config::get_global_tokensave_dir(home.path());
    fs::create_dir_all(&ts_dir).expect("global tokensave dir");
    fs::write(
        home.path().join(".tokensave").join("config.toml"),
        format!(
            "last_pricing_fetch_at = {}\n",
            constants::FUTURE_PRICING_EPOCH
        ),
    )
    .expect("write config.toml");

    // Write local Copilot and Augment session fixtures.
    let copilot_dir = home
        .path()
        .join(".copilot")
        .join("session-state")
        .join("session-1");
    fs::create_dir_all(&copilot_dir).expect("copilot dir");
    fs::write(
        copilot_dir.join("events.jsonl"),
        format!(
            r#"{{"type":"session.usage_checkpoint","data":{{"totalNanoAiu":{},"totalPremiumRequests":0}},"id":"cp-1","timestamp":"2026-07-31T12:00:00.000Z"}}
"#,
            constants::COPILOT_NANO_AIU
        ),
    )
    .expect("copilot events");

    let augment_dir = home.path().join(".augment").join("sessions");
    fs::create_dir_all(&augment_dir).expect("augment dir");
    fs::write(
        augment_dir.join("session.json"),
        format!(
            r#"{{"sessionId":"aug-1","created":"2026-07-31T12:00:00.000Z","subAgentCostUsd":{}}}"#,
            constants::AUGMENT_SUBAGENT_USD
        ),
    )
    .expect("augment session");

    // Seed GlobalDb with recent and older turns plus savings ledger entries.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let recent = now.saturating_sub(60);
    let twenty_days_ago = now.saturating_sub(20 * constants::SECONDS_PER_DAY);

    let db = GlobalDb::open_at(&ts_dir.join("global.db"))
        .await
        .expect("open global db");
    assert!(
        db.insert_turn(&CostTurn {
            message_id: "claude-recent".into(),
            project_hash: "proj".into(),
            session_id: "sess-1".into(),
            model: "claude-opus-4-6".into(),
            timestamp: recent,
            input_tokens: 1_000,
            output_tokens: 200,
            cache_write_tokens: 0,
            cache_read_tokens: 1_000,
            cost_usd: 3.50,
            category: "Coding".into(),
            tool_names: "Edit".into(),
            agent: "claude".into(),
            credits: None,
        })
        .await
    );
    assert!(
        db.insert_turn(&CostTurn {
            message_id: "pi-older".into(),
            project_hash: "proj".into(),
            session_id: "sess-2".into(),
            model: "claude-sonnet-4".into(),
            timestamp: twenty_days_ago,
            input_tokens: 500,
            output_tokens: 100,
            cache_write_tokens: 0,
            cache_read_tokens: 0,
            cost_usd: 0.75,
            category: "Exploration".into(),
            tool_names: String::new(),
            agent: "pi".into(),
            credits: None,
        })
        .await
    );
    assert!(
        db.insert_turn(&CostTurn {
            message_id: "agy-unpriced".into(),
            project_hash: "proj".into(),
            session_id: "sess-3".into(),
            model: "preview-unpriced".into(),
            timestamp: recent,
            input_tokens: 4_000,
            output_tokens: 500,
            cache_write_tokens: 0,
            cache_read_tokens: 0,
            cost_usd: 0.0,
            category: "Coding".into(),
            tool_names: String::new(),
            agent: "antigravity".into(),
            credits: None,
        })
        .await
    );
    db.record_savings(
        "/demo/project",
        "tokensave_context",
        10_000,
        500,
        i64::try_from(recent).expect("timestamp fits i64"),
    )
    .await;
    drop(db);

    // 7d window includes recent Claude & unpriced Antigravity, excludes 20d-old Pi.
    let week = tui_cost_json(&home, &["--range", "7d"]);
    assert_eq!(week["range"], "7d");
    assert_eq!(week["ledger_present"], true);
    assert_eq!(week["billed_spend_available"], false);
    assert_eq!(week["task_scope"], "claude_turns");
    assert_eq!(week["totals"]["estimated_cost_usd"], 3.5);
    assert_eq!(week["totals"]["estimated_tokens_saved"], 9_500);
    assert_eq!(week["totals"]["recorded_mcp_calls"], 1);
    assert_eq!(week["by_task"][0]["category"], "Coding");
    assert_eq!(week["by_task"][0]["turns"], 1);

    // Unpriced Antigravity model reports null USD rather than 0.0.
    let unpriced_model = week["by_model"]
        .as_array()
        .expect("by_model")
        .iter()
        .find(|row| row["model"] == "preview-unpriced")
        .expect("unpriced model row");
    assert!(unpriced_model["estimated_cost_usd"].is_null());
    assert_eq!(unpriced_model["recorded_tokens"], 4_500);

    // Lifetime (`--range all` alias) includes Pi, Copilot nano-AIU, and Augment subagent USD.
    let lifetime = tui_cost_json(&home, &["--range", "all"]);
    assert_eq!(lifetime["range"], "lifetime");
    assert_eq!(lifetime["totals"]["estimated_cost_usd"], 3.5);
    assert_eq!(lifetime["totals"]["reported_cost_usd"], 2.0); // 0.75 Pi + 1.25 Augment
    assert_eq!(
        lifetime["totals"]["copilot_nano_aiu"],
        constants::COPILOT_NANO_AIU
    );

    let copilot_agent = lifetime["by_agent"]
        .as_array()
        .expect("by_agent")
        .iter()
        .find(|row| row["agent"] == "copilot")
        .expect("copilot row");
    assert!(copilot_agent["estimated_cost_usd"].is_null());
    assert!(copilot_agent["reported_cost_usd"].is_null());
    assert_eq!(copilot_agent["credits"], constants::COPILOT_NANO_AIU);
    assert_eq!(copilot_agent["credit_unit"], "nano_aiu");

    let charted_usd = |report: &Value| -> f64 {
        report["buckets"]
            .as_array()
            .expect("buckets")
            .iter()
            .filter_map(|bucket| bucket["reported_cost_usd"].as_f64())
            .sum()
    };
    assert_eq!(charted_usd(&lifetime), 2.0);

    // Removing the local Augment directory hides its cached subagent spend,
    // including from the chart that still holds Pi's reported spend.
    fs::remove_dir_all(home.path().join(".augment")).expect("remove augment dir");
    let after_removal = tui_cost_json(&home, &["--range", "lifetime"]);
    assert_eq!(after_removal["totals"]["reported_cost_usd"], 0.75);
    assert_eq!(charted_usd(&after_removal), 0.75);
    let augment_agent = after_removal["by_agent"]
        .as_array()
        .expect("by_agent")
        .iter()
        .find(|row| row["agent"] == "augment")
        .expect("augment row");
    assert_eq!(augment_agent["coverage"], "absent");
    assert!(augment_agent["reported_cost_usd"].is_null());

    // Ordinary `tokensave cost` CLI keeps its non-interactive default table output.
    let legacy = run_cost(&home, &["cost", "all"]);
    assert!(legacy.status.success());
    let stdout = String::from_utf8_lossy(&legacy.stdout);
    assert!(stdout.contains("Period"), "{stdout}");
    assert!(stdout.contains("Coverage:"), "{stdout}");
}
