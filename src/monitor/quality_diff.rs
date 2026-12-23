//! Run the existing quality comparison in a cancellable child process.

use std::path::Path;
use std::process::Stdio;

use serde::Deserialize;
use tokensave_tui::{QualityFinding, QualityReport, QualityStatus};
use tokio::process::Command;

use crate::errors::{Result, TokenSaveError};
use crate::quality_diff::QualityOptions;

#[derive(Deserialize)]
struct Report {
    base: String,
    target: String,
    base_commit: String,
    target_commit: String,
    complete: bool,
    findings: Vec<Finding>,
    limitations: Vec<String>,
}

#[derive(Deserialize)]
struct Finding {
    code: String,
    severity: String,
    file: String,
    symbol: Option<String>,
    line: Option<u32>,
    base_value: Option<u32>,
    target_value: Option<u32>,
    status: String,
    confidence: String,
    explanation: String,
}

#[derive(Deserialize)]
struct Failure {
    error: String,
}

fn failure(message: impl Into<String>) -> TokenSaveError {
    TokenSaveError::Config {
        message: message.into(),
    }
}

/// The comparison settings, as shown in the view.
pub(super) fn describe(options: &QualityOptions) -> Vec<String> {
    vec![
        format!("Cyclomatic complexity: {}", options.cyclomatic),
        format!("Cognitive complexity: {}", options.cognitive),
        format!("Function lines: {}", options.function_lines),
        format!("Fan-in and fan-out: {}", options.fan_out),
        format!("Increase that counts as worsened: {}", options.min_increase),
        format!(
            "Stale indexes: {}",
            if options.allow_stale {
                "allowed, with an incomplete result"
            } else {
                "refused"
            }
        ),
    ]
}

pub(super) async fn collect(
    root: &Path,
    base: &str,
    target: &str,
    options: &QualityOptions,
) -> Result<QualityReport> {
    run(&std::env::current_exe()?, root, base, target, options).await
}

async fn run(
    executable: &Path,
    root: &Path,
    base: &str,
    target: &str,
    options: &QualityOptions,
) -> Result<QualityReport> {
    let mut command = Command::new(executable);
    command
        .current_dir(root)
        .arg("quality-diff")
        // The `=` form keeps a name that starts with `-` from reading as a flag.
        .arg(format!("--base={base}"))
        .arg(format!("--target={target}"))
        .arg("--json")
        .arg(format!("--cyclomatic={}", options.cyclomatic))
        .arg(format!("--cognitive={}", options.cognitive))
        .arg(format!("--function-lines={}", options.function_lines))
        .arg(format!("--fan-out={}", options.fan_out))
        .arg(format!("--min-increase={}", options.min_increase))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if options.allow_stale {
        command.arg("--allow-stale");
    }
    let output = command.output().await?;
    let mut report = decode(&output.stdout, output.status.code()).map_err(|error| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        match stderr.trim() {
            "" => error,
            details => failure(format!("{error}\n{details}")),
        }
    })?;
    report.project = root.display().to_string();
    Ok(report)
}

fn decode(stdout: &[u8], code: Option<i32>) -> Result<QualityReport> {
    if let Ok(Failure { error }) = serde_json::from_slice(stdout) {
        // The child already formatted this as a configuration error.
        return Err(failure(
            error.strip_prefix("config error: ").unwrap_or(&error),
        ));
    }
    let report: Report = serde_json::from_slice(stdout)
        .map_err(|error| failure(format!("The comparison returned no usable report: {error}")))?;
    let expected = if report.complete { 0 } else { 2 };
    if code != Some(expected) {
        return Err(failure(format!(
            "The comparison ended with an unexpected exit code: {code:?}"
        )));
    }
    let findings = report
        .findings
        .into_iter()
        .map(|finding| {
            Ok(QualityFinding {
                status: status(&finding.status)?,
                code: finding.code,
                severity: finding.severity,
                file: finding.file,
                symbol: finding.symbol,
                line: finding.line,
                base_value: finding.base_value,
                target_value: finding.target_value,
                confidence: finding.confidence,
                explanation: finding.explanation,
            })
        })
        .collect::<Result<_>>()?;
    Ok(QualityReport {
        project: String::new(),
        base: report.base,
        target: report.target,
        base_commit: report.base_commit,
        target_commit: report.target_commit,
        complete: report.complete,
        findings,
        limitations: report.limitations,
    })
}

