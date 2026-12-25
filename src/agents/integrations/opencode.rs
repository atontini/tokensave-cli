// Rust guideline compliant 2025-10-17
//! `OpenCode` agent integration.
//!
//! Handles registration of the tokensave MCP server in `OpenCode`'s config
//! file (`$HOME/.config/opencode/opencode.json` or `$XDG_CONFIG_HOME/opencode/opencode.json`),
//! and V2 prompt rules via `AGENTS.md` beside that config.
//!
//! `OpenCode` has no shell hooks, but its plugins run before every tool call.
//! The search guardrail is the `TokenSave` `OpenCode` plugin from tokensave-plugins
//! (`opencode/`), which the user installs through `OpenCode`; it asks
//! `tokensave hook-opencode-pre-tool-use` ([`hook`]) before native searches.
//! This integration never writes or removes plugin files: doctor only reports
//! whether the plugin is installed. Unless `manage_permissions` is off, install
//! also approves the read-only tools by exact name: V1 `permission`, V2
//! `permissions` rules.

mod constants;
pub mod hook;
mod permissions;
mod plugin;

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::errors::Result;

use super::*;
/// Filename of the managed rules file, colocated next to `opencode.json` and
/// referenced from its `"instructions"` array.
const INSTRUCTIONS_ENTRY: &str = "tokensave.md";

/// Filename of the project-local `OpenCode` config read by doctor.
const CONFIG_FILE_NAME: &str = "opencode.json";

/// Argument that identifies a `TokenSave` MCP launch command.
const SERVE_ARG: &str = "serve";

/// `OpenCode` agent.
pub struct OpenCodeIntegration;

