//! Google Antigravity agent integration.
//!
//! Handles registration of the tokensave MCP server, managed steering rules,
//! and lifecycle hooks in Antigravity's native configuration directories:
//!
//! - Global (Antigravity CLI `agy`, Antigravity 2.0, and Antigravity IDE):
//!   - `~/.gemini/config/mcp_config.json`
//!   - `~/.gemini/config/rules/tokensave.md`
//!   - `~/.gemini/config/hooks.json`
//!   - `~/.gemini/antigravity-cli/settings.json` (`permissions.allow` for `agy` CLI)
//! - Project-local (`--local`):
//!   - `<project>/.agents/mcp_config.json`
//!   - `<project>/.agents/rules/tokensave.md`
//!   - `<project>/.agents/hooks.json`
//!
//! MCP configs use the `{"mcpServers": {"tokensave": {"command": "...", "args": ["serve"]}}}`
//! shape. Lifecycle hooks register a `tokensave` `PreToolUse` entry matching
//! `run_command` that invokes `tokensave hook-pre-tool-use-antigravity`.
//! Older `TokenSave` releases wrote `~/.gemini/antigravity/mcp_config.json`
//! and a flat `~/.gemini/antigravity-cli/plugins/tokensave.json` (#85), which
//! current Antigravity releases ignore (#1261); global `install` and `uninstall`
//! clean up those `TokenSave`-owned legacy artifacts while preserving unrelated
//! user configuration.

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::agents::constants::{PERMISSIONS_USER_MANAGED_DOCTOR, PERMISSIONS_USER_MANAGED_NOTE};
use crate::agents::fs;
use crate::agents::permissions_management_enabled;
use crate::agents::preserve_mcp_command;
use crate::agents::rules;
use crate::agents::traits::{
    AgentIntegration, DoctorCounters, HealthcheckContext, InstallContext, InstallScope,
};
use crate::agents::uninstall::{self, Removal, UninstallPlan};
use crate::errors::{Result, TokenSaveError};
use crate::tokensave::TokenSave;

/// Named paths, JSON keys, and diagnostic labels for Antigravity (#1261, #1262, #1274).
mod constants {
    pub const AGENT_NAME: &str = "Antigravity";
    pub const AGENT_ID: &str = "antigravity";

    pub const GEMINI_DIR: &str = ".gemini";
    pub const CONFIG_DIR: &str = "config";
    pub const RULES_DIR: &str = "rules";
    pub const LEGACY_APP_DIR: &str = "antigravity";
    pub const CLI_DIR: &str = "antigravity-cli";
    pub const IDE_DIR: &str = "antigravity-ide";
    pub const PLUGINS_DIR: &str = "plugins";
    pub const WORKSPACE_AGENTS_DIR: &str = ".agents";

    pub const MCP_CONFIG_FILE: &str = "mcp_config.json";
    pub const CLI_SETTINGS_FILE: &str = "settings.json";
    pub const RULES_FILE: &str = "tokensave.md";
    pub const HOOKS_FILE: &str = "hooks.json";
    pub const LEGACY_CLI_PLUGIN_FILE: &str = "tokensave.json";

    pub const MCP_SERVERS_KEY: &str = "mcpServers";
    pub const TOKENSAVE_SERVER_KEY: &str = "tokensave";
    pub const TOKENSAVE_COMMAND_POINTER: &str = "/mcpServers/tokensave/command";
    pub const COMMAND_KEY: &str = "command";
    pub const ARGS_KEY: &str = "args";
    pub const ENV_KEY: &str = "env";
    pub const DISABLED_KEY: &str = "disabled";
    pub const SERVE_ARG: &str = "serve";

    pub const LIVE_MCP_PROTOCOL_VERSION: &str = "2024-11-05";
    pub const LIVE_MCP_CLIENT_NAME: &str = "tokensave-doctor";
    pub const LIVE_MCP_CORE_TOOL: &str = "tokensave_callees";
    pub const LIVE_MCP_STATUS_TOOL: &str = "tokensave_status";
    pub const LIVE_MCP_TIMEOUT_SECS: u64 = 15;
    pub const LIVE_MCP_SHUTDOWN_MS: u64 = 1500;
    pub const LIVE_MCP_MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

    pub const PERMISSIONS_KEY: &str = "permissions";
    pub const ALLOW_KEY: &str = "allow";
    pub const ASK_KEY: &str = "ask";
    pub const DENY_KEY: &str = "deny";
    pub const MCP_PERM_PREFIX: &str = "mcp(tokensave/";
    pub const MCP_PERM_SUFFIX: &str = ")";
    pub const MCP_GLOBAL_WILDCARD: &str = "mcp(*)";
    pub const WILDCARD_STR: &str = "*";

    pub const HOOK_NAME: &str = "tokensave";
    pub const HOOK_ENABLED_KEY: &str = "enabled";
    pub const PRE_TOOL_USE_KEY: &str = "PreToolUse";
    pub const MATCHER_KEY: &str = "matcher";
    pub const HOOKS_KEY: &str = "hooks";
    pub const TYPE_KEY: &str = "type";
    pub const COMMAND_TYPE: &str = "command";
    pub const PRE_TOOL_USE_MATCHER: &str = "run_command|grep_search|find_by_name";
    pub const LEGACY_RUN_COMMAND_MATCHER: &str = "run_command";
    pub const PRE_TOOL_USE_SUBCOMMAND: &str = "hook-pre-tool-use-antigravity";
    pub const LEGACY_PRE_TOOL_USE_SUBCOMMAND: &str = "hook-pre-tool-use";
    pub const TOKENSAVE_COMMAND_STEM: &str = "tokensave";
    #[cfg(windows)]
    pub const HOOK_LAUNCHER_PREFIX: &str = concat!(
        "powershell.exe -NoProfile -NonInteractive -Command \"",
        "$ErrorActionPreference='Stop';",
        "$p=New-Object Diagnostics.ProcessStartInfo;",
        "$p.FileName=[Text.Encoding]::UTF8.GetString([byte[]]([regex]::Matches('",
    );
    #[cfg(windows)]
    pub const HOOK_LAUNCHER_ARGUMENTS: &str = concat!(
        "','..')|ForEach-Object{[Convert]::ToByte($_.Value,16)}));",
        "$p.Arguments='",
    );
    #[cfg(windows)]
    pub const HOOK_LAUNCHER_SUFFIX: &str = concat!(
        "';",
        "$p.UseShellExecute=$false;",
        "$c=[Diagnostics.Process]::Start($p);",
        "$c.WaitForExit();exit $c.ExitCode\"",
    );

    pub const HOOKS_LABEL: &str = "Hooks";
    pub const CLI_PERMISSIONS_LABEL: &str = "CLI permissions";
    pub const LEGACY_IDE_LABEL: &str = "Legacy MCP server";
    pub const LEGACY_CLI_PLUGIN_LABEL: &str = "Legacy CLI plugin";
}

/// Google Antigravity agent.
pub struct AntigravityIntegration;

fn global_mcp_config_path(home: &Path) -> PathBuf {
    home.join(constants::GEMINI_DIR)
        .join(constants::CONFIG_DIR)
        .join(constants::MCP_CONFIG_FILE)
}

fn project_mcp_config_path(project_path: &Path) -> PathBuf {
    project_path
        .join(constants::WORKSPACE_AGENTS_DIR)
        .join(constants::MCP_CONFIG_FILE)
}

fn mcp_config_path_for(ctx: &InstallContext) -> PathBuf {
    match &ctx.scope {
        InstallScope::Global => global_mcp_config_path(&ctx.home),
        InstallScope::Local { project_path } => project_mcp_config_path(project_path),
    }
}

/// Path to the user-level managed tokensave rules file for Antigravity.
pub fn antigravity_managed_rules_path(home: &Path) -> PathBuf {
    global_rules_path(home)
}

fn global_rules_path(home: &Path) -> PathBuf {
    home.join(constants::GEMINI_DIR)
        .join(constants::CONFIG_DIR)
        .join(constants::RULES_DIR)
        .join(constants::RULES_FILE)
}

