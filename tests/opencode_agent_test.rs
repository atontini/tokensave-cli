use std::path::Path;
use std::sync::Mutex;

use tempfile::TempDir;
use tokensave::agents::{
    AgentIntegration, DoctorCounters, HealthcheckContext, InstallContext, InstallScope,
    OpenCodeIntegration,
};

mod common;
use common::{make_install_ctx as make_ctx, read_json};

// `TOKENSAVE_OPENCODE_VERSION` is a process-global env var that
// `opencode_major_version` reads (#689). Cargo runs tests in parallel within
// a binary, so every test here holds this lock while pinning the version.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn env_v1() -> std::sync::MutexGuard<'static, ()> {
    let guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("TOKENSAVE_OPENCODE_VERSION", "1");
    guard
}

fn env_v2() -> std::sync::MutexGuard<'static, ()> {
    let guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("TOKENSAVE_OPENCODE_VERSION", "2.0.28");
    guard
}

fn opencode_config_path(home: &Path) -> std::path::PathBuf {
    home.join(".config").join("opencode").join("opencode.json")
}

fn opencode_prompt_path(home: &Path) -> std::path::PathBuf {
    // Mirrors the logic: if .config/opencode exists, use it
    let modern = home.join(".config").join("opencode").join("AGENTS.md");
    if modern.exists() || home.join(".config").join("opencode").exists() {
        return modern;
    }
    home.join("AGENTS.md")
}

/// Path to the managed tokensave rules file, colocated with opencode.json.
fn opencode_rules_path(home: &Path) -> std::path::PathBuf {
    opencode_config_path(home)
        .parent()
        .unwrap()
        .join("tokensave.md")
}

#[cfg(unix)]
#[test]
fn v2_global_install_keeps_rules_with_xdg_config_and_cleans_up_split_installs() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let xdg = home.path().join("custom-config");
    let config_dir = xdg.join("opencode");
    let default_rules = home.path().join(".config/opencode/AGENTS.md");
    let xdg_rules = config_dir.join("AGENTS.md");
    let default_user_rules = "# Default user rules\n";
    let xdg_user_rules = "# Custom user rules\n";
    std::fs::create_dir_all(default_rules.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(&default_rules, default_user_rules).unwrap();
    std::fs::write(&xdg_rules, xdg_user_rules).unwrap();

    let run = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_tokensave"))
            .args(args)
            .current_dir(project.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .env("TOKENSAVE_USER_CONFIG_DIR", home.path().join("tokensave"))
            .env("TOKENSAVE_OPENCODE_VERSION", "2.0.28")
            .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
            .env("TOKENSAVE_UPDATE_CHECK", "off")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "tokensave {args:?} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    run(&["install", "--agent", "opencode", "--git-hook", "no"]);
    let config = read_json(&config_dir.join("opencode.json"));
    assert!(config.pointer("/mcp/servers/tokensave").is_some());
    let installed_rules = std::fs::read_to_string(&xdg_rules).unwrap();
    assert!(installed_rules.contains("tokensave rules begin (agent: opencode,"));
    assert!(installed_rules.starts_with(xdg_user_rules));
    assert_eq!(
        std::fs::read_to_string(&default_rules).unwrap(),
        default_user_rules
    );

    // Simulate an RC6 install that also left an owned block in the old path.
    let managed_block = installed_rules.split_once("\n\n").unwrap().1;
    std::fs::write(
        &default_rules,
        format!("{default_user_rules}\n{managed_block}"),
    )
    .unwrap();
    run(&["uninstall", "--agent", "opencode", "--keep-git-hooks"]);
    assert!(read_json(&config_dir.join("opencode.json"))
        .pointer("/mcp/servers/tokensave")
        .is_none());
    assert_eq!(
        std::fs::read_to_string(&xdg_rules).unwrap().trim_end(),
        xdg_user_rules.trim_end()
    );
    assert_eq!(
        std::fs::read_to_string(&default_rules).unwrap().trim_end(),
        default_user_rules.trim_end()
    );
}

// ===========================================================================
// Install content verification
// ===========================================================================

#[test]
fn test_install_creates_opencode_json() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let config_path = opencode_config_path(home);
    assert!(config_path.exists(), "opencode.json should be created");

    let config = read_json(&config_path);
    let ts = &config["mcp"]["tokensave"];
    assert!(ts.is_object(), "mcp.tokensave should be an object");
    assert_eq!(
        ts["type"].as_str().unwrap(),
        "local",
        "type should be local"
    );

    let command: Vec<&str> = ts["command"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        command,
        vec!["/usr/local/bin/tokensave", "serve"],
        "command should be [bin, \"serve\"]"
    );

    let instructions: Vec<&str> = config["instructions"]
        .as_array()
        .expect("instructions array should be created")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    // Global installs must use an absolute path: OpenCode resolves a bare
    // relative entry by globbing upward from the *project* currently being
    // worked on, not from opencode.json's own directory, so a plain
    // "tokensave.md" here would never actually resolve to the global file.
    let expected = opencode_rules_path(home);
    assert_eq!(
        instructions,
        vec![expected.to_string_lossy()],
        "instructions should reference the managed rules file by absolute path"
    );
}