fn status(name: &str) -> Result<QualityStatus> {
    Ok(match name {
        "new" => QualityStatus::New,
        "worsened" => QualityStatus::Worsened,
        "resolved" => QualityStatus::Resolved,
        "improved" => QualityStatus::Improved,
        "unchanged" => QualityStatus::Unchanged,
        // Dropping an unknown status could hide a regression.
        other => return Err(failure(format!("Unknown finding status: {other}"))),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn report(complete: bool, status: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "base": "main", "target": "HEAD", "base_commit": "a", "target_commit": "b",
            "baseline": "branch_tips", "complete": complete, "summary": {},
            "limitations": ["tip to tip"],
            "findings": [{
                "code": "Q", "category": "c", "severity": "warning", "identity": "i",
                "file": "a.rs", "symbol": null, "line": null, "base_value": null,
                "target_value": 4, "status": status, "confidence": "high", "explanation": "e"
            }]
        }))
        .unwrap()
    }

    #[test]
    fn reports_must_match_their_exit_code_and_known_statuses() {
        let complete = decode(&report(true, "new"), Some(0)).unwrap();
        assert!(complete.complete);
        assert_eq!(complete.findings[0].base_value, None);
        assert!(!decode(&report(false, "new"), Some(2)).unwrap().complete);
        assert!(decode(&report(true, "new"), Some(2)).is_err());
        assert!(decode(&report(false, "new"), Some(0)).is_err());
        assert!(decode(&report(true, "new"), None).is_err());
        assert!(decode(&report(true, "moved"), Some(0)).is_err());
        assert!(decode(b"", Some(0)).is_err());
        let error = decode(
            br#"{"error":"config error: index is stale","complete":false}"#,
            Some(2),
        )
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "config error: index is stale");
    }

    #[test]
    fn the_report_of_the_command_is_understood() {
        let report = crate::quality_diff::QualityReport {
            base: "main".to_owned(),
            target: "HEAD".to_owned(),
            base_commit: "a".to_owned(),
            target_commit: "b".to_owned(),
            baseline: "branch_tips".to_owned(),
            complete: true,
            summary: std::collections::BTreeMap::new(),
            findings: vec![crate::quality_diff::Finding {
                code: "Q".to_owned(),
                category: "c".to_owned(),
                severity: "warning".to_owned(),
                identity: "i".to_owned(),
                file: "a.rs".to_owned(),
                symbol: Some("a::b".to_owned()),
                line: Some(3),
                base_value: Some(1),
                target_value: Some(4),
                status: "worsened".to_owned(),
                confidence: "high".to_owned(),
                explanation: "e".to_owned(),
            }],
            limitations: vec!["tip to tip".to_owned()],
        };
        let decoded = decode(&serde_json::to_vec(&report).unwrap(), Some(0)).unwrap();
        let finding = &decoded.findings[0];
        assert!(finding.status == QualityStatus::Worsened);
        assert_eq!(finding.symbol.as_deref(), Some("a::b"));
        assert_eq!(finding.line, Some(3));
        assert_eq!(
            (finding.base_value, finding.target_value),
            (Some(1), Some(4))
        );
        assert_eq!(decoded.limitations, ["tip to tip"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_a_comparison_stops_its_process() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::time::Duration;

        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("fake-tokensave");
        // The pipe closes when the process ends, however that happens.
        let pipe = directory.path().join("alive");
        assert!(std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success());
        std::fs::write(&program, "#!/bin/sh\nexec 3>alive\nexec sleep 60\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let root = directory.path().to_owned();
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(async move {
            run(&program, &root, "main", "HEAD", &QualityOptions::default())
                .await
                .is_ok()
        });
        // Opening succeeds once the child holds the other end.
        let reader = tokio::time::timeout(
            Duration::from_secs(20),
            tokio::task::spawn_blocking(move || std::fs::File::open(pipe)),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        drop(tasks);
        let ended = tokio::task::spawn_blocking(move || {
            std::io::Read::read_to_end(&mut &reader, &mut Vec::new())
        });
        tokio::time::timeout(Duration::from_secs(20), ended)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