impl AgentIntegration for OpenCodeIntegration {
    fn name(&self) -> &'static str {
        "OpenCode"
    }

    fn id(&self) -> &'static str {
        "opencode"
    }

    fn supports_local(&self) -> bool {
        true
    }

    fn install(&self, ctx: &InstallContext) -> Result<()> {
        let config_path = opencode_config_path_for(ctx);
        let rules_path = opencode_rules_path(&config_path);
        let instructions_entry = instructions_entry_for(&ctx.scope, &rules_path);
        let v2 = opencode_is_v2();
        let permissions_managed = crate::agents::permissions_management_enabled(&ctx.home);
        let approved = crate::agents::approved_tool_names(&ctx.tool_permissions);
        let grants = permissions_managed.then(|| PermissionGrants {
            approved: &approved,
            reset: ctx.force_permission_style,
        });
        install_mcp_server(
            &config_path,
            &ctx.tokensave_bin,
            &instructions_entry,
            v2,
            grants,
        )?;
        if permissions_managed {
            crate::agent_note!(
                "\x1b[32m✔\x1b[0m Allowed {} read-only tokensave tools in {}",
                approved.len(),
                config_path.display()
            );
        } else {
            crate::agent_note!("{PERMISSIONS_USER_MANAGED_NOTE}");
        }

        // Resolved after the config write: on a fresh install that is what
        // creates the config directory, and the V2 rules block must land in
        // `<config-dir>/AGENTS.md`, the file OpenCode actually reads.
        let prompt_path = opencode_prompt_path_for(ctx);

        let rules = rules_for_agent("opencode")?;
        if v2 {
            // #689: V2 accepts the `instructions` array but never resolves
            // it; persistent instructions must live in AGENTS.md. This
            // refreshes the block in place and migrates a pre-#256 one.
            write_rules_block(&prompt_path, "opencode", &rules).map(|_| ())?;
        } else {
            // V1 (or unknown): managed tokensave.md referenced from
            // opencode.json's "instructions". Any rules in AGENTS.md go. A
            // migration failure must fail the install rather than be swallowed
            // — silently succeeding here would report install as complete while
            // stale rules text stays stuck in AGENTS.md.
            remove_rules_block(&prompt_path, "opencode").ok();
            uninstall_prompt_rules(&prompt_path)?;
            write_managed_rules_file(&rules_path, &rules).map(|_| ())?;
        }

        crate::agent_note!();
        crate::agent_note!("Setup complete. Next steps:");
        crate::agent_note!("  1. cd into your project and run: tokensave init");
        crate::agent_note!("  2. Start a new OpenCode session — tokensave tools are now available");
        crate::agent_note!(
            "  3. OpenCode will prompt for approval on first use of each write tool"
        );
        crate::agent_note!(
            "  4. For the search guardrail, install the TokenSave OpenCode plugin: {}",
            constants::PLUGIN_SOURCE
        );
        Ok(())
    }

    fn uninstall(&self, ctx: &InstallContext) -> Result<()> {
        let config_path = opencode_config_path_for(ctx);
        let rules_path = opencode_rules_path(&config_path);
        let instructions_entry = instructions_entry_for(&ctx.scope, &rules_path);
        let permissions_managed = crate::agents::permissions_management_enabled(&ctx.home);
        uninstall_mcp_server(&config_path, &instructions_entry, permissions_managed);
        let prompt_path = opencode_prompt_path_for(ctx);
        for path in std::iter::once(&prompt_path)
            .chain(previous_global_prompt_path(ctx, &prompt_path).as_ref())
        {
            // Remove the managed block before the heading-based legacy strip.
            remove_rules_block(path, "opencode").ok();
            uninstall_prompt_rules(path).ok(); // legacy pre-#256 installs
        }
        remove_managed_rules_file(&rules_path);

        crate::agent_note!();
        crate::agent_note!("Uninstall complete. Tokensave has been removed from OpenCode.");
        crate::agent_note!("Start a new OpenCode session for changes to take effect.");
        Ok(())
    }

    fn install_paths(&self, ctx: &InstallContext) -> Vec<PathBuf> {
        match &ctx.scope {
            InstallScope::Global => {
                vec![opencode_config_path(&ctx.home).with_file_name("AGENTS.md")]
            }
            InstallScope::Local { .. } => Vec::new(),
        }
    }

    fn install_note(&self, ctx: &InstallContext) -> Option<String> {
        let current = opencode_prompt_path_for(ctx);
        // The install creates the configuration directory first, and then the
        // rules go next to the configuration.
        let written = match &ctx.scope {
            InstallScope::Global => opencode_config_path(&ctx.home).with_file_name("AGENTS.md"),
            InstallScope::Local { .. } => current.clone(),
        };
        (written != current)
            .then(|| format!("An install writes its rules to {}.", written.display()))
    }

    fn plan_uninstall(
        &self,
        ctx: &InstallContext,
        plan: &mut crate::agents::uninstall::UninstallPlan,
    ) -> Result<()> {
        let config_path = opencode_config_path_for(ctx);
        let rules_path = opencode_rules_path(&config_path);
        let entry = instructions_entry_for(&ctx.scope, &rules_path);
        let permissions_managed = crate::agents::permissions_management_enabled(&ctx.home);
        plan.json(
            "MCP server, instructions reference and tool permissions",
            &config_path,
            true,
            move |config| {
                let legacy = crate::agents::uninstall::remove_mcp(config, &["mcp"]);
                let current = crate::agents::uninstall::remove_mcp(config, &["mcp", "servers"]);
                let instructions = crate::agents::rules_management_enabled()
                    && remove_instructions_entry(config, &entry);
                let grants = permissions_managed && permissions::remove(config);
                legacy || current || instructions || grants
            },
        );
        let prompt_path = opencode_prompt_path_for(ctx);
        for path in std::iter::once(&prompt_path)
            .chain(previous_global_prompt_path(ctx, &prompt_path).as_ref())
        {
            plan.rules(path, crate::agents::rules::LEGACY_RULES_MARKER, &[]);
        }
        plan.managed_rules(&rules_path);
        Ok(())
    }

    fn healthcheck(&self, dc: &mut DoctorCounters, ctx: &HealthcheckContext) {
        dc.agent_heading("OpenCode integration");
        self.healthcheck_project(dc, ctx);
        if dc.read_only {
            doctor_check_config(dc, &ctx.home, false);
            dc.info("OpenCode version and version-specific rules checks skipped in read-only mode");
            return;
        }
        let v2 = opencode_is_v2();
        doctor_check_config(dc, &ctx.home, v2);
        doctor_check_prompt(dc, &ctx.home, v2);
        doctor_check_guardrail_and_permissions(dc, &ctx.home, &ctx.project_path, v2);
    }

    fn healthcheck_project(&self, dc: &mut DoctorCounters, ctx: &HealthcheckContext) -> bool {
        let config_path = ctx.project_path.join(CONFIG_FILE_NAME);
        if !config_path.exists() {
            return false;
        }

        let config = super::load_json_file(&config_path);
        let Some(entry) = config
            .pointer("/mcp/servers/tokensave")
            .or_else(|| config.pointer("/mcp/tokensave"))
        else {
            return false;
        };
        if !entry.is_object() || !has_serve_arg(entry) {
            return false;
        }

        dc.pass(&format!(
            "OpenCode project MCP server registered in {} with \"{SERVE_ARG}\"",
            config_path.display()
        ));
        // Only a V2 install writes both the V2 server entry and V2 approvals,
        // and its rules go to AGENTS.md. A server that the user registered by
        // hand says nothing about rules.
        if config.pointer("/mcp/servers/tokensave").is_some() && permissions::has_v2_grant(&config)
        {
            check_project_rules_block(dc, &ctx.project_path.join("AGENTS.md"), "opencode");
        }
        true
    }

    fn is_detected(&self, home: &Path) -> bool {
        home.join(".config").join("opencode").is_dir()
    }

    fn primary_config_path(&self, home: &Path) -> Option<std::path::PathBuf> {
        Some(opencode_config_path(home))
    }

    fn has_tokensave(&self, home: &Path) -> bool {
        let config_path = opencode_config_path(home);
        if !config_path.exists() {
            return false;
        }
        let json = super::load_json_file(&config_path);
        json.get("mcp").and_then(|v| v.get("tokensave")).is_some()
            || json.pointer("/mcp/servers/tokensave").is_some()
    }
}

