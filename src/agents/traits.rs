// ---------------------------------------------------------------------------
// AgentIntegration trait
// ---------------------------------------------------------------------------

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::doctor::{CheckStatus, DoctorCheck, DoctorSection};

/// A CLI agent that can be configured to use tokensave via MCP.
pub trait AgentIntegration {
    /// Human-readable name (e.g. "Claude Code").
    fn name(&self) -> &'static str;

    /// CLI identifier used in `--agent <id>` (e.g. "claude").
    fn id(&self) -> &'static str;

    /// Register MCP server, permissions, hooks, and prompt rules.
    fn install(&self, ctx: &InstallContext) -> crate::errors::Result<()>;

    /// Remove everything installed by [`AgentIntegration::install`].
    fn uninstall(&self, ctx: &InstallContext) -> crate::errors::Result<()>;

    /// Inventory the owned integration artifacts without modifying configuration.
    fn plan_uninstall(
        &self,
        _ctx: &InstallContext,
        plan: &mut super::uninstall::UninstallPlan,
    ) -> crate::errors::Result<()> {
        plan.skipped("Integration", "no uninstall inventory available");
        Ok(())
    }

    /// Verify installation health (replaces agent-specific doctor checks).
    fn healthcheck(&self, dc: &mut DoctorCounters, ctx: &HealthcheckContext);

    /// Report project-scoped configuration when the user integration is absent.
    /// Returns true if a project-scoped TokenSave registration was found.
    fn healthcheck_project(&self, _dc: &mut DoctorCounters, _ctx: &HealthcheckContext) -> bool {
        false
    }

    /// Returns true if this agent appears to be installed on the system
    /// (its config directory exists).
    fn is_detected(&self, _home: &Path) -> bool {
        false
    }

    /// Returns true if tokensave MCP server is already registered in this
    /// agent's config. Used for migration backfill.
    fn has_tokensave(&self, _home: &Path) -> bool {
        false
    }

    /// True if this agent has a project-scoped config that `--local` can
    /// target. Default false; supporting integrations override to true.
    fn supports_local(&self) -> bool {
        false
    }

    /// Where an install writes besides the places that [`Self::plan_uninstall`]
    /// finds now. This must not start a program or change anything.
    fn install_note(&self, _ctx: &InstallContext) -> Option<String> {
        None
    }

    /// Files that an install can write and [`Self::plan_uninstall`] can leave
    /// out. Reviews name their link targets and notice when they change.
    fn install_paths(&self, _ctx: &InstallContext) -> Vec<PathBuf> {
        Vec::new()
    }

    /// The single config file this agent rewrites on install / uninstall, if
    /// any. Returning `Some(path)` lets tests (and any future external tool)
    /// ask the integration for its own path instead of re-deriving it via
    /// `#[cfg(target_os = ...)]`, which is how the v4.3.15 zed regression
    /// test silently disagreed with the Windows install path. Implementors
    /// should return the same path the install helper writes to, including
    /// any platform-conditional branching. Returning `None` means "no single
    /// primary config" (e.g. an append-only TOML file with no rewrite path).
    fn primary_config_path(&self, _home: &Path) -> Option<PathBuf> {
        None
    }
}

/// Where an install writes its configuration.
#[derive(Clone, Debug, PartialEq)]
pub enum InstallScope {
    /// User-level config under `$HOME` (default).
    Global,
    /// Project-level config rooted at `project_path` (`--local`).
    Local { project_path: PathBuf },
}

/// Context passed to [`AgentIntegration::install`] and [`AgentIntegration::uninstall`].
pub struct InstallContext {
    pub home: PathBuf,
    pub tokensave_bin: String,
    pub tool_permissions: Vec<String>,
    pub scope: InstallScope,
    /// Whether the user explicitly requested a reset of `TokenSave` approvals.
    /// Regular installs, reinstalls and automatic maintenance merge exact
    /// grants without replacing an existing approval policy.
    pub force_permission_style: bool,
}

impl InstallContext {
    /// True when this is a project-scoped (`--local`) install.
    pub fn is_local(&self) -> bool {
        matches!(self.scope, InstallScope::Local { .. })
    }

    /// Directory that agent config paths are rooted at: the user's home for
    /// global installs, the project directory for `--local`. Use this only for
    /// agents whose project-scoped path is the same relative path as the
    /// global one (e.g. `.cursor/mcp.json`). Agents whose layout differs must
    /// match on `scope` directly.
    pub fn base_dir(&self) -> &Path {
        match &self.scope {
            InstallScope::Global => &self.home,
            InstallScope::Local { project_path } => project_path,
        }
    }
}

/// Context passed to [`AgentIntegration::healthcheck`].
pub struct HealthcheckContext {
    pub home: PathBuf,
    pub project_path: PathBuf,
}

// ---------------------------------------------------------------------------
// DoctorCounters
// ---------------------------------------------------------------------------

/// Diagnostic counters for doctor checks.
#[derive(Default)]
pub struct DoctorCounters {
    pub issues: u32,
    pub warnings: u32,
    pub(crate) read_only: bool,
    pub(crate) live_mcp: bool,
    pub(crate) sections: Option<Mutex<Vec<DoctorSection>>>,
}

impl DoctorCounters {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn pass(&self, msg: &str) {
        self.emit(CheckStatus::Passed, "  \x1b[32m✔\x1b[0m ", msg);
    }
    pub fn fail(&mut self, msg: &str) {
        self.emit(CheckStatus::Failed, "  \x1b[31m✘\x1b[0m ", msg);
        self.issues += 1;
    }
    pub fn warn(&mut self, msg: &str) {
        self.emit(CheckStatus::Warning, "  \x1b[33m!\x1b[0m ", msg);
        self.warnings += 1;
    }
    pub fn info(&self, msg: &str) {
        self.emit(CheckStatus::Info, "    ", msg);
    }

    pub(crate) fn skipped(&self, msg: &str) {
        self.emit(CheckStatus::Skipped, "    ", msg);
    }

    pub(crate) fn heading(&self, title: &str) {
        if let Some(sections) = &self.sections {
            sections
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(DoctorSection {
                    title: title.into(),
                    checks: Vec::new(),
                });
        } else {
            eprintln!("\n\x1b[1m{title}\x1b[0m");
        }
    }

    pub(crate) fn agent_heading(&self, title: &str) {
        if self.sections.is_some() {
            self.info(title);
        } else {
            crate::agent_note!("\n\x1b[1m{title}\x1b[0m");
        }
    }

    fn emit(&self, status: CheckStatus, prefix: &str, message: &str) {
        if let Some(sections) = &self.sections {
            let mut sections = sections.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(section) = sections.last_mut() {
                section.checks.push(DoctorCheck {
                    status,
                    message: message.into(),
                });
            }
        } else {
            eprintln!("{prefix}{message}");
        }
    }
}