#[test]
fn test_install_creates_managed_rules_file() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    // Issue #256: rules live in a tokensave-owned managed file referenced from
    // opencode.json's "instructions" array, not appended to AGENTS.md.
    assert!(
        !opencode_prompt_path(home).exists(),
        "install should not create/touch AGENTS.md"
    );

    let rules_path = opencode_rules_path(home);
    assert!(rules_path.exists(), "managed rules file should be created");

    let content = std::fs::read_to_string(&rules_path).unwrap();
    assert!(
        content.contains("## Prefer tokensave MCP tools"),
        "managed rules file should contain the tokensave rules marker"
    );
    assert!(
        content.contains("tokensave_context"),
        "managed rules file should mention tokensave tools"
    );
}

#[test]
fn test_install_preserves_existing_opencode_json() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Pre-populate opencode.json with existing content
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{"theme": "dark", "mcp": {"other-tool": {"type": "local", "command": ["other"]}}}"#,
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let config = read_json(&config_path);
    assert_eq!(
        config["theme"].as_str().unwrap(),
        "dark",
        "existing settings should be preserved"
    );
    assert!(
        config["mcp"]["other-tool"].is_object(),
        "existing MCP server should be preserved"
    );
    assert!(
        config["mcp"]["tokensave"].is_object(),
        "tokensave should be added"
    );
}

#[test]
fn test_install_idempotent_opencode_json() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);

    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.install(&ctx).unwrap();

    let config = read_json(&opencode_config_path(home));
    let mcp = config["mcp"].as_object().unwrap();
    let ts_count = mcp.keys().filter(|k| *k == "tokensave").count();
    assert_eq!(ts_count, 1, "tokensave should appear exactly once");
}

#[test]
fn test_install_idempotent_managed_rules_file() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);

    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.install(&ctx).unwrap();

    let content = std::fs::read_to_string(opencode_rules_path(home)).unwrap();
    let marker = "## Prefer tokensave MCP tools";
    let count = content.matches(marker).count();
    assert_eq!(
        count, 1,
        "marker should appear exactly once after double install, found {count}"
    );

    let config = read_json(&opencode_config_path(home));
    let instructions = config["instructions"].as_array().unwrap();
    assert_eq!(
        instructions.len(),
        1,
        "instructions array should not accumulate duplicate entries"
    );
}

#[test]
fn test_install_does_not_touch_existing_agents_md() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Create AGENTS.md with pre-existing content
    let config_dir = home.join(".config").join("opencode");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("AGENTS.md"),
        "## My Custom Rules\n\nAlways use TypeScript.\n",
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let content = std::fs::read_to_string(config_dir.join("AGENTS.md")).unwrap();
    assert_eq!(
        content, "## My Custom Rules\n\nAlways use TypeScript.\n",
        "AGENTS.md should be left untouched by install"
    );

    let rules_content = std::fs::read_to_string(config_dir.join("tokensave.md")).unwrap();
    assert!(
        rules_content.contains("Prefer tokensave MCP tools"),
        "managed rules file should contain tokensave rules"
    );
}