// ---------------------------------------------------------------------------
// Version detection (#689)
// ---------------------------------------------------------------------------

/// `OpenCode` major version. `TOKENSAVE_OPENCODE_VERSION` overrides the binary
/// probe (tests, hosts without the binary on PATH); otherwise ask
/// `opencode --version` ("opencode v2.0.28"). `None` when neither answers —
/// callers treat that as V1, the shape installs wrote before V2 existed.
///
/// shortcut: `output()` waits unbounded; `--version` is a trivial flag, and
/// the bounded-wait pattern (omp.rs) is only warranted for commands that do
/// real work. Revisit if a hung `opencode --version` is ever observed.
fn opencode_major_version() -> Option<u64> {
    if let Ok(v) = std::env::var("TOKENSAVE_OPENCODE_VERSION") {
        return parse_opencode_major(&v);
    }
    let out = std::process::Command::new("opencode")
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_opencode_major(&String::from_utf8_lossy(&out.stdout))
}

/// Extract the major version from `opencode --version` output or a bare
/// version string; `None` for empty or unparseable input.
fn parse_opencode_major(output: &str) -> Option<u64> {
    let digits = output
        .trim()
        .trim_start_matches(|c: char| !c.is_ascii_digit());
    digits.split('.').next()?.parse().ok()
}

/// True when the target `OpenCode` reads the native V2 config shape: servers
/// under `mcp.servers`, rules from `AGENTS.md` (the `instructions` array is
/// accepted but never resolved).
fn opencode_is_v2() -> bool {
    opencode_major_version().is_some_and(|major| major >= 2)
}

// ---------------------------------------------------------------------------
// Config path resolution
// ---------------------------------------------------------------------------

/// opencode.json path for this install: global config path, or
/// `<project>/opencode.json` for `--local`.
fn opencode_config_path_for(ctx: &InstallContext) -> std::path::PathBuf {
    match &ctx.scope {
        InstallScope::Global => opencode_config_path(&ctx.home),
        InstallScope::Local { project_path } => opencode_project_config_path(project_path),
    }
}

/// Path to the project-local `opencode.json` used by `--local` and doctor.
fn opencode_project_config_path(project_path: &Path) -> std::path::PathBuf {
    project_path.join(CONFIG_FILE_NAME)
}

/// AGENTS.md path for this install: global prompt path, or
/// `<project>/AGENTS.md` for `--local`.
fn opencode_prompt_path_for(ctx: &InstallContext) -> std::path::PathBuf {
    match &ctx.scope {
        InstallScope::Global => opencode_prompt_path(&ctx.home),
        InstallScope::Local { project_path } => project_path.join("AGENTS.md"),
    }
}

