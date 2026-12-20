use std::path::Path;
use tempfile::TempDir;
use tokensave::accounting::CoverageState;
use tokensave::monitor::{cost_panel_lines, CostCache};

/// Helper: write an entry to a specific mmap dir.
fn write(dir: &Path, project: &Path, prefix: &str, tool: &str, delta: u64, before: u64) {
    tokensave::monitor::write_entry_to(dir, project, prefix, tool, delta, before);
}

/// Helper: open reader at a specific mmap dir.
fn reader(dir: &Path) -> tokensave::monitor::MmapReader {
    tokensave::monitor::MmapReader::open_at(dir).unwrap()
}

#[test]
fn test_write_and_read_entry() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        63_102,
        290_000,
    );

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 1);

    let entry = r.entry(0).unwrap();
    assert_eq!(entry.prefix, "tokensave");
    assert_eq!(entry.tool_name, "tokensave_context");
    assert_eq!(entry.delta, 63_102);
    assert_eq!(entry.before, 290_000);
    assert!(entry.timestamp > 0);
    assert!(!entry.project.is_empty());
}

#[test]
fn test_ring_buffer_wraps() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    for i in 0..260u64 {
        write(
            dir.path(),
            project.path(),
            "tokensave",
            "tokensave_search",
            i + 1,
            i * 10,
        );
    }

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 260);

    // Slot 0 should now have entry 256 (index 256, delta=257)
    let entry = r.entry(0).unwrap();
    assert_eq!(entry.delta, 257);

    // Slot 3 should have entry 259 (index 259, delta=260)
    let entry = r.entry(3).unwrap();
    assert_eq!(entry.delta, 260);
}

#[test]
fn test_write_entry_accumulates() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        100,
        500,
    );
    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_search",
        50,
        200,
    );

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 2);

    let e0 = r.entry(0).unwrap();
    let e1 = r.entry(1).unwrap();
    assert_eq!(e0.delta + e1.delta, 150);
}

#[test]
fn test_entry_label_format() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        42,
        100,
    );

    let r = reader(dir.path());
    let entry = r.entry(0).unwrap();
    let label = entry.label();
    assert!(label.starts_with("tokensave - "), "got: {label}");
    assert!(label.ends_with(" - tokensave_context"), "got: {label}");
}

#[test]
fn test_tool_name_truncation() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    let long_name = "a".repeat(100);
    write(dir.path(), project.path(), "tokensave", &long_name, 42, 100);

    let r = reader(dir.path());
    let entry = r.entry(0).unwrap();
    // Should be truncated to 31 chars (32 bytes with null)
    assert_eq!(entry.tool_name.len(), 31);
}

#[test]
fn test_multiple_projects() {
    let dir = TempDir::new().unwrap();
    let project_a = TempDir::with_prefix("alpha").unwrap();
    let project_b = TempDir::with_prefix("bravo").unwrap();

    write(
        dir.path(),
        project_a.path(),
        "tokensave",
        "tokensave_context",
        100,
        500,
    );
    write(
        dir.path(),
        project_b.path(),
        "tokensave",
        "tokensave_search",
        200,
        600,
    );

    let r = reader(dir.path());
    assert_eq!(r.write_idx(), 2);

    let e0 = r.entry(0).unwrap();
    let e1 = r.entry(1).unwrap();
    assert_ne!(e0.project, e1.project);
}

#[test]
fn test_different_prefixes() {
    let dir = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();

    write(
        dir.path(),
        project.path(),
        "tokensave",
        "tokensave_context",
        100,
        500,
    );
    write(
        dir.path(),
        project.path(),
        "othertool",
        "do_stuff",
        200,
        600,
    );

    let r = reader(dir.path());
    let e0 = r.entry(0).unwrap();
    let e1 = r.entry(1).unwrap();
    assert_eq!(e0.prefix, "tokensave");
    assert_eq!(e1.prefix, "othertool");
}

// ── cost_panel_lines tests ────────────────────────────────────────────