fn project_rules_path(project_path: &Path) -> PathBuf {
    project_path
        .join(constants::WORKSPACE_AGENTS_DIR)
        .join(constants::RULES_DIR)
        .join(constants::RULES_FILE)
}

fn rules_path_for(ctx: &InstallContext) -> PathBuf {
    match &ctx.scope {
        InstallScope::Global => global_rules_path(&ctx.home),
        InstallScope::Local { project_path } => project_rules_path(project_path),
    }
}

fn global_hooks_path(home: &Path) -> PathBuf {
    home.join(constants::GEMINI_DIR)
        .join(constants::CONFIG_DIR)
        .join(constants::HOOKS_FILE)
}

fn project_hooks_path(project_path: &Path) -> PathBuf {
    project_path
        .join(constants::WORKSPACE_AGENTS_DIR)
        .join(constants::HOOKS_FILE)
}

fn hooks_path_for(ctx: &InstallContext) -> PathBuf {
    match &ctx.scope {
        InstallScope::Global => global_hooks_path(&ctx.home),
        InstallScope::Local { project_path } => project_hooks_path(project_path),
    }
}

/// Antigravity CLI settings path holding fine-grained tool permissions (#1274).
fn cli_settings_path(home: &Path) -> PathBuf {
    home.join(constants::GEMINI_DIR)
        .join(constants::CLI_DIR)
        .join(constants::CLI_SETTINGS_FILE)
}

/// Obsolete IDE MCP path written by `TokenSave` prior to #1261.
fn legacy_ide_mcp_config_path(home: &Path) -> PathBuf {
    home.join(constants::GEMINI_DIR)
        .join(constants::LEGACY_APP_DIR)
        .join(constants::MCP_CONFIG_FILE)
}

/// Obsolete flat CLI plugin file written by `TokenSave` #85 prior to #1261.
fn legacy_cli_plugin_path(home: &Path) -> PathBuf {
    home.join(constants::GEMINI_DIR)
        .join(constants::CLI_DIR)
        .join(constants::PLUGINS_DIR)
        .join(constants::LEGACY_CLI_PLUGIN_FILE)
}

impl AgentIntegration for AntigravityIntegration {
    fn name(&self) -> &'static str {
        constants::AGENT_NAME
    }

    fn id(&self) -> &'static str {
        constants::AGENT_ID
    }

    fn supports_local(&self) -> bool {
        true
    }

    fn install(&self, ctx: &InstallContext) -> Result<()> {
        let mcp_path = mcp_config_path_for(ctx);
        if let Some(parent) = mcp_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| TokenSaveError::Config {
                message: format!("failed to create directory {}: {e}", parent.display()),
            })?;
        }

        let backup = fs::backup_config_file(&mcp_path)?;
        let mut settings = match fs::load_json_file_strict(&mcp_path) {
            Ok(v) => v,
            Err(e) => {
                if let Some(ref b) = backup {
                    crate::agent_note!("  Backup preserved at: {}", b.display());
                }
                return Err(e);
            }
        };

        let Some(root) = settings.as_object_mut() else {
            if let Some(ref b) = backup {
                crate::agent_note!("  Backup preserved at: {}", b.display());
            }
            return Err(TokenSaveError::Config {
                message: format!("expected a JSON object in {}", mcp_path.display()),
            });
        };

        if root
            .get(constants::MCP_SERVERS_KEY)
            .is_some_and(|v| !v.is_object())
        {
            if let Some(ref b) = backup {
                crate::agent_note!("  Backup preserved at: {}", b.display());
            }
            return Err(TokenSaveError::Config {
                message: format!(
                    "expected `{}` to be a JSON object in {}",
                    constants::MCP_SERVERS_KEY,
                    mcp_path.display()
                ),
            });
        }

        let legacy_cmd = if ctx.is_local() {
            None
        } else {
            fs::load_json_file(&legacy_ide_mcp_config_path(&ctx.home))
                .pointer(constants::TOKENSAVE_COMMAND_POINTER)
                .cloned()
        };
        let existing_cmd = settings
            .pointer(constants::TOKENSAVE_COMMAND_POINTER)
            .or(legacy_cmd.as_ref());
        let bin = preserve_mcp_command(existing_cmd, &ctx.tokensave_bin);

        let mut entry = settings
            .get(constants::MCP_SERVERS_KEY)
            .and_then(|v| v.get(constants::TOKENSAVE_SERVER_KEY))
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        entry[constants::COMMAND_KEY] = json!(bin);
        entry[constants::ARGS_KEY] = json!([constants::SERVE_ARG]);
        settings[constants::MCP_SERVERS_KEY][constants::TOKENSAVE_SERVER_KEY] = entry;

        fs::safe_write_json_file(&mcp_path, &settings, backup.as_deref())?;
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Added tokensave MCP server to {}",
            mcp_path.display()
        );

        let rules_body = rules::rules_for_agent(constants::AGENT_ID)?;
        rules::write_managed_rules_file(&rules_path_for(ctx), &rules_body)?;

        install_hooks(&hooks_path_for(ctx), &bin)?;

        if !ctx.is_local() {
            install_cli_permissions(ctx)?;
            cleanup_legacy_install(&ctx.home);
        }

        crate::agent_note!();
        crate::agent_note!("Setup complete. Next steps:");
        crate::agent_note!("  1. cd into your project and run: tokensave init");
        crate::agent_note!(
            "  2. Restart Antigravity (IDE, App, or `agy` CLI) — tokensave tools are now available"
        );
        if !ctx.is_local() {
            crate::agent_note!(
                "  Note: Antigravity App and IDE manage MCP tool permissions in Settings > Global Permissions."
            );
        }
        Ok(())
    }

    fn uninstall(&self, ctx: &InstallContext) -> Result<()> {
        let mcp_path = mcp_config_path_for(ctx);
        uninstall_mcp_server(&mcp_path);
        rules::remove_managed_rules_file(&rules_path_for(ctx));
        uninstall_hooks(&hooks_path_for(ctx));

        if !ctx.is_local() {
            uninstall_cli_permissions(
                &cli_settings_path(&ctx.home),
                permissions_management_enabled(&ctx.home),
            );
            let legacy_ide = legacy_ide_mcp_config_path(&ctx.home);
            if legacy_ide.exists() {
                uninstall_mcp_server(&legacy_ide);
            }
            let legacy_plugin = legacy_cli_plugin_path(&ctx.home);
            if legacy_plugin.exists() {
                uninstall_legacy_cli_plugin(&legacy_plugin);
            }
        }

        crate::agent_note!();
        crate::agent_note!("Uninstall complete. Tokensave has been removed from Antigravity.");
        crate::agent_note!(
            "Restart Antigravity (IDE, App, or `agy` CLI) for changes to take effect."
        );
        Ok(())
    }

    fn install_paths(&self, ctx: &InstallContext) -> Vec<PathBuf> {
        if ctx.is_local() || !permissions_management_enabled(&ctx.home) {
            Vec::new()
        } else {
            vec![cli_settings_path(&ctx.home)]
        }
    }

    fn install_note(&self, ctx: &InstallContext) -> Option<String> {
        if ctx.is_local() {
            return None;
        }
        let mut effects = Vec::new();
        if permissions_management_enabled(&ctx.home) {
            let settings = cli_settings_path(&ctx.home);
            effects.push(format!("allows read-only tools in {}", settings.display()));
        }
        for legacy in [
            legacy_ide_mcp_config_path(&ctx.home),
            legacy_cli_plugin_path(&ctx.home),
        ] {
            if legacy.exists() {
                effects.push(format!(
                    "removes any TokenSave entry from {}, and deletes the file if nothing else is left",
                    legacy.display()
                ));
            }
        }
        (!effects.is_empty()).then(|| format!("An install also {}.", effects.join("; ")))
    }

    fn plan_uninstall(&self, ctx: &InstallContext, plan: &mut UninstallPlan) -> Result<()> {
        let mcp_path = mcp_config_path_for(ctx);
        plan.mcp(&mcp_path, &[constants::MCP_SERVERS_KEY], false);
        plan.managed_rules(&rules_path_for(ctx));
        plan.json(
            constants::HOOKS_LABEL,
            &hooks_path_for(ctx),
            false,
            remove_tokensave_hook,
        );

        if !ctx.is_local() {
            let settings_path = cli_settings_path(&ctx.home);
            let manage_permissions = permissions_management_enabled(&ctx.home);
            if path_present(&settings_path) {
                plan.json(
                    constants::CLI_PERMISSIONS_LABEL,
                    &settings_path,
                    false,
                    move |config| manage_permissions && remove_tokensave_permissions(config),
                );
            }

            let legacy_ide = legacy_ide_mcp_config_path(&ctx.home);
            if path_present(&legacy_ide) {
                plan.json(constants::LEGACY_IDE_LABEL, &legacy_ide, false, |config| {
                    uninstall::remove_mcp(config, &[constants::MCP_SERVERS_KEY])
                });
            }

            let legacy_plugin = legacy_cli_plugin_path(&ctx.home);
            if path_present(&legacy_plugin) {
                plan.inspect(constants::LEGACY_CLI_PLUGIN_LABEL, &legacy_plugin, |text| {
                    Ok(is_exclusive_legacy_plugin(text).then_some(Removal::Delete))
                });
            }
        }
        Ok(())
    }

    fn healthcheck(&self, dc: &mut DoctorCounters, ctx: &HealthcheckContext) {
        print_doctor_heading(dc);
        let project_ok = inspect_project_registration(ctx)
            .is_some_and(|(path, outcome)| report_project_registration(dc, ctx, &path, outcome));
        let global_mcp_present = doctor_check_global_settings(dc, &ctx.home, project_ok);
        if global_mcp_present || !project_ok {
            rules::check_managed_rules_file(dc, &global_rules_path(&ctx.home), constants::AGENT_ID);
            doctor_check_hooks(dc, &global_hooks_path(&ctx.home), false);
            doctor_check_cli_permissions(dc, &ctx.home, permissions_management_enabled(&ctx.home));
        }
        doctor_check_legacy_locations(dc, &ctx.home);
        if dc.live_mcp && !dc.read_only {
            doctor_check_live_mcp(dc, ctx);
        }
        print_live_mcp_note(dc);
    }

    /// Checks a project-local registration on its own. `doctor` calls this
    /// when no global integration is present, so it prints the same heading
    /// and live-check note as [`Self::healthcheck`] whenever there is a
    /// project registration to report, and stays silent otherwise.
    fn healthcheck_project(&self, dc: &mut DoctorCounters, ctx: &HealthcheckContext) -> bool {
        let Some((mcp_path, outcome)) = inspect_project_registration(ctx) else {
            return false;
        };
        print_doctor_heading(dc);
        let project_ok = report_project_registration(dc, ctx, &mcp_path, outcome);
        if dc.live_mcp && !dc.read_only {
            doctor_check_live_mcp(dc, ctx);
        }
        print_live_mcp_note(dc);
        project_ok
    }

    fn is_detected(&self, home: &Path) -> bool {
        let gemini = home.join(constants::GEMINI_DIR);
        gemini.join(constants::CONFIG_DIR).is_dir()
            || gemini.join(constants::LEGACY_APP_DIR).is_dir()
            || gemini.join(constants::CLI_DIR).is_dir()
            || gemini.join(constants::IDE_DIR).is_dir()
    }

    fn primary_config_path(&self, home: &Path) -> Option<PathBuf> {
        Some(global_mcp_config_path(home))
    }

    fn has_tokensave(&self, home: &Path) -> bool {
        [
            global_mcp_config_path(home),
            legacy_ide_mcp_config_path(home),
            legacy_cli_plugin_path(home),
        ]
        .iter()
        .any(|path| has_tokensave_entry(path))
    }
}

