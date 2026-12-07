//! Kilo CLI agent integration.
//!
//! Handles registration of the tokensave MCP server in Kilo CLI's config
//! file (`~/.config/kilo/kilo.jsonc`). Kilo uses the `mcp` key (not
//! `mcpServers`) with entries having `type`, `command` (as array), and
//! `enabled` fields.
//!
//! Kilo also reads `~/.config/kilo/kilo.json` and merges it with
//! `kilo.jsonc`, with `kilo.jsonc` taking precedence. Install only writes
//! `kilo.jsonc`; the doctor check, `has_tokensave` and uninstall also handle a
//! registration found in `kilo.json` (#1259).
//!
//! Registering the server alone left the model with the tools but no reason
//! to use them (#1255). Install therefore also writes the managed rules file
//! `~/.config/kilo/tokensave.md`, lists it in the `instructions` array, and
//! (unless `manage_permissions` is off) allows the read-only tools by exact
//! name in `permission`, with Kilo's `{server}_{tool}` naming. Kilo
//! plugins (`tool.execute.before`) could steer native searches, but whether
//! that hook sees MCP calls is undocumented, so no guardrail is installed and
//! doctor says so.

use std::path::Path;

use serde_json::json;

use crate::errors::Result;

use super::*;

/// Kilo CLI agent.
pub struct KiloIntegration;

fn kilo_config_dir(home: &Path) -> std::path::PathBuf {
    home.join(".config").join("kilo")
}

/// Config file the installer writes. Kilo gives it precedence over
/// [`KILO_JSON_FILE`].
const KILO_JSONC_FILE: &str = "kilo.jsonc";

/// Plain JSON global config that Kilo also reads. The installer never writes
/// it, but a user may have registered tokensave there.
const KILO_JSON_FILE: &str = "kilo.json";

/// Managed rules file, next to the config and referenced by absolute path
/// from `instructions`: Kilo does not document what a relative entry is
/// resolved against.
const RULES_FILE: &str = "tokensave.md";

/// Kilo names an MCP tool `{server}_{tool}`: this server's tools are
/// `tokensave_<tool name>` in `permission`.
const PERMISSION_PREFIX: &str = "tokensave_";
const PERMISSION_ALLOW: &str = "allow";
/// A blanket rule an earlier hand-written config may hold. Never written by
/// install, since it would approve write tools; removed by a reset.
const PERMISSION_WILDCARD: &str = "tokensave_*";

fn kilo_rules_path(home: &Path) -> std::path::PathBuf {
    kilo_config_dir(home).join(RULES_FILE)
}

fn instructions_entry(home: &Path) -> String {
    kilo_rules_path(home).to_string_lossy().into_owned()
}

/// Adds `entry` to the `instructions` array, creating it if needed. Returns
/// whether it changed. A non-array value is the user's: left alone.
fn add_instructions_entry(settings: &mut serde_json::Value, entry: &str) -> bool {
    match settings.get_mut("instructions") {
        None => {
            settings["instructions"] = json!([entry]);
            true
        }
        Some(serde_json::Value::Array(items)) => {
            if items.iter().any(|v| v.as_str() == Some(entry)) {
                false
            } else {
                items.push(json!(entry));
                true
            }
        }
        Some(_) => false,
    }
}

/// Removes `entry` from `instructions`, dropping an emptied array.
fn remove_instructions_entry(settings: &mut serde_json::Value, entry: &str) -> bool {
    let Some(items) = settings
        .get_mut("instructions")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return false;
    };
    let before = items.len();
    items.retain(|v| v.as_str() != Some(entry));
    let removed = items.len() != before;
    if removed && items.is_empty() {
        if let Some(obj) = settings.as_object_mut() {
            obj.remove("instructions");
        }
    }
    removed
}

/// Allows each tool in `approved` (exact MCP tool names) unless the user
/// already set a rule for it. A `permission` that is a single string
/// (`"allow"` / `"ask"` for everything) is the user's policy: left alone.
/// `reset` first drops `TokenSave` grants that say `allow`, including a
/// blanket `tokensave_*`, as `--reset-tool-approvals` does for other agents.
fn add_permissions(settings: &mut serde_json::Value, approved: &[String], reset: bool) -> bool {
    if settings.get("permission").is_none() {
        settings["permission"] = json!({});
    }
    let Some(rules) = settings
        .get_mut("permission")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return false;
    };
    let mut changed = false;
    if reset {
        let before = rules.len();
        rules.retain(|key, value| {
            !(key.starts_with(PERMISSION_PREFIX) && value.as_str() == Some(PERMISSION_ALLOW))
        });
        changed |= rules.len() != before;
    }
    for name in approved {
        // Kilo applies the last matching rule, so new entries go last.
        let key = format!("{PERMISSION_PREFIX}{name}");
        if !rules.contains_key(&key) {
            rules.insert(key, json!(PERMISSION_ALLOW));
            changed = true;
        }
    }
    changed
}