/// Path to the managed tokensave rules file, colocated with `opencode.json`
/// (`~/.config/opencode/tokensave.md` globally, `<project>/tokensave.md`
/// locally).
fn opencode_rules_path(config_path: &Path) -> std::path::PathBuf {
    config_path.parent().map_or_else(
        || std::path::PathBuf::from(INSTRUCTIONS_ENTRY),
        |p| p.join(INSTRUCTIONS_ENTRY),
    )
}

/// The value to store in / match against opencode.json's `"instructions"`
/// array for the managed rules file at `rules_path`.
///
/// `OpenCode` resolves a *relative* instruction entry by globbing upward from
/// the current project's working directory toward its worktree root —
/// nothing to do with where `opencode.json` itself lives (see
/// `Instruction.systemPaths`/`globUp` upstream). For a local project install
/// that's exactly right: `tokensave.md` sits at the project root, which is
/// the glob-up stop point, so a bare relative filename resolves correctly
/// and stays portable across machines/checkouts. For a *global* install,
/// though, the project being worked on has nothing to do with
/// `~/.config/opencode/`, so a bare "tokensave.md" there would silently
/// never match — the global entry must be the absolute path instead, which
/// `OpenCode` resolves relative to its own directory regardless of the
/// caller's cwd.
fn instructions_entry_for(scope: &InstallScope, rules_path: &Path) -> String {
    match scope {
        InstallScope::Global => rules_path.to_string_lossy().into_owned(),
        InstallScope::Local { .. } => INSTRUCTIONS_ENTRY.to_string(),
    }
}

fn opencode_config_path(home: &Path) -> std::path::PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let xdg_path = std::path::PathBuf::from(&xdg);
        if xdg_path.starts_with(home) {
            return xdg_path.join("opencode").join("opencode.json");
        }
    }
    default_opencode_dir(home).join(CONFIG_FILE_NAME)
}

fn default_opencode_dir(home: &Path) -> std::path::PathBuf {
    home.join(".config").join("opencode")
}

/// Keep V2 rules alongside the selected global config, with the original
/// home-level fallback for a legacy install without a config directory.
fn opencode_prompt_path(home: &Path) -> std::path::PathBuf {
    let modern = opencode_config_path(home).with_file_name("AGENTS.md");
    if modern.parent().is_some_and(Path::is_dir) {
        return modern;
    }
    home.join("AGENTS.md")
}

/// RC6 could write global rules in the default directory while using XDG for
/// opencode.json. Keep that file in the uninstall inventory for split installs.
fn previous_global_prompt_path(ctx: &InstallContext, current: &Path) -> Option<std::path::PathBuf> {
    let previous = default_opencode_dir(&ctx.home).join("AGENTS.md");
    (matches!(ctx.scope, InstallScope::Global) && previous != current && previous.is_file())
        .then_some(previous)
}

// ---------------------------------------------------------------------------
// Install helpers
// ---------------------------------------------------------------------------

/// Read-only tool approvals install writes, when `manage_permissions` is on.
struct PermissionGrants<'a> {
    approved: &'a [String],
    /// Drop existing tokensave `allow` grants first (`--reset-tool-approvals`).
    reset: bool,
}

