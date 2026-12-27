//! T068: recover orphaned RUNNING tasks after restart.
//!
//! When the dispatcher restarts, attempts recorded as RUNNING may have lost
//! their worker. Recovery uses **leases**: every RUNNING attempt holds a
//! lease (`lease_holder`, `lease_expires_ms`). A lease that has expired at
//! recovery time means no live worker owns the attempt anymore, so the
//! attempt is cancelled and the task is requeued as attempt N+1. A live lease
//! means hands off.
//!
//! # Durable state store
//!
//! [`FileDurableState`] is the concrete production store: an append-only
//! JSONL log, fsync'd per write, flock-serialized across processes with a
//! refresh-before-decide on every write (the same discipline as
//! [`crate::idem::DurableEffectLog`]). Recovery is written against the
//! [`DurableState`] trait only. The trait's CAS contract:
//! - `compare_and_swap(record, expected_version)` stores `record` **only if**
//!   the stored record's version equals `expected_version`.
//! - `record.version` must equal `expected_version + 1`.
//! - Returns `Ok(true)` on swap, `Ok(false)` on version mismatch (a racing
//!   recovery or the worker itself settled the attempt first).

use crate::progress::AttemptKey;
use fabric_types::{Result, TaskId, TaskState};
use serde::{Deserialize, Serialize};

/// Durable record of one attempt, persisted by [`FileDurableState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub task_id: TaskId,
    pub attempt: u32,
    pub state: TaskState,
    /// Worker (or recovery) holding the lease.
    pub lease_holder: String,
    /// Unix millis at which the lease expires.
    pub lease_expires_ms: u64,
    /// Monotonic version for compare-and-swap.
    pub version: u64,
}

impl AttemptRecord {
    pub fn key(&self) -> AttemptKey {
        // attempt >= 1 is an invariant of the record; validated at write time.
        AttemptKey {
            task_id: self.task_id.clone(),
            attempt: self.attempt,
        }
    }

    /// True when no live worker can own this attempt anymore.
    pub fn lease_expired(&self, now_ms: u64) -> bool {
        self.lease_expires_ms <= now_ms
    }
}

/// Minimal durable-state interface for attempt records.
pub trait DurableState {
    /// Fetch one attempt record, if present.
    fn get_attempt(&self, task_id: &TaskId, attempt: u32) -> Option<AttemptRecord>;
    /// Blind write of a record (used for brand-new attempts).
    fn put_attempt(&mut self, record: &AttemptRecord) -> Result<()>;
    /// Atomic compare-and-swap: store `record` only if the stored version
    /// equals `expected_version`. `record.version` must be `expected_version + 1`.
    fn compare_and_swap(&mut self, record: &AttemptRecord, expected_version: u64) -> Result<bool>;
    /// Every record currently in RUNNING state, for restart scans.
    fn running_attempts(&self) -> Vec<AttemptRecord>;
}

/// Concrete durable [`DurableState`]: append-only JSONL at `path`, one
/// full [`AttemptRecord`] per line, latest line per (task, attempt) wins.
///
/// Crash/corruption semantics mirror the effect log: a torn final line
/// (no trailing newline, unparseable) is truncated on open — it was never
/// fsync-acknowledged; a complete line that does not parse fails the open
/// closed. Every write takes an exclusive flock, refreshes from records
/// other processes appended, decides, appends and fsyncs — so
/// `compare_and_swap` is atomic across processes, not just in-process.
pub struct FileDurableState {
    path: std::path::PathBuf,
    file: std::fs::File,
    map: std::collections::HashMap<(TaskId, u32), AttemptRecord>,
    seen_len: u64,
}

fn state_err(what: &str, e: std::io::Error) -> fabric_types::FabricError {
    fabric_types::FabricError::TransportFailure(format!("attempt state {what}: {e}"))
}