/// Removes every `TokenSave` grant that still says `allow`: the exact entries
/// install adds, and a blanket `tokensave_*`. Other values are the user's.
fn remove_permissions(settings: &mut serde_json::Value) -> bool {
    let Some(rules) = settings
        .get_mut("permission")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return false;
    };
    let before = rules.len();
    rules.retain(|key, value| {
        !(key.starts_with(PERMISSION_PREFIX) && value.as_str() == Some(PERMISSION_ALLOW))
    });
    let removed = rules.len() != before;
    if removed && rules.is_empty() {
        if let Some(obj) = settings.as_object_mut() {
            obj.remove("permission");
        }
    }
    removed
}

fn kilo_config_path(home: &Path) -> std::path::PathBuf {
    kilo_config_dir(home).join(KILO_JSONC_FILE)
}

fn kilo_json_path(home: &Path) -> std::path::PathBuf {
    kilo_config_dir(home).join(KILO_JSON_FILE)
}

/// Global config files Kilo reads that can hold the tokensave registration,
/// in precedence order (highest first).
fn kilo_registration_paths(home: &Path) -> [std::path::PathBuf; 2] {
    let dir = kilo_config_dir(home);
    [dir.join(KILO_JSONC_FILE), dir.join(KILO_JSON_FILE)]
}

/// Whether `config_path` exists and has a `mcp.tokensave` entry.
fn registers_tokensave(config_path: &Path) -> bool {
    config_path.exists()
        && load_jsonc_file(config_path)
            .get("mcp")
            .and_then(|v| v.get("tokensave"))
            .is_some()
}

