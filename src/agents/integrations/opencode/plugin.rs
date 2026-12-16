//! Read-only detection of the `TokenSave` `OpenCode` plugin.
//!
//! The plugin is maintained in tokensave-plugins and installed through
//! `OpenCode` itself, so the CLI never writes or removes it; doctor only
//! reports whether it is present.

use std::path::Path;

use serde_json::Value;

use crate::agents::DoctorCounters;

use super::constants::{PLUGIN_CONFIG_KEYS, PLUGIN_DIRS, PLUGIN_NAME_HINT, PLUGIN_SOURCE};

/// Whether `name` (a file stem, package name or path) names the `TokenSave`
/// plugin.
fn names_tokensave(name: &str) -> bool {
    name.to_ascii_lowercase().contains(PLUGIN_NAME_HINT)
}

/// A plugin file or package directory named `tokensave*` in one of the
/// plugin directories under `config_dir`. Only the directory listings are
/// read, never the files.
fn found_in_plugin_dirs(config_dir: &Path) -> bool {
    PLUGIN_DIRS.iter().any(|dir| {
        std::fs::read_dir(config_dir.join(dir)).is_ok_and(|entries| {
            entries.filter_map(std::result::Result::ok).any(|entry| {
                Path::new(&entry.file_name())
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(names_tokensave)
            })
        })
    })
}

/// A `plugins`/`plugin` config entry naming the `TokenSave` plugin, as a
/// string spec or an object with a `package` field.
fn found_in_config(config: &Value) -> bool {
    PLUGIN_CONFIG_KEYS.iter().any(|key| {
        config
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry
                        .as_str()
                        .or_else(|| entry.get("package").and_then(Value::as_str))
                        .is_some_and(names_tokensave)
                })
            })
    })
}

/// Whether the `TokenSave` `OpenCode` plugin is installed for the global
/// config in `config_dir`.
pub(super) fn is_installed(config_dir: &Path, config: &Value) -> bool {
    found_in_config(config) || found_in_plugin_dirs(config_dir)
}

/// Reports the plugin as information only: users may choose not to install
/// the guardrail, so its absence is never an issue.
pub(super) fn doctor_check(dc: &mut DoctorCounters, config_dir: &Path, config: &Value) {
    if is_installed(config_dir, config) {
        dc.pass("TokenSave OpenCode plugin installed (search guardrail)");
    } else {
        dc.info(&format!(
            "TokenSave OpenCode plugin not found — native searches are not redirected; \
             install it from {PLUGIN_SOURCE}"
        ));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_entries_name_the_plugin() {
        assert!(found_in_config(
            &json!({ "plugins": ["@tokensave/opencode@0.1.0"] })
        ));
        assert!(found_in_config(
            &json!({ "plugin": ["./tokensave-guardrail"] })
        ));
        assert!(found_in_config(
            &json!({ "plugins": [{ "package": "@tokensave/opencode", "options": {} }] })
        ));
    }

    #[test]
    fn plugin_files_are_found_in_either_plugin_directory() {
        let dir = tempfile::TempDir::new().unwrap();
        assert!(!is_installed(dir.path(), &json!({})));
        std::fs::create_dir_all(dir.path().join("plugin")).unwrap();
        std::fs::write(dir.path().join("plugin").join("other.ts"), "").unwrap();
        assert!(!is_installed(dir.path(), &json!({})), "unrelated plugin");
        std::fs::create_dir_all(dir.path().join("plugins")).unwrap();
        std::fs::write(
            dir.path().join("plugins").join("tokensave-guardrail.ts"),
            "",
        )
        .unwrap();
        assert!(is_installed(dir.path(), &json!({})));
    }

    #[test]
    fn unrelated_or_malformed_config_is_not_a_match() {
        assert!(!found_in_config(&json!({ "plugins": ["opencode-acme"] })));
        assert!(!found_in_config(&json!({ "plugins": "tokensave" })));
        assert!(!found_in_config(&json!({})));
    }
}