#[test]
fn test_install_migrates_legacy_agents_md_block() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Pre-populate AGENTS.md with the pre-#256 inline block.
    let config_dir = home.join(".config").join("opencode");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("AGENTS.md"),
        "## My Custom Rules\n\nAlways use TypeScript.\n\n\
        ## Prefer tokensave MCP tools\n\n\
        Before reading source files or scanning the codebase, use the tokensave MCP tools \
        (`tokensave_context`, `tokensave_search`, `tokensave_callers`, `tokensave_callees`, \
        `tokensave_impact`, `tokensave_node`, `tokensave_files`, `tokensave_affected`). \
        They provide instant semantic results from a pre-built knowledge graph and are \
        faster than file reads.\n",
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let content = std::fs::read_to_string(config_dir.join("AGENTS.md")).unwrap();
    assert!(
        !content.contains("Prefer tokensave MCP tools"),
        "install should strip the legacy inline block from AGENTS.md"
    );
    assert!(
        content.contains("My Custom Rules"),
        "install should preserve unrelated AGENTS.md content"
    );

    let rules_content = std::fs::read_to_string(config_dir.join("tokensave.md")).unwrap();
    assert!(
        rules_content.contains("Prefer tokensave MCP tools"),
        "managed rules file should contain the rules (no duplication, no loss)"
    );
}

// ===========================================================================
// Uninstall verification
// ===========================================================================

#[test]
fn test_uninstall_removes_mcp_from_config() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);

    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();

    let config_path = opencode_config_path(home);
    // When tokensave was the only content, file should be removed entirely
    if config_path.exists() {
        let config = read_json(&config_path);
        let has_tokensave = config.get("mcp").and_then(|v| v.get("tokensave")).is_some();
        assert!(!has_tokensave, "mcp.tokensave should be removed");
    }
}

#[test]
fn test_uninstall_removes_empty_config_file() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);

    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();

    let config_path = opencode_config_path(home);
    // Since tokensave was the only entry, the file should be deleted
    assert!(
        !config_path.exists(),
        "opencode.json should be deleted when empty"
    );
}

#[test]
fn test_uninstall_preserves_other_mcp_servers() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Pre-populate with another server
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{"mcp": {"other-tool": {"type": "local", "command": ["other"]}}}"#,
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();

    assert!(
        config_path.exists(),
        "config should still exist with other servers"
    );
    let config = read_json(&config_path);
    assert!(
        config["mcp"]["other-tool"].is_object(),
        "other server should be preserved"
    );
    let has_tokensave = config.get("mcp").and_then(|v| v.get("tokensave")).is_some();
    assert!(!has_tokensave, "tokensave should be removed");
}

#[test]
fn test_uninstall_removes_managed_rules_file() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);

    OpenCodeIntegration.install(&ctx).unwrap();
    let rules_path = opencode_rules_path(home);
    assert!(rules_path.exists());

    OpenCodeIntegration.uninstall(&ctx).unwrap();

    assert!(
        !rules_path.exists(),
        "managed rules file should be removed after uninstall"
    );
}

#[test]
fn test_uninstall_removes_instructions_entry() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Pre-populate with another server + another instructions entry.
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{"mcp": {"other-tool": {"type": "local", "command": ["other"]}}, "instructions": ["other.md"]}"#,
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();

    let config = read_json(&config_path);
    let instructions: Vec<&str> = config["instructions"]
        .as_array()
        .expect("instructions array should survive since other.md is still there")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        instructions,
        vec!["other.md"],
        "tokensave.md entry should be removed, other.md preserved"
    );
}