/// Register MCP server (and, when given, tool approvals) in opencode.json.
///
/// Safety: creates a `.bak` backup before writing and restores it on any
/// error. Uses strict JSON parsing so an existing file with invalid syntax
/// is never silently replaced with an empty object.
fn install_mcp_server(
    config_path: &Path,
    tokensave_bin: &str,
    instructions_entry: &str,
    v2: bool,
    grants: Option<PermissionGrants<'_>>,
) -> Result<()> {
    let backup = backup_config_file(config_path)?;
    let mut config = match load_json_file_strict(config_path) {
        Ok(v) => v,
        Err(e) => {
            if let Some(ref b) = backup {
                crate::agent_note!("  Backup preserved at: {}", b.display());
            }
            return Err(e);
        }
    };

    let bin = crate::agents::preserve_mcp_command(
        config
            .pointer("/mcp/servers/tokensave/command")
            .or_else(|| config.pointer("/mcp/tokensave/command")),
        tokensave_bin,
    );
    let mcp_server = json!({
        "type": "local",
        "command": [bin, "serve"]
    });
    // #689: V2 reads servers only under `mcp.servers` and never resolves the
    // `instructions` array. Write the shape the detected major reads, and
    // drop the tokensave entry from the other shape so a version change does
    // not leave a stale duplicate. An unknown version keeps the existing
    // shape (V2 config already using `mcp.servers` stays there).
    let use_servers = v2 || config.pointer("/mcp/servers").is_some();
    if use_servers {
        config["mcp"]["servers"]["tokensave"] = mcp_server;
        if let Some(mcp) = config.get_mut("mcp").and_then(|v| v.as_object_mut()) {
            mcp.remove("tokensave");
        }
    } else {
        config["mcp"]["tokensave"] = mcp_server;
        if let Some(servers) = config
            .pointer_mut("/mcp/servers")
            .and_then(|v| v.as_object_mut())
        {
            servers.remove("tokensave");
        }
    }
    if v2 {
        remove_instructions_entry(&mut config, instructions_entry);
    } else {
        add_instructions_entry(&mut config, instructions_entry);
    }
    if let Some(grants) = grants {
        permissions::add(&mut config, grants.approved, grants.reset, v2);
    }

    safe_write_json_file(config_path, &config, backup.as_deref())?;
    crate::agent_note!(
        "\x1b[32m✔\x1b[0m Added tokensave MCP server to {}",
        config_path.display()
    );
    Ok(())
}

/// Add `entry` to the config's `"instructions"` array, creating it if absent
/// and skipping if already present (dedupe).
fn add_instructions_entry(config: &mut serde_json::Value, entry: &str) {
    let mut arr: Vec<String> = config["instructions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if !arr.iter().any(|e| e == entry) {
        arr.push(entry.to_string());
    }
    config["instructions"] =
        serde_json::Value::Array(arr.into_iter().map(serde_json::Value::String).collect());
}

/// Remove `entry` from the config's `"instructions"` array, dropping the key
/// entirely if that empties it. Returns whether anything was removed.
fn remove_instructions_entry(config: &mut serde_json::Value, entry: &str) -> bool {
    let removed = if let Some(arr) = config
        .get_mut("instructions")
        .and_then(|v| v.as_array_mut())
    {
        let before = arr.len();
        arr.retain(|v| v.as_str() != Some(entry));
        arr.len() < before
    } else {
        false
    };
    if removed && config["instructions"].as_array().is_some_and(Vec::is_empty) {
        if let Some(obj) = config.as_object_mut() {
            obj.remove("instructions");
        }
    }
    removed
}

// ---------------------------------------------------------------------------
// Uninstall helpers
// ---------------------------------------------------------------------------

/// Remove MCP server (and its `"instructions"` entry and, when managed, the
/// tokensave tool approvals) from opencode.json.
fn uninstall_mcp_server(config_path: &Path, instructions_entry: &str, permissions_managed: bool) {
    if !config_path.exists() {
        return;
    }
    let Ok(contents) = std::fs::read_to_string(config_path) else {
        return;
    };
    let Ok(mut config) = serde_json::from_str::<serde_json::Value>(&contents) else {
        return;
    };

    let mcp_removed_v1 = config
        .get_mut("mcp")
        .and_then(|v| v.as_object_mut())
        .is_some_and(|mcp| mcp.remove("tokensave").is_some());
    let mcp_removed_v2 = config
        .pointer_mut("/mcp/servers")
        .and_then(|v| v.as_object_mut())
        .is_some_and(|servers| servers.remove("tokensave").is_some());
    let mcp_removed = mcp_removed_v1 || mcp_removed_v2;
    if mcp_removed
        && config["mcp"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
    {
        if let Some(obj) = config.as_object_mut() {
            obj.remove("mcp");
        }
    }
    let instructions_removed = remove_instructions_entry(&mut config, instructions_entry);
    let grants_removed = permissions_managed && permissions::remove(&mut config);

    if !mcp_removed && !instructions_removed && !grants_removed {
        crate::agent_note!(
            "  No tokensave MCP server in {}, skipping",
            config_path.display()
        );
        return;
    }

    let is_empty = config.as_object().is_some_and(serde_json::Map::is_empty);
    if is_empty {
        std::fs::remove_file(config_path).ok();
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed {} (was empty)",
            config_path.display()
        );
    } else if backup_and_write_json(config_path, &config) {
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed tokensave MCP server from {}",
            config_path.display()
        );
    }
}

