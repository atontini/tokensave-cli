//! Shared dependency vulnerability reachability report for the CLI, JSON snapshot, and TUI.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::errors::{Result, TokenSaveError};
use crate::tokensave::TokenSave;

/// Reachability classification decoded from [`crate::vulnerability::Report`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParsedVerdict {
    Reachable,
    ImportedNotCalled,
    NotReachable,
    Unknown,
}

/// Counts per reachability verdict before report truncation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedCounts {
    pub reachable: usize,
    pub imported_not_called: usize,
    pub not_reachable: usize,
    pub unknown: usize,
}

/// One decoded advisory finding and its indexed call evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFinding {
    pub advisory: String,
    pub ecosystem: String,
    pub package: String,
    pub version: String,
    pub approximate_version: bool,
    pub verdict: ParsedVerdict,
    pub call_path: Option<[String; 2]>,
}

/// Typed representation of [`crate::vulnerability::Report`] including its private fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedReport {
    pub advisory_data_available: bool,
    pub advisory_data_age_seconds: Option<u64>,
    pub note: Option<String>,
    pub queried_dependencies: usize,
    pub unresolved_dependencies: usize,
    pub counts: ParsedCounts,
    pub omitted_findings: usize,
    pub findings: Vec<ParsedFinding>,
}

fn required_option<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Deserialize)]
struct SerializedPackage {
    ecosystem: String,
    name: String,
}

#[derive(Deserialize)]
struct SerializedDependency {
    package: SerializedPackage,
    version: String,
}

#[derive(Deserialize)]
struct SerializedFinding {
    advisory: String,
    dependency: SerializedDependency,
    approximate_version: bool,
    verdict: ParsedVerdict,
    #[serde(deserialize_with = "required_option")]
    call_path: Option<[String; 2]>,
}

#[derive(Deserialize)]
struct SerializedReport {
    advisory_data_available: bool,
    #[serde(deserialize_with = "required_option")]
    advisory_data_age_seconds: Option<u64>,
    #[serde(deserialize_with = "required_option")]
    note: Option<String>,
    queried_dependencies: usize,
    unresolved_dependencies: usize,
    counts: BTreeMap<ParsedVerdict, usize>,
    omitted_findings: usize,
    findings: Vec<SerializedFinding>,
}

/// Run the dependency advisory reachability check for `path` (or discover the project root),
/// preserving the read-only preflight before an online lookup opens the writable project cache.
pub async fn check(path: Option<String>, online: bool) -> Result<crate::vulnerability::Report> {
    let root = crate::config::resolve_path_with_discovery(path);
    check_root(&root, online).await
}

/// Run the dependency advisory reachability check against an explicit project root.
pub async fn check_root(root: &Path, online: bool) -> Result<crate::vulnerability::Report> {
    // Preflight initialization before an online run is allowed to open
    // the writable project cache.
    let read_only = TokenSave::open_read_only(root, None).await?;
    let project = if online {
        drop(read_only);
        TokenSave::open(root).await?
    } else {
        read_only
    };
    crate::vulnerability::check(&project, online).await
}

/// Open the project for one check from the terminal view. An online check
/// writes only the advisory cache of the index that already serves the
/// checkout: consent to an OSV lookup does not cover the branch tracking and
/// cleanup that [`TokenSave::open`] may run.
pub async fn open_for_view(root: &Path, online: bool) -> Result<TokenSave> {
    let read_only = TokenSave::open_read_only(root, None).await?;
    if !online {
        return Ok(read_only);
    }
    let branch = read_only.serving_branch().map(str::to_owned);
    drop(read_only);
    match branch {
        Some(branch) => TokenSave::open_branch(root, &branch).await,
        // Without tracked branches there is nothing to track or clean up.
        None => TokenSave::open(root).await,
    }
}