#[test]
fn test_uninstall_preserves_other_agents_md_content() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Create AGENTS.md with pre-existing content
    let config_dir = home.join(".config").join("opencode");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("AGENTS.md"),
        "## My Custom Rules\n\nAlways use TypeScript.\n",
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();

    let prompt_path = config_dir.join("AGENTS.md");
    assert!(prompt_path.exists(), "AGENTS.md should still exist");
    let content = std::fs::read_to_string(&prompt_path).unwrap();
    assert_eq!(
        content, "## My Custom Rules\n\nAlways use TypeScript.\n",
        "AGENTS.md should be untouched throughout install+uninstall"
    );
    assert!(
        !config_dir.join("tokensave.md").exists(),
        "managed rules file should be removed after uninstall"
    );
}

#[test]
fn test_uninstall_without_install_does_not_crash() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    // Should not panic or error
    OpenCodeIntegration.uninstall(&ctx).unwrap();
}

#[test]
fn test_uninstall_config_with_no_tokensave_is_noop() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Create opencode.json without tokensave
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{"mcp": {"something-else": {"type": "local", "command": ["x"]}}}"#,
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.uninstall(&ctx).unwrap();

    // File should remain with existing content
    let config = read_json(&config_path);
    assert!(config["mcp"]["something-else"].is_object());
}

// ===========================================================================
// Healthcheck verification
// ===========================================================================

#[test]
fn test_healthcheck_clean_install_no_issues() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert_eq!(dc.issues, 0, "clean OpenCode install should have no issues");
}

#[test]
fn test_healthcheck_missing_config_produces_warnings() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert!(
        dc.warnings > 0 || dc.issues > 0,
        "healthcheck on empty dir should report warnings or issues"
    );
}

#[test]
fn test_healthcheck_detects_missing_mcp_entry() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Create opencode.json without tokensave
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(&config_path, r#"{"theme": "dark"}"#).unwrap();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert!(dc.issues > 0, "healthcheck should detect missing MCP entry");
}

#[test]
fn test_healthcheck_detects_missing_serve_arg() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Create opencode.json with tokensave but no "serve" in command
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{"mcp": {"tokensave": {"type": "local", "command": ["/usr/local/bin/tokensave"]}}, "instructions": ["tokensave.md"]}"#,
    )
    .unwrap();

    // Also create the managed rules file so the prompt check passes
    std::fs::write(
        opencode_rules_path(home),
        "## Prefer tokensave MCP tools\ntokensave rules here\n",
    )
    .unwrap();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert!(
        dc.issues > 0,
        "healthcheck should detect missing 'serve' in command array"
    );
}

#[test]
fn test_healthcheck_detects_missing_managed_rules_file() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    std::fs::remove_file(opencode_rules_path(home)).unwrap();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert!(
        dc.issues > 0,
        "healthcheck should flag a missing managed rules file"
    );
}

#[test]
fn test_healthcheck_detects_missing_tokensave_rules_in_managed_file() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    // Overwrite the managed rules file without any mention of tokensave
    std::fs::write(
        opencode_rules_path(home),
        "## Some other content\n\nGeneric rules only.\n",
    )
    .unwrap();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert!(
        dc.issues > 0,
        "healthcheck should detect missing tokensave rules in the managed file"
    );
}

#[test]
fn test_healthcheck_detects_missing_instructions_entry() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    // Strip the instructions entry from opencode.json while leaving the
    // managed rules file itself in place.
    let config_path = opencode_config_path(home);
    let mut config = read_json(&config_path);
    config.as_object_mut().unwrap().remove("instructions");
    std::fs::write(&config_path, serde_json::to_string_pretty(&config).unwrap()).unwrap();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert!(
        dc.issues > 0,
        "healthcheck should detect a missing instructions entry"
    );
}

// ===========================================================================
// is_detected / has_tokensave
// ===========================================================================

#[test]
fn test_is_detected_empty_home() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    assert!(
        !OpenCodeIntegration.is_detected(home),
        "should not be detected on empty home"
    );
}

#[test]
fn test_is_detected_with_opencode_dir() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    std::fs::create_dir_all(home.join(".config").join("opencode")).unwrap();
    assert!(
        OpenCodeIntegration.is_detected(home),
        "should be detected when .config/opencode exists"
    );
}