// ---------------------------------------------------------------------------
// Doctor helpers
// ---------------------------------------------------------------------------

fn print_doctor_heading(dc: &DoctorCounters) {
    dc.agent_heading("Antigravity integration (configuration checks)");
}

fn print_live_mcp_note(dc: &DoctorCounters) {
    if !dc.live_mcp && !dc.read_only {
        dc.info(
            "Static configuration checks only. Run `tokensave doctor --agent antigravity --live-mcp` to verify the stdio MCP handshake.",
        );
    }
    dc.info(
        "Live MCP checks require an Antigravity session. Use /mcp in the CLI or Manage MCP Servers in the IDE, then verify a tool call in the session.",
    );
}

/// Reads the project-local config. Returns `None` when there is no
/// tokensave registration to report: no project, no file, or a readable file
/// without a tokensave server.
fn inspect_project_registration(ctx: &HealthcheckContext) -> Option<(PathBuf, ConfigReadOutcome)> {
    if ctx.project_path == ctx.home {
        return None;
    }
    let mcp_path = project_mcp_config_path(&ctx.project_path);
    let outcome = inspect_mcp_config(&mcp_path);
    match &outcome {
        ConfigReadOutcome::Missing => None,
        ConfigReadOutcome::Loaded(settings) if tokensave_server_object(settings).is_none() => None,
        _ => Some((mcp_path, outcome)),
    }
}

/// Reports a registration found by [`inspect_project_registration`] and
/// returns whether it is valid.
fn report_project_registration(
    dc: &mut DoctorCounters,
    ctx: &HealthcheckContext,
    mcp_path: &Path,
    outcome: ConfigReadOutcome,
) -> bool {
    match outcome {
        ConfigReadOutcome::Missing => false,
        ConfigReadOutcome::ReadError(err) => {
            dc.fail(&format!("cannot read {}: {err}", mcp_path.display()));
            false
        }
        ConfigReadOutcome::ParseError(err) => {
            dc.fail(&format!(
                "cannot parse {} as JSON: {err}",
                mcp_path.display()
            ));
            false
        }
        ConfigReadOutcome::NotObject => {
            dc.fail(&format!("expected a JSON object in {}", mcp_path.display()));
            false
        }
        ConfigReadOutcome::Loaded(settings) => {
            let Some(server) = tokensave_server_object(&settings) else {
                return false;
            };
            if !has_serve_arg(server) {
                dc.fail(&format!(
                    "Antigravity project MCP server in {} is missing \"{}\" in args — \
                     run `tokensave install --local --agent {}`",
                    mcp_path.display(),
                    constants::SERVE_ARG,
                    constants::AGENT_ID
                ));
                return false;
            }
            if is_server_disabled(server) {
                dc.warn(&format!(
                    "Antigravity project MCP server is disabled in {}",
                    mcp_path.display()
                ));
            }
            dc.pass(&format!(
                "Antigravity project MCP server registered in {}",
                mcp_path.display()
            ));
            rules::check_managed_rules_file(
                dc,
                &project_rules_path(&ctx.project_path),
                constants::AGENT_ID,
            );
            doctor_check_hooks(dc, &project_hooks_path(&ctx.project_path), true);
            true
        }
    }
}

// ---------------------------------------------------------------------------
// Inspection & ownership helpers
// ---------------------------------------------------------------------------

enum ConfigReadOutcome {
    Missing,
    ReadError(io::Error),
    ParseError(serde_json::Error),
    NotObject,
    Loaded(Value),
}

fn inspect_mcp_config(path: &Path) -> ConfigReadOutcome {
    // Reading a named pipe would block.
    if path.exists() && !path.is_file() {
        return ConfigReadOutcome::ReadError(io::Error::other("not a regular file"));
    }
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return ConfigReadOutcome::Missing,
        Err(err) => return ConfigReadOutcome::ReadError(err),
    };
    if contents.trim().is_empty() {
        return ConfigReadOutcome::Loaded(json!({}));
    }
    match serde_json::from_str::<Value>(&contents) {
        Ok(value) if value.is_object() => ConfigReadOutcome::Loaded(value),
        Ok(_) => ConfigReadOutcome::NotObject,
        Err(err) => ConfigReadOutcome::ParseError(err),
    }
}

