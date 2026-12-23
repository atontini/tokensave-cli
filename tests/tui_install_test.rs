//! Check the Install inventory against real installs in disposable homes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

struct Fixture {
    _directory: TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = TempDir::new().expect("fixture directory");
        // A command reports the resolved path of its working directory, and
        // the temporary directory of macOS is behind a link.
        let root = PathBuf::from(crate::common::reported_root(directory.path()));
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir(&home).expect("isolated home");
        std::fs::create_dir(&project).expect("isolated project");
        Self {
            _directory: directory,
            home,
            project,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tokensave"));
        for variable in [
            "APPDATA",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "COPILOT_HOME",
            "GROK_HOME",
            "KIMI_CONFIG_DIR",
            "KIRO_HOME",
            "LOCALAPPDATA",
            "OPENCODE_CONFIG",
            "PI_CODING_AGENT_DIR",
            "TOKENSAVE_USER_CONFIG_DIR",
            "VIBE_HOME",
            "XDG_CONFIG_HOME",
        ] {
            command.env_remove(variable);
        }
        command
            .args(args)
            .current_dir(&self.project)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            // No agent executable from this machine may be started.
            .env("PATH", self.home.join("bin"))
            .env("TOKENSAVE_TELEMETRY", "0")
            .env("TOKENSAVE_UPDATE_CHECK", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .output()
            .expect("run tokensave")
    }

    fn inventory(&self, local: bool) -> Value {
        let mut args = vec!["tui", "install", "--json"];
        if local {
            args.push("--local");
        }
        let output = self.run(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("inventory JSON")
    }

    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        for root in [&self.home, &self.project] {
            read_files(root, &mut files);
        }
        files
    }
}

fn read_files(directory: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in std::fs::read_dir(directory).expect("read directory") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            read_files(&path, files);
        } else {
            let contents = std::fs::read(&path).expect("read file");
            files.insert(path, contents);
        }
    }
}

fn agent<'a>(inventory: &'a Value, id: &str) -> &'a Value {
    inventory["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .find(|agent| agent["id"] == id)
        .expect("listed agent")
}

#[test]
fn inventory_is_read_only_and_lists_every_agent_in_both_scopes() {
    let fixture = Fixture::new();
    let state = fixture.home.join(".tokensave");
    std::fs::create_dir(&state).expect("state directory");
    // Loading this through UserConfig would move it aside.
    std::fs::write(state.join("config.toml"), "[unterminated").expect("damaged config");
    let before = fixture.files();
    for (local, scope) in [(false, "global"), (true, "project")] {
        let report = fixture.inventory(local);
        assert_eq!(report["scope"], scope);
        assert_eq!(report["project"].is_string(), local);
        let ids: Vec<_> = report["agents"]
            .as_array()
            .expect("agents")
            .iter()
            .map(|agent| agent["id"].as_str().expect("agent id"))
            .collect();
        assert_eq!(ids, tokensave::agents::available_integrations());
        for entry in report["agents"].as_array().expect("agents") {
            assert_eq!(entry["installed"], false, "{entry}");
            let unsupported = local && entry["supports_local"] == false;
            let expected = if unsupported {
                "unsupported"
            } else {
                "not_installed"
            };
            assert_eq!(entry["state"], expected, "{entry}");
        }
    }
    assert_eq!(fixture.files(), before);
}

#[test]
fn unreadable_configuration_is_not_reported_as_absent() {
    let fixture = Fixture::new();
    let cursor = fixture.home.join(".cursor");
    std::fs::create_dir(&cursor).expect("Cursor directory");
    std::fs::write(cursor.join("mcp.json"), "{broken").expect("damaged config");
    let report = fixture.inventory(false);
    let entry = agent(&report, "cursor");
    assert_eq!(entry["state"], "unknown", "{entry}");
    assert_eq!(entry["detected"], true, "{entry}");
    assert!(entry["files"][0]["has_tokensave_content"].is_null());
    assert!(entry["notes"][0]
        .as_str()
        .expect("note")
        .contains("invalid JSON"));
}