#[test]
fn test_has_tokensave_before_install() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    assert!(
        !OpenCodeIntegration.has_tokensave(home),
        "has_tokensave should be false before install"
    );
}

#[test]
fn test_has_tokensave_after_install() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();
    assert!(
        OpenCodeIntegration.has_tokensave(home),
        "has_tokensave should be true after install"
    );
}

#[test]
fn test_has_tokensave_after_uninstall() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();
    assert!(
        !OpenCodeIntegration.has_tokensave(home),
        "has_tokensave should be false after uninstall"
    );
}

#[test]
fn test_has_tokensave_with_config_but_no_mcp() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Create opencode.json without mcp section
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(&config_path, r#"{"theme": "dark"}"#).unwrap();

    assert!(
        !OpenCodeIntegration.has_tokensave(home),
        "has_tokensave should be false when mcp section is missing"
    );
}

// ===========================================================================
// Name / ID
// ===========================================================================

#[test]
fn test_name_and_id() {
    let _env = env_v1();
    assert_eq!(OpenCodeIntegration.name(), "OpenCode");
    assert_eq!(OpenCodeIntegration.id(), "opencode");
}

#[test]
fn test_opencode_v2_servers_install_and_healthcheck() {
    let _env = env_v2();
    let dir = TempDir::new().unwrap();
    let home = dir.path();

    // Pre-populate opencode.json with OpenCode v2 structure (mcp.servers)
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{"plugins": [], "mcp": {"servers": {"other": {"type": "local", "command": ["other"]}}}}"#,
    )
    .unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let config = read_json(&config_path);
    assert!(config["mcp"]["servers"]["other"].is_object());
    assert!(config["mcp"]["servers"]["tokensave"].is_object());
    assert!(OpenCodeIntegration.has_tokensave(home));

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert_eq!(
        dc.issues, 0,
        "healthcheck should pass on v2 mcp.servers config"
    );

    OpenCodeIntegration.uninstall(&ctx).unwrap();
    let config_after = read_json(&config_path);
    assert!(config_after["mcp"]["servers"]["other"].is_object());
    assert!(config_after["mcp"]["servers"].get("tokensave").is_none());
}

// ===========================================================================
// #689: OpenCode V2 config shape
// ===========================================================================

#[test]
fn test_689_v2_install_writes_servers_and_agents_block() {
    let _env = env_v2();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let config = read_json(&opencode_config_path(home));
    assert!(
        config["mcp"]["servers"]["tokensave"].is_object(),
        "V2 install must register under mcp.servers"
    );
    assert!(
        config["mcp"].get("tokensave").is_none(),
        "V2 install must not leave a V1 mcp.tokensave entry"
    );
    assert!(
        config.get("instructions").is_none(),
        "V2 ignores the instructions array; do not write it"
    );
    assert!(
        !opencode_rules_path(home).exists(),
        "V2 rules live in AGENTS.md; the managed tokensave.md must not be written"
    );

    let agents_md = std::fs::read_to_string(opencode_prompt_path(home)).unwrap();
    assert!(
        agents_md.contains("tokensave"),
        "AGENTS.md must carry the managed rules block"
    );

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert_eq!(dc.issues, 0, "V2 install should healthcheck clean");

    OpenCodeIntegration.uninstall(&ctx).unwrap();
    assert!(
        !std::fs::read_to_string(opencode_prompt_path(home))
            .unwrap_or_default()
            .contains("tokensave"),
        "uninstall must remove the managed AGENTS.md block"
    );
}

#[test]
fn test_689_v2_install_migrates_v1_shape() {
    let _env = env_v2();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let rules_path = opencode_rules_path(home);
    std::fs::write(&rules_path, "# rules\n").unwrap();
    let seed = serde_json::json!({
        "mcp": {"tokensave": {"type": "local", "command": ["/usr/local/bin/tokensave", "serve"]}},
        "instructions": [rules_path.to_string_lossy()],
    });
    std::fs::write(&config_path, serde_json::to_string(&seed).unwrap()).unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();

    let config = read_json(&config_path);
    assert!(
        config["mcp"]["servers"]["tokensave"].is_object(),
        "re-install on V2 must move the entry under mcp.servers"
    );
    assert!(
        config["mcp"].get("tokensave").is_none(),
        "the stale V1 entry must be removed"
    );
    assert!(
        config.get("instructions").is_none(),
        "the inert instructions entry must be removed"
    );
}