fn path_present(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(err) => err.kind() != io::ErrorKind::NotFound,
    }
}

fn tokensave_server_object(settings: &Value) -> Option<&serde_json::Map<String, Value>> {
    settings
        .get(constants::MCP_SERVERS_KEY)
        .and_then(|v| v.get(constants::TOKENSAVE_SERVER_KEY))
        .and_then(Value::as_object)
}

fn has_tokensave_entry(path: &Path) -> bool {
    matches!(
        inspect_mcp_config(path),
        ConfigReadOutcome::Loaded(ref settings) if tokensave_server_object(settings).is_some()
    )
}

fn has_serve_arg(server: &serde_json::Map<String, Value>) -> bool {
    server
        .get(constants::ARGS_KEY)
        .and_then(Value::as_array)
        .is_some_and(|args| {
            args.iter()
                .any(|v| v.as_str() == Some(constants::SERVE_ARG))
        })
}

fn is_server_disabled(server: &serde_json::Map<String, Value>) -> bool {
    server
        .get(constants::DISABLED_KEY)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn is_exclusive_legacy_plugin(text: &str) -> bool {
    let Ok(mut config) = fs::parse_config_json(text, false) else {
        return false;
    };
    let is_owned = uninstall::remove_mcp(&mut config, &[constants::MCP_SERVERS_KEY]);
    let only_empty_servers = config.as_object().is_some_and(|obj| obj.len() == 1)
        && config
            .get(constants::MCP_SERVERS_KEY)
            .and_then(Value::as_object)
            .is_some_and(serde_json::Map::is_empty);
    is_owned && only_empty_servers
}

// ---------------------------------------------------------------------------
// Legacy cleanup & uninstall helpers
// ---------------------------------------------------------------------------

/// Remove obsolete pre-#1261 `TokenSave` artifacts on global reinstall/upgrade
/// without failing if they are absent or contain unrelated user content.
fn cleanup_legacy_install(home: &Path) {
    let legacy_ide = legacy_ide_mcp_config_path(home);
    if legacy_ide.exists() {
        uninstall_mcp_server(&legacy_ide);
    }
    let legacy_plugin = legacy_cli_plugin_path(home);
    if legacy_plugin.exists() {
        uninstall_legacy_cli_plugin(&legacy_plugin);
    }
}

fn uninstall_mcp_server(mcp_path: &Path) {
    if !mcp_path.exists() {
        crate::agent_note!("  {} not found, skipping", mcp_path.display());
        return;
    }

    let Ok(contents) = std::fs::read_to_string(mcp_path) else {
        return;
    };
    let Ok(mut settings) = serde_json::from_str::<Value>(&contents) else {
        return;
    };

    if !uninstall::remove_mcp(&mut settings, &[constants::MCP_SERVERS_KEY]) {
        crate::agent_note!(
            "  No tokensave MCP server in {}, skipping",
            mcp_path.display()
        );
        return;
    }

    let is_empty = settings.as_object().is_some_and(|o| {
        o.iter().all(|(k, v)| {
            k == constants::MCP_SERVERS_KEY && v.as_object().is_some_and(serde_json::Map::is_empty)
        })
    });

    if is_empty {
        std::fs::remove_file(mcp_path).ok();
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed {} (was empty)",
            mcp_path.display()
        );
    } else if fs::backup_and_write_json(mcp_path, &settings) {
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed tokensave MCP server from {}",
            mcp_path.display()
        );
    }
}

/// Remove the obsolete flat CLI plugin file only when it contains exclusively
/// a TokenSave-owned `mcpServers.tokensave` entry.
fn uninstall_legacy_cli_plugin(plugin_path: &Path) {
    if !plugin_path.exists() {
        crate::agent_note!("  {} not found, skipping", plugin_path.display());
        return;
    }
    let Ok(contents) = std::fs::read_to_string(plugin_path) else {
        return;
    };
    if !is_exclusive_legacy_plugin(&contents) {
        crate::agent_note!(
            "  {} has non-tokensave content, leaving untouched",
            plugin_path.display()
        );
        return;
    }
    if std::fs::remove_file(plugin_path).is_ok() {
        crate::agent_note!("\x1b[32m✔\x1b[0m Removed {}", plugin_path.display());
    }
}

// ---------------------------------------------------------------------------
// Lifecycle hooks helpers (hooks.json)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn windows_hook_launcher(binary: &str) -> String {
    let prefix = constants::HOOK_LAUNCHER_PREFIX;
    let suffix = constants::HOOK_LAUNCHER_SUFFIX;
    let arguments = constants::HOOK_LAUNCHER_ARGUMENTS;
    let subcommand = constants::PRE_TOOL_USE_SUBCOMMAND;
    // Keep characters interpreted by cmd.exe out of the command line.
    // ProcessStartInfo inherits stdin, stdout, and stderr from the hook runner.
    let binary = hex::encode(binary);
    format!("{prefix}{binary}{arguments}{subcommand}{suffix}")
}

fn format_hook_command(binary: &str) -> String {
    #[cfg(windows)]
    if binary.contains(['%', '!']) {
        return windows_hook_launcher(binary);
    }

    let quoted = if cfg!(windows) {
        if binary.chars().any(|c| {
            c.is_whitespace()
                || matches!(c, '"' | '&' | '^' | '(' | ')' | '%' | '!' | '|' | '<' | '>')
        }) {
            format!("\"{}\"", binary.replace('"', "\\\""))
        } else {
            binary.to_string()
        }
    } else if binary.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '\'' | '"' | '$' | '`' | '\\' | ';' | '&' | '|' | '<' | '>' | '(' | ')'
            )
    }) {
        format!("'{}'", binary.replace('\'', "'\\''"))
    } else {
        binary.to_string()
    };
    format!("{quoted} {}", constants::PRE_TOOL_USE_SUBCOMMAND)
}

fn is_tokensave_hook_command(command: &str) -> bool {
    #[cfg(windows)]
    if let Some(script) = command.trim().strip_prefix(constants::HOOK_LAUNCHER_PREFIX) {
        return script
            .split_once(constants::HOOK_LAUNCHER_ARGUMENTS)
            .and_then(|(encoded, _)| hex::decode(encoded).ok())
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .is_some_and(|binary| command.trim() == windows_hook_launcher(&binary));
    }

    let Some((binary, subcommand)) = command.trim().rsplit_once(' ') else {
        return false;
    };
    if subcommand != constants::PRE_TOOL_USE_SUBCOMMAND
        && subcommand != constants::LEGACY_PRE_TOOL_USE_SUBCOMMAND
    {
        return false;
    }
    let unquoted = binary.trim().trim_matches(['\'', '"']);
    Path::new(unquoted)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem.eq_ignore_ascii_case(constants::TOKENSAVE_COMMAND_STEM))
}

fn matches_pre_tool_use_matcher(group: &Value) -> bool {
    group.get(constants::MATCHER_KEY).and_then(Value::as_str)
        == Some(constants::PRE_TOOL_USE_MATCHER)
}

fn matches_legacy_run_command(group: &Value) -> bool {
    group.get(constants::MATCHER_KEY).and_then(Value::as_str)
        == Some(constants::LEGACY_RUN_COMMAND_MATCHER)
}

fn matches_tokensave_matcher(group: &Value) -> bool {
    matches_pre_tool_use_matcher(group) || matches_legacy_run_command(group)
}

fn is_tokensave_handler(handler: &Value) -> bool {
    handler
        .get(constants::TYPE_KEY)
        .is_none_or(|value| value.as_str() == Some(constants::COMMAND_TYPE))
        && handler
            .get(constants::COMMAND_KEY)
            .and_then(Value::as_str)
            .is_some_and(is_tokensave_hook_command)
}

