//! Memory-mapped ring-buffer reader and writer for `~/.tokensave/monitor.mmap`.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fs2::FileExt;

use super::constants::LOCK_FILENAME;
use super::constants::{
    ENTRY_SIZE, EOFF_BEFORE, EOFF_DELTA, EOFF_PREFIX, EOFF_PROJECT, EOFF_TIMESTAMP, EOFF_TOOL,
    FIELD_LEN, FILE_SIZE, GLOBAL_DIRNAME, HEADER_SIZE, MMAP_FILENAME, OFF_WRITE_IDX, RING_CAPACITY,
    U64_BYTES,
};

/// Acquire the exclusive single-instance lock on `~/.tokensave/monitor.lock`.
///
/// Keeps the lockfile in place across runs so every process locks the same
/// inode/handle even when a new monitor starts as the previous one exits.
pub(super) fn acquire_monitor_lock(dir: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK_FILENAME))?;
    match FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(Some(file)),
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Resolve the global `~/.tokensave/` directory.
///
/// Resolved the way [`crate::global_db::global_db_path`] resolves it (`HOME`,
/// then `USERPROFILE`), so the monitor and the savings ledger it mirrors live
/// under one home. `dirs::home_dir` asks the known-folder API on Windows and
/// ignores both variables, which split the two whenever `HOME` or
/// `USERPROFILE` pointed elsewhere.
pub(super) fn global_tokensave_dir() -> Option<PathBuf> {
    crate::agents::home_dir().map(|home| home.join(GLOBAL_DIRNAME))
}

/// A single ring-buffer entry read from the mmap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorEntry {
    pub prefix: String,
    pub project: String,
    pub tool_name: String,
    pub delta: u64,
    pub before: u64,
    pub timestamp: u64,
}

impl MonitorEntry {
    /// Display label: `prefix - project - tool_name`.
    pub fn label(&self) -> String {
        format!("{} - {} - {}", self.prefix, self.project, self.tool_name)
    }
}

/// Write a tool-call entry to the global monitor mmap.
///
/// `project_root` is used to derive the folder name. `prefix` identifies
/// the tool suite (e.g. `"tokensave"`). Best-effort: silently returns on
/// any failure.
pub fn write_entry(project_root: &Path, prefix: &str, tool_name: &str, delta: u64, before: u64) {
    let Some(dir) = global_tokensave_dir() else {
        return;
    };
    write_entry_to(&dir, project_root, prefix, tool_name, delta, before);
}

/// Write a tool-call entry to a specific mmap directory (for testing).
pub fn write_entry_to(
    dir: &Path,
    project_root: &Path,
    prefix: &str,
    tool_name: &str,
    delta: u64,
    before: u64,
) {
    let _ = std::fs::create_dir_all(dir);
    let mmap_path = dir.join(MMAP_FILENAME);
    let project = project_root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let _ = write_entry_inner(&mmap_path, prefix, &project, tool_name, delta, before);
}

fn write_str(mmap: &mut memmap2::MmapMut, offset: usize, value: &str) {
    let bytes = value.as_bytes();
    let copy_len = bytes.len().min(FIELD_LEN - 1);
    mmap[offset..offset + FIELD_LEN].fill(0);
    mmap[offset..offset + copy_len].copy_from_slice(&bytes[..copy_len]);
}

pub(super) fn open_mmap_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

pub(super) fn ensure_mmap_size(file: &File) -> io::Result<()> {
    if file.metadata()?.len() < FILE_SIZE as u64 {
        file.set_len(FILE_SIZE as u64)?;
    }
    Ok(())
}

/// Ensure `monitor.mmap` exists under `dir` and is at least `FILE_SIZE` bytes
/// without truncating any entries written concurrently by MCP servers.
pub(super) fn ensure_mmap_at(dir: &Path) -> io::Result<()> {
    ensure_mmap_size(&open_mmap_file(&dir.join(MMAP_FILENAME))?)
}