/// Print the JSON vulnerability reachability report to stdout.
pub async fn write_snapshot(path: Option<String>, online: bool) -> Result<()> {
    let report = check(path, online).await?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

/// Decode a [`crate::vulnerability::Report`] through its serialized JSON form.
pub fn decode_report(report: &crate::vulnerability::Report) -> Result<ParsedReport> {
    let value = serde_json::to_value(report)?;
    decode_value(value)
}

/// Decode a serialized vulnerability report JSON value, rejecting missing fields
/// (including nullable ones) and unknown verdicts.
pub fn decode_value(value: serde_json::Value) -> Result<ParsedReport> {
    let raw: SerializedReport =
        serde_json::from_value(value).map_err(|error| TokenSaveError::Config {
            message: format!("invalid vulnerability reachability report: {error}"),
        })?;
    Ok(ParsedReport {
        advisory_data_available: raw.advisory_data_available,
        advisory_data_age_seconds: raw.advisory_data_age_seconds,
        note: raw.note,
        queried_dependencies: raw.queried_dependencies,
        unresolved_dependencies: raw.unresolved_dependencies,
        counts: ParsedCounts {
            reachable: raw
                .counts
                .get(&ParsedVerdict::Reachable)
                .copied()
                .unwrap_or(0),
            imported_not_called: raw
                .counts
                .get(&ParsedVerdict::ImportedNotCalled)
                .copied()
                .unwrap_or(0),
            not_reachable: raw
                .counts
                .get(&ParsedVerdict::NotReachable)
                .copied()
                .unwrap_or(0),
            unknown: raw
                .counts
                .get(&ParsedVerdict::Unknown)
                .copied()
                .unwrap_or(0),
        },
        omitted_findings: raw.omitted_findings,
        findings: raw
            .findings
            .into_iter()
            .map(|finding| ParsedFinding {
                advisory: finding.advisory,
                ecosystem: finding.dependency.package.ecosystem,
                package: finding.dependency.package.name,
                version: finding.dependency.version,
                approximate_version: finding.approximate_version,
                verdict: finding.verdict,
                call_path: finding.call_path,
            })
            .collect(),
    })
}

#[cfg(feature = "tui")]
impl ParsedVerdict {
    const fn into_tui(self) -> tokensave_tui::VulnVerdict {
        match self {
            Self::Reachable => tokensave_tui::VulnVerdict::Reachable,
            Self::ImportedNotCalled => tokensave_tui::VulnVerdict::ImportedNotCalled,
            Self::NotReachable => tokensave_tui::VulnVerdict::NotReachable,
            Self::Unknown => tokensave_tui::VulnVerdict::Unknown,
        }
    }
}

#[cfg(feature = "tui")]
impl ParsedReport {
    fn into_tui(
        self,
        project_root: String,
        borrowed_index: Option<String>,
        online: bool,
    ) -> tokensave_tui::VulnReachabilityReport {
        tokensave_tui::VulnReachabilityReport {
            project_root,
            borrowed_index,
            online,
            advisory_data_available: self.advisory_data_available,
            advisory_data_age_seconds: self.advisory_data_age_seconds,
            note: self.note,
            queried_dependencies: self.queried_dependencies,
            unresolved_dependencies: self.unresolved_dependencies,
            counts: tokensave_tui::VulnCounts {
                reachable: self.counts.reachable,
                imported_not_called: self.counts.imported_not_called,
                not_reachable: self.counts.not_reachable,
                unknown: self.counts.unknown,
            },
            omitted_findings: self.omitted_findings,
            findings: self
                .findings
                .into_iter()
                .map(|finding| tokensave_tui::VulnFinding {
                    advisory: finding.advisory,
                    ecosystem: finding.ecosystem,
                    package: finding.package,
                    version: finding.version,
                    approximate_version: finding.approximate_version,
                    verdict: finding.verdict.into_tui(),
                    call_path: finding.call_path,
                })
                .collect(),
        }
    }
}

#[cfg(feature = "tui")]
pub(crate) async fn collect_tui(
    path: Option<String>,
    online: bool,
) -> Result<tokensave_tui::VulnReachabilityReport> {
    let root = crate::config::resolve_path_with_discovery(path);
    // The index of an untracked branch is borrowed from an ancestor.
    let served = TokenSave::open_read_only(&root, None).await?;
    let borrowed_index = served
        .is_fallback()
        .then(|| served.serving_branch().unwrap_or("unknown").to_owned());
    drop(served);
    let project = open_for_view(&root, online).await?;
    let report = crate::vulnerability::check(&project, online).await?;
    let parsed = decode_report(&report)?;
    Ok(parsed.into_tui(root.to_string_lossy().into_owned(), borrowed_index, online))
}