fn install_hooks(hooks_path: &Path, binary: &str) -> Result<()> {
    if let Some(parent) = hooks_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| TokenSaveError::Config {
            message: format!("failed to create directory {}: {e}", parent.display()),
        })?;
    }

    let backup = fs::backup_config_file(hooks_path)?;
    let mut hooks = match fs::load_json_file_strict(hooks_path) {
        Ok(v) => v,
        Err(e) => {
            if let Some(ref b) = backup {
                crate::agent_note!("  Backup preserved at: {}", b.display());
            }
            return Err(e);
        }
    };

    let Some(root) = hooks.as_object_mut() else {
        if let Some(ref b) = backup {
            crate::agent_note!("  Backup preserved at: {}", b.display());
        }
        return Err(TokenSaveError::Config {
            message: format!("expected a JSON object in {}", hooks_path.display()),
        });
    };

    let groups = root
        .entry(constants::HOOK_NAME)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .and_then(|entry| {
            entry
                .entry(constants::PRE_TOOL_USE_KEY)
                .or_insert_with(|| json!([]))
                .as_array_mut()
        })
        .ok_or_else(|| TokenSaveError::Config {
            message: format!(
                "expected an array at {}.{} in {}",
                constants::HOOK_NAME,
                constants::PRE_TOOL_USE_KEY,
                hooks_path.display()
            ),
        })?;
    let command = format_hook_command(binary);
    if let Some(handler) = groups
        .iter_mut()
        .filter(|group| matches_pre_tool_use_matcher(group))
        .filter_map(|group| group.get_mut(constants::HOOKS_KEY)?.as_array_mut())
        .flatten()
        .find(|handler| is_tokensave_handler(handler))
    {
        handler[constants::COMMAND_KEY] = json!(command);
    } else {
        // Migrate a pre-#1285 `run_command`-only handler onto the unified
        // search matcher while leaving any unrelated user handlers on their
        // original `run_command` matcher untouched.
        let mut migrated_handler: Option<Value> = None;
        groups.retain_mut(|group| {
            if !matches_legacy_run_command(group) {
                return true;
            }
            let Some(handlers) = group
                .get_mut(constants::HOOKS_KEY)
                .and_then(Value::as_array_mut)
            else {
                return true;
            };
            let Some(idx) = handlers.iter().position(is_tokensave_handler) else {
                return true;
            };
            let mut old = handlers.remove(idx);
            old[constants::COMMAND_KEY] = json!(command);
            migrated_handler = Some(old);
            !handlers.is_empty()
                || group.as_object().is_some_and(|obj| {
                    obj.keys()
                        .any(|k| k != constants::MATCHER_KEY && k != constants::HOOKS_KEY)
                })
        });
        let handler_entry = migrated_handler.unwrap_or_else(|| {
            json!({
                constants::TYPE_KEY: constants::COMMAND_TYPE,
                constants::COMMAND_KEY: command,
            })
        });
        groups.push(json!({
            constants::MATCHER_KEY: constants::PRE_TOOL_USE_MATCHER,
            constants::HOOKS_KEY: [handler_entry]
        }));
    }

    fs::safe_write_json_file(hooks_path, &hooks, backup.as_deref())?;
    crate::agent_note!(
        "\x1b[32m✔\x1b[0m Configured Antigravity PreToolUse hook in {}",
        hooks_path.display()
    );
    Ok(())
}

fn remove_tokensave_hook(config: &mut Value) -> bool {
    let Some(root) = config.as_object_mut() else {
        return false;
    };
    let Some(entry) = root
        .get_mut(constants::HOOK_NAME)
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let Some(groups) = entry
        .get_mut(constants::PRE_TOOL_USE_KEY)
        .and_then(Value::as_array_mut)
    else {
        return false;
    };

    let mut removed = false;
    groups.retain_mut(|group| {
        if !matches_tokensave_matcher(group) {
            return true;
        }
        let Some(handlers) = group
            .get_mut(constants::HOOKS_KEY)
            .and_then(Value::as_array_mut)
        else {
            return true;
        };
        let before = handlers.len();
        handlers.retain(|handler| !is_tokensave_handler(handler));
        if handlers.len() == before {
            return true;
        }
        removed = true;
        !handlers.is_empty()
            || group.as_object().is_some_and(|group| {
                group
                    .keys()
                    .any(|key| key != constants::MATCHER_KEY && key != constants::HOOKS_KEY)
            })
    });

    if removed && groups.is_empty() {
        entry.remove(constants::PRE_TOOL_USE_KEY);
        if entry.is_empty()
            || (entry.len() == 1
                && entry
                    .get(constants::HOOK_ENABLED_KEY)
                    .is_some_and(Value::is_boolean))
        {
            root.remove(constants::HOOK_NAME);
        }
    }
    removed
}

fn uninstall_hooks(hooks_path: &Path) {
    if !hooks_path.exists() {
        crate::agent_note!("  {} not found, skipping", hooks_path.display());
        return;
    }

    let Ok(contents) = std::fs::read_to_string(hooks_path) else {
        return;
    };
    let Ok(mut hooks) = serde_json::from_str::<Value>(&contents) else {
        return;
    };

    if !remove_tokensave_hook(&mut hooks) {
        crate::agent_note!("  No tokensave hook in {}, skipping", hooks_path.display());
        return;
    }

    let is_empty = hooks.as_object().is_some_and(serde_json::Map::is_empty);
    if is_empty {
        std::fs::remove_file(hooks_path).ok();
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed {} (was empty)",
            hooks_path.display()
        );
    } else if fs::backup_and_write_json(hooks_path, &hooks) {
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed tokensave hook from {}",
            hooks_path.display()
        );
    }
}

fn has_valid_pre_tool_use_hook(entry: &serde_json::Map<String, Value>) -> bool {
    entry
        .get(constants::PRE_TOOL_USE_KEY)
        .and_then(Value::as_array)
        .is_some_and(|groups| {
            groups.iter().any(|group| {
                matches_tokensave_matcher(group)
                    && group
                        .get(constants::HOOKS_KEY)
                        .and_then(Value::as_array)
                        .is_some_and(|handlers| handlers.iter().any(is_tokensave_handler))
            })
        })
}

// ---------------------------------------------------------------------------
// Healthcheck helpers
// ---------------------------------------------------------------------------

fn doctor_check_global_settings(dc: &mut DoctorCounters, home: &Path, project_ok: bool) -> bool {
    let mcp_path = global_mcp_config_path(home);

    match inspect_mcp_config(&mcp_path) {
        ConfigReadOutcome::Missing => {
            if project_ok {
                dc.info(&format!(
                    "Global Antigravity config {} not present (project-local registration found)",
                    mcp_path.display()
                ));
            } else {
                dc.fail(&format!(
                    "{} not found — run `tokensave install --agent {}`",
                    mcp_path.display(),
                    constants::AGENT_ID
                ));
            }
            false
        }
        ConfigReadOutcome::ReadError(err) => {
            dc.fail(&format!("cannot read {}: {err}", mcp_path.display()));
            false
        }
        ConfigReadOutcome::ParseError(err) => {
            dc.fail(&format!(
                "cannot parse {} as JSON: {err}",
                mcp_path.display()
            ));
            false
        }
        ConfigReadOutcome::NotObject => {
            dc.fail(&format!("expected a JSON object in {}", mcp_path.display()));
            false
        }
        ConfigReadOutcome::Loaded(settings) => {
            let Some(server) = tokensave_server_object(&settings) else {
                if project_ok {
                    dc.info(&format!(
                        "Global Antigravity config {} has no tokensave entry \
                         (project-local registration found)",
                        mcp_path.display()
                    ));
                } else {
                    dc.fail(&format!(
                        "MCP server NOT registered in {} — run `tokensave install --agent {}`",
                        mcp_path.display(),
                        constants::AGENT_ID
                    ));
                }
                return false;
            };

            if !has_serve_arg(server) {
                dc.fail(&format!(
                    "MCP server in {} is missing \"{}\" in args — \
                     run `tokensave install --agent {}`",
                    mcp_path.display(),
                    constants::SERVE_ARG,
                    constants::AGENT_ID
                ));
                return true;
            }

            if is_server_disabled(server) {
                dc.warn(&format!(
                    "MCP server is disabled in {} — enable it via `agy mcp enable {}`",
                    mcp_path.display(),
                    constants::TOKENSAVE_SERVER_KEY
                ));
            }

            dc.pass(&format!("MCP server registered in {}", mcp_path.display()));
            true
        }
    }
}