/// Remove the pre-#256 tokensave rules block from AGENTS.md, if present.
///
/// Thin wrapper around the shared [`remove_legacy_rules_block`] engine — see
/// that function for the backup/atomic-write/error-propagation contract.
/// `OpenCode`'s block has no sub-headings of its own to skip past.
fn uninstall_prompt_rules(prompt_path: &Path) -> Result<()> {
    remove_legacy_rules_block(prompt_path, "## Prefer tokensave MCP tools", &[])
}

// ---------------------------------------------------------------------------
// Healthcheck helpers
// ---------------------------------------------------------------------------

/// Check opencode.json has tokensave registered, in the shape the detected
/// `OpenCode` major reads (#689: a V1-shaped entry on V2 is silently ignored,
/// so doctor must not call it healthy).
fn doctor_check_config(dc: &mut DoctorCounters, home: &Path, v2: bool) {
    let config_path = opencode_config_path(home);
    if !config_path.exists() {
        dc.warn(&format!(
            "{} not found — run `tokensave install --agent opencode` if you use OpenCode",
            config_path.display()
        ));
        return;
    }

    let config = load_json_file(&config_path);
    let mcp_entry = if v2 {
        config.pointer("/mcp/servers/tokensave")
    } else {
        config
            .pointer("/mcp/servers/tokensave")
            .or_else(|| config.pointer("/mcp/tokensave"))
    };
    let Some(mcp_entry) = mcp_entry else {
        if v2 && config.pointer("/mcp/tokensave").is_some() {
            dc.fail(
                "MCP server registered in the V1 shape (mcp.tokensave), which OpenCode 2 \
                 ignores — run `tokensave install --agent opencode` to rewrite it under \
                 mcp.servers",
            );
            return;
        }
        dc.fail(&format!(
            "MCP server NOT registered in {} — run `tokensave install --agent opencode`",
            config_path.display()
        ));
        return;
    };
    if !mcp_entry.is_object() {
        dc.fail(&format!(
            "MCP server NOT registered in {} — run `tokensave install --agent opencode`",
            config_path.display()
        ));
        return;
    }
    dc.pass(&format!(
        "MCP server registered in {}",
        config_path.display()
    ));

    if has_serve_arg(mcp_entry) {
        dc.pass(&format!("MCP server args include \"{SERVE_ARG}\""));
    } else {
        dc.fail(&format!(
            "MCP server args missing \"{SERVE_ARG}\" — run `tokensave install --agent opencode`"
        ));
    }
}

/// Checks the read-only tool approvals of the global install for the
/// detected major, and reports whether the `TokenSave` plugin is installed,
/// globally or in the project. Returns whether the plugin was found.
fn doctor_check_guardrail_and_permissions(
    dc: &mut DoctorCounters,
    home: &Path,
    project_path: &Path,
    v2: bool,
) -> bool {
    let config_path = opencode_config_path(home);
    let project_config_path = opencode_project_config_path(project_path);
    let has_global = config_path.exists();
    let has_project = project_config_path.exists();
    if !has_global && !has_project {
        return false;
    }
    let config = if has_global {
        load_json_file(&config_path)
    } else {
        serde_json::Value::Null
    };
    if has_global {
        if crate::agents::permissions_management_enabled(home) {
            permissions::doctor_check(dc, &config, v2);
        } else {
            dc.pass(PERMISSIONS_USER_MANAGED_DOCTOR);
        }
    }
    let project_config = if has_project {
        load_json_file(&project_config_path)
    } else {
        serde_json::Value::Null
    };
    let project_plugin_root = project_path.join(constants::PROJECT_PLUGIN_ROOT);
    plugin::doctor_check(
        dc,
        &[
            plugin::PluginLocation {
                dir: config_path.parent().unwrap_or(home),
                config: &config,
            },
            plugin::PluginLocation {
                dir: &project_plugin_root,
                config: &project_config,
            },
        ],
    )
}