fn write_entry_inner(
    mmap_path: &Path,
    prefix: &str,
    project: &str,
    tool_name: &str,
    delta: u64,
    before: u64,
) -> io::Result<()> {
    let file = open_mmap_file(mmap_path)?;

    // Exclusive lock for concurrent writer safety.
    file.lock_exclusive()?;
    ensure_mmap_size(&file)?;

    // SAFETY: `memmap2` requires that the file not be truncated or modified
    // unexpectedly while mapped. tokensave only ever grows this file to
    // `FILE_SIZE` and never shrinks it, and writers serialize on the
    // exclusive lock held above. Readers in other processes copy bytes out
    // and tolerate torn values, the accepted risk of mmap-based telemetry.
    let mut mmap = unsafe { memmap2::MmapMut::map_mut(&file)? };

    let write_idx = u64::from_le_bytes(
        mmap[OFF_WRITE_IDX..OFF_WRITE_IDX + U64_BYTES]
            .try_into()
            .unwrap_or([0; U64_BYTES]),
    );
    let slot = (write_idx as usize) % RING_CAPACITY;
    let off = HEADER_SIZE + slot * ENTRY_SIZE;

    write_str(&mut mmap, off + EOFF_PREFIX, prefix);
    write_str(&mut mmap, off + EOFF_PROJECT, project);
    write_str(&mut mmap, off + EOFF_TOOL, tool_name);

    mmap[off + EOFF_DELTA..off + EOFF_DELTA + U64_BYTES].copy_from_slice(&delta.to_le_bytes());
    mmap[off + EOFF_BEFORE..off + EOFF_BEFORE + U64_BYTES].copy_from_slice(&before.to_le_bytes());

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    mmap[off + EOFF_TIMESTAMP..off + EOFF_TIMESTAMP + U64_BYTES]
        .copy_from_slice(&timestamp.to_le_bytes());

    // Increment write_idx last so readers see initialized slot bytes.
    let new_idx = write_idx + 1;
    mmap[OFF_WRITE_IDX..OFF_WRITE_IDX + U64_BYTES].copy_from_slice(&new_idx.to_le_bytes());

    mmap.flush()?;
    file.unlock()?;
    Ok(())
}

/// Read-only view of the global monitor mmap.
pub struct MmapReader {
    mmap: memmap2::Mmap,
    dir: PathBuf,
}