fn doctor_check_hooks(dc: &mut DoctorCounters, hooks_path: &Path, is_local: bool) {
    let install_cmd = if is_local {
        format!("tokensave install --local --agent {}", constants::AGENT_ID)
    } else {
        format!("tokensave install --agent {}", constants::AGENT_ID)
    };
    match inspect_mcp_config(hooks_path) {
        ConfigReadOutcome::Missing => {
            dc.warn(&format!(
                "Antigravity PreToolUse hook not found at {} — run `{install_cmd}`",
                hooks_path.display()
            ));
        }
        ConfigReadOutcome::ReadError(err) => {
            dc.fail(&format!("cannot read {}: {err}", hooks_path.display()));
        }
        ConfigReadOutcome::ParseError(err) => {
            dc.fail(&format!(
                "cannot parse {} as JSON: {err}",
                hooks_path.display()
            ));
        }
        ConfigReadOutcome::NotObject => {
            dc.fail(&format!(
                "expected a JSON object in {}",
                hooks_path.display()
            ));
        }
        ConfigReadOutcome::Loaded(hooks) => {
            let Some(entry) = hooks.get(constants::HOOK_NAME).and_then(Value::as_object) else {
                dc.warn(&format!(
                    "Antigravity PreToolUse hook missing in {} — run `{install_cmd}`",
                    hooks_path.display()
                ));
                return;
            };
            if entry
                .get(constants::HOOK_ENABLED_KEY)
                .and_then(Value::as_bool)
                == Some(false)
            {
                dc.warn(&format!(
                    "Antigravity PreToolUse hook is disabled in {}",
                    hooks_path.display()
                ));
            }
            if has_valid_pre_tool_use_hook(entry) {
                dc.pass(&format!(
                    "Antigravity PreToolUse hook configured in {}",
                    hooks_path.display()
                ));
            } else {
                dc.warn(&format!(
                    "Antigravity PreToolUse hook in {} is incomplete — run `{install_cmd}`",
                    hooks_path.display()
                ));
            }
        }
    }
}

fn doctor_check_legacy_locations(dc: &mut DoctorCounters, home: &Path) {
    let legacy_ide = legacy_ide_mcp_config_path(home);
    match inspect_mcp_config(&legacy_ide) {
        ConfigReadOutcome::ReadError(err) => {
            dc.warn(&format!(
                "cannot inspect legacy Antigravity config {}: {err}",
                legacy_ide.display()
            ));
        }
        ConfigReadOutcome::Loaded(ref settings) if tokensave_server_object(settings).is_some() => {
            dc.warn(&format!(
                "Obsolete legacy Antigravity MCP entry found in {} (ignored by current Antigravity) — \
                 run `tokensave install --agent {}` to migrate and clean up",
                legacy_ide.display(),
                constants::AGENT_ID
            ));
        }
        ConfigReadOutcome::Missing
        | ConfigReadOutcome::ParseError(_)
        | ConfigReadOutcome::NotObject
        | ConfigReadOutcome::Loaded(_) => {}
    }

    let legacy_plugin = legacy_cli_plugin_path(home);
    match inspect_mcp_config(&legacy_plugin) {
        ConfigReadOutcome::ReadError(err) => {
            dc.warn(&format!(
                "cannot inspect legacy Antigravity CLI plugin {}: {err}",
                legacy_plugin.display()
            ));
        }
        ConfigReadOutcome::Loaded(ref settings) if tokensave_server_object(settings).is_some() => {
            dc.warn(&format!(
                "Obsolete flat Antigravity CLI plugin found at {} (ignored by `agy`) — \
                 run `tokensave install --agent {}` to migrate and clean up",
                legacy_plugin.display(),
                constants::AGENT_ID
            ));
        }
        ConfigReadOutcome::Missing
        | ConfigReadOutcome::ParseError(_)
        | ConfigReadOutcome::NotObject
        | ConfigReadOutcome::Loaded(_) => {}
    }
}

// ---------------------------------------------------------------------------
// Live stdio MCP handshake check (`doctor --live-mcp`, #1284)
// ---------------------------------------------------------------------------

struct StdioRegistration {
    scope_label: &'static str,
    config_path: PathBuf,
    command: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    disabled: bool,
}

/// Ensures a spawned MCP server child process is always terminated and reaped,
/// including on timeout, error, or unwind.
struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn shutdown(mut self) {
        let deadline = Instant::now() + Duration::from_millis(constants::LIVE_MCP_SHUTDOWN_MS);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn active_stdio_registration(
    ctx: &HealthcheckContext,
) -> std::result::Result<StdioRegistration, String> {
    let candidates = [
        ("workspace", project_mcp_config_path(&ctx.project_path)),
        ("global", global_mcp_config_path(&ctx.home)),
    ];
    for (scope_label, path) in candidates {
        if scope_label == "workspace" && ctx.project_path == ctx.home {
            continue;
        }
        let ConfigReadOutcome::Loaded(settings) = inspect_mcp_config(&path) else {
            continue;
        };
        let Some(server) = tokensave_server_object(&settings) else {
            continue;
        };
        let command = server
            .get(constants::COMMAND_KEY)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                format!(
                    "Antigravity {scope_label} MCP entry in {} has no valid `{}`",
                    path.display(),
                    constants::COMMAND_KEY
                )
            })?
            .to_string();
        let args: Vec<String> = server
            .get(constants::ARGS_KEY)
            .and_then(Value::as_array)
            .ok_or_else(|| {
                format!(
                    "Antigravity {scope_label} MCP entry in {} has no `{}` array",
                    path.display(),
                    constants::ARGS_KEY
                )
            })?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| format!("non-string argument in {}", path.display()))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut env = Vec::new();
        if let Some(env_val) = server.get(constants::ENV_KEY) {
            let Some(env_obj) = env_val.as_object() else {
                return Err(format!(
                    "expected `{}` to be an object in {}",
                    constants::ENV_KEY,
                    path.display()
                ));
            };
            for (k, v) in env_obj {
                let Some(val) = v.as_str() else {
                    return Err(format!(
                        "non-string env value for `{k}` in {}",
                        path.display()
                    ));
                };
                env.push((k.clone(), val.to_string()));
            }
        }
        return Ok(StdioRegistration {
            scope_label,
            config_path: path,
            command,
            args,
            env,
            disabled: is_server_disabled(server),
        });
    }
    Err("no active Antigravity MCP registration found".to_string())
}

fn send_jsonrpc(stdin: &mut impl Write, message: &Value) -> std::result::Result<(), String> {
    let serialized = serde_json::to_string(message).map_err(|e| e.to_string())?;
    stdin
        .write_all(serialized.as_bytes())
        .and_then(|()| stdin.write_all(b"\n"))
        .and_then(|()| stdin.flush())
        .map_err(|e| format!("failed to write to MCP server stdin: {e}"))
}

fn recv_jsonrpc_response(
    rx: &mpsc::Receiver<io::Result<String>>,
    request_id: u64,
    method: &str,
    timeout: Duration,
) -> std::result::Result<Value, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(format!("{method}: timed out after {}s", timeout.as_secs()));
        };
        let line = match rx.recv_timeout(remaining) {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => return Err(format!("{method}: stdout read error: {err}")),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(format!("{method}: timed out after {}s", timeout.as_secs()));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(format!("{method}: server closed stdout before replying"));
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("{method}: invalid JSON-RPC frame: {e}"))?;
        if parsed.get("id").and_then(Value::as_u64) != Some(request_id) {
            continue;
        }
        if let Some(error) = parsed.get("error") {
            return Err(format!("{method}: server returned JSON-RPC error: {error}"));
        }
        let Some(result) = parsed.get("result") else {
            return Err(format!("{method}: JSON-RPC response missing `result`"));
        };
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(format!("{method}: tool returned `isError: true`"));
        }
        return Ok(result.clone());
    }
}