#[test]
fn test_689_v2_healthcheck_fails_on_v1_shape() {
    let _env = env_v2();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(
        &config_path,
        r#"{"mcp": {"tokensave": {"type": "local", "command": ["/usr/local/bin/tokensave", "serve"]}}}"#,
    )
    .unwrap();

    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    assert!(
        dc.issues > 0,
        "a V1-shaped config on V2 must not report healthy"
    );
}

#[test]
fn opencode_local_writes_project_config() {
    let _env = env_v1();
    let home = TempDir::new().unwrap();
    let proj = TempDir::new().unwrap();
    let ctx = InstallContext {
        home: home.path().to_path_buf(),
        tokensave_bin: "/usr/bin/tokensave".to_string(),
        tool_permissions: vec![],
        scope: InstallScope::Local {
            project_path: proj.path().to_path_buf(),
        },
        force_permission_style: false,
    };
    OpenCodeIntegration.install(&ctx).unwrap();
    let cfg = read_json(&proj.path().join("opencode.json"));
    assert!(cfg["mcp"]["tokensave"].is_object());
    assert!(
        !proj.path().join("AGENTS.md").exists(),
        "local V1 install should not create/touch project AGENTS.md"
    );
    assert!(proj.path().join("tokensave.md").exists());
    let instructions = cfg["instructions"].as_array().unwrap();
    assert!(instructions
        .iter()
        .any(|v| v.as_str() == Some("tokensave.md")));
}

// ===========================================================================
// Read-only tool approvals and plugin detection (the guardrail plugin itself
// is maintained in tokensave-plugins)
// ===========================================================================

fn opencode_plugins_dir(home: &Path) -> std::path::PathBuf {
    home.join(".config").join("opencode").join("plugins")
}

fn healthcheck(home: &Path) -> DoctorCounters {
    let mut dc = DoctorCounters::new();
    let hctx = HealthcheckContext {
        home: home.to_path_buf(),
        project_path: home.to_path_buf(),
    };
    OpenCodeIntegration.healthcheck(&mut dc, &hctx);
    dc
}

#[test]
fn v1_install_writes_permission_object_and_no_plugin() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    OpenCodeIntegration.install(&make_ctx(home)).unwrap();

    assert!(
        !opencode_plugins_dir(home).exists(),
        "the CLI never writes the OpenCode plugin"
    );
    let config = read_json(&opencode_config_path(home));
    assert_eq!(
        config["permission"]["tokensave_tokensave_context"].as_str(),
        Some("allow")
    );
    assert!(config.get("permissions").is_none());
    assert!(
        config["permission"].get("tokensave_*").is_none(),
        "install never writes a wildcard grant"
    );
    assert_eq!(
        healthcheck(home).issues,
        0,
        "a missing plugin is not an issue"
    );
}

#[test]
fn v2_install_writes_permissions_rules() {
    let _env = env_v2();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    OpenCodeIntegration.install(&make_ctx(home)).unwrap();

    let config = read_json(&opencode_config_path(home));
    let rules = config["permissions"].as_array().unwrap();
    assert!(rules
        .iter()
        .any(|r| r["action"] == "tokensave_tokensave_context"
            && r["resource"] == "*"
            && r["effect"] == "allow"));
    assert!(config.get("permission").is_none());
    assert_eq!(healthcheck(home).issues, 0);
}