#[test]
fn inventory_follows_installs_and_removals_in_each_scope() {
    for local in [false, true] {
        for integration in tokensave::agents::all_integrations() {
            let id = integration.id();
            if local && !integration.supports_local() {
                continue;
            }
            let fixture = Fixture::new();
            let scope = if local { &["--local"][..] } else { &[] };
            let mut install = vec!["install", "--agent", id, "--git-hook", "no"];
            install.extend(scope);
            let output = fixture.run(&install);
            if !output.status.success() {
                // OMP needs its own executable.
                assert_eq!(id, "omp", "{}", String::from_utf8_lossy(&output.stderr));
                continue;
            }
            let report = fixture.inventory(local);
            let entry = agent(&report, id);
            assert_eq!(entry["installed"], true, "local={local} {entry}");
            assert!(
                entry["files"]
                    .as_array()
                    .expect("files")
                    .iter()
                    .any(|file| file["has_tokensave_content"] == true
                        && Path::new(file["path"].as_str().expect("path")).is_file()),
                "local={local} {entry}"
            );

            let mut uninstall = vec!["uninstall", "--agent", id, "--keep-git-hooks"];
            uninstall.extend(scope);
            let output = fixture.run(&uninstall);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let report = fixture.inventory(local);
            let entry = agent(&report, id);
            assert_eq!(entry["state"], "not_installed", "local={local} {entry}");
        }
    }
}

