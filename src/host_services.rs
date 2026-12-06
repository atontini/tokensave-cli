//! The CLI's implementation of [`tokensave_mcp::host_services::HostServices`].
//!
//! The shared MCP server and hooks reach telemetry, release checks, online
//! advisory lookups, the `tokensave monitor` feed and Caveman detection only
//! through these services. `main` installs them before serving or running a
//! hook; without them the shared layer stays offline.

use std::path::Path;

use serde_json::Value;
use tokensave_mcp::host_services::{
    self as shared, HostServices, HttpJsonError, HttpJsonRequest, HttpMethod,
};

use crate::cloud::UpdateNoticeScope;
use crate::user_config::UserConfig;

/// Services backed by the CLI's `cloud`, `monitor` and `caveman` modules.
#[derive(Debug, Default, Clone, Copy)]
pub struct CliHostServices;

impl HostServices for CliHostServices {
    fn telemetry_enabled(&self) -> bool {
        crate::cloud::telemetry_enabled()
    }

    fn upload_is_due(&self, config: &UserConfig, now: i64) -> bool {
        crate::cloud::upload_is_due(config, now)
    }

    fn flush_pending(&self, amount: u64) -> Option<u64> {
        crate::cloud::flush_pending(amount)
    }

    fn update_check_enabled(&self) -> bool {
        crate::cloud::update_check_enabled()
    }

    fn fetch_latest_version(&self) -> Option<String> {
        crate::cloud::fetch_latest_version()
    }

    fn update_notice(&self, latest: &str) -> Option<String> {
        crate::cloud::available_update(
            env!("CARGO_PKG_VERSION"),
            latest,
            UpdateNoticeScope::MinorOrMajor,
        )
        .map(|update| update.agent_notice())
    }

    fn caveman_cooperation_enabled(&self, project: Option<&Path>) -> bool {
        crate::caveman::cooperation_enabled(project)
    }

    fn record_tool_call(
        &self,
        project_root: &Path,
        prefix: &str,
        tool_name: &str,
        delta: u64,
        before: u64,
    ) {
        crate::monitor::write_entry(project_root, prefix, tool_name, delta, before);
    }

    fn http_json(&self, request: HttpJsonRequest<'_>) -> Option<Result<Value, HttpJsonError>> {
        let agent = crate::cloud::agent_with_timeout_no_redirect(request.timeout);
        let response = match request.method {
            HttpMethod::Get => agent.get(request.url).call(),
            HttpMethod::Post => agent
                .post(request.url)
                .send_json(request.body.unwrap_or(&Value::Null)),
        };
        Some(match response {
            Ok(mut response) => response
                .body_mut()
                .with_config()
                .limit(request.max_response_bytes)
                .read_json()
                .map_err(|_| HttpJsonError::Body),
            Err(_) => Err(HttpJsonError::Request),
        })
    }
}

/// Registers [`CliHostServices`] with the shared layer. Idempotent.
pub fn install() -> bool {
    shared::install(Box::new(CliHostServices))
}
