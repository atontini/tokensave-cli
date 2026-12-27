//! Checks that the binary an agent hook names implements the hook subcommand.
//!
//! A newer build can register a hook subcommand (for example
//! `hook-claude-session-start`, added in 3740e19e) while the configuration
//! names an older installed binary that rejects it, so every hook run fails
//! with `unrecognized subcommand`. `doctor` uses [`hook_subcommand_support`]
//! to find such hooks and move them to the running executable.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use super::constants::{HOOK_PROBE_HELP_FLAG, HOOK_PROBE_POLL_INTERVAL, HOOK_PROBE_TIMEOUT};

/// Whether a hook binary implements a hook subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookSupport {
    /// The binary is the running executable or accepted the subcommand.
    Supported,
    /// The binary ran and rejected the subcommand.
    Unsupported,
    /// The binary could not be started or did not answer in time.
    Unknown,
}

/// Report whether `bin` implements `subcommand`.
///
/// The running executable implements every subcommand this build registers,
/// so it is accepted without starting a process. Any other binary is asked
/// for the subcommand's help, which only parses arguments: exit status 0
/// means supported, any other exit status means unsupported, and a binary
/// that cannot be started or exceeds [`HOOK_PROBE_TIMEOUT`] is unknown.
pub fn hook_subcommand_support(bin: &str, subcommand: &str) -> HookSupport {
    if hook_support_without_launch(bin, subcommand) == HookSupport::Supported {
        return HookSupport::Supported;
    }
    probe_subcommand(bin, subcommand)
}

/// Confirm the running executable without spawning an external binary.
pub(crate) fn hook_support_without_launch(bin: &str, _subcommand: &str) -> HookSupport {
    if std::env::current_exe().is_ok_and(|exe| same_executable(Path::new(bin), &exe)) {
        HookSupport::Supported
    } else {
        HookSupport::Unknown
    }
}

/// Capability probe used by installers and diagnostics.
pub(crate) type HookSupportProbe<'a> = dyn Fn(&str, &str) -> HookSupport + 'a;

/// Cache answers only for this install, repair, or diagnostic operation.
pub(crate) fn memoized_hook_support() -> impl Fn(&str, &str) -> HookSupport {
    let answers = RefCell::new(HashMap::new());
    move |bin: &str, subcommand: &str| {
        let key = (bin.to_owned(), subcommand.to_owned());
        if let Some(answer) = answers.borrow().get(&key) {
            return *answer;
        }
        let answer = hook_subcommand_support(bin, subcommand);
        answers.borrow_mut().insert(key, answer);
        answer
    }
}

/// Prefer the installation's normal binary. It may be a stable symlink to
/// a different version, so fall back to the running CLI if needed.
pub(crate) fn compatible_hook_binary(
    preferred: Option<&str>,
    subcommand: &str,
    support: &HookSupportProbe<'_>,
) -> Option<String> {
    preferred
        .filter(|bin| support(bin, subcommand) == HookSupport::Supported)
        .map(str::to_owned)
        .or_else(|| {
            let executable = std::env::current_exe().ok()?;
            let bin = super::normalize_path_separators(executable.to_str()?);
            (super::uninstall::is_tokensave_command(Some(&bin))
                && support(&bin, subcommand) == HookSupport::Supported)
                .then_some(bin)
        })
}

/// True when both paths resolve to the same file after following symlinks,
/// so the Homebrew `bin` symlink matches its Cellar target.
fn same_executable(configured: &Path, running: &Path) -> bool {
    let canonical =
        |path: &Path| -> PathBuf { path.canonicalize().unwrap_or_else(|_| path.to_path_buf()) };
    canonical(configured) == canonical(running)
}

/// Run `bin <subcommand> --help` with no input or output and a bounded wait.
fn probe_subcommand(bin: &str, subcommand: &str) -> HookSupport {
    let Ok(mut child) = Command::new(bin)
        .args([subcommand, HOOK_PROBE_HELP_FLAG])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return HookSupport::Unknown;
    };

    let deadline = Instant::now() + HOOK_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return HookSupport::Supported,
            Ok(Some(_)) => return HookSupport::Unsupported,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(HOOK_PROBE_POLL_INTERVAL),
            Ok(None) | Err(_) => {
                // Reap the child so a slow or hung binary leaves no zombie.
                let _ = child.kill();
                let _ = child.wait();
                return HookSupport::Unknown;
            }
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const SUBCOMMAND: &str = "hook-example";

    /// Write an executable shell script that answers the probe like a
    /// tokensave binary that does (`exit 0`) or does not (`exit 2`) know the
    /// subcommand.
    fn script(dir: &Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A process that another test forks at this moment can briefly inherit
        // the write handle, and Linux refuses to run a file open for writing.
        let deadline = Instant::now() + HOOK_PROBE_TIMEOUT;
        while Command::new(&path)
            .status()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ExecutableFileBusy)
        {
            assert!(Instant::now() < deadline, "the script stays busy");
            std::thread::sleep(HOOK_PROBE_POLL_INTERVAL);
        }
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn running_executable_is_supported_without_a_probe() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            hook_subcommand_support(&exe.to_string_lossy(), SUBCOMMAND),
            HookSupport::Supported
        );
    }

    #[test]
    fn a_symlink_to_the_running_executable_is_supported() {
        let dir = tempfile::TempDir::new().unwrap();
        let link = dir.path().join("tokensave");
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &link).unwrap();
        assert_eq!(
            hook_subcommand_support(&link.to_string_lossy(), SUBCOMMAND),
            HookSupport::Supported
        );
    }

    #[test]
    fn exit_status_decides_between_supported_and_unsupported() {
        let dir = tempfile::TempDir::new().unwrap();
        let new = script(dir.path(), "new", "exit 0");
        let old = script(dir.path(), "old", "exit 2");
        assert_eq!(probe_subcommand(&new, SUBCOMMAND), HookSupport::Supported);
        assert_eq!(probe_subcommand(&old, SUBCOMMAND), HookSupport::Unsupported);
    }

    #[test]
    fn the_probe_passes_the_subcommand_and_help_flag() {
        let dir = tempfile::TempDir::new().unwrap();
        let bin = script(
            dir.path(),
            "checks-args",
            &format!("[ \"$1\" = {SUBCOMMAND} ] && [ \"$2\" = {HOOK_PROBE_HELP_FLAG} ]"),
        );
        assert_eq!(probe_subcommand(&bin, SUBCOMMAND), HookSupport::Supported);
    }

    #[test]
    fn a_probe_that_exceeds_the_deadline_is_unknown() {
        let dir = tempfile::TempDir::new().unwrap();
        let bin = script(dir.path(), "slow", "[ $# -eq 0 ] || exec sleep 30");
        assert_eq!(probe_subcommand(&bin, SUBCOMMAND), HookSupport::Unknown);
    }

    #[test]
    fn a_missing_binary_is_unknown() {
        let dir = tempfile::TempDir::new().unwrap();
        let missing = dir.path().join("missing").to_string_lossy().into_owned();
        assert_eq!(
            hook_subcommand_support(&missing, SUBCOMMAND),
            HookSupport::Unknown
        );
    }
}