fn read_str(mmap: &memmap2::Mmap, offset: usize) -> String {
    let bytes = &mmap[offset..offset + FIELD_LEN];
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(FIELD_LEN);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

impl MmapReader {
    /// Open the global monitor mmap for reading.
    pub fn open() -> io::Result<Self> {
        let dir = global_tokensave_dir().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "cannot resolve home directory")
        })?;
        Self::open_at(&dir)
    }

    /// Open a monitor mmap at an explicit directory (for testing).
    pub fn open_at(dir: &Path) -> io::Result<Self> {
        let mmap_path = dir.join(MMAP_FILENAME);
        let file = OpenOptions::new().read(true).open(&mmap_path)?;
        // SAFETY: tokensave only ever grows this file to `FILE_SIZE` and never
        // truncates it, so the mapping stays backed. Writers in other
        // processes may update entries while it is mapped; every access is
        // bounds-checked against `mmap.len()` and copies bytes out, so a
        // concurrent write yields at most a torn entry.
        let mmap = unsafe { memmap2::Mmap::map(&file)? };
        Ok(Self {
            mmap,
            dir: dir.to_path_buf(),
        })
    }

    /// Current write index (number of entries ever written).
    pub fn write_idx(&self) -> u64 {
        if self.mmap.len() < HEADER_SIZE {
            return 0;
        }
        u64::from_le_bytes(
            self.mmap[OFF_WRITE_IDX..OFF_WRITE_IDX + U64_BYTES]
                .try_into()
                .unwrap_or([0; U64_BYTES]),
        )
    }

    /// Read the entry at the given ring-buffer slot (`0..256`).
    pub fn entry(&self, slot: usize) -> Option<MonitorEntry> {
        if slot >= RING_CAPACITY {
            return None;
        }
        let off = HEADER_SIZE + slot * ENTRY_SIZE;
        if self.mmap.len() < off + ENTRY_SIZE {
            return None;
        }

        let prefix = read_str(&self.mmap, off + EOFF_PREFIX);
        let project = read_str(&self.mmap, off + EOFF_PROJECT);
        let tool_name = read_str(&self.mmap, off + EOFF_TOOL);

        let delta = u64::from_le_bytes(
            self.mmap[off + EOFF_DELTA..off + EOFF_DELTA + U64_BYTES]
                .try_into()
                .unwrap_or([0; U64_BYTES]),
        );
        let before = u64::from_le_bytes(
            self.mmap[off + EOFF_BEFORE..off + EOFF_BEFORE + U64_BYTES]
                .try_into()
                .unwrap_or([0; U64_BYTES]),
        );
        let timestamp = u64::from_le_bytes(
            self.mmap[off + EOFF_TIMESTAMP..off + EOFF_TIMESTAMP + U64_BYTES]
                .try_into()
                .unwrap_or([0; U64_BYTES]),
        );

        Some(MonitorEntry {
            prefix,
            project,
            tool_name,
            delta,
            before,
            timestamp,
        })
    }

    /// The ring-buffer capacity.
    pub fn capacity(&self) -> usize {
        RING_CAPACITY
    }

    /// Re-read the mmap to pick up new writes.
    pub fn refresh(&mut self) -> io::Result<()> {
        let mmap_path = self.dir.join(MMAP_FILENAME);
        let file = OpenOptions::new().read(true).open(&mmap_path)?;
        // SAFETY: tokensave only ever grows this file to `FILE_SIZE` and never
        // truncates it, so the mapping stays backed. Writers in other
        // processes may update entries while it is mapped; every access is
        // bounds-checked against `mmap.len()` and copies bytes out, so a
        // concurrent write yields at most a torn entry.
        self.mmap = unsafe { memmap2::Mmap::map(&file)? };
        Ok(())
    }

    /// Collect existing positive-delta entries retained in the ring buffer up to
    /// `write_idx`, in chronological order, and return `(entries, write_idx)`.
    pub fn collect_initial_entries(&self) -> (Vec<MonitorEntry>, u64) {
        let current_idx = self.write_idx();
        let populated = current_idx.min(RING_CAPACITY as u64) as usize;
        let mut entries = Vec::with_capacity(populated);
        if populated > 0 {
            let start_slot = if current_idx > RING_CAPACITY as u64 {
                (current_idx as usize) % RING_CAPACITY
            } else {
                0
            };
            for offset in 0..populated {
                let slot = (start_slot + offset) % RING_CAPACITY;
                if let Some(entry) = self.entry(slot) {
                    if entry.delta > 0 {
                        entries.push(entry);
                    }
                }
            }
        }
        (entries, current_idx)
    }

    /// Collect retained entries written after `last_idx`, advancing `last_idx`
    /// and skipping slots already overwritten on a ring overrun.
    pub fn collect_new_entries(&self, last_idx: &mut u64) -> Vec<MonitorEntry> {
        let current_idx = self.write_idx();
        if current_idx <= *last_idx {
            return Vec::new();
        }
        let first_available = current_idx.saturating_sub(RING_CAPACITY as u64);
        let start = (*last_idx).max(first_available);
        let mut entries = Vec::with_capacity((current_idx - start) as usize);
        for index in start..current_idx {
            let slot = (index % RING_CAPACITY as u64) as usize;
            if let Some(entry) = self.entry(slot) {
                entries.push(entry);
            }
        }
        *last_idx = current_idx;
        entries
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn monitor_lock_survives_restart_and_reports_open_failures() {
        let dir = TempDir::new().unwrap();
        let first = acquire_monitor_lock(dir.path()).unwrap().unwrap();
        assert!(acquire_monitor_lock(dir.path()).unwrap().is_none());
        drop(first);
        assert!(dir.path().join(LOCK_FILENAME).is_file());
        assert!(acquire_monitor_lock(dir.path()).unwrap().is_some());
        assert_eq!(
            acquire_monitor_lock(&dir.path().join("missing"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn mmap_initialization_extends_without_overwriting_existing_data() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(MMAP_FILENAME);
        ensure_mmap_size(&open_mmap_file(&path).unwrap()).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), FILE_SIZE as u64);

        let existing = b"existing monitor data";
        fs::write(&path, existing).unwrap();
        ensure_mmap_size(&open_mmap_file(&path).unwrap()).unwrap();
        let full = fs::read(&path).unwrap();
        assert_eq!(full.len(), FILE_SIZE);
        assert!(full.starts_with(existing));

        ensure_mmap_size(&open_mmap_file(&path).unwrap()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), full);
    }

    #[test]
    fn reader_only_collects_retained_entries_after_overrun() {
        let dir = TempDir::new().unwrap();
        let total = RING_CAPACITY as u64 + 3;
        for index in 0..total {
            write_entry_inner(
                &dir.path().join(MMAP_FILENAME),
                "TS",
                "project",
                "tool",
                index,
                0,
            )
            .unwrap();
        }
        let reader = MmapReader::open_at(dir.path()).unwrap();
        let mut last = 0;
        let mut entries = reader.collect_new_entries(&mut last);
        assert_eq!(last, total);
        assert_eq!(
            entries.iter().map(|entry| entry.delta).collect::<Vec<_>>(),
            (3..total).collect::<Vec<_>>()
        );
        entries.extend(reader.collect_new_entries(&mut last));
        assert_eq!(entries.len(), RING_CAPACITY);
    }
}
