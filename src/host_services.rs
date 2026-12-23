//! The CLI's implementation of [`tokensave_mcp::host_services::HostServices`].
//!
//! The shared MCP server and hooks reach telemetry, release checks, online
//! advisory lookups, the `tokensave monitor` feed and Caveman detection only
//! through these services. `main` installs them before serving or running a
//! hook; without them the shared layer stays offline.

use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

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
        Some(send_json(&agent, &request))
    }
}

/// Send one bounded request, unless the check it belongs to was cancelled.
fn send_json(agent: &ureq::Agent, request: &HttpJsonRequest<'_>) -> Result<Value, HttpJsonError> {
    if requests_cancelled() {
        return Err(HttpJsonError::Request);
    }
    let response = match request.method {
        HttpMethod::Get => agent.get(request.url).call(),
        HttpMethod::Post => agent
            .post(request.url)
            .send_json(request.body.unwrap_or(&Value::Null)),
    };
    match response {
        Ok(mut response) => response
            .body_mut()
            .with_config()
            .limit(request.max_response_bytes)
            .read_json()
            .map_err(|_| HttpJsonError::Body),
        Err(_) => Err(HttpJsonError::Request),
    }
}

thread_local! {
    /// Set on threads whose lookups belong to a check that the user can cancel.
    static CANCELLATION: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

fn requests_cancelled() -> bool {
    CANCELLATION.with_borrow(|flag| {
        flag.as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    })
}

/// Build a runtime whose blocking lookups send no further request once `flag`
/// is set. A request that is already running ends within its own timeout.
#[cfg(feature = "tui")]
pub(crate) fn cancellable_runtime(
    flag: &Arc<AtomicBool>,
) -> std::io::Result<tokio::runtime::Runtime> {
    let flag = Arc::clone(flag);
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .on_thread_start(move || CANCELLATION.set(Some(Arc::clone(&flag))))
        .build()
}

/// Registers [`CliHostServices`] with the shared layer. Idempotent.
pub fn install() -> bool {
    shared::install(Box::new(CliHostServices))
}

#[cfg(all(test, feature = "tui"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    use super::*;

    const DEADLINE: Duration = Duration::from_secs(10);

    #[test]
    fn cancelling_a_lookup_prevents_its_next_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let flag = Arc::new(AtomicBool::new(false));
        let runtime = cancellable_runtime(&flag).unwrap();
        let lookup = runtime.spawn_blocking(move || {
            // No proxy: the environment must not redirect the loopback request.
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(DEADLINE))
                .proxy(None)
                .build()
                .into();
            let get = || {
                let request = HttpJsonRequest {
                    method: HttpMethod::Get,
                    url: &url,
                    body: None,
                    timeout: DEADLINE,
                    max_response_bytes: 1024,
                };
                send_json(&agent, &request).is_ok()
            };
            (get(), get())
        });

        listener.set_nonblocking(true).unwrap();
        let started = Instant::now();
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(started.elapsed() < DEADLINE, "no request arrived");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(DEADLINE)).unwrap();
        let _ = stream.read(&mut [0; 1024]).unwrap();
        flag.store(true, Ordering::Relaxed);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        drop(stream);

        assert_eq!(runtime.block_on(lookup).unwrap(), (true, false));
        assert!(listener.accept().is_err(), "a cancelled lookup connected");
    }
}