fn base_cache() -> CostCache {
    CostCache {
        today_cost: 0.0,
        week_cost: 0.0,
        tokens_saved: 0,
        efficiency_pct: 0.0,
        top_model: String::new(),
        top_model_cost: 0.0,
        today_credits: None,
        week_credits: None,
        week_droid_tokens: 0,
        droid_state: CoverageState::Absent,
        today_aiu: None,
        week_aiu: None,
        copilot_state: CoverageState::Absent,
        today_augment_cost: 0.0,
        week_augment_cost: 0.0,
        augment_state: CoverageState::Absent,
        last_refresh: std::time::Instant::now(),
        ..CostCache::new()
    }
}

/// Copilot AIU activity appends a compact segment to the coverage line, and
/// nano-AIU is rendered as whole AIU (900_000_000_000 nano = 900 AIU).
#[test]
fn copilot_aiu_appends_segment_to_coverage_line() {
    let cache = CostCache {
        today_aiu: Some(900_000_000_000),
        week_aiu: Some(1_500_000_000_000),
        copilot_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    assert_eq!(lines.len(), 3);
    let line2 = &lines[1];
    assert!(line2.contains("Copilot: 900 AIU today"), "got: {line2}");
    assert!(line2.contains("1.5k 7d"), "got: {line2}");
    assert!(
        !line2.contains('$'),
        "coverage line must not contain USD: {line2}"
    );
}

/// With Droid absent but Copilot active, the segment still appends after the
/// Claude-local base text.
#[test]
fn copilot_segment_appends_when_droid_absent() {
    let cache = CostCache {
        today_aiu: Some(0),
        week_aiu: Some(900_000_000_000),
        copilot_state: CoverageState::Partial,
        droid_state: CoverageState::Absent,
        ..base_cache()
    };
    let line2 = &cost_panel_lines(&cache)[1];
    assert!(
        line2.starts_with("  Coverage: Claude local; Droid absent"),
        "got: {line2}"
    );
    assert!(
        line2.contains("Copilot: 0 AIU today | 900 7d (partial source, checkpoint timestamp)"),
        "got: {line2}"
    );
}

/// A missing Copilot source does not alter a Droid coverage line.
#[test]
fn copilot_absence_leaves_droid_coverage_line_unchanged() {
    let cache = CostCache {
        today_credits: Some(100),
        week_credits: Some(500),
        week_aiu: None,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let droid_line = &cost_panel_lines(&cache)[1];
    assert!(droid_line.starts_with("  Droid:"), "{droid_line}");
    assert!(!droid_line.contains("Copilot"), "{droid_line}");
}

#[test]
fn droid_monitor_preserves_existing_cost_labels() {
    let cache = CostCache {
        today_cost: 1.0,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);

    assert!(
        lines[0].starts_with("  USD spent: "),
        "Droid-present cost label changed: {}",
        lines[0]
    );
    assert!(
        lines[2].contains("Top priced model:"),
        "Droid-present model label changed: {}",
        lines[2]
    );
}

#[test]
fn copilot_partial_without_weekly_usage_keeps_panel_and_discloses_coverage() {
    let cache = CostCache {
        copilot_state: CoverageState::Partial,
        ..base_cache()
    };

    assert!(cache.has_activity(), "partial source coverage is activity");
    let line2 = &cost_panel_lines(&cache)[1];
    assert!(
        line2.contains("Copilot partial; no usage in range"),
        "got: {line2}"
    );
}

#[test]
fn copilot_complete_without_weekly_usage_keeps_panel_and_discloses_coverage() {
    let cache = CostCache {
        copilot_state: CoverageState::Complete,
        ..base_cache()
    };

    assert!(cache.has_activity(), "complete source coverage is activity");
    let line2 = &cost_panel_lines(&cache)[1];
    assert!(
        line2.contains("Copilot complete; no usage in range"),
        "got: {line2}"
    );
}

#[test]
fn absent_copilot_source_does_not_render_stale_cached_aiu() {
    let cache = CostCache {
        week_aiu: Some(900_000_000_000),
        copilot_state: CoverageState::Absent,
        ..base_cache()
    };

    assert!(
        !cache.has_activity(),
        "stale Copilot usage must not show panel"
    );
    let lines = cost_panel_lines(&cache);
    assert_eq!(
        lines.len(),
        2,
        "stale Copilot data must not add a panel line"
    );
    assert!(lines.iter().all(|line| !line.contains("Copilot")));
}

/// Droid credits and raw tokens render as lowercase compact notation (2.9k, 24.6k).
#[test]
fn droid_credits_and_tokens_formatted_compact_lowercase() {
    let cache = CostCache {
        today_credits: Some(2_900),
        week_credits: Some(2_900),
        week_droid_tokens: 24_600,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        droid_line.contains("2.9k"),
        "expected 2.9k in droid line, got: {droid_line}"
    );
    assert!(
        droid_line.contains("24.6k"),
        "expected 24.6k in droid line, got: {droid_line}"
    );
}

/// Droid line must never contain a dollar sign.
#[test]
fn droid_line_contains_no_dollar_sign() {
    let cache = CostCache {
        today_credits: Some(100),
        week_credits: Some(500),
        week_droid_tokens: 10_000,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        !droid_line.contains('$'),
        "droid line must not contain '$': {droid_line}"
    );
}

/// Panel has_activity returns true when only credits are present (no USD).
#[test]
fn has_activity_true_for_droid_only_credits() {
    let cache = CostCache {
        today_credits: None,
        week_credits: Some(500),
        week_droid_tokens: 0,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    assert!(
        cache.has_activity(),
        "expected has_activity=true when week_credits > 0"
    );
}

/// Panel has_activity returns true when only raw droid tokens are present.
#[test]
fn has_activity_true_for_droid_only_tokens() {
    let cache = CostCache {
        week_droid_tokens: 1000,
        droid_state: CoverageState::Partial,
        ..base_cache()
    };
    assert!(
        cache.has_activity(),
        "expected has_activity=true when week_droid_tokens > 0"
    );
}

/// Panel has_activity returns false when everything is zero.
#[test]
fn has_activity_false_when_all_zero() {
    let cache = base_cache();
    assert!(
        !cache.has_activity(),
        "expected has_activity=false for empty cache"
    );
}

/// Partial coverage renders 'credits n/a' when week_credits is None.
#[test]
fn droid_partial_coverage_renders_credits_na() {
    let cache = CostCache {
        week_droid_tokens: 5_000,
        droid_state: CoverageState::Partial,
        ..base_cache() // week_credits: None
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        droid_line.contains("credits n/a"),
        "partial line should contain 'credits n/a': {droid_line}"
    );
    assert!(
        droid_line.contains("partial"),
        "partial line should contain 'partial': {droid_line}"
    );
    assert!(
        !droid_line.contains('$'),
        "partial droid line must not contain '$': {droid_line}"
    );
}

/// Regression: global Partial state + valid window credits renders credits (not n/a)
/// and includes "partial source" in the parenthetical.
#[test]
fn partial_global_with_valid_window_credits_renders_credits_and_partial_source() {
    let cache = CostCache {
        today_credits: Some(300),
        week_credits: Some(1_500),
        week_droid_tokens: 8_000,
        droid_state: CoverageState::Partial,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        !droid_line.contains("credits n/a"),
        "should render actual credits when week_credits is Some: {droid_line}"
    );
    assert!(
        droid_line.contains("1.5k"),
        "should show week credit count: {droid_line}"
    );
    assert!(
        droid_line.contains("partial source"),
        "should label partial source in parenthetical: {droid_line}"
    );
    assert!(
        !droid_line.contains('$'),
        "droid line must not contain '$': {droid_line}"
    );
}

/// Regression: global Partial state + missing window credits (None) remains 'credits n/a'.
#[test]
fn partial_global_with_missing_window_credits_renders_na() {
    let cache = CostCache {
        week_droid_tokens: 3_000,
        droid_state: CoverageState::Partial,
        ..base_cache() // week_credits: None
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(
        droid_line.contains("credits n/a"),
        "should render 'credits n/a' when week_credits is None: {droid_line}"
    );
}

#[test]
fn complete_droid_source_without_week_usage_is_not_partial() {
    let cache = CostCache {
        today_cost: 1.0,
        week_cost: 2.0,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(droid_line.contains("no usage in 7d"), "{droid_line}");
    assert!(!droid_line.contains("partial"), "{droid_line}");
}

#[test]
fn complete_droid_source_with_tokens_and_no_credits_is_not_partial() {
    let cache = CostCache {
        week_droid_tokens: 2_000,
        droid_state: CoverageState::Complete,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    let droid_line = &lines[1];
    assert!(droid_line.contains("credits n/a"), "{droid_line}");
    assert!(droid_line.contains("2.0k raw tokens"), "{droid_line}");
    assert!(!droid_line.contains("partial"), "{droid_line}");
}

/// Without a Droid source, preserve the pre-Droid monitor exactly.
#[test]
fn droid_absent_preserves_legacy_monitor_lines() {
    let cache = CostCache {
        today_cost: 1.23,
        week_cost: 5.67,
        tokens_saved: 100_000,
        efficiency_pct: 25.0,
        top_model: "claude-opus-4".to_string(),
        top_model_cost: 1.11,
        ..base_cache()
    };
    let lines = cost_panel_lines(&cache);
    assert_eq!(lines.len(), 2, "got: {lines:?}");
    assert_eq!(lines[0], "  Spent: $1.23 today | $5.67 7d    Saved: 100.0k");
    assert_eq!(
        lines[1],
        "  Efficiency: 25%    Top model: claude-opus-4 ($1.11)"
    );
}

/// Top-priced model shows 'n/a' when no model is set.
#[test]
fn efficiency_line_shows_na_when_no_model() {
    let cache = base_cache();
    let lines = cost_panel_lines(&cache);
    let eff_line = lines.last().expect("efficiency line");
    assert!(
        eff_line.contains("n/a"),
        "efficiency line should show n/a when no top model: {eff_line}"
    );
}

/// Narrow-width truncation keeps lines within the character limit.
#[test]
fn narrow_width_truncation_respects_limit() {
    use tokensave::monitor::truncate_to_chars;
    let long_line = "  USD spent: $1.23 today | $5.67 7d    Saved: 100.0k";
    let truncated = truncate_to_chars(long_line, 20);
    assert_eq!(
        truncated.chars().count(),
        20,
        "truncated to 20 chars: {truncated:?}"
    );
}

/// Truncation returns original when within limit.
#[test]
fn truncation_noop_when_within_limit() {
    use tokensave::monitor::truncate_to_chars;
    let line = "short";
    let truncated = truncate_to_chars(line, 80);
    assert_eq!(truncated, line);
}

// ── State, non-TTY CLI, and Ratatui TestBackend tests ────────────────

#[test]
fn monitor_state_aggregates_ring_entries_and_ranks_recency() {
    use tokensave::monitor::{LogRowKind, MonitorAction, MonitorState, RecencyRank};

    let dir = TempDir::new().unwrap();
    let proj_alpha = dir.path().join("alpha");
    let proj_bravo = dir.path().join("bravo");
    std::fs::create_dir_all(&proj_alpha).unwrap();
    std::fs::create_dir_all(&proj_bravo).unwrap();

    write(
        dir.path(),
        &proj_bravo,
        "tokensave",
        "tokensave_search",
        400,
        1_000,
    );
    write(
        dir.path(),
        &proj_alpha,
        "tokensave",
        "tokensave_context",
        1_250,
        5_000,
    );
    write(
        dir.path(),
        &proj_alpha,
        "tokensave",
        "tokensave_read",
        350,
        900,
    );
    write(
        dir.path(),
        &proj_bravo,
        "tokensave",
        "tokensave_search",
        600,
        1_500,
    );

    let r = reader(dir.path());
    let (initial, mut last_idx) = r.collect_initial_entries();
    assert_eq!(last_idx, 4);

    let mut state = MonitorState::new();
    state.ingest_initial(&initial);

    let rows = state.all_rows();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0].kind, LogRowKind::ProjectHeader);
    assert_eq!(rows[0].text, "alpha (1,600)");
    assert_eq!(rows[1].text, "  tokensave_context  1,250");
    assert_eq!(rows[1].recency, RecencyRank::Third);
    assert_eq!(rows[2].text, "  tokensave_read  350");
    assert_eq!(rows[2].recency, RecencyRank::Second);
    assert_eq!(rows[3].text, "bravo (1,000)");
    assert_eq!(rows[4].text, "  tokensave_search  1,000");
    assert_eq!(rows[4].recency, RecencyRank::Latest);
    assert_eq!(rows[5].kind, LogRowKind::GrandTotal);
    assert_eq!(rows[5].text, "TOTAL  2,600");

    // Live write updates existing bucket incrementally without duplicating rows.
    write(
        dir.path(),
        &proj_alpha,
        "tokensave",
        "tokensave_context",
        750,
        2_000,
    );
    let mut r = r;
    r.refresh().unwrap();
    let delta_entries = r.collect_new_entries(&mut last_idx);
    assert!(state.ingest_live(&delta_entries));
    let updated = state.all_rows();
    assert_eq!(updated[0].text, "alpha (2,350)");
    assert_eq!(updated[1].text, "  tokensave_context  2,000");
    assert_eq!(updated[1].recency, RecencyRank::Latest);
    assert_eq!(updated[5].text, "TOTAL  3,350");

    assert!(state.apply_action(MonitorAction::Reset));
    assert_eq!(state.all_rows().len(), 1);
    assert_eq!(state.all_rows()[0].text, "TOTAL  0");
}

#[test]
fn monitor_alias_and_tui_monitor_share_noninteractive_behavior() {
    use std::process::{Command, Stdio};

    let home = TempDir::new().unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_tokensave"))
            .args(args)
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
            .stdin(Stdio::null())
            .output()
            .expect("spawn tokensave monitor");

        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?} emitted terminal output");
        String::from_utf8(output.stderr).expect("monitor error should be UTF-8")
    };

    let alias = run(&["monitor"]);
    let tui = run(&["tui", "monitor"]);
    let alias_error = alias
        .strip_prefix("Monitor error: ")
        .expect("monitor error prefix");
    let tui_error = tui.strip_prefix("TUI error: ").expect("TUI error prefix");
    assert_eq!(alias_error, tui_error);
    assert!(alias_error.contains("`tokensave monitor --json`"));
    #[cfg(feature = "tui")]
    assert!(alias_error.contains("interactive terminal (TTY)"));
    #[cfg(not(feature = "tui"))]
    assert!(alias_error.contains("built without the `tui` feature"));
    assert!(!home.path().join(".tokensave").exists());
}

#[test]
fn tui_routes_reject_pipes_without_opening_the_activity_feed() {
    use std::process::{Command, Stdio};

    let home = TempDir::new().unwrap();
    for args in [
        &["tui"][..],
        &["tui", "overview"],
        &["tui", "monitor"],
        &["tui", "unknown-view"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tokensave"))
            .args(args)
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
            .stdin(Stdio::null())
            .output()
            .expect("spawn tokensave tui");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.stdout.is_empty(), "{args:?} emitted terminal output");
        if args.last() == Some(&"unknown-view") {
            assert_eq!(output.status.code(), Some(2), "{stderr}");
            assert!(stderr.contains("unknown-view"), "{stderr}");
        } else {
            assert_eq!(output.status.code(), Some(1), "{stderr}");
            assert!(stderr.contains("tokensave monitor --json"), "{stderr}");
            #[cfg(feature = "tui")]
            assert!(stderr.contains("interactive terminal (TTY)"), "{stderr}");
            #[cfg(not(feature = "tui"))]
            assert!(
                stderr.contains("built without the `tui` feature"),
                "{stderr}"
            );
        }
    }
    assert!(!home.path().join(".tokensave").join("monitor.mmap").exists());
}

#[test]
fn monitor_json_runs_without_tty_and_bounds_project_details() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(".tokensave");
    for (project, tool, tokens) in [
        ("alpha", "tokensave_context", 80),
        ("alpha", "tokensave_search", 20),
        ("bravo", "tokensave_context", 300),
    ] {
        write(
            &dir,
            &home.path().join(project),
            "tokensave",
            tool,
            tokens,
            500,
        );
    }

    let run = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_tokensave"))
            .arg("monitor")
            .args(args)
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .current_dir(home.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.stdout.contains(&0x1b));
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };

    let all = run(&["--json", "--limit", "1"]);
    assert_eq!(all["schema_version"], 1);
    assert_eq!(all["activity_window"], "retained_ring");
    assert_eq!(all["project_count"], 2);
    assert_eq!(all["projects"].as_array().unwrap().len(), 1);
    assert_eq!(all["projects"][0]["name"], "bravo");
    assert_eq!(all["tools"][0]["estimated_tokens_saved"], 380);
    assert!(all["accounting"]["efficiency_percent"].is_null());
    assert!(all["accounting"]["today_utc"]["estimated_cost_usd"].is_null());
    assert!(all.get("history").is_none());

    let filtered = run(&["--json", "--project", "alpha"]);
    assert_eq!(filtered["project_count"], 1);
    assert_eq!(filtered["projects"][0]["estimated_tokens_saved"], 100);
    assert_eq!(filtered["tools"][0]["estimated_tokens_saved"], 80);
    assert_eq!(filtered["tools"][1]["name"], "tokensave_search");

    use tokensave::profile::{recorder::Sample, storage::Store, IndexPhase, McpPhase, Recorder};
    let recorder = Recorder::new();
    recorder.record(
        McpPhase::GraphTraversal.into(),
        Sample {
            inclusive_us: 2_000,
            ..Sample::default()
        },
    );
    recorder.record(
        IndexPhase::Total.into(),
        Sample {
            inclusive_us: 10_000,
            ..Sample::default()
        },
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    Store::new(dir.join("profile"), 7, 64 * 1024)
        .flush(&recorder.drain(), now)
        .unwrap();
    let history = run(&["--json", "--range", "7d", "--limit", "1"]);
    assert_eq!(history["history"]["range"], "7d");
    assert_eq!(history["history"]["bucket_seconds"], 86_400);
    assert_eq!(history["history"]["buckets"].as_array().unwrap().len(), 7);
    assert!(history["history"]["buckets"][0]["estimated_cost_usd"].is_null());
    let performance = history["history"]["performance"].as_array().unwrap();
    assert_eq!(performance.len(), 2);
    assert!(performance
        .iter()
        .any(|row| row["operation"] == "mcp.graph_traversal" && row["mean_ms"] == 2.0));
    assert!(performance
        .iter()
        .any(|row| row["operation"] == "index.total" && row["mean_ms"] == 10.0));
    assert!(performance.iter().all(|row| row["p95_ms"].is_null()));
}

#[test]
fn monitor_json_describes_missing_activity() {
    let home = TempDir::new().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .args(["monitor", "--json"])
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .current_dir(home.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let snapshot: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(snapshot["activity_status"], "missing");
    assert!(snapshot["oldest_event_unix_seconds"].is_null());
    assert_eq!(snapshot["project_count"], 0);
    assert_eq!(snapshot["tool_count"], 0);
}

#[test]
fn monitor_json_retains_zero_savings_event_metadata() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(".tokensave");
    write(
        &dir,
        &home.path().join("alpha"),
        "tokensave",
        "tokensave_context",
        0,
        500,
    );
    let timestamp = reader(&dir).entry(0).unwrap().timestamp;
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .args(["monitor", "--json"])
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .current_dir(home.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let snapshot: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(snapshot["activity_status"], "available");
    assert_eq!(snapshot["oldest_event_unix_seconds"], timestamp);
    assert_eq!(snapshot["newest_event_unix_seconds"], timestamp);
    assert_eq!(snapshot["estimated_tokens_saved"], 0);
    assert_eq!(snapshot["project_count"], 0);
    assert_eq!(snapshot["tool_count"], 0);
}

#[cfg(feature = "tui")]
mod ratatui_widget_tests {
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use tokensave::monitor::{
        classify_event, Dashboard, MonitorAction, MonitorEntry, MonitorState,
    };

    fn entry(project: &str, tool: &str, delta: u64) -> MonitorEntry {
        MonitorEntry {
            prefix: "tokensave".to_owned(),
            project: project.to_owned(),
            tool_name: tool.to_owned(),
            delta,
            before: delta * 3,
            timestamp: 1_700_000_000,
        }
    }

    fn draw(
        terminal: &mut Terminal<TestBackend>,
        dashboard: &mut Dashboard,
        state: &MonitorState,
        cache: &CostCache,
    ) -> String {
        terminal
            .draw(|frame| dashboard.render(frame, state, cache))
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..buf.area().height)
            .map(|y| {
                (0..buf.area().width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(dashboard: &mut Dashboard, state: &mut MonitorState, code: KeyCode) {
        let action = classify_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        assert!(dashboard.apply_action(action, state));
    }

    #[test]
    fn dashboard_resizes_with_shared_totals_and_honest_cost_labels() {
        let mut state = MonitorState::new();
        state.ingest_live(&[
            entry("alpha", "tokensave_context", 600),
            entry("bravo", "tokensave_context", 300),
            entry("bravo", "tokensave_search", 100),
        ]);
        let cache = CostCache {
            today_cost: 4.63,
            week_cost: 301.0,
            reported_pi_costs: [Some(1.0), Some(1.0)],
            today_augment_cost: 0.63,
            week_augment_cost: 1.0,
            augment_state: CoverageState::Partial,
            coverage: ["augment", "claude", "codex", "copilot", "droid", "pi"]
                .map(|agent| tokensave::accounting::parser::SourceCoverage {
                    agent,
                    state: CoverageState::Partial,
                    sessions: 1,
                })
                .into(),
            tokens_saved: 1_000,
            savings_present: true,
            estimated_costs: [Some(3.0), Some(299.0)],
            refreshed_at: Some(1_700_000_000),
            ..base_cache()
        };
        let mut dashboard = Dashboard::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for (width, height) in [(80, 24), (120, 40), (200, 50)] {
            terminal.backend_mut().resize(width, height);
            let screen = draw(&mut terminal, &mut dashboard, &state, &cache);
            for expected in [
                "TokenSave Monitor",
                "Updated 22:13 UTC",
                "Est. USD today UTC",
                "$3.00",
                "$299.00",
                "1.0k tokens",
                "N/A",
                "augment partial",
                "$0.63",
                "Projects",
                "Tools",
                "alpha",
                "tokensave_context",
                "900",
            ] {
                assert!(
                    screen.contains(expected),
                    "missing {expected} in {width}×{height}\n{screen}"
                );
            }
        }
        terminal.backend_mut().resize(44, 24);
        let screen = draw(&mut terminal, &mut dashboard, &state, &cache);
        assert!(screen.contains("Pi reported USD $1.00 / $1.00"), "{screen}");
        assert!(
            screen.contains("Augment subagent USD $0.63 / $1.00"),
            "{screen}"
        );
        for (width, height) in [(34, 10), (24, 3), (16, 1), (0, 0)] {
            terminal.backend_mut().resize(width, height);
            draw(&mut terminal, &mut dashboard, &state, &cache);
        }
    }

    #[test]
    fn dashboard_keeps_selection_through_sort_refresh_and_drilldown() {
        let mut state = MonitorState::new();
        state.ingest_live(&[
            entry("alpha", "tokensave_context", 600),
            entry("bravo", "tokensave_search", 300),
        ]);
        let mut dashboard = Dashboard::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let cache = base_cache();
        draw(&mut terminal, &mut dashboard, &state, &cache);

        let release = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Down,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(classify_event(&release), MonitorAction::Noop);
        key(&mut dashboard, &mut state, KeyCode::Down);
        key(&mut dashboard, &mut state, KeyCode::Char('s'));
        state.ingest_live(&[entry("aardvark", "tokensave_read", 900)]);
        draw(&mut terminal, &mut dashboard, &state, &cache);
        key(&mut dashboard, &mut state, KeyCode::Enter);

        let details = draw(&mut terminal, &mut dashboard, &state, &cache);
        assert!(details.contains("Tools · bravo"));
        assert!(details.contains("tokensave_search"));
        assert!(!details.contains("tokensave_context"));
        key(&mut dashboard, &mut state, KeyCode::Tab);
        key(&mut dashboard, &mut state, KeyCode::Home);
        key(&mut dashboard, &mut state, KeyCode::Enter);
        let details = draw(&mut terminal, &mut dashboard, &state, &cache);
        assert!(details.contains("Tools · aardvark"));
        key(&mut dashboard, &mut state, KeyCode::Esc);
        assert!(
            draw(&mut terminal, &mut dashboard, &state, &cache).contains("Tools · All projects")
        );
        key(&mut dashboard, &mut state, KeyCode::Char('?'));
        assert!(draw(&mut terminal, &mut dashboard, &state, &cache).contains("Keyboard shortcuts"));
        key(&mut dashboard, &mut state, KeyCode::Esc);
        assert!(dashboard.apply_action(MonitorAction::Reset, &mut state));
        assert!(
            draw(&mut terminal, &mut dashboard, &state, &cache).contains("No observed activity")
        );
    }
}
