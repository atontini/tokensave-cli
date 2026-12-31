use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use tokensave::config::{get_global_tokensave_dir, get_tokensave_dir};
use tokensave::db::Database;
use tokensave::global_db::GlobalDb;

mod constants {
    pub(super) const USER_CONFIG_DIR_ENV: &str = "TOKENSAVE_USER_CONFIG_DIR";
    pub(super) const TEST_HOME_ENV: &str = "HOME";
    pub(super) const PROJECT_DB_FILENAME: &str = "tokensave.db";
    pub(super) const GLOBAL_DB_FILENAME: &str = "global.db";
    pub(super) const VACUUM_CANDIDATE_BYTES: i64 = 128 * 1024;
    /// Path of the marker the fake `git` creates when its check starts.
    #[cfg(all(unix, feature = "tui"))]
    pub(super) const GIT_STARTED_MARKER_ENV: &str = "DOCTOR_GIT_STARTED";
    /// Path of the marker the fake `git` creates when its check completes.
    #[cfg(all(unix, feature = "tui"))]
    pub(super) const GIT_COMPLETED_MARKER_ENV: &str = "DOCTOR_GIT_COMPLETED";
}

fn run_doctor(home: &Path, project: &Path, config_dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tokensave"))
        .args(args)
        .current_dir(project)
        .env(constants::TEST_HOME_ENV, home)
        .env(constants::USER_CONFIG_DIR_ENV, config_dir)
        .env(tokensave::state_dir::STATE_DIR_ENV, "")
        .stdin(Stdio::null())
        .output()
        .expect("run read-only doctor")
}

fn snapshot(root: &Path) -> Vec<(PathBuf, Option<(Vec<u8>, SystemTime)>)> {
    walkdir::WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .map(|entry| {
            let entry = entry.expect("inspect fixture");
            let path = entry.path();
            let contents = entry.file_type().is_file().then(|| {
                (
                    fs::read(path).expect("read fixture file"),
                    fs::metadata(path)
                        .expect("read fixture metadata")
                        .modified()
                        .expect("read modification time"),
                )
            });
            (path.to_path_buf(), contents)
        })
        .collect()
}

#[tokio::test]
async fn read_only_doctor_preserves_database_and_settings_files() {
    let temp = tempfile::tempdir().expect("create fixture");
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    let config_dir = home.join("config");
    let claude_dir = home.join(".claude");
    fs::create_dir_all(&config_dir).expect("create config directory");
    fs::create_dir_all(&claude_dir).expect("create Claude config directory");
    fs::write(claude_dir.join("settings.json"), "{}").expect("write settings needing repair");
    fs::write(config_dir.join("config.toml"), "unparseable = [").expect("write damaged config");
    fs::write(
        config_dir.join("state.toml"),
        "installed_agents = ['claude']\npending_upload = 10\n",
    )
    .expect("register Claude");

    let project_db = get_tokensave_dir(&project).join(constants::PROJECT_DB_FILENAME);
    let (database, _) = Database::initialize(&project_db)
        .await
        .expect("initialize fixture index");
    database
        .conn()
        .execute_batch("CREATE TABLE doctor_fixture (data BLOB);")
        .await
        .expect("create fixture table");
    database
        .conn()
        .execute(
            "INSERT INTO doctor_fixture VALUES (zeroblob(?1))",
            [constants::VACUUM_CANDIDATE_BYTES],
        )
        .await
        .expect("grow fixture database");
    database
        .conn()
        .execute("DELETE FROM doctor_fixture", ())
        .await
        .expect("leave free pages");
    drop(database);

    let global_db = get_global_tokensave_dir(&home).join(constants::GLOBAL_DB_FILENAME);
    let registry = GlobalDb::open_at(&global_db)
        .await
        .expect("create global registry");
    registry
        .upsert(&temp.path().join("removed-project"), 10)
        .await;
    assert_eq!(registry.list_project_paths().await.len(), 1);
    drop(registry);

    let before = snapshot(temp.path());
    let output = run_doctor(&home, &project, &config_dir, &["doctor", "--read-only"]);
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{report}");
    assert!(report.contains("Index found:"), "{report}");
    assert!(report.contains("DB size:"), "{report}");
    assert!(
        report.contains("Stale project inspection and cleanup skipped"),
        "{report}"
    );
    assert!(report.contains("Settings:"), "{report}");
    assert!(report.contains("Network probes skipped"), "{report}");
    assert_eq!(snapshot(temp.path()), before);

    let output = run_doctor(&home, &project, &config_dir, &["tui", "doctor", "--json"]);
    assert!(output.status.success());
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse diagnostics");
    let checks: Vec<_> = json["sections"]
        .as_array()
        .expect("diagnostic sections")
        .iter()
        .flat_map(|section| section["checks"].as_array().expect("section checks"))
        .collect();
    for (status, prefix) in [
        ("passed", "Index found:"),
        ("passed", "DB size:"),
        ("skipped", "Stale project inspection and cleanup skipped"),
        ("skipped", "Network probes skipped"),
    ] {
        assert!(
            checks.iter().any(|check| {
                check["status"] == status
                    && check["message"]
                        .as_str()
                        .is_some_and(|message| message.starts_with(prefix))
            }),
            "{status} {prefix}: {json}"
        );
    }
    assert!(
        checks.iter().any(|check| {
            check["message"]
                .as_str()
                .is_some_and(|message| message.contains("Settings:"))
        }),
        "{json}"
    );
    assert_eq!(snapshot(temp.path()), before);
}

