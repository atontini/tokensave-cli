//! Exact read-only tool approvals in `opencode.json`.
//!
//! V1 reads a `permission` object (`{ "tokensave_<tool>": "allow" }`), the
//! shape Kilo CLI kept. V2 reads a `permissions` array of
//! `{ action, resource, effect }` rules where the last matching rule wins and
//! an MCP tool's action is `<server>_<tool>` with resource `*`. Install only
//! adds exact names, never `tokensave_*`, so write tools keep prompting.

use serde_json::{json, Value};

use crate::agents::DoctorCounters;

use super::constants::{
    PERMISSION_ALLOW, PERMISSION_PREFIX, V1_PERMISSION_KEY, V2_ACTION_FIELD, V2_ANY_RESOURCE,
    V2_EFFECT_FIELD, V2_PERMISSIONS_KEY, V2_RESOURCE_FIELD,
};

/// Adds the approvals for `approved` in the shape the detected major reads,
/// and drops tokensave grants from the other shape so a major change leaves
/// no stale duplicate. `reset` first drops every tokensave `allow` grant, as
/// `--reset-tool-approvals` does for other agents. Returns whether the
/// config changed.
pub(super) fn add(config: &mut Value, approved: &[String], reset: bool, v2: bool) -> bool {
    let mut changed = false;
    if v2 {
        changed |= remove_v1(config);
        if reset {
            changed |= remove_v2(config);
        }
        changed |= add_v2(config, approved);
    } else {
        changed |= remove_v2(config);
        if reset {
            changed |= remove_v1(config);
        }
        changed |= add_v1(config, approved);
    }
    changed
}

/// Removes every tokensave `allow` grant from both shapes.
pub(super) fn remove(config: &mut Value) -> bool {
    let v1 = remove_v1(config);
    let v2 = remove_v2(config);
    v1 || v2
}

fn v1_key(name: &str) -> String {
    format!("{PERMISSION_PREFIX}{name}")
}

/// A `permission` that is a single string is the user's blanket policy and
/// is left alone.
fn add_v1(config: &mut Value, approved: &[String]) -> bool {
    if config.get(V1_PERMISSION_KEY).is_none() {
        config[V1_PERMISSION_KEY] = json!({});
    }
    let Some(rules) = config
        .get_mut(V1_PERMISSION_KEY)
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let mut changed = false;
    for name in approved {
        let key = v1_key(name);
        if !rules.contains_key(&key) {
            rules.insert(key, json!(PERMISSION_ALLOW));
            changed = true;
        }
    }
    changed
}

fn remove_v1(config: &mut Value) -> bool {
    let Some(rules) = config
        .get_mut(V1_PERMISSION_KEY)
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let before = rules.len();
    rules.retain(|key, value| {
        !(key.starts_with(PERMISSION_PREFIX) && value.as_str() == Some(PERMISSION_ALLOW))
    });
    let removed = rules.len() != before;
    if removed && rules.is_empty() {
        if let Some(obj) = config.as_object_mut() {
            obj.remove(V1_PERMISSION_KEY);
        }
    }
    removed
}

/// Whether `rule` is a tokensave MCP grant: a `tokensave_` action on any
/// resource with effect `allow`.
fn is_tokensave_v2_grant(rule: &Value) -> bool {
    rule.get(V2_ACTION_FIELD)
        .and_then(Value::as_str)
        .is_some_and(|action| action.starts_with(PERMISSION_PREFIX))
        && rule.get(V2_RESOURCE_FIELD).and_then(Value::as_str) == Some(V2_ANY_RESOURCE)
        && rule.get(V2_EFFECT_FIELD).and_then(Value::as_str) == Some(PERMISSION_ALLOW)
}

/// Whether the config has a tokensave grant in the V2 shape.
pub(super) fn has_v2_grant(config: &Value) -> bool {
    config
        .get(V2_PERMISSIONS_KEY)
        .and_then(Value::as_array)
        .is_some_and(|rules| rules.iter().any(is_tokensave_v2_grant))
}

/// Appends a rule per approved tool unless the user already has a rule for
/// that action. A `permissions` value that is not an array is left alone.
fn add_v2(config: &mut Value, approved: &[String]) -> bool {
    if config.get(V2_PERMISSIONS_KEY).is_none() {
        config[V2_PERMISSIONS_KEY] = json!([]);
    }
    let Some(rules) = config
        .get_mut(V2_PERMISSIONS_KEY)
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut changed = false;
    for name in approved {
        let action = v1_key(name);
        let present = rules
            .iter()
            .any(|r| r.get(V2_ACTION_FIELD).and_then(Value::as_str) == Some(action.as_str()));
        if !present {
            // The last matching rule wins, so new grants go last.
            rules.push(json!({
                V2_ACTION_FIELD: action,
                V2_RESOURCE_FIELD: V2_ANY_RESOURCE,
                V2_EFFECT_FIELD: PERMISSION_ALLOW,
            }));
            changed = true;
        }
    }
    changed
}