#[test]
fn every_file_an_install_writes_is_announced() {
    let mut missing = Vec::new();
    for local in [false, true] {
        for integration in tokensave::agents::all_integrations() {
            let id = integration.id();
            if local && !integration.supports_local() {
                continue;
            }
            let fixture = Fixture::new();
            let before = fixture.files();
            let report = fixture.inventory(local);
            let entry = agent(&report, id);
            let mut install = vec!["install", "--agent", id, "--git-hook", "no"];
            install.extend(local.then_some("--local"));
            if !fixture.run(&install).status.success() {
                assert_eq!(id, "omp");
                assert!(notes(entry).contains("omp config path"));
                continue;
            }
            for (path, contents) in fixture.files() {
                let own_state = path.starts_with(fixture.home.join(".tokensave"));
                if own_state || before.get(&path) == Some(&contents) {
                    continue;
                }
                let name = path.to_str().expect("fixture path");
                let listed = entry["files"]
                    .as_array()
                    .expect("files")
                    .iter()
                    .any(|file| file["path"] == name);
                // A note alone would leave the file out of the change check.
                if !listed {
                    missing.push(format!("{id} local={local}: {name}"));
                }
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}

fn notes(entry: &Value) -> String {
    format!("{} {}", entry["notes"], entry["install_notes"])
}

#[test]
fn a_global_claude_install_announces_its_project_cleanup() {
    let fixture = Fixture::new();
    let config = fixture.project.join(".mcp.json");
    let before = fixture.inventory(false);
    assert!(!notes(agent(&before, "claude")).contains("also removes"));
    std::fs::write(
        &config,
        r#"{"mcpServers":{"tokensave":{"command":"tokensave","args":["serve"]}}}"#,
    )
    .expect("project configuration");
    let report = fixture.inventory(false);
    let noted = notes(agent(&report, "claude"));
    assert!(
        noted.contains("also removes TokenSave from") && noted.contains(".mcp.json"),
        "{noted}"
    );
    let output = fixture.run(&["install", "--agent", "claude", "--git-hook", "no"]);
    assert!(output.status.success());
    assert!(!config.exists());
}

#[test]
fn an_instructions_reference_alone_is_not_an_installed_server() {
    let fixture = Fixture::new();
    let output = fixture.run(&[
        "install",
        "--agent",
        "opencode",
        "--git-hook",
        "no",
        "--local",
    ]);
    assert!(output.status.success());
    let config = fixture.project.join("opencode.json");
    let mut contents: Value =
        serde_json::from_slice(&std::fs::read(&config).expect("OpenCode configuration"))
            .expect("OpenCode JSON");
    assert!(contents["instructions"].is_array(), "{contents}");
    contents.as_object_mut().expect("object").remove("mcp");
    std::fs::write(&config, contents.to_string()).expect("configuration without the server");
    let report = fixture.inventory(true);
    let entry = agent(&report, "opencode");
    assert_eq!(entry["state"], "partial", "{entry}");
}

#[cfg(unix)]
#[test]
fn links_out_of_the_project_name_the_file_that_changes() {
    let fixture = Fixture::new();
    let outside = fixture.home.join("shared");
    std::fs::create_dir(&outside).expect("outside directory");
    let cursor = fixture.project.join(".cursor");
    // The file does not exist yet, but an install would create it outside.
    std::os::unix::fs::symlink(&outside, &cursor).expect("directory link");
    let report = fixture.inventory(true);
    let noted = notes(agent(&report, "cursor"));
    assert!(
        noted.contains("shared/mcp.json. Changes are written there."),
        "{noted}"
    );

    std::fs::remove_file(&cursor).expect("remove link");
    std::fs::create_dir(&cursor).expect("Cursor directory");
    std::os::unix::fs::symlink(outside.join("missing.json"), cursor.join("mcp.json"))
        .expect("dangling link");
    let report = fixture.inventory(true);
    let noted = notes(agent(&report, "cursor"));
    assert!(noted.contains("shared/missing.json"), "{noted}");
}

#[cfg(unix)]
#[test]
fn named_pipes_do_not_block_the_inventory() {
    let fixture = Fixture::new();
    let report = fixture.inventory(false);
    let mut paths: Vec<_> = report["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .flat_map(|agent| agent["files"].as_array().expect("files"))
        .map(|file| PathBuf::from(file["path"].as_str().expect("path")))
        .collect();
    paths.push(fixture.project.join(".mcp.json"));
    paths.push(fixture.home.join(".tokensave").join("config.toml"));
    paths.push(fixture.home.join(".tokensave").join("state.toml"));
    paths.sort();
    paths.dedup();
    for path in paths {
        let inside = path.starts_with(&fixture.home) || path.starts_with(&fixture.project);
        assert!(inside, "{path:?}");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        let status = Command::new("mkfifo").arg(&path).status().expect("mkfifo");
        assert!(status.success(), "{path:?}");
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        sender.send(fixture.inventory(false)).ok();
    });
    let report = receiver
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the inventory must not wait for a pipe");
    assert_eq!(agent(&report, "claude")["state"], "unknown");
}

#[test]
fn a_reinstall_over_user_approvals_announces_every_file_and_backup() {
    let cases = [
        (
            "codex",
            ".codex/config.toml",
            "[mcp_servers.tokensave]\ncommand = \"old\"\n\
             [mcp_servers.tokensave.tools.demo]\napproval_mode = \"approve\"\n",
        ),
        (
            "gemini",
            ".gemini/settings.json",
            r#"{"mcpServers":{"tokensave":{"command":"old","trust":true}}}"#,
        ),
        (
            "qwen",
            ".qwen/settings.json",
            r#"{"mcpServers":{"tokensave":{"command":"old","trust":true}}}"#,
        ),
        (
            "kiro",
            ".kiro/agents/tokensave.json",
            r#"{"name":"tokensave","allowedTools":["demo"]}"#,
        ),
    ];
    let mut backups = 0;
    for (id, file, contents) in cases {
        let fixture = Fixture::new();
        let settings = fixture.home.join(".tokensave");
        std::fs::create_dir(&settings).expect("settings directory");
        std::fs::write(settings.join("config.toml"), "manage_permissions = false\n")
            .expect("user settings");
        let config = file
            .split('/')
            .fold(fixture.home.clone(), |path, part| path.join(part));
        std::fs::create_dir_all(config.parent().expect("parent")).expect("agent directory");
        std::fs::write(&config, contents).expect("agent configuration");

        let report = fixture.inventory(false);
        let entry = agent(&report, id);
        let listed: Vec<_> = entry["files"]
            .as_array()
            .expect("files")
            .iter()
            .map(|file| file["path"].as_str().expect("path"))
            .collect();
        assert!(listed.contains(&config.to_str().expect("path")), "{entry}");
        assert!(notes(entry).contains("user-managed"), "{entry}");
        if id != "kiro" {
            assert_eq!(entry["state"], "installed", "{entry}");
        }

        let before = fixture.files();
        let output = fixture.run(&["install", "--agent", id, "--git-hook", "no"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for (path, contents) in fixture.files() {
            if path.starts_with(&settings) || before.get(&path) == Some(&contents) {
                continue;
            }
            let name = path.to_str().expect("fixture path");
            let original = name.strip_suffix(".bak").unwrap_or(name);
            backups += usize::from(original != name);
            assert!(
                listed.contains(&original) || notes(entry).contains(original),
                "{id}: {name}"
            );
        }
    }
    assert!(backups > 0, "no install made a backup");
}