#[test]
fn read_only_doctor_does_not_create_missing_user_state() {
    let temp = tempfile::tempdir().expect("create fixture");
    let home = temp.path();
    let config_dir = home.join("missing-config");
    let before = snapshot(home);
    let output = run_doctor(home, home, &config_dir, &["doctor", "--read-only"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(snapshot(home), before);

    let output = run_doctor(home, home, &config_dir, &["tui", "doctor"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("tokensave tui doctor --json"), "{stderr}");
    assert_eq!(snapshot(home), before);
}

#[cfg(all(unix, feature = "tui"))]
#[tokio::test]
async fn tui_doctor_quits_promptly_while_git_check_is_in_flight() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().expect("create fixture");
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    let config_dir = home.join("config");
    let bin_dir = temp.path().join("bin");
    let started_marker = temp.path().join("git-started");
    let completed_marker = temp.path().join("git-completed");
    fs::create_dir_all(&config_dir).expect("create config dir");
    fs::create_dir_all(&bin_dir).expect("create bin dir");

    // Initialize an index so read-only Doctor enters `check_hook_freshness`,
    // which invokes `git rev-parse --git-common-dir`.
    let project_db = get_tokensave_dir(&project).join(constants::PROJECT_DB_FILENAME);
    let (database, _) = Database::initialize(&project_db)
        .await
        .expect("initialize fixture index");
    drop(database);
    fs::write(
        get_tokensave_dir(&project).join(tokensave::config::CONFIG_FILENAME),
        "{}",
    )
    .expect("write project config");

    let fake_git = bin_dir.join("git");
    fs::write(
        &fake_git,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"rev-parse\" ]; then\n  : > \"${started}\"\n  sleep 8\n  : > \"${completed}\"\nfi\nexit 1\n",
            started = constants::GIT_STARTED_MARKER_ENV,
            completed = constants::GIT_COMPLETED_MARKER_ENV,
        ),
    )
    .expect("write fake git");
    let mut perms = fs::metadata(&fake_git)
        .expect("stat fake git")
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_git, perms).expect("chmod fake git");

    let inherited_path = std::env::var_os("PATH").unwrap_or_default();
    let path_env = std::env::join_paths(
        std::iter::once(bin_dir).chain(std::env::split_paths(&inherited_path)),
    )
    .expect("build PATH");

    let driver = r#"
import fcntl, os, pty, re, select, struct, subprocess, sys, termios, time

exe, project, home, config_dir, started_env, completed_env = sys.argv[1:7]
marker = os.environ[started_env]
completed = os.environ[completed_env]
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 8, 36, 0, 0))
original_mode = termios.tcgetattr(slave)
env = os.environ.copy()
env["HOME"] = home
env["TOKENSAVE_USER_CONFIG_DIR"] = config_dir
env["TOKENSAVE_STATE_DIR"] = ""
env["TOKENSAVE_SKIP_AGENT_MAINTENANCE"] = "1"
env["TERM"] = "xterm-256color"

proc = subprocess.Popen(
    [exe, "tui", "doctor"],
    cwd=project,
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env=env,
    close_fds=True,
)
buf = bytearray()
# Ratatui can move the cursor over the spaces between words.
gap = rb"(?: +|\x1b\[[0-9;]*H)+"
loading = re.compile(rb"Running" + gap + rb"read-only" + gap + rb"diagnostics")
exit_screen = b"\x1b[?1049l"

def read_until(deadline, condition):
    while not condition():
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        ready, _, _ = select.select([master], [], [], min(0.05, remaining))
        if ready:
            chunk = os.read(master, 4096)
            if not chunk:
                break
            buf.extend(chunk)

try:
    read_until(time.monotonic() + 5.0, lambda: os.path.exists(marker) and loading.search(buf))
    assert os.path.exists(marker), f"fake git was never started; screen={buf!r}"
    assert loading.search(buf), f"loading state missing; screen={buf!r}"

    quit_deadline = time.monotonic() + 1.5
    os.write(master, b"q")
    # Keep the slave open while reading. macOS can discard queued output
    # when the last slave descriptor closes.
    read_until(quit_deadline, lambda: exit_screen in buf or proc.poll() not in (None, 0))
    assert exit_screen in buf, f"terminal alternate screen was not restored; screen={buf!r}"
    rc = proc.wait(timeout=max(0, quit_deadline - time.monotonic()))
    assert rc == 0, f"unexpected exit status {rc}"
    assert not os.path.exists(completed), "quit waited for the fake git check"
    assert termios.tcgetattr(slave) == original_mode, "terminal mode was not restored"
finally:
    if proc.poll() is None:
        proc.kill()
        proc.wait()
    os.close(slave)
    os.close(master)
"#;

    let output = Command::new("python3")
        .arg("-c")
        .arg(driver)
        .arg(env!("CARGO_BIN_EXE_tokensave"))
        .arg(&project)
        .arg(&home)
        .arg(&config_dir)
        .arg(constants::GIT_STARTED_MARKER_ENV)
        .arg(constants::GIT_COMPLETED_MARKER_ENV)
        .env(constants::GIT_STARTED_MARKER_ENV, &started_marker)
        .env(constants::GIT_COMPLETED_MARKER_ENV, &completed_marker)
        .env("PATH", path_env)
        .output()
        .expect("run python3 PTY harness");
    assert!(
        output.status.success(),
        "PTY quit test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