fn remove_v2(config: &mut Value) -> bool {
    let Some(rules) = config
        .get_mut(V2_PERMISSIONS_KEY)
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let before = rules.len();
    rules.retain(|rule| !is_tokensave_v2_grant(rule));
    let removed = rules.len() != before;
    if removed && rules.is_empty() {
        if let Some(obj) = config.as_object_mut() {
            obj.remove(V2_PERMISSIONS_KEY);
        }
    }
    removed
}

/// Whether the config approves `name` in the detected major's shape.
fn allows(config: &Value, name: &str, v2: bool) -> bool {
    let key = v1_key(name);
    if v2 {
        config
            .get(V2_PERMISSIONS_KEY)
            .and_then(Value::as_array)
            .and_then(|rules| {
                rules
                    .iter()
                    .rev()
                    .find(|r| r.get(V2_ACTION_FIELD).and_then(Value::as_str) == Some(key.as_str()))
            })
            .and_then(|r| r.get(V2_EFFECT_FIELD))
            .and_then(Value::as_str)
            == Some(PERMISSION_ALLOW)
    } else {
        match config.get(V1_PERMISSION_KEY) {
            Some(Value::String(all)) => all == PERMISSION_ALLOW,
            Some(Value::Object(rules)) => {
                rules.get(&key).and_then(Value::as_str) == Some(PERMISSION_ALLOW)
            }
            _ => false,
        }
    }
}

/// Reports how many read-only tools the config does not approve.
pub(super) fn doctor_check(dc: &mut DoctorCounters, config: &Value, v2: bool) {
    let key = if v2 {
        V2_PERMISSIONS_KEY
    } else {
        V1_PERMISSION_KEY
    };
    let missing = crate::agents::read_only_tool_names()
        .iter()
        .filter(|name| !allows(config, name, v2))
        .count();
    if missing == 0 {
        dc.pass(&format!("Read-only tokensave tools allowed in \"{key}\""));
    } else {
        dc.info(&format!(
            "{missing} read-only tokensave tool(s) not allowed in \"{key}\" — OpenCode asks \
             before those calls; `tokensave install --agent opencode` adds them"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec![
            "tokensave_context".to_string(),
            "tokensave_search".to_string(),
        ]
    }

    #[test]
    fn v2_adds_exact_rules_and_removes_v1_grants() {
        let mut config = json!({ "permission": { "tokensave_tokensave_context": "allow" } });
        assert!(add(&mut config, &names(), false, true));
        assert!(config.get("permission").is_none());
        let rules = config["permissions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["action"], "tokensave_tokensave_context");
        assert_eq!(rules[0]["resource"], "*");
        assert_eq!(rules[0]["effect"], "allow");
        assert!(!add(&mut config, &names(), false, true), "idempotent");
    }

    #[test]
    fn v2_keeps_user_rules_and_non_array_values() {
        let user =
            json!({ "action": "tokensave_tokensave_search", "resource": "*", "effect": "deny" });
        let mut config = json!({ "permissions": [user.clone()] });
        add(&mut config, &names(), false, true);
        let rules = config["permissions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0], user, "user rule kept");

        let mut odd = json!({ "permissions": "ask" });
        assert!(!add(&mut odd, &names(), false, true));
        assert_eq!(odd["permissions"], "ask");
    }

    #[test]
    fn v1_leaves_string_policy_alone_and_remove_cleans_both() {
        let mut config = json!({ "permission": "ask" });
        assert!(!add(&mut config, &names(), false, false));
        assert_eq!(config["permission"], "ask");

        let mut both = json!({
            "permission": { "tokensave_tokensave_context": "allow", "edit": "ask" },
            "permissions": [{ "action": "tokensave_tokensave_search", "resource": "*", "effect": "allow" }]
        });
        assert!(remove(&mut both));
        assert_eq!(both, json!({ "permission": { "edit": "ask" } }));
    }

    #[test]
    fn v2_allows_uses_last_matching_rule() {
        let config = json!({ "permissions": [
            { "action": "tokensave_tokensave_search", "resource": "*", "effect": "allow" },
            { "action": "tokensave_tokensave_search", "resource": "*", "effect": "deny" }
        ]});
        assert!(!allows(&config, "tokensave_search", true));
    }
}
