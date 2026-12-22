//! Read-only inventory of running MCP servers for the terminal browser and JSON.

use std::io;
use std::path::Path;

use crate::errors::Result;
use crate::servers::{list_at, ServerEntry};

/// List live servers without changing the registry.
pub(crate) fn collect() -> io::Result<Vec<ServerEntry>> {
    // The same location as the registry written by `serve`.
    dirs::home_dir().map_or_else(
        || Ok(Vec::new()),
        |home| collect_from(&home.join(".tokensave").join("servers")),
    )
}

/// Core checks process identity and prunes stale markers in one step, so check
/// a private copy of the markers and leave the registry as it is.
fn collect_from(registry: &Path) -> io::Result<Vec<ServerEntry>> {
    let markers = match std::fs::read_dir(registry) {
        Ok(markers) => markers,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let copy = tempfile::tempdir()?;
    for marker in markers {
        let marker = marker?;
        if Path::new(&marker.file_name())
            .extension()
            .is_none_or(|extension| extension != "json")
        {
            continue;
        }
        match std::fs::copy(marker.path(), copy.path().join(marker.file_name())) {
            // The server may have exited since the directory was listed.
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(list_at(copy.path()))
}

/// Print one server inventory without entering the interactive shell.
pub fn write_snapshot() -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&collect()?)?);
    Ok(())
}