#[test]
fn reinstall_after_major_change_switches_permission_shape() {
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    {
        let _env = env_v1();
        OpenCodeIntegration.install(&make_ctx(home)).unwrap();
    }
    let _env = env_v2();
    OpenCodeIntegration.install(&make_ctx(home)).unwrap();
    let config = read_json(&opencode_config_path(home));
    assert!(config.get("permission").is_none());
    assert!(config["permissions"].is_array());
    assert_eq!(healthcheck(home).issues, 0);
}

#[test]
fn existing_plugin_file_is_untouched_by_install_and_uninstall() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let plugin = opencode_plugins_dir(home).join("tokensave-guardrail.ts");
    std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    std::fs::write(&plugin, "// plugin installed through OpenCode\n").unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();
    assert_eq!(
        std::fs::read_to_string(&plugin).unwrap(),
        "// plugin installed through OpenCode\n"
    );
}

#[test]
fn uninstall_removes_grants_but_keeps_user_rules() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let config_path = opencode_config_path(home);
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(&config_path, r#"{"permission": {"edit": "ask"}}"#).unwrap();

    let ctx = make_ctx(home);
    OpenCodeIntegration.install(&ctx).unwrap();
    OpenCodeIntegration.uninstall(&ctx).unwrap();

    let config = read_json(&config_path);
    assert_eq!(config["permission"], serde_json::json!({"edit": "ask"}));
}

/// Doctor counts do not change whether or not the plugin is found, so this
/// only proves the report is information-only; detection itself is asserted
/// by the unit tests in `src/agents/integrations/opencode.rs` and
/// `opencode/plugin.rs`.
#[test]
fn doctor_plugin_presence_never_changes_issue_counts() {
    let _env = env_v1();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    OpenCodeIntegration.install(&make_ctx(home)).unwrap();
    let without = healthcheck(home);
    assert_eq!((without.issues, without.warnings), (0, 0));

    let plugin = opencode_plugins_dir(home).join("tokensave-guardrail.ts");
    std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    std::fs::write(&plugin, "export default {}\n").unwrap();
    let with = healthcheck(home);
    assert_eq!((with.issues, with.warnings), (0, 0));
}

/// Sets `TOKENSAVE_MANAGE_PERMISSIONS=0` and removes it on drop, so a
/// panicking install cannot leak it into later tests. Create it only while
/// holding [`ENV_LOCK`].
struct ManagePermissionsOff;

impl ManagePermissionsOff {
    fn set() -> Self {
        std::env::set_var("TOKENSAVE_MANAGE_PERMISSIONS", "0");
        Self
    }
}

impl Drop for ManagePermissionsOff {
    fn drop(&mut self) {
        std::env::remove_var("TOKENSAVE_MANAGE_PERMISSIONS");
    }
}

#[test]
fn permissions_left_alone_when_management_is_off() {
    let _env = env_v1();
    let _manage = ManagePermissionsOff::set();
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    OpenCodeIntegration.install(&make_ctx(home)).unwrap();

    let config = read_json(&opencode_config_path(home));
    assert!(config.get("permission").is_none());
    assert!(config.get("permissions").is_none());
}

#[test]
fn local_install_writes_no_project_plugin() {
    let _env = env_v2();
    let home = TempDir::new().unwrap();
    let proj = TempDir::new().unwrap();
    let ctx = InstallContext {
        home: home.path().to_path_buf(),
        tokensave_bin: "/usr/bin/tokensave".to_string(),
        tool_permissions: vec![],
        scope: InstallScope::Local {
            project_path: proj.path().to_path_buf(),
        },
        force_permission_style: false,
    };
    OpenCodeIntegration.install(&ctx).unwrap();
    assert!(!proj.path().join(".opencode").exists());
}