/// Whether the MCP entry launches `tokensave serve`.
fn has_serve_arg(mcp_entry: &serde_json::Value) -> bool {
    mcp_entry["command"]
        .as_array()
        .is_some_and(|args| args.iter().any(|arg| arg.as_str() == Some(SERVE_ARG)))
}

/// Check the rules surface the detected major actually reads: the managed
/// tokensave.md wired into opencode.json's `"instructions"` for V1 (issue
/// #256), or the managed AGENTS.md block for V2 (#689).
fn doctor_check_prompt(dc: &mut DoctorCounters, home: &Path, v2: bool) {
    if v2 {
        check_shared_rules_block(dc, &opencode_prompt_path(home), "opencode");
        return;
    }
    let config_path = opencode_config_path(home);
    let rules_path = opencode_rules_path(&config_path);
    check_managed_rules_file(dc, &rules_path, "opencode");

    let config = load_json_file(&config_path);
    let expected_entry = instructions_entry_for(&InstallScope::Global, &rules_path);
    let wired = config["instructions"].as_array().is_some_and(|arr| {
        arr.iter()
            .any(|v| v.as_str() == Some(expected_entry.as_str()))
    });
    if wired {
        dc.pass("opencode.json \"instructions\" includes tokensave.md");
    } else {
        dc.fail(
            "opencode.json \"instructions\" missing tokensave.md — run `tokensave install --agent opencode`",
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{
        constants, doctor_check_guardrail_and_permissions, opencode_config_path,
        opencode_project_config_path, parse_opencode_major,
    };
    use crate::agents::DoctorCounters;

    fn write(path: &std::path::Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn doctor_detects_the_global_plugin() {
        let home = tempfile::TempDir::new().unwrap();
        let project = tempfile::TempDir::new().unwrap();
        let config = opencode_config_path(home.path());
        write(&config, "{}");
        let mut dc = DoctorCounters::new();
        assert!(!doctor_check_guardrail_and_permissions(
            &mut dc,
            home.path(),
            project.path(),
            false
        ));
        write(
            &config
                .parent()
                .unwrap()
                .join("plugins")
                .join("tokensave-guardrail.ts"),
            "",
        );
        assert!(doctor_check_guardrail_and_permissions(
            &mut dc,
            home.path(),
            project.path(),
            false
        ));
    }

    #[test]
    fn doctor_detects_a_project_plugin_without_a_global_config() {
        let home = tempfile::TempDir::new().unwrap();
        let project = tempfile::TempDir::new().unwrap();
        let mut dc = DoctorCounters::new();
        assert!(
            !doctor_check_guardrail_and_permissions(&mut dc, home.path(), project.path(), true),
            "nothing installed: nothing to report"
        );
        write(&opencode_project_config_path(project.path()), "{}");
        assert!(!doctor_check_guardrail_and_permissions(
            &mut dc,
            home.path(),
            project.path(),
            true
        ));
        write(
            &project
                .path()
                .join(constants::PROJECT_PLUGIN_ROOT)
                .join("plugins")
                .join("tokensave-guardrail.ts"),
            "",
        );
        assert!(doctor_check_guardrail_and_permissions(
            &mut dc,
            home.path(),
            project.path(),
            true
        ));
        assert_eq!((dc.issues, dc.warnings), (0, 0));
    }

    #[test]
    fn doctor_detects_a_plugin_listed_in_the_project_config() {
        let home = tempfile::TempDir::new().unwrap();
        let project = tempfile::TempDir::new().unwrap();
        write(
            &opencode_project_config_path(project.path()),
            r#"{"plugins": ["@tokensave/opencode@0.1.0"]}"#,
        );
        let mut dc = DoctorCounters::new();
        assert!(doctor_check_guardrail_and_permissions(
            &mut dc,
            home.path(),
            project.path(),
            true
        ));
    }

    #[test]
    fn parses_version_command_output() {
        assert_eq!(parse_opencode_major("opencode v2.0.28\n"), Some(2));
        assert_eq!(parse_opencode_major("1.14.20"), Some(1));
        assert_eq!(parse_opencode_major("v10.0"), Some(10));
    }

    #[test]
    fn rejects_unparseable_output() {
        assert_eq!(parse_opencode_major(""), None);
        assert_eq!(parse_opencode_major("opencode"), None);
        assert_eq!(parse_opencode_major("not-a-version"), None);
    }
}