fn doctor_check_live_mcp(dc: &mut DoctorCounters, ctx: &HealthcheckContext) {
    dc.agent_heading("Antigravity live stdio MCP checks");
    let reg = match active_stdio_registration(ctx) {
        Ok(reg) => reg,
        Err(err) => {
            dc.fail(&format!("Live stdio MCP check failed (config): {err}"));
            return;
        }
    };
    if reg.disabled {
        dc.warn(&format!(
            "Live stdio MCP check skipped: {} registration in {} is disabled",
            reg.scope_label,
            reg.config_path.display()
        ));
        return;
    }

    let mut cmd = Command::new(&reg.command);
    cmd.args(&reg.args)
        .current_dir(&ctx.project_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in &reg.env {
        cmd.env(k, v);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            dc.fail(&format!(
                "Live stdio MCP launch failed ({}, {}): {err}",
                reg.scope_label,
                reg.config_path.display()
            ));
            return;
        }
    };
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        dc.fail("Live stdio MCP launch failed: stdin pipe unavailable");
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        dc.fail("Live stdio MCP launch failed: stdout pipe unavailable");
        return;
    };
    let guard = ChildGuard { child };

    let (tx, rx) = mpsc::channel();
    let reader_handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if line.len() > constants::LIVE_MCP_MAX_RESPONSE_BYTES {
                        let _ = tx.send(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "MCP response exceeded size cap",
                        )));
                        break;
                    }
                    if tx.send(Ok(std::mem::take(&mut line))).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err));
                    break;
                }
            }
        }
    });

    let timeout = Duration::from_secs(constants::LIVE_MCP_TIMEOUT_SECS);
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": constants::LIVE_MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": constants::LIVE_MCP_CLIENT_NAME,
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    });
    if let Err(err) = send_jsonrpc(&mut stdin, &init_req)
        .and_then(|()| recv_jsonrpc_response(&rx, 1, "initialize", timeout))
    {
        dc.fail(&format!("Live stdio MCP handshake failed: {err}"));
        drop(stdin);
        guard.shutdown();
        let _ = reader_handle.join();
        return;
    }
    if let Err(err) = send_jsonrpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }),
    ) {
        dc.fail(&format!("Live stdio MCP handshake failed: {err}"));
        drop(stdin);
        guard.shutdown();
        let _ = reader_handle.join();
        return;
    }
    dc.pass(&format!(
        "Live stdio MCP initialize succeeded ({} config: {})",
        reg.scope_label,
        reg.config_path.display()
    ));

    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });
    match send_jsonrpc(&mut stdin, &list_req)
        .and_then(|()| recv_jsonrpc_response(&rx, 2, "tools/list", timeout))
    {
        Ok(result) => {
            let tools = result
                .get("tools")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            let has_core = tools.iter().any(|t| {
                t.get("name").and_then(Value::as_str) == Some(constants::LIVE_MCP_CORE_TOOL)
            });
            if has_core {
                dc.pass(&format!(
                    "Live stdio MCP tools/list advertised {} tool(s), including {}",
                    tools.len(),
                    constants::LIVE_MCP_CORE_TOOL
                ));
            } else {
                dc.fail(&format!(
                    "Live stdio MCP tools/list did not advertise `{}` ({} tool(s) returned)",
                    constants::LIVE_MCP_CORE_TOOL,
                    tools.len()
                ));
            }
        }
        Err(err) => {
            dc.fail(&format!("Live stdio MCP tools/list failed: {err}"));
            drop(stdin);
            guard.shutdown();
            let _ = reader_handle.join();
            return;
        }
    }

    if TokenSave::is_initialized(&ctx.project_path) {
        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": constants::LIVE_MCP_STATUS_TOOL,
                "arguments": {}
            }
        });
        match send_jsonrpc(&mut stdin, &call_req)
            .and_then(|()| recv_jsonrpc_response(&rx, 3, "tools/call", timeout))
        {
            Ok(_) => dc.pass(&format!(
                "Live stdio MCP tools/call ({}) succeeded for indexed workspace",
                constants::LIVE_MCP_STATUS_TOOL
            )),
            Err(err) => dc.fail(&format!(
                "Live stdio MCP tools/call ({}) failed: {err}",
                constants::LIVE_MCP_STATUS_TOOL
            )),
        }
    } else {
        dc.info("Live stdio MCP tools/call skipped: current workspace is not initialized (`tokensave init`)");
    }

    drop(stdin);
    guard.shutdown();
    let _ = reader_handle.join();
}

// ---------------------------------------------------------------------------
// CLI MCP tool permissions helpers (~/.gemini/antigravity-cli/settings.json)
// ---------------------------------------------------------------------------

fn format_mcp_permission(tool_name: &str) -> String {
    format!(
        "{}{tool_name}{}",
        constants::MCP_PERM_PREFIX,
        constants::MCP_PERM_SUFFIX
    )
}

fn permission_tool_target(entry: &str) -> Option<&str> {
    entry
        .strip_prefix(constants::MCP_PERM_PREFIX)?
        .strip_suffix(constants::MCP_PERM_SUFFIX)
}

fn is_tokensave_permission(entry: &str) -> bool {
    permission_tool_target(entry).is_some()
}

fn is_server_wide_tokensave_permission(entry: &str) -> bool {
    permission_tool_target(entry)
        .is_some_and(|target| target == constants::WILDCARD_STR || target.contains('*'))
}

/// Whether `tool_name` is already covered by a `TokenSave`-scoped grant in
/// `permissions.allow` (exact tool or anchored `mcp(tokensave/<prefix>*)`).
/// Global `mcp(*)` is deliberately excluded so revoking it never silently
/// drops `TokenSave`'s own grants.
fn permission_is_covered(tool_name: &str, installed: &[&str]) -> bool {
    installed.iter().any(|entry| {
        let Some(target) = permission_tool_target(entry) else {
            return false;
        };
        if target == tool_name || target == constants::WILDCARD_STR {
            return true;
        }
        target
            .strip_suffix(constants::WILDCARD_STR)
            .is_some_and(|prefix| tool_name.starts_with(prefix))
    })
}

fn blocking_tokensave_policy_entry<'a>(entries: &[&'a str]) -> Option<&'a str> {
    entries
        .iter()
        .copied()
        .find(|entry| *entry == constants::MCP_GLOBAL_WILDCARD || is_tokensave_permission(entry))
}