impl AgentIntegration for KiloIntegration {
    fn name(&self) -> &'static str {
        "Kilo CLI"
    }

    fn id(&self) -> &'static str {
        "kilo"
    }

    fn install(&self, ctx: &InstallContext) -> Result<()> {
        let config_dir = kilo_config_dir(&ctx.home);
        std::fs::create_dir_all(&config_dir).ok();
        let config_path = kilo_config_path(&ctx.home);

        let backup = backup_config_file(&config_path)?;
        let mut settings = match load_jsonc_file_strict(&config_path) {
            Ok(v) => v,
            Err(e) => {
                if let Some(ref b) = backup {
                    crate::agent_note!("  Backup preserved at: {}", b.display());
                }
                return Err(e);
            }
        };

        let bin = crate::agents::preserve_mcp_command(
            settings.pointer("/mcp/tokensave/command"),
            &ctx.tokensave_bin,
        );
        settings["mcp"]["tokensave"] = json!({
            "type": "local",
            "command": [bin, "serve"],
            "enabled": true
        });
        let rules_path = kilo_rules_path(&ctx.home);
        let rules_managed = crate::agents::rules_management_enabled();
        if rules_managed {
            add_instructions_entry(&mut settings, &instructions_entry(&ctx.home));
        }
        let permissions_managed = crate::agents::permissions_management_enabled(&ctx.home);
        let approved = crate::agents::approved_tool_names(&ctx.tool_permissions);
        if permissions_managed {
            add_permissions(&mut settings, &approved, ctx.force_permission_style);
        }

        safe_write_json_file(&config_path, &settings, backup.as_deref())?;
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Added tokensave MCP server to {}",
            config_path.display()
        );
        if permissions_managed {
            crate::agent_note!(
                "\x1b[32m✔\x1b[0m Allowed {} read-only tokensave tools in {}",
                approved.len(),
                config_path.display()
            );
        } else {
            crate::agent_note!("{PERMISSIONS_USER_MANAGED_NOTE}");
        }
        if write_managed_rules_file(&rules_path, &rules_for_agent("kilo")?)? {
            crate::agent_note!(
                "\x1b[32m✔\x1b[0m Wrote tokensave rules to {}",
                rules_path.display()
            );
        }

        crate::agent_note!();
        crate::agent_note!("Setup complete. Next steps:");
        crate::agent_note!("  1. cd into your project and run: tokensave init");
        crate::agent_note!("  2. Start a new Kilo CLI session — tokensave tools are now available");
        Ok(())
    }

    fn uninstall(&self, ctx: &InstallContext) -> Result<()> {
        let config_path = kilo_config_path(&ctx.home);
        let entry = instructions_entry(&ctx.home);
        let permissions_managed = crate::agents::permissions_management_enabled(&ctx.home);
        for path in kilo_registration_paths(&ctx.home) {
            if path.exists() {
                uninstall_settings(&path, &entry, permissions_managed);
            }
        }
        uninstall_mcp_server(&config_path);
        let json_path = kilo_json_path(&ctx.home);
        if json_path.exists() {
            uninstall_mcp_server(&json_path);
        }
        remove_managed_rules_file(&kilo_rules_path(&ctx.home));

        crate::agent_note!();
        crate::agent_note!("Uninstall complete. Tokensave has been removed from Kilo CLI.");
        crate::agent_note!("Start a new Kilo CLI session for changes to take effect.");
        Ok(())
    }

    fn plan_uninstall(
        &self,
        ctx: &InstallContext,
        plan: &mut crate::agents::uninstall::UninstallPlan,
    ) -> Result<()> {
        let entry = instructions_entry(&ctx.home);
        let permissions_managed = crate::agents::permissions_management_enabled(&ctx.home);
        for path in kilo_registration_paths(&ctx.home) {
            let entry = entry.clone();
            plan.json(
                "MCP server, instructions reference and tool permission",
                &path,
                true,
                move |config| {
                    let mcp = crate::agents::uninstall::remove_mcp(config, &["mcp"]);
                    let instructions = crate::agents::rules_management_enabled()
                        && remove_instructions_entry(config, &entry);
                    let permission = permissions_managed && remove_permissions(config);
                    mcp || instructions || permission
                },
            );
        }
        plan.managed_rules(&kilo_rules_path(&ctx.home));
        Ok(())
    }

    fn healthcheck(&self, dc: &mut DoctorCounters, ctx: &HealthcheckContext) {
        crate::agent_note!("\n\x1b[1mKilo CLI integration\x1b[0m");
        doctor_check_settings(dc, &ctx.home);
        doctor_check_readiness(dc, &ctx.home);
    }

    fn is_detected(&self, home: &Path) -> bool {
        kilo_config_dir(home).is_dir()
    }

    fn primary_config_path(&self, home: &Path) -> Option<std::path::PathBuf> {
        Some(kilo_config_path(home))
    }

    fn has_tokensave(&self, home: &Path) -> bool {
        kilo_registration_paths(home)
            .iter()
            .any(|path| registers_tokensave(path))
    }
}

// ---------------------------------------------------------------------------
// Uninstall helpers
// ---------------------------------------------------------------------------

/// Removes the instructions entry and permission rule install added.
fn uninstall_settings(config_path: &Path, entry: &str, permissions_managed: bool) {
    let mut settings = load_jsonc_file(config_path);
    let instructions = crate::agents::rules_management_enabled()
        && remove_instructions_entry(&mut settings, entry);
    let permission = permissions_managed && remove_permissions(&mut settings);
    if (instructions || permission) && backup_and_write_json(config_path, &settings) {
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed tokensave instructions and permission from {}",
            config_path.display()
        );
    }
}

fn uninstall_mcp_server(config_path: &Path) {
    if !config_path.exists() {
        crate::agent_note!("  {} not found, skipping", config_path.display());
        return;
    }

    let Ok(contents) = std::fs::read_to_string(config_path) else {
        return;
    };
    let Ok(mut settings) = serde_json::from_str::<serde_json::Value>(&contents) else {
        // Try JSONC parsing
        let mut settings = super::parse_jsonc(&contents);
        let Some(servers) = settings.get_mut("mcp").and_then(|v| v.as_object_mut()) else {
            return;
        };
        if servers.remove("tokensave").is_some() && backup_and_write_json(config_path, &settings) {
            crate::agent_note!(
                "\x1b[32m✔\x1b[0m Removed tokensave MCP server from {}",
                config_path.display()
            );
        }
        return;
    };

    let Some(servers) = settings.get_mut("mcp").and_then(|v| v.as_object_mut()) else {
        crate::agent_note!(
            "  No tokensave MCP server in {}, skipping",
            config_path.display()
        );
        return;
    };

    if servers.remove("tokensave").is_none() {
        crate::agent_note!(
            "  No tokensave MCP server in {}, skipping",
            config_path.display()
        );
        return;
    }

    if backup_and_write_json(config_path, &settings) {
        crate::agent_note!(
            "\x1b[32m✔\x1b[0m Removed tokensave MCP server from {}",
            config_path.display()
        );
    }
}