impl FileDurableState {
    /// Open (creating parent dirs and the file), replay, truncate a torn
    /// tail. Corrupt complete records refuse the open.
    pub fn open(path: &std::path::Path) -> Result<Self> {
        use std::io::Read;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| state_err("create dir", e))?;
            }
        }
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| state_err("open", e))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| state_err("read", e))?;
        let mut map = std::collections::HashMap::new();
        let good_end = Self::replay_into(&bytes, &mut map)?;
        if good_end < bytes.len() {
            file.set_len(good_end as u64)
                .map_err(|e| state_err("truncate torn tail", e))?;
            file.sync_all()
                .map_err(|e| state_err("fsync truncate", e))?;
        }
        Ok(Self {
            path: path.to_path_buf(),
            file,
            map,
            seen_len: good_end as u64,
        })
    }

    /// Replay complete lines into `map`; returns bytes consumed. A torn
    /// final line stops replay (caller truncates); any other unparseable
    /// line is corruption and fails closed.
    fn replay_into(
        bytes: &[u8],
        map: &mut std::collections::HashMap<(TaskId, u32), AttemptRecord>,
    ) -> Result<usize> {
        let mut offset = 0usize;
        let mut good_end = 0usize;
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            offset += line.len();
            let text =
                std::str::from_utf8(line).map_err(|_| fabric_types::FabricError::InvalidInput {
                    field: "attempt_state",
                    reason: "non-UTF8 attempt record".to_string(),
                })?;
            let text = text.trim_end_matches(['\n', '\r']);
            if text.is_empty() {
                good_end = offset;
                continue;
            }
            match serde_json::from_str::<AttemptRecord>(text) {
                Ok(rec) => {
                    if rec.attempt == 0 {
                        return Err(fabric_types::FabricError::InvalidInput {
                            field: "attempt_state",
                            reason: "attempt numbers start at 1".to_string(),
                        });
                    }
                    map.insert((rec.task_id.clone(), rec.attempt), rec);
                    good_end = offset;
                }
                Err(_) if offset >= bytes.len() && !line.ends_with(b"\n") => break,
                Err(e) => {
                    return Err(fabric_types::FabricError::InvalidInput {
                        field: "attempt_state",
                        reason: format!("unparseable attempt record: {e}"),
                    })
                }
            }
        }
        Ok(good_end)
    }

    /// Refresh from records appended by other writers since our watermark.
    /// Caller holds the flock. A trailing partial line is left unconsumed.
    fn refresh(&mut self) -> Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        let len = self
            .file
            .metadata()
            .map_err(|e| state_err("stat", e))?
            .len();
        if len < self.seen_len {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "attempt_state",
                reason: format!(
                    "attempt state {} shrank below watermark ({} < {})",
                    self.path.display(),
                    len,
                    self.seen_len
                ),
            });
        }
        if len == self.seen_len {
            return Ok(());
        }
        self.file
            .seek(SeekFrom::Start(self.seen_len))
            .map_err(|e| state_err("seek", e))?;
        let mut bytes = Vec::new();
        self.file
            .read_to_end(&mut bytes)
            .map_err(|e| state_err("refresh read", e))?;
        // Only complete lines are consumable under the lock; a partial
        // tail belongs to a writer that crashed mid-append and is
        // truncated by the next open, never half-applied here.
        let consumed = Self::replay_into(&bytes, &mut self.map)?;
        self.seen_len += consumed as u64;
        Ok(())
    }

    fn append_record(&mut self, record: &AttemptRecord) -> Result<()> {
        use std::io::Write;
        let mut line =
            serde_json::to_vec(record).map_err(|e| fabric_types::FabricError::InvalidInput {
                field: "attempt_state",
                reason: format!("serialize attempt record: {e}"),
            })?;
        line.push(b'\n');
        self.file
            .write_all(&line)
            .map_err(|e| state_err("append", e))?;
        self.file.sync_all().map_err(|e| state_err("fsync", e))?;
        self.seen_len += line.len() as u64;
        self.map
            .insert((record.task_id.clone(), record.attempt), record.clone());
        Ok(())
    }

    fn write_section<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        use fs2::FileExt;
        self.file
            .lock_exclusive()
            .map_err(|e| state_err("lock", e))?;
        let r = self.refresh().and_then(|()| f(self));
        let _ = self.file.unlock();
        r
    }
}

impl DurableState for FileDurableState {
    fn get_attempt(&self, task_id: &TaskId, attempt: u32) -> Option<AttemptRecord> {
        self.map.get(&(task_id.clone(), attempt)).cloned()
    }

    fn put_attempt(&mut self, record: &AttemptRecord) -> Result<()> {
        if record.attempt == 0 {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "attempt",
                reason: "attempt numbers start at 1".to_string(),
            });
        }
        let record = record.clone();
        self.write_section(|me| me.append_record(&record))
    }

    fn compare_and_swap(&mut self, record: &AttemptRecord, expected_version: u64) -> Result<bool> {
        let record = record.clone();
        self.write_section(|me| {
            // Decide against refreshed state: a racing process's write is
            // visible here, so exactly one CAS wins.
            let key = (record.task_id.clone(), record.attempt);
            match me.map.get(&key) {
                Some(cur)
                    if cur.version == expected_version
                        && record.version == expected_version.checked_add(1).unwrap_or(0) =>
                {
                    me.append_record(&record)?;
                    Ok(true)
                }
                _ => Ok(false),
            }
        })
    }

    fn running_attempts(&self) -> Vec<AttemptRecord> {
        let mut out: Vec<AttemptRecord> = self
            .map
            .values()
            .filter(|r| r.state == TaskState::Running)
            .cloned()
            .collect();
        out.sort_by(|a, b| (a.task_id.as_str(), a.attempt).cmp(&(b.task_id.as_str(), b.attempt)));
        out
    }
}

