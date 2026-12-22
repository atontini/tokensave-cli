//! Finite output shared by `quality-diff` and `tui quality-diff --json`.

use tokensave::errors::{Result, TokenSaveError};
use tokensave::quality_diff::{compare, QualityOptions};

/// Compare two indexed branch tips, print the report, and return the exit code.
pub(crate) async fn run(
    base: &str,
    target: &str,
    json: bool,
    fail_on_regression: bool,
    options: &QualityOptions,
) -> Result<i32> {
    let root = tokensave::config::resolve_path_with_discovery(None);
    match compare(&root, base, target, options).await {
        Ok(report) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| TokenSaveError::Config {
                        message: e.to_string(),
                    })?
                );
            } else {
                print!("{}", report.human());
            }
            Ok(report.exit_code(fail_on_regression))
        }
        Err(e) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"error": e.to_string(), "complete": false})
                );
            } else {
                eprintln!("{e}");
            }
            Ok(2)
        }
    }
}