fn install_cli_permissions(ctx: &InstallContext) -> Result<()> {
    if !permissions_management_enabled(&ctx.home) {
        crate::agent_note!("{PERMISSIONS_USER_MANAGED_NOTE}");
        return Ok(());
    }

    let settings_path = cli_settings_path(&ctx.home);
    if let Some(parent) = settings_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| TokenSaveError::Config {
            message: format!("failed to create directory {}: {e}", parent.display()),
        })?;
    }

    let existed = settings_path.exists();
    let backup = fs::backup_config_file(&settings_path)?;
    let mut settings = match fs::load_json_file_strict(&settings_path) {
        Ok(v) => v,
        Err(e) => {
            if let Some(ref b) = backup {
                crate::agent_note!("  Backup preserved at: {}", b.display());
            }
            return Err(e);
        }
    };

    let Some(root) = settings.as_object_mut() else {
        if let Some(ref b) = backup {
            crate::agent_note!("  Backup preserved at: {}", b.display());
        }
        return Err(TokenSaveError::Config {
            message: format!("expected a JSON object in {}", settings_path.display()),
        });
    };

    if root
        .get(constants::PERMISSIONS_KEY)
        .is_some_and(|v| !v.is_object())
    {
        crate::agent_note!(
            "  Skipping Antigravity CLI permissions in {}: unexpected `{}` format",
            settings_path.display(),
            constants::PERMISSIONS_KEY
        );
        return Ok(());
    }
    if root
        .get(constants::PERMISSIONS_KEY)
        .and_then(|v| v.get(constants::ALLOW_KEY))
        .is_some_and(|v| !v.is_array())
    {
        crate::agent_note!(
            "  Skipping Antigravity CLI permissions in {}: unexpected `{}.{}` format",
            settings_path.display(),
            constants::PERMISSIONS_KEY,
            constants::ALLOW_KEY
        );
        return Ok(());
    }

    let original_allow = root
        .get(constants::PERMISSIONS_KEY)
        .and_then(|v| v.get(constants::ALLOW_KEY))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut allow = original_allow.clone();

    if ctx.force_permission_style {
        allow.retain(|entry| !entry.as_str().is_some_and(is_tokensave_permission));
    } else if allow
        .iter()
        .filter_map(Value::as_str)
        .any(is_server_wide_tokensave_permission)
    {
        crate::agent_note!(
            "  Existing Antigravity server-wide approval kept. Run tokensave install --agent {} --reset-tool-approvals to restore write prompts.",
            constants::AGENT_ID
        );
    }

    let existing: Vec<String> = allow
        .iter()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect();
    let existing_refs: Vec<&str> = existing.iter().map(String::as_str).collect();
    for tool_name in crate::agents::approved_tool_names(&ctx.tool_permissions) {
        if !permission_is_covered(&tool_name, &existing_refs) {
            allow.push(Value::String(format_mcp_permission(&tool_name)));
        }
    }

    if existed && allow == original_allow {
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Antigravity CLI tool permissions up to date in {}",
            settings_path.display()
        );
        return Ok(());
    }

    let perms = root
        .entry(constants::PERMISSIONS_KEY)
        .or_insert_with(|| json!({}));
    if let Some(perms_obj) = perms.as_object_mut() {
        perms_obj.insert(constants::ALLOW_KEY.to_string(), Value::Array(allow));
    }

    fs::safe_write_json_file(&settings_path, &settings, backup.as_deref())?;
    crate::agent_note!(
        "\x1b[32m✔\x1b[0m Configured Antigravity CLI tool permissions in {}",
        settings_path.display()
    );
    Ok(())
}

fn remove_tokensave_permissions(settings: &mut Value) -> bool {
    let Some(perms) = settings
        .get_mut(constants::PERMISSIONS_KEY)
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let Some(allow) = perms
        .get_mut(constants::ALLOW_KEY)
        .and_then(Value::as_array_mut)
    else {
        return false;
    };

    let before = allow.len();
    allow.retain(|entry| !entry.as_str().is_some_and(is_tokensave_permission));
    if allow.len() == before {
        return false;
    }

    if allow.is_empty() {
        perms.remove(constants::ALLOW_KEY);
        if perms.is_empty() {
            if let Some(root) = settings.as_object_mut() {
                root.remove(constants::PERMISSIONS_KEY);
            }
        }
    }
    true
}

fn uninstall_cli_permissions(settings_path: &Path, manage_permissions: bool) {
    if !manage_permissions {
        crate::agent_note!("{PERMISSIONS_USER_MANAGED_NOTE}");
        return;
    }
    if !settings_path.exists() {
        crate::agent_note!("  {} not found, skipping", settings_path.display());
        return;
    }
    let Ok(contents) = std::fs::read_to_string(settings_path) else {
        return;
    };
    let Ok(mut settings) = serde_json::from_str::<Value>(&contents) else {
        return;
    };
    if !remove_tokensave_permissions(&mut settings) {
        crate::agent_note!(
            "  No tokensave permissions in {}, skipping",
            settings_path.display()
        );
        return;
    }

    let is_empty = settings.as_object().is_some_and(serde_json::Map::is_empty);
    if is_empty {
        std::fs::remove_file(settings_path).ok();
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed {} (was empty)",
            settings_path.display()
        );
    } else if fs::backup_and_write_json(settings_path, &settings) {
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed tokensave CLI tool permissions from {}",
            settings_path.display()
        );
    }
}

fn doctor_check_cli_permissions(dc: &mut DoctorCounters, home: &Path, manage_permissions: bool) {
    if !manage_permissions {
        dc.info(PERMISSIONS_USER_MANAGED_DOCTOR);
        return;
    }

    let settings_path = cli_settings_path(home);
    match inspect_mcp_config(&settings_path) {
        ConfigReadOutcome::Missing => {
            dc.warn(&format!(
                "Antigravity CLI settings not found at {} — run `tokensave install --agent {}` \
                 to auto-approve read-only TokenSave MCP tools in `agy` CLI",
                settings_path.display(),
                constants::AGENT_ID
            ));
        }
        ConfigReadOutcome::ReadError(err) => {
            dc.fail(&format!("cannot read {}: {err}", settings_path.display()));
        }
        ConfigReadOutcome::ParseError(err) => {
            dc.fail(&format!(
                "cannot parse {} as JSON: {err}",
                settings_path.display()
            ));
        }
        ConfigReadOutcome::NotObject => {
            dc.fail(&format!(
                "expected a JSON object in {}",
                settings_path.display()
            ));
        }
        ConfigReadOutcome::Loaded(settings) => {
            if settings
                .get(constants::PERMISSIONS_KEY)
                .is_some_and(|v| !v.is_object())
                || settings
                    .get(constants::PERMISSIONS_KEY)
                    .and_then(|v| v.get(constants::ALLOW_KEY))
                    .is_some_and(|v| !v.is_array())
            {
                dc.warn(&format!(
                    "Antigravity CLI permissions in {} use an unrecognized schema; skipping permission checks",
                    settings_path.display()
                ));
                return;
            }

            let perms = settings
                .get(constants::PERMISSIONS_KEY)
                .and_then(Value::as_object);
            let extract_strs = |key: &str| -> Vec<&str> {
                perms
                    .and_then(|p| p.get(key))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default()
            };

            let deny = extract_strs(constants::DENY_KEY);
            if let Some(rule) = blocking_tokensave_policy_entry(&deny) {
                dc.warn(&format!(
                    "Antigravity CLI `permissions.deny` contains `{rule}` in {} — Deny overrides Allow",
                    settings_path.display()
                ));
            }
            let ask = extract_strs(constants::ASK_KEY);
            if let Some(rule) = blocking_tokensave_policy_entry(&ask) {
                dc.warn(&format!(
                    "Antigravity CLI `permissions.ask` contains `{rule}` in {} — Ask overrides Allow",
                    settings_path.display()
                ));
            }

            let allow = extract_strs(constants::ALLOW_KEY);
            if allow
                .iter()
                .copied()
                .any(is_server_wide_tokensave_permission)
            {
                dc.warn(&format!(
                    "Existing Antigravity server-wide approval includes write tools. Run `tokensave install --agent {} --reset-tool-approvals` to restore write prompts.",
                    constants::AGENT_ID
                ));
            }

            let expected = crate::agents::read_only_tool_names();
            let missing: Vec<String> = expected
                .iter()
                .filter(|name| !permission_is_covered(name, &allow))
                .map(|name| format_mcp_permission(name))
                .collect();

            if missing.is_empty() {
                dc.pass(&format!(
                    "All {} Antigravity CLI tool permissions granted in {}",
                    expected.len(),
                    settings_path.display()
                ));
            } else {
                dc.fail(&format!(
                    "{} Antigravity CLI tool permission(s) missing in {} — run `tokensave install --agent {}`",
                    missing.len(),
                    settings_path.display(),
                    constants::AGENT_ID
                ));
                for perm in &missing {
                    dc.info(&format!("missing: {perm}"));
                }
            }

            let stale: Vec<&str> = allow
                .iter()
                .copied()
                .filter(|entry| {
                    permission_tool_target(entry).is_some_and(|target| {
                        !target.ends_with(constants::WILDCARD_STR)
                            && crate::mcp::tools::tool_capability(target).is_none()
                    })
                })
                .collect();
            if !stale.is_empty() {
                dc.warn(&format!(
                    "{} stale Antigravity CLI permission(s) from older version (harmless)",
                    stale.len()
                ));
            }
        }
    }
}
