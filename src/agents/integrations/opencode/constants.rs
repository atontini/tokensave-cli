//! Named values for `OpenCode` plugin detection, the guardrail hook and tool
//! approvals.

/// Plugin directories, beside the global `opencode.json`, that `OpenCode`
/// scans for single-file plugins (the plural is current; the singular is
/// still accepted).
pub(super) const PLUGIN_DIRS: [&str; 2] = ["plugins", "plugin"];

/// Directory, under a project root, that holds the project's `plugins/`
/// (`OpenCode` does not scan a `plugins/` folder beside a project-root
/// `opencode.json`).
pub(super) const PROJECT_PLUGIN_ROOT: &str = ".opencode";

/// Config keys that list plugin packages or paths (`plugins` in current
/// releases, `plugin` in older ones).
pub(super) const PLUGIN_CONFIG_KEYS: [&str; 2] = ["plugins", "plugin"];

/// Name fragment that identifies the `TokenSave` plugin, as a file stem in a
/// plugin directory or inside a package name or path in the config.
pub(super) const PLUGIN_NAME_HINT: &str = "tokensave";

/// Where the `TokenSave` `OpenCode` plugin is maintained.
pub(super) const PLUGIN_SOURCE: &str =
    "https://github.com/tokensave-dev/tokensave-plugins/tree/main/opencode";

/// `OpenCode` names an MCP tool `{server}_{tool}`, so this server's tools are
/// `tokensave_<tool name>` in permission rules.
pub(super) const PERMISSION_PREFIX: &str = "tokensave_";

/// V1 config key: an object of `{ "<tool>": "allow" | "ask" | "deny" }`.
pub(super) const V1_PERMISSION_KEY: &str = "permission";

/// V2 config key: an ordered array of `{ action, resource, effect }` rules.
pub(super) const V2_PERMISSIONS_KEY: &str = "permissions";

/// V2 rule field naming the tool.
pub(super) const V2_ACTION_FIELD: &str = "action";

/// V2 rule field naming the resource; MCP tools use [`V2_ANY_RESOURCE`].
pub(super) const V2_RESOURCE_FIELD: &str = "resource";

/// V2 rule field holding the decision.
pub(super) const V2_EFFECT_FIELD: &str = "effect";

/// Resource of an MCP tool permission rule.
pub(super) const V2_ANY_RESOURCE: &str = "*";

/// Decision value that approves a tool, in both majors.
pub(super) const PERMISSION_ALLOW: &str = "allow";

/// Upper bound on the hook event read from stdin. A tool-call envelope is a
/// few kilobytes; anything larger is not the plugin's and passes.
pub(super) const HOOK_STDIN_LIMIT_BYTES: u64 = 1024 * 1024;

/// Envelope key holding the tool name, shared with the Kilo relay contract.
pub(super) const HOOK_TOOL_KEY: &str = "tool";

/// `OpenCode` V2 name of the native shell tool.
pub(super) const V2_SHELL_TOOL: &str = "shell";

/// Tool name the shared Kilo/OpenCode V1 evaluator reads for shell calls.
pub(super) const V1_BASH_TOOL: &str = "bash";

/// Exit status with which the hook asks the plugin to block the call.
pub(super) const HOOK_BLOCK_EXIT_CODE: i32 = 2;
