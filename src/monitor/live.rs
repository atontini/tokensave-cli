//! Shared activity and accounting for the two interactive frontends.

use std::{fs, io};

use super::constants::COST_REFRESH_INTERVAL;
use super::cost::{collect_cost, CostCache};
use super::ring::{acquire_monitor_lock, ensure_mmap_at, global_tokensave_dir, MmapReader};
use super::MonitorState;

pub(super) struct LiveMonitor {
    _lock: fs::File,
    reader: MmapReader,
    last_idx: u64,
    pub state: MonitorState,
    accounting: tokio::sync::mpsc::Receiver<CostCache>,
    accounting_task: tokio::task::JoinHandle<()>,
}

impl LiveMonitor {
    pub fn open() -> io::Result<Option<Self>> {
        let dir = global_tokensave_dir().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "cannot resolve home directory")
        })?;
        fs::create_dir_all(&dir)?;
        let Some(lock) = acquire_monitor_lock(&dir)? else {
            return Ok(None);
        };
        ensure_mmap_at(&dir)?;

        let reader = MmapReader::open_at(&dir)?;
        let (initial, last_idx) = reader.collect_initial_entries();
        let mut state = MonitorState::new();
        state.incomplete = last_idx > reader.capacity() as u64;
        state.ingest_initial(&initial);

        let (sender, accounting) = tokio::sync::mpsc::channel(1);
        let accounting_task = tokio::spawn(async move {
            while sender.send(collect_cost().await).await.is_ok() {
                tokio::time::sleep(COST_REFRESH_INTERVAL).await;
            }
        });
        Ok(Some(Self {
            _lock: lock,
            reader,
            last_idx,
            state,
            accounting,
            accounting_task,
        }))
    }

    pub fn refresh(&mut self) -> io::Result<bool> {
        self.reader.refresh()?;
        let previous = self.last_idx;
        let entries = self.reader.collect_new_entries(&mut self.last_idx);
        let incomplete = self.state.incomplete;
        self.state.incomplete |=
            self.last_idx.saturating_sub(previous) > self.reader.capacity() as u64;
        Ok(self.state.ingest_live(&entries) || incomplete != self.state.incomplete)
    }

    pub fn poll_accounting(&mut self) -> Option<CostCache> {
        self.accounting.try_recv().ok()
    }
}

impl Drop for LiveMonitor {
    fn drop(&mut self) {
        self.accounting_task.abort();
    }
}
