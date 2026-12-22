//! Read-only snapshots of resident memory for locally recorded TokenSave processes.

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

use crate::memstats::{InstanceSlot, SlotReader};

#[derive(Serialize)]
pub(crate) struct MemoryReport {
    sampled_at: u64,
    processes: Vec<MemoryRow>,
}

#[derive(Serialize)]
struct MemoryRow {
    pid: u64,
    parent_pid: Option<u64>,
    first_recorded_at: u64,
    last_recorded_at: u64,
    live_rss_bytes: Option<u64>,
    last_recorded_rss_bytes: Option<u64>,
    peak_recorded_rss_bytes: Option<u64>,
    samples: u64,
    graph_nodes: Option<u64>,
    kind: String,
    project: String,
    phase: String,
    peak_phase: String,
}

pub(crate) fn collect() -> io::Result<MemoryReport> {
    let slots = match SlotReader::open() {
        Ok(reader) => reader.occupied(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    Ok(sample(slots))
}

fn sample(slots: Vec<InstanceSlot>) -> MemoryReport {
    // Sample only recorded PIDs, at most the telemetry table's capacity.
    let pids: Vec<Pid> = slots
        .iter()
        .filter_map(|slot| u32::try_from(slot.pid).ok().map(Pid::from_u32))
        .collect();
    let mut system = if pids.is_empty() {
        None
    } else {
        System::new().ok()
    };
    if let Some(system) = &mut system {
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
    }

    let sampled_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut processes = Vec::with_capacity(slots.len());
    for slot in slots {
        let process = u32::try_from(slot.pid)
            .ok()
            .and_then(|pid| system.as_ref()?.process(Pid::from_u32(pid)));
        // A process that started after this slot was claimed has reused its PID.
        let live_rss_bytes = process
            .filter(|process| {
                let started_at = process.start_time();
                started_at > 0
                    && started_at <= slot.start_timestamp
                    && !matches!(
                        process.status(),
                        ProcessStatus::Zombie | ProcessStatus::Dead
                    )
            })
            .and_then(|process| nonzero(process.memory()));
        processes.push(MemoryRow {
            pid: slot.pid,
            parent_pid: nonzero(slot.ppid),
            first_recorded_at: slot.start_timestamp,
            last_recorded_at: slot.last_update_timestamp,
            live_rss_bytes,
            last_recorded_rss_bytes: nonzero(slot.current_rss),
            peak_recorded_rss_bytes: nonzero(slot.peak_rss),
            samples: slot.samples,
            graph_nodes: nonzero(slot.graph_nodes),
            kind: slot.kind,
            project: slot.project,
            phase: slot.phase,
            peak_phase: slot.peak_phase,
        });
    }
    processes.sort_unstable_by_key(|row| row.pid);
    MemoryReport {
        sampled_at,
        processes,
    }
}

fn nonzero(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

/// Write one local memory report without entering the interactive shell.
pub fn write_snapshot() -> crate::errors::Result<()> {
    let report = collect().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Could not read memory telemetry: {error}"),
        )
    })?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(feature = "tui")]
impl From<MemoryReport> for tokensave_tui::MemoryReport {
    fn from(report: MemoryReport) -> Self {
        Self {
            sampled_at: report.sampled_at,
            processes: report
                .processes
                .into_iter()
                .map(|row| tokensave_tui::MemoryRow {
                    pid: row.pid,
                    parent_pid: row.parent_pid,
                    first_recorded_at: row.first_recorded_at,
                    last_recorded_at: row.last_recorded_at,
                    live_rss_bytes: row.live_rss_bytes,
                    last_recorded_rss_bytes: row.last_recorded_rss_bytes,
                    peak_recorded_rss_bytes: row.peak_recorded_rss_bytes,
                    samples: row.samples,
                    graph_nodes: row.graph_nodes,
                    kind: row.kind,
                    project: row.project,
                    phase: row.phase,
                    peak_phase: row.peak_phase,
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reused_pid_keeps_the_recorded_peak_without_live_memory() {
        let slot = |start_timestamp| InstanceSlot {
            pid: std::process::id().into(),
            ppid: 0,
            start_timestamp,
            last_update_timestamp: start_timestamp,
            current_rss: 80,
            peak_rss: 100,
            samples: 2,
            graph_nodes: 0,
            kind: "serve".to_owned(),
            project: "fixture".to_owned(),
            phase: "idle".to_owned(),
            peak_phase: "sync:extract".to_owned(),
        };
        // The test process is alive. It started long after the first slot was
        // claimed, and before the second one.
        let report = sample(vec![slot(1), slot(u64::MAX)]);
        let [reused, current] = report.processes.as_slice() else {
            panic!("expected one row per slot");
        };
        assert_eq!(reused.live_rss_bytes, None);
        assert_eq!(reused.last_recorded_rss_bytes, Some(80));
        assert_eq!(reused.peak_recorded_rss_bytes, Some(100));
        assert_eq!(reused.peak_phase, "sync:extract");
        assert!(current.live_rss_bytes.is_some());
    }
}