/// What recovery decided for one RUNNING record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryAction {
    /// Lease expired: old attempt cancelled, task requeued as `to_attempt`.
    Requeued {
        task_id: TaskId,
        from_attempt: u32,
        to_attempt: u32,
    },
    /// Lease still valid: left alone.
    LeaseLive { task_id: TaskId, attempt: u32 },
    /// Record was settled by a racing worker/recovery between scan and CAS.
    AlreadySettled { task_id: TaskId, attempt: u32 },
}

/// Scan RUNNING attempts after restart and recover orphans.
///
/// For each RUNNING record with an expired lease:
/// 1. CAS the record RUNNING -> Cancelled (version+1, holder "recovery").
///    Cancellation here means "this attempt will never produce a verdict",
///    which is exactly what an expired lease guarantees.
/// 2. Write a fresh record for attempt N+1 in Ready state with no lease
///    (`lease_holder` empty, `lease_expires_ms` 0); dispatch will lease it.
///
/// If the CAS loses a race, the attempt settled without us: `AlreadySettled`.
pub fn recover_orphans(store: &mut dyn DurableState, now_ms: u64) -> Result<Vec<RecoveryAction>> {
    let mut actions = Vec::new();
    for record in store.running_attempts() {
        // Defensive: a store returning a non-RUNNING record must not have it
        // cancelled/requeued by recovery.
        if record.state != TaskState::Running {
            continue;
        }
        if !record.lease_expired(now_ms) {
            actions.push(RecoveryAction::LeaseLive {
                task_id: record.task_id.clone(),
                attempt: record.attempt,
            });
            continue;
        }
        // Checked arithmetic: a hostile/corrupt record at u64::MAX/u32::MAX
        // must fail closed (AlreadySettled), never panic or wrap.
        let (Some(next_version), Some(next_attempt)) =
            (record.version.checked_add(1), record.attempt.checked_add(1))
        else {
            actions.push(RecoveryAction::AlreadySettled {
                task_id: record.task_id.clone(),
                attempt: record.attempt,
            });
            continue;
        };
        // Never blind-overwrite an existing attempt N+1 (duplicate/racing
        // recovery): if it already exists, this attempt is settled.
        if store.get_attempt(&record.task_id, next_attempt).is_some() {
            actions.push(RecoveryAction::AlreadySettled {
                task_id: record.task_id.clone(),
                attempt: record.attempt,
            });
            continue;
        }
        let cancelled = AttemptRecord {
            state: TaskState::Cancelled,
            lease_holder: "recovery".to_string(),
            version: next_version,
            ..record.clone()
        };
        if !store.compare_and_swap(&cancelled, record.version)? {
            actions.push(RecoveryAction::AlreadySettled {
                task_id: record.task_id.clone(),
                attempt: record.attempt,
            });
            continue;
        }
        let next = AttemptRecord {
            task_id: record.task_id.clone(),
            attempt: next_attempt,
            state: TaskState::Ready,
            lease_holder: String::new(),
            lease_expires_ms: 0,
            version: 0,
        };
        store.put_attempt(&next)?;
        actions.push(RecoveryAction::Requeued {
            task_id: record.task_id.clone(),
            from_attempt: record.attempt,
            to_attempt: next.attempt,
        });
    }
    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// In-memory DurableState for unit tests of recovery logic only;
    /// production uses [`FileDurableState`] (tested below).
    #[derive(Default)]
    struct MemStore {
        map: HashMap<(TaskId, u32), AttemptRecord>,
    }

    impl DurableState for MemStore {
        fn get_attempt(&self, task_id: &TaskId, attempt: u32) -> Option<AttemptRecord> {
            self.map.get(&(task_id.clone(), attempt)).cloned()
        }
        fn put_attempt(&mut self, record: &AttemptRecord) -> Result<()> {
            self.map
                .insert((record.task_id.clone(), record.attempt), record.clone());
            Ok(())
        }
        fn compare_and_swap(
            &mut self,
            record: &AttemptRecord,
            expected_version: u64,
        ) -> Result<bool> {
            let key = (record.task_id.clone(), record.attempt);
            match self.map.get(&key) {
                Some(cur)
                    if cur.version == expected_version
                        && record.version == expected_version + 1 =>
                {
                    self.map.insert(key, record.clone());
                    Ok(true)
                }
                _ => Ok(false),
            }
        }
        fn running_attempts(&self) -> Vec<AttemptRecord> {
            self.map
                .values()
                .filter(|r| r.state == TaskState::Running)
                .cloned()
                .collect()
        }
    }

    fn running(id: &str, attempt: u32, lease_expires_ms: u64) -> AttemptRecord {
        AttemptRecord {
            task_id: TaskId::new(id).unwrap(),
            attempt,
            state: TaskState::Running,
            lease_holder: "worker-7".to_string(),
            lease_expires_ms,
            version: 3,
        }
    }

    #[test]
    fn expired_lease_is_requeued_as_next_attempt() {
        let mut s = MemStore::default();
        s.put_attempt(&running("T001", 1, 100)).unwrap();
        let actions = recover_orphans(&mut s, 10_000).unwrap();
        assert_eq!(
            actions,
            vec![RecoveryAction::Requeued {
                task_id: TaskId::new("T001").unwrap(),
                from_attempt: 1,
                to_attempt: 2,
            }]
        );
        let old = s.get_attempt(&TaskId::new("T001").unwrap(), 1).unwrap();
        assert_eq!(old.state, TaskState::Cancelled);
        assert_eq!(old.version, 4);
        let next = s.get_attempt(&TaskId::new("T001").unwrap(), 2).unwrap();
        assert_eq!(next.state, TaskState::Ready);
        assert_eq!(next.attempt, 2);
    }

    #[test]
    fn live_lease_is_left_alone() {
        let mut s = MemStore::default();
        s.put_attempt(&running("T002", 1, 99_999)).unwrap();
        let actions = recover_orphans(&mut s, 10_000).unwrap();
        assert_eq!(
            actions,
            vec![RecoveryAction::LeaseLive {
                task_id: TaskId::new("T002").unwrap(),
                attempt: 1,
            }]
        );
        let r = s.get_attempt(&TaskId::new("T002").unwrap(), 1).unwrap();
        assert_eq!(r.state, TaskState::Running);
        assert_eq!(r.version, 3); // untouched
    }

    #[test]
    fn cas_race_yields_already_settled() {
        struct RacingStore(MemStore);
        impl DurableState for RacingStore {
            fn get_attempt(&self, t: &TaskId, a: u32) -> Option<AttemptRecord> {
                self.0.get_attempt(t, a)
            }
            fn put_attempt(&mut self, r: &AttemptRecord) -> Result<()> {
                self.0.put_attempt(r)
            }
            fn compare_and_swap(&mut self, _: &AttemptRecord, _: u64) -> Result<bool> {
                Ok(false) // someone else won the race
            }
            fn running_attempts(&self) -> Vec<AttemptRecord> {
                self.0.running_attempts()
            }
        }
        let mut s = RacingStore(MemStore::default());
        s.put_attempt(&running("T003", 1, 100)).unwrap();
        let actions = recover_orphans(&mut s, 10_000).unwrap();
        assert_eq!(
            actions,
            vec![RecoveryAction::AlreadySettled {
                task_id: TaskId::new("T003").unwrap(),
                attempt: 1,
            }]
        );
        // No phantom requeue was written.
        assert!(s.get_attempt(&TaskId::new("T003").unwrap(), 2).is_none());
    }

    #[test]
    fn empty_store_recovers_nothing() {
        let mut s = MemStore::default();
        assert_eq!(recover_orphans(&mut s, 10_000).unwrap(), vec![]);
    }

    #[test]
    fn overflow_and_existing_next_attempt_fail_closed() {
        // version at u64::MAX: no panic/wrap, no requeue.
        let mut s = MemStore::default();
        let mut r = running("T005", 1, 100);
        r.version = u64::MAX;
        s.put_attempt(&r).unwrap();
        let actions = recover_orphans(&mut s, 10_000).unwrap();
        assert!(matches!(actions[0], RecoveryAction::AlreadySettled { .. }));
        assert!(s.get_attempt(&TaskId::new("T005").unwrap(), 2).is_none());
        // Existing attempt N+1 is never overwritten.
        let mut s = MemStore::default();
        s.put_attempt(&running("T006", 1, 100)).unwrap();
        let mut existing = running("T006", 2, 99_999);
        existing.state = TaskState::Ready;
        existing.lease_holder = "keep-me".to_string();
        s.put_attempt(&existing).unwrap();
        let actions = recover_orphans(&mut s, 10_000).unwrap();
        assert!(matches!(actions[0], RecoveryAction::AlreadySettled { .. }));
        let kept = s.get_attempt(&TaskId::new("T006").unwrap(), 2).unwrap();
        assert_eq!(kept.lease_holder, "keep-me");
        // Non-RUNNING records returned by a buggy store are left alone.
        let s = MemStore::default();
        let mut done = running("T007", 1, 100);
        done.state = TaskState::Cancelled;
        // MemStore::running_attempts filters, so wrap it:
        struct Buggy(MemStore);
        impl DurableState for Buggy {
            fn get_attempt(&self, t: &TaskId, a: u32) -> Option<AttemptRecord> {
                self.0.get_attempt(t, a)
            }
            fn put_attempt(&mut self, r: &AttemptRecord) -> Result<()> {
                self.0.put_attempt(r)
            }
            fn compare_and_swap(&mut self, r: &AttemptRecord, v: u64) -> Result<bool> {
                self.0.compare_and_swap(r, v)
            }
            fn running_attempts(&self) -> Vec<AttemptRecord> {
                self.0.map.values().cloned().collect()
            }
        }
        let mut s = Buggy(s);
        s.put_attempt(&done).unwrap();
        assert_eq!(recover_orphans(&mut s, 10_000).unwrap(), vec![]);
    }

    #[test]
    fn lease_boundary_is_expired() {
        let r = running("T004", 1, 10_000);
        assert!(r.lease_expired(10_000));
        assert!(!r.lease_expired(9_999));
    }
    fn tmp_state(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "fabric-attempt-state-{tag}-{}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn file_store_survives_reopen_and_recovers_orphans() {
        let path = tmp_state("reopen");
        {
            let mut s = FileDurableState::open(&path).unwrap();
            s.put_attempt(&running("T100", 1, 100)).unwrap(); // expired lease
            s.put_attempt(&running("T101", 1, 99_999)).unwrap(); // live lease
        }
        // Simulated restart: fresh handle, recovery over durable state.
        let mut s = FileDurableState::open(&path).unwrap();
        let actions = recover_orphans(&mut s, 10_000).unwrap();
        assert_eq!(actions.len(), 2);
        assert!(actions
            .iter()
            .any(|a| matches!(a, RecoveryAction::Requeued { to_attempt: 2, .. })));
        assert!(actions
            .iter()
            .any(|a| matches!(a, RecoveryAction::LeaseLive { .. })));
        drop(s);
        let s = FileDurableState::open(&path).unwrap();
        assert_eq!(
            s.get_attempt(&TaskId::new("T100").unwrap(), 1)
                .unwrap()
                .state,
            TaskState::Cancelled
        );
        assert_eq!(
            s.get_attempt(&TaskId::new("T100").unwrap(), 2)
                .unwrap()
                .state,
            TaskState::Ready
        );
        assert_eq!(s.running_attempts().len(), 1); // only T101
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn file_store_cas_is_atomic_across_handles() {
        let path = tmp_state("cas");
        let mut a = FileDurableState::open(&path).unwrap();
        a.put_attempt(&running("T102", 1, 100)).unwrap(); // version 3
        let mut b = FileDurableState::open(&path).unwrap();
        let mut next = running("T102", 1, 100);
        next.state = TaskState::Cancelled;
        next.version = 4;
        assert!(a.compare_and_swap(&next, 3).unwrap(), "first CAS wins");
        // B's in-memory view is stale; refresh-before-decide must refuse.
        assert!(!b.compare_and_swap(&next, 3).unwrap(), "racing CAS loses");
        // Wrong version arithmetic never swaps.
        let mut bad = next.clone();
        bad.version = 99;
        assert!(!b.compare_and_swap(&bad, 4).unwrap());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn file_store_torn_tail_truncated_corrupt_complete_line_refused() {
        let path = tmp_state("torn");
        {
            let mut s = FileDurableState::open(&path).unwrap();
            s.put_attempt(&running("T103", 1, 100)).unwrap();
        }
        // Crash mid-append: partial line, no newline.
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"task_id\":\"T104\"")
            .unwrap();
        let s = FileDurableState::open(&path).unwrap();
        assert!(s.get_attempt(&TaskId::new("T103").unwrap(), 1).is_some());
        assert!(s.get_attempt(&TaskId::new("T104").unwrap(), 1).is_none());
        drop(s);
        // Complete but corrupt line: fail closed, never silently skip.
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"not json\n")
            .unwrap();
        assert!(FileDurableState::open(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