/// Droid, Pi and OpenCode read the same `AGENTS.md` in a project (#1521).
#[test]
fn installing_in_a_project_keeps_the_rules_of_other_agents() {
    use tokensave::agents::{DroidIntegration, PiIntegration};

    for v2 in [false, true] {
        let _env = if v2 { env_v2() } else { env_v1() };
        let home = TempDir::new().unwrap();
        let project = TempDir::new().unwrap();
        let mut ctx = make_ctx(home.path());
        ctx.scope = InstallScope::Local {
            project_path: project.path().to_path_buf(),
        };
        let rules = project.path().join("AGENTS.md");
        std::fs::write(&rules, "# Project rules\n").unwrap();
        let owners = || {
            let contents = std::fs::read_to_string(&rules).unwrap();
            assert!(contents.starts_with("# Project rules\n"), "{contents}");
            ["droid", "pi", "opencode"]
                .map(|id| contents.matches(&format!("(agent: {id},")).count())
        };

        DroidIntegration.install(&ctx).unwrap();
        PiIntegration.install(&ctx).unwrap();
        assert_eq!(owners(), [1, 1, 0]);
        // OpenCode V1 keeps its rules in another file.
        let opencode = usize::from(v2);
        OpenCodeIntegration.install(&ctx).unwrap();
        assert_eq!(owners(), [1, 1, opencode]);
        let installed = std::fs::read_to_string(&rules).unwrap();
        for agent in [
            &DroidIntegration as &dyn AgentIntegration,
            &PiIntegration,
            &OpenCodeIntegration,
        ] {
            agent.install(&ctx).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&rules).unwrap(), installed);

        OpenCodeIntegration.uninstall(&ctx).unwrap();
        assert_eq!(owners(), [1, 1, 0]);
        DroidIntegration.uninstall(&ctx).unwrap();
        assert_eq!(owners(), [0, 1, 0]);
        PiIntegration.uninstall(&ctx).unwrap();
        assert_eq!(owners(), [0, 0, 0]);
    }
}

/// A V2 refresh changes only TokenSave's own block (#1521).
#[test]
fn v2_install_refreshes_its_block_in_place() {
    let _env = env_v2();
    let home = TempDir::new().unwrap();
    let ctx = make_ctx(home.path());
    OpenCodeIntegration.install(&ctx).unwrap();
    let rules = opencode_prompt_path(home.path());
    let block = std::fs::read_to_string(&rules).unwrap();
    let around = |block: &str| format!("# Mine\n\n{block}\n    code 1\n    code 2\n\nAfter.\n");
    let drifted = around(&block.replace("## Prefer", "## Choose"));
    std::fs::write(&rules, &drifted).unwrap();

    OpenCodeIntegration.install(&ctx).unwrap();
    assert_eq!(std::fs::read_to_string(&rules).unwrap(), around(&block));
    let backup = std::fs::read_to_string(rules.with_file_name("AGENTS.md.bak")).unwrap();
    assert_eq!(backup, drifted, "the backup holds the original text");
}

/// Doctor looks at a project's rules only after a local install (#1521).
#[test]
fn healthcheck_reports_erased_project_rules() {
    let _env = env_v2();
    let (home, project) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let mut ctx = make_ctx(home.path());
    OpenCodeIntegration.install(&ctx).unwrap();
    let issues = || {
        let mut dc = DoctorCounters::new();
        let hctx = HealthcheckContext {
            home: home.path().to_path_buf(),
            project_path: project.path().to_path_buf(),
        };
        OpenCodeIntegration.healthcheck(&mut dc, &hctx);
        (dc.issues, dc.warnings)
    };
    let rules = project.path().join("AGENTS.md");
    std::fs::write(&rules, "# Mine\n").unwrap();
    let clean = issues();
    assert_eq!(clean.0, 0, "no local install");

    // A server that the user registered by hand is not a local install.
    let config = project.path().join("opencode.json");
    std::fs::write(
        &config,
        r#"{"mcp": {"servers": {"tokensave": {"type": "local", "command": ["tokensave", "serve"]}}}}"#,
    )
    .unwrap();
    assert_eq!(issues(), clean, "only a server");

    ctx.scope = InstallScope::Local {
        project_path: project.path().to_path_buf(),
    };
    OpenCodeIntegration.install(&ctx).unwrap();
    assert_eq!(issues(), clean, "rules in place");
    std::fs::write(&rules, "# Mine\n").unwrap();
    assert_eq!(issues(), (clean.0 + 1, clean.1), "rules erased");
}
