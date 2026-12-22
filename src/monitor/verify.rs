//! Run the existing verification CLI in a cancellable child process.

use std::io;
use std::process::Stdio;

use serde::Deserialize;
use tokensave_tui::{VerifyFinding, VerifyReport};
use tokio::process::Command;

#[derive(Deserialize)]
struct Report {
    completed: bool,
    checked_files: u64,
    findings: u64,
    omitted: u64,
    diagnostics: Vec<Finding>,
}

#[derive(Deserialize)]
struct Finding {
    code: String,
    severity: String,
    entity: String,
    action: String,
    repair_status: String,
}

pub(super) async fn collect(project: Option<String>, deep: bool) -> io::Result<VerifyReport> {
    let root = project.map_or_else(
        || crate::config::resolve_path_with_discovery(None),
        std::path::PathBuf::from,
    );
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["verify", "--json"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if deep {
        command.arg("--deep");
    }
    let output = command.arg("--").arg(&root).output().await?;
    // The command uses 1 for findings and 2 for incomplete checks. Both can carry a report.
    let report: Report = serde_json::from_slice(&output.stdout).map_err(|error| {
        io::Error::other(format!(
            "Verify returned {} without a usable report: {error}",
            output.status
        ))
    })?;
    let expected_code = if report.completed {
        i32::from(report.findings != 0)
    } else {
        2
    };
    if output.status.code() != Some(expected_code) {
        return Err(io::Error::other(format!(
            "Verify failed with {}",
            output.status
        )));
    }
    Ok(VerifyReport {
        root: root.display().to_string(),
        completed: report.completed,
        checked_files: report.checked_files,
        findings: report.findings,
        omitted: report.omitted,
        diagnostics: report
            .diagnostics
            .into_iter()
            .map(|finding| VerifyFinding {
                code: finding.code,
                severity: finding.severity,
                entity: finding.entity,
                action: finding.action,
                repair_status: finding.repair_status,
            })
            .collect(),
    })
}