// ---------------------------------------------------------------------------
// Healthcheck helpers
// ---------------------------------------------------------------------------

fn doctor_check_settings(dc: &mut DoctorCounters, home: &Path) {
    let paths = kilo_registration_paths(home);
    let existing: Vec<&std::path::PathBuf> = paths.iter().filter(|p| p.exists()).collect();

    let Some(first) = existing.first() else {
        dc.warn(&format!(
            "{} not found — run `tokensave install --agent kilo` if you use Kilo CLI",
            kilo_config_path(home).display()
        ));
        return;
    };

    for path in &existing {
        let settings = load_jsonc_file(path);
        let server = settings.get("mcp").and_then(|v| v.get("tokensave"));
        if server.and_then(|v| v.as_object()).is_some() {
            dc.pass(&format!("MCP server registered in {}", path.display()));
            return;
        }
    }

    dc.fail(&format!(
        "MCP server NOT registered in {} — run `tokensave install --agent kilo`",
        first.display()
    ));
}

/// Whether every read-only tool is allowed by some Kilo config.
fn doctor_check_permissions(dc: &mut DoctorCounters, configs: &[serde_json::Value]) {
    let allowed = |name: &String| {
        configs.iter().any(|c| match c.get("permission") {
            Some(serde_json::Value::String(all)) => all == PERMISSION_ALLOW,
            Some(serde_json::Value::Object(rules)) => [
                format!("{PERMISSION_PREFIX}{name}"),
                PERMISSION_WILDCARD.to_string(),
            ]
            .iter()
            .any(|key| rules.get(key).and_then(|v| v.as_str()) == Some(PERMISSION_ALLOW)),
            _ => false,
        })
    };
    let missing = crate::agents::read_only_tool_names()
        .iter()
        .filter(|name| !allowed(name))
        .count();
    if missing == 0 {
        dc.pass("Read-only tokensave tools allowed in \"permission\"");
    } else {
        dc.info(&format!(
            "{missing} read-only tokensave tool(s) not allowed in \"permission\" — Kilo asks \
             before those calls; `tokensave install --agent kilo` adds them"
        ));
    }
}

/// What decides whether the model uses the tools, beyond registration
/// (#1255): the rules file and its `instructions` entry, the tool
/// permission, and what doctor cannot check.
fn doctor_check_readiness(dc: &mut DoctorCounters, home: &Path) {
    let configs: Vec<serde_json::Value> = kilo_registration_paths(home)
        .iter()
        .filter(|p| p.exists())
        .map(|p| load_jsonc_file(p))
        .collect();
    if configs.is_empty() {
        return;
    }

    if crate::agents::rules_management_enabled() {
        let rules_path = kilo_rules_path(home);
        if rules_path.exists() {
            check_managed_rules_file(dc, &rules_path, "kilo");
        } else {
            dc.warn(&format!(
                "{} missing — Kilo gets no TokenSave guidance; run `tokensave install --agent kilo`",
                rules_path.display()
            ));
        }
        let entry = instructions_entry(home);
        let wired = configs.iter().any(|c| {
            c.get("instructions")
                .and_then(|v| v.as_array())
                .is_some_and(|items| items.iter().any(|v| v.as_str() == Some(entry.as_str())))
        });
        if wired {
            dc.pass("\"instructions\" includes tokensave.md");
        } else {
            dc.warn(
                "\"instructions\" does not list tokensave.md — run `tokensave install --agent kilo`",
            );
        }
    } else {
        dc.info("Rules are user-managed (manage_rules = false): not checked");
    }

    if crate::agents::permissions_management_enabled(home) {
        doctor_check_permissions(dc, &configs);
    } else {
        dc.pass(PERMISSIONS_USER_MANAGED_DOCTOR);
    }

    dc.info(
        "Search guardrail: not installed (Kilo plugin hooks are not verified to see MCP calls)",
    );
    dc.info(
        "Not verified by doctor: that the model sees and calls the tools — run `kilo mcp list`, \
         then ask a fresh session to call tokensave_tokensave_status",
    );
}
