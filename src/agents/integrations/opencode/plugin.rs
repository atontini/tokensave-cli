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

/// One place `OpenCode` loads plugins from: a directory holding `plugins/`
/// or `plugin/`, and the config whose plugin list may name the package.
#[derive(Clone, Copy)]
pub(super) struct PluginLocation<'a> {
    /// The global config directory, or a project's `.opencode/` directory.
    pub dir: &'a Path,
    /// The `opencode.json` read for that scope (`Value::Null` when absent).
    pub config: &'a Value,
}

/// Whether the `TokenSave` `OpenCode` plugin is installed at `location`.
fn is_installed(location: PluginLocation<'_>) -> bool {
    found_in_config(location.config) || found_in_plugin_dirs(location.dir)
}

/// Reports the plugin as information only: users may choose not to install
/// the guardrail, so its absence is never an issue. Returns whether the
/// plugin was found in any of `locations`.
pub(super) fn doctor_check(dc: &mut DoctorCounters, locations: &[PluginLocation<'_>]) -> bool {
    let found = locations.iter().copied().any(is_installed);
    if found {
        dc.pass("TokenSave OpenCode plugin installed (search guardrail)");
    } else {
        dc.info(&format!(
            "TokenSave OpenCode plugin not found — native searches are not redirected; \
             install it from {PLUGIN_SOURCE}"
        ));
    }
    found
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
        let empty = json!({});
        let at = PluginLocation {
            dir: dir.path(),
            config: &empty,
        };
        assert!(!is_installed(at));
        std::fs::create_dir_all(dir.path().join("plugin")).unwrap();
        std::fs::write(dir.path().join("plugin").join("other.ts"), "").unwrap();
        assert!(!is_installed(at), "unrelated plugin");
        std::fs::create_dir_all(dir.path().join("plugins")).unwrap();
        std::fs::write(
            dir.path().join("plugins").join("tokensave-guardrail.ts"),
            "",
        )
        .unwrap();
        assert!(is_installed(at));
    }

    #[test]
    fn unrelated_or_malformed_config_is_not_a_match() {
        assert!(!found_in_config(&json!({ "plugins": ["opencode-acme"] })));
        assert!(!found_in_config(&json!({ "plugins": "tokensave" })));
        assert!(!found_in_config(&json!({})));
        assert!(!found_in_config(&Value::Null));
    }

    #[test]
    fn doctor_check_reports_whether_any_location_has_the_plugin() {
        let global = tempfile::TempDir::new().unwrap();
        let project = tempfile::TempDir::new().unwrap();
        let none = Value::Null;
        let locations = [
            PluginLocation {
                dir: global.path(),
                config: &none,
            },
            PluginLocation {
                dir: project.path(),
                config: &none,
            },
        ];
        let mut dc = DoctorCounters::new();
        assert!(!doctor_check(&mut dc, &locations));

        std::fs::create_dir_all(project.path().join("plugins")).unwrap();
        std::fs::write(project.path().join("plugins").join("tokensave.ts"), "").unwrap();
        assert!(
            doctor_check(&mut dc, &locations),
            "found in the second location"
        );
        assert_eq!((dc.issues, dc.warnings), (0, 0), "information only");
    }
}
