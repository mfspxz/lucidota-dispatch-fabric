//! T069: idempotency keys and effect receipts.
//!
//! # Inference delivery semantics
//!
//! "Exactly once" is a property of the *effect*, not of the network. This
//! module gives each external side effect an idempotency key and records an
//! effect receipt, so retries and hedged duplicates collapse to a single
//! accepted effect. The guarantees differ per effect kind — they are stated
//! here, not assumed:
//!
//! | Effect kind     | Delivery        | Dedup mechanism                                             |
//! |-----------------|-----------------|-------------------------------------------------------------|
//! | `InferenceCall` | at-least-once   | Key checked before dispatch; only the first receipt's       |
//! |                 |                 | result is accepted. Retries and hedge legs (T065) may      |
//! |                 |                 | execute the model twice — the *effect* is still single.     |
//! | `ArtifactWrite` | at-most-once    | Content-addressed: same digest + same key is a no-op       |
//! |                 |                 | success. A different digest under the same key is a        |
//! |                 |                 | conflict and is rejected, never overwritten.                |
//! | `ExternalPost`  | at-most-once*   | GUARDED path: `reserve` (durable, fsync'd via
//! |                 | (guarded)       | [`DurableEffectLog`]) BEFORE send; `confirm` after.
//! |                 |                 | A crash between send and confirm leaves UNKNOWN,
//! |                 |                 | never a silent gap: restart reconciles, it does
//! |                 |                 | NOT re-send. *The UNGUARDED check -> record path
//! |                 |                 | still carries the old caveat: a crash between
//! |                 |                 | send and record can duplicate, and receivers
//! |                 |                 | MUST dedupe on the idempotency key, which is
//! |                 |                 | always included in the payload.                     |
//! | `LedgerAppend`  | at-least-once   | Receipts carry the key; replays dedupe on read. The       |
//! |                 | delivery,       | ledger itself stays append-only — duplicates are filtered  |
//! |                 | exactly-once    | at query time, never deleted.                               |
//! |                 | effect          |                                                             |
//!
//! Rules that follow from the table:
//! - A retry or hedge leg MUST reuse the attempt's key for the same effect;
//!   a new key means a new effect.
//! - `record` is called only after the effect actually happened. Recording
//!   before performing is forgery and is not possible through this API's
//!   intended flow (`check` -> perform -> `record`).
//! - Keys are derived deterministically (see [`IdempotencyLog::derive_key`])
//!   so a restarted dispatcher derives the same key for the same effect.
//!
//! # Generation fencing (publication cluster, external review P0 #2)
//!
//! A caller holding a work lease carries its attempt number as a
//! *generation*. [`IdempotencyLog::reserve_fenced`] /
//! [`IdempotencyLog::confirm_fenced`] (and the durable mirrors on
//! [`DurableEffectLog`]) record the generation with each write; the log
//! keeps, per key, the highest generation that has written (the fence)
//! and the generation holding the live reservation. A write presented
//! with a generation BELOW the fence is rejected as stale — the
//! DESTINATION refuses it, atomically with the write, so a worker whose
//! lease was taken over cannot land its effect even if it passes every
//! check on its own side. A fenced reserve with a generation ABOVE the
//! live reservation's supersedes it: the takeover becomes visible at the
//! destination without re-performing the effect (the reservation stays
//! UNKNOWN; only its owner generation advances). Unfenced writes
//! (generation absent) keep the pre-fencing semantics and never move a
//! fence.

use fabric_types::{Result, TaskId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

/// Opaque idempotency key. Non-empty, `[A-Za-z0-9-_.:]`, max 256 chars.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    pub fn new(s: impl Into<String>) -> Result<Self> {
        let s = s.into();
        if s.is_empty() || s.len() > 256 {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "idempotency_key",
                reason: "length must be 1..=256".to_string(),
            });
        }
        if !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')) {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "idempotency_key",
                reason: "charset is [A-Za-z0-9-_.:]".to_string(),
            });
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The kind of external side effect being guarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EffectKind {
    InferenceCall,
    ArtifactWrite,
    ExternalPost,
    LedgerAppend,
}

impl EffectKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::InferenceCall => "INFERENCE_CALL",
            Self::ArtifactWrite => "ARTIFACT_WRITE",
            Self::ExternalPost => "EXTERNAL_POST",
            Self::LedgerAppend => "LEDGER_APPEND",
        }
    }
}

/// Proof that an effect was performed exactly once under its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectReceipt {
    pub key: IdempotencyKey,
    pub effect: EffectKind,
    pub task_id: TaskId,
    pub attempt: u32,
    /// Unix millis when the effect completed.
    pub performed_ms: u64,
    /// sha256 of the effect's result bytes.
    pub result_digest: String,
}

impl EffectReceipt {
    pub fn new(
        key: IdempotencyKey,
        effect: EffectKind,
        task_id: TaskId,
        attempt: u32,
        performed_ms: u64,
        result_digest: impl Into<String>,
    ) -> Result<Self> {
        if attempt == 0 {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "attempt",
                reason: "attempt numbers start at 1".to_string(),
            });
        }
        let result_digest = result_digest.into();
        if result_digest.is_empty() {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "result_digest",
                reason: "must be non-empty".to_string(),
            });
        }
        Ok(Self {
            key,
            effect,
            task_id,
            attempt,
            performed_ms,
            result_digest,
        })
    }
}

/// Outcome of consulting the idempotency log before acting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotentOutcome {
    /// Effect already performed: do NOT perform it again. The receipt is the
    /// authoritative result — reuse it.
    AlreadyPerformed(EffectReceipt),
    /// First time this key is seen: perform the effect, then `record`.
    FirstTime,
    /// Intent for this key was reserved durably (see [`IdempotencyLog::reserve`])
    /// but its outcome is UNKNOWN: the effect may or may not have happened
    /// (e.g. the process crashed between send and confirm). This is NEITHER
    /// `FirstTime` NOR `AlreadyPerformed`: the caller MUST reconcile
    /// (see [`IdempotencyLog::confirm`]) and MUST NOT blindly perform the
    /// effect again. Treating UNKNOWN as `FirstTime` is exactly the
    /// duplicate-send bug this module exists to prevent.
    ReservedUnknown { reserved_ms: u64 },
}

/// Durable state of one guarded effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EffectState {
    /// Intent reserved, outcome unknown. Reserved BEFORE the outbound
    /// effect is attempted, so a crash after the send still leaves a
    /// durable UNKNOWN instead of a silent gap.
    Unknown { reserved_ms: u64 },
    /// Effect confirmed performed, with its receipt.
    Proven(EffectReceipt),
}

/// Generation-fencing state for one key (publication cluster P0 #2).
/// `fence` is the highest generation that has WRITTEN (reserved or
/// confirmed) under the key; `reserved_gen` is the generation holding
/// the live reservation. Invariant: `reserved_gen <= fence` whenever
/// both are set — every reservation write advances the fence to at
/// least its own generation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct GenerationState {
    reserved_gen: Option<u32>,
    fence: Option<u32>,
}

/// In-memory idempotency log. The durable version is [`DurableEffectLog`]
/// below (same protocol, fsync'd append-only JSONL); this type owns the
/// key-derivation and check/record/reserve/confirm protocol.
#[derive(Debug, Default)]
pub struct IdempotencyLog {
    entries: HashMap<IdempotencyKey, EffectState>,
    generations: HashMap<IdempotencyKey, GenerationState>,
}

impl IdempotencyLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Derive the canonical key for an effect: envelope digest + effect kind
    /// + attempt. Deterministic across restarts by construction.
    ///
    /// Fails if the envelope digest contains characters outside the key
    /// charset — callers must pass the real envelope digest, not free text.
    pub fn derive_key(
        envelope_digest: &str,
        effect: EffectKind,
        attempt: u32,
    ) -> Result<IdempotencyKey> {
        IdempotencyKey::new(format!("idem:{}:{}:{attempt}", effect.name(), envelope_digest))
    }

    /// Check whether the effect was already performed.
    ///
    /// UNKNOWN keys report [`IdempotentOutcome::ReservedUnknown`], never
    /// `FirstTime`: a caller that retries on `FirstTime` must not be
    /// handed an uncertain effect.
    pub fn check(&self, key: &IdempotencyKey) -> IdempotentOutcome {
        match self.entries.get(key) {
            Some(EffectState::Proven(r)) => IdempotentOutcome::AlreadyPerformed(r.clone()),
            Some(EffectState::Unknown { reserved_ms }) => {
                IdempotentOutcome::ReservedUnknown {
                    reserved_ms: *reserved_ms,
                }
            }
            None => IdempotentOutcome::FirstTime,
        }
    }

    /// Reserve intent for an effect BEFORE attempting it. This is the
    /// guarded path for effects whose outcome can become uncertain
    /// (`ExternalPost` especially; see the module table):
    ///
    /// ```text
    /// reserve(key) -> FirstTime  ... perform the effect ...
    /// confirm(key, receipt)     ... outcome now PROVEN
    /// // crash anywhere between reserve and confirm:
    /// check(key) == ReservedUnknown -> RECONCILE, never re-perform blindly
    /// ```
    ///
    /// Re-reserving an UNKNOWN key is an idempotent no-op returning
    /// `ReservedUnknown` (the original reservation stands); reserving a
    /// PROVEN key returns `AlreadyPerformed`. Reservation never overwrites.
    pub fn reserve(
        &mut self,
        key: IdempotencyKey,
        reserved_ms: u64,
    ) -> Result<IdempotentOutcome> {
        match self.entries.get(&key) {
            None => {
                self.entries
                    .insert(key, EffectState::Unknown { reserved_ms });
                Ok(IdempotentOutcome::FirstTime)
            }
            Some(EffectState::Unknown { reserved_ms }) => Ok(
                IdempotentOutcome::ReservedUnknown {
                    reserved_ms: *reserved_ms,
                },
            ),
            Some(EffectState::Proven(r)) => {
                Ok(IdempotentOutcome::AlreadyPerformed(r.clone()))
            }
        }
    }

    /// Reconcile an UNKNOWN effect after a crash (or after any uncertain
    /// completion): transition UNKNOWN -> PROVEN with the provider's
    /// receipt. This is the ONLY way an UNKNOWN effect leaves UNKNOWN,
    /// and it requires evidence (the receipt digest), not a re-execution.
    ///
    /// Errors: unreserved key (reserve first — confirming an effect that
    /// was never reserved is forgery-shaped and refused); a different
    /// digest under an already-PROVEN key (conflict, first write wins).
    /// Same digest under a PROVEN key is an idempotent no-op.
    pub fn confirm(&mut self, receipt: EffectReceipt) -> Result<()> {
        match self.entries.get(&receipt.key) {
            None => Err(fabric_types::FabricError::InvalidInput {
                field: "idempotency_key",
                reason: "cannot confirm an effect that was never reserved".to_string(),
            }),
            Some(EffectState::Unknown { .. }) => {
                self.entries
                    .insert(receipt.key.clone(), EffectState::Proven(receipt));
                Ok(())
            }
            Some(EffectState::Proven(existing)) => {
                if existing.result_digest != receipt.result_digest {
                    return Err(fabric_types::FabricError::Conflict(format!(
                        "idempotency key {} already recorded with a different result digest",
                        receipt.key
                    )));
                }
                Ok(())
            }
        }
    }

    /// Record a performed effect. A *different* result digest under an
    /// existing key is a conflict: the first write wins and the conflict is
    /// reported rather than silently overwritten. Recording over an
    /// UNKNOWN reservation is the same transition as [`Self::confirm`].
    pub fn record(&mut self, receipt: EffectReceipt) -> Result<()> {
        if let Some(existing) = self.entries.get(&receipt.key) {
            match existing {
                EffectState::Proven(prev) if prev.result_digest != receipt.result_digest => {
                    return Err(fabric_types::FabricError::Conflict(format!(
                        "idempotency key {} already recorded with a different result digest",
                        receipt.key
                    )));
                }
                EffectState::Proven(_) => return Ok(()), // same digest: no-op
                EffectState::Unknown { .. } => {}        // fall through: prove it
            }
        }
        self.entries
            .insert(receipt.key.clone(), EffectState::Proven(receipt));
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    // -- Generation fencing (publication cluster P0 #2) ----------------

    /// The generation holding the live reservation for `key`, if any
    /// fenced reservation exists. A legacy (unfenced) reservation
    /// reports `None` and is treated as generation 0 by the fenced
    /// paths: any fenced generation (>= 1) supersedes it.
    pub fn reservation_generation(&self, key: &IdempotencyKey) -> Option<u32> {
        self.generations.get(key).and_then(|g| g.reserved_gen)
    }

    /// The highest generation that has written under `key` — the
    /// destination-side fence. Writes presented below it are stale.
    pub fn fence_generation(&self, key: &IdempotencyKey) -> Option<u32> {
        self.generations.get(key).and_then(|g| g.fence)
    }

    fn note_write(&mut self, key: &IdempotencyKey, generation: u32, reservation: bool) {
        let g = self.generations.entry(key.clone()).or_default();
        g.fence = Some(g.fence.map_or(generation, |f| f.max(generation)));
        if reservation {
            g.reserved_gen = Some(generation);
        }
    }

    fn stale_error(&self, key: &IdempotencyKey, generation: u32) -> fabric_types::FabricError {
        fabric_types::FabricError::Conflict(format!(
            "stale generation {generation} for idempotency key {key}: destination fence is at \
             generation {} — a newer lease generation owns this effect; the obsolete \
             generation's write is refused",
            self.fence_generation(key).unwrap_or(0)
        ))
    }

    /// Fenced reserve: like [`Self::reserve`], but the reservation is
    /// owned by `generation` (a work-lease attempt number).
    ///
    /// - generation BELOW the fence or below the live reservation's
    ///   generation: rejected as stale (the destination refuses the
    ///   obsolete holder before it can act).
    /// - generation ABOVE the live reservation's generation: SUPERSEDES
    ///   — the reservation stays UNKNOWN (the effect is never
    ///   re-armed), but its owner generation advances and the fence
    ///   moves up, so the superseded holder's later confirm is refused.
    ///   Returns `FirstTime` in the sense "this generation now owns the
    ///   reservation"; callers that supersede an UNKNOWN reservation
    ///   must still treat the EFFECT as unknown (see
    ///   [`Self::check`]) — supersession transfers the fence, it does
    ///   not prove or re-perform anything.
    /// - generation EQUAL to the live reservation's: idempotent
    ///   `ReservedUnknown`, no state change.
    pub fn reserve_fenced(
        &mut self,
        key: IdempotencyKey,
        reserved_ms: u64,
        generation: u32,
    ) -> Result<IdempotentOutcome> {
        if generation == 0 {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "generation",
                reason: "generations start at 1".to_string(),
            });
        }
        if let Some(f) = self.fence_generation(&key) {
            if generation < f {
                return Err(self.stale_error(&key, generation));
            }
        }
        match self.entries.get(&key) {
            Some(EffectState::Proven(r)) => Ok(IdempotentOutcome::AlreadyPerformed(r.clone())),
            Some(EffectState::Unknown { reserved_ms: orig }) => {
                let orig = *orig;
                let holder = self.reservation_generation(&key).unwrap_or(0);
                if generation < holder {
                    Err(self.stale_error(&key, generation))
                } else if generation == holder && self.reservation_generation(&key).is_some() {
                    Ok(IdempotentOutcome::ReservedUnknown { reserved_ms: orig })
                } else {
                    // Supersede (or first fenced claim on a legacy
                    // reservation): advance the owner generation and
                    // the fence; the reservation's original timestamp
                    // stands — the effect's age is evidence, and the
                    // takeover does not make it younger.
                    self.note_write(&key, generation, true);
                    Ok(IdempotentOutcome::FirstTime)
                }
            }
            None => {
                self.entries
                    .insert(key.clone(), EffectState::Unknown { reserved_ms });
                self.note_write(&key, generation, true);
                Ok(IdempotentOutcome::FirstTime)
            }
        }
    }

    /// Fenced confirm: like [`Self::confirm`], but the write is
    /// presented by `generation`. A generation below the destination
    /// fence is rejected as stale EVEN IF the receipt would otherwise
    /// be acceptable (including a same-digest receipt under a PROVEN
    /// key): the obsolete holder's write does not land. This is the
    /// recipient-side rejection the publication protocol requires —
    /// the destination, not the sender, refuses.
    pub fn confirm_fenced(&mut self, receipt: EffectReceipt, generation: u32) -> Result<()> {
        if generation == 0 {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "generation",
                reason: "generations start at 1".to_string(),
            });
        }
        if let Some(f) = self.fence_generation(&receipt.key) {
            if generation < f {
                return Err(self.stale_error(&receipt.key, generation));
            }
        }
        let key = receipt.key.clone();
        self.confirm(receipt)?;
        self.note_write(&key, generation, false);
        Ok(())
    }

    /// Replay one durable Reserve record's generation bookkeeping
    /// (used by [`DurableEffectLog::open`]). Mirrors
    /// [`Self::reserve_fenced`]'s supersession ordering without
    /// outcome semantics: a later record with a higher generation
    /// advances the reservation owner; the original `reserved_ms`
    /// stands (first reservation wins the timestamp).
    fn apply_reserve_generation(&mut self, key: &IdempotencyKey, generation: Option<u32>) {
        if let Some(g) = generation {
            let holder = self.reservation_generation(key).unwrap_or(0);
            if g >= holder {
                self.note_write(key, g, true);
            } else if self.fence_generation(key).is_none() {
                self.note_write(key, g, false);
            }
        }
    }

    /// Replay one durable Confirm record's generation bookkeeping.
    fn apply_confirm_generation(&mut self, key: &IdempotencyKey, generation: Option<u32>) {
        if let Some(g) = generation {
            self.note_write(key, g, false);
        }
    }
}

/// One record of the durable effect-state file. JSONL, one record per
/// line, appended and fsync'd BEFORE the corresponding in-memory
/// transition is reported as done — so a returned reservation is durable
/// against process crash (machine-crash safety is modulo the OS/storage
/// stack honoring fsync, same bound as the host receipt log).
///
/// This file is the SOLE effect-state truth for a deployment: the host
/// receipt chain (ORL1) remains the sole receipt truth, and the two are
/// correlated by idempotency key, never duplicated. The host-side reader
/// of this same schema lives in `organelle-host::receipt_log`
/// (`EffectStateLog`); both sides replay the same file, they are not two
/// independent stores.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum EffectRecord {
    Reserve {
        key: IdempotencyKey,
        effect: EffectKind,
        task_id: TaskId,
        attempt: u32,
        reserved_ms: u64,
        /// Lease generation owning this reservation write (publication
        /// cluster P0 #2). Absent on pre-fencing records and on
        /// unfenced writes; omitted from serialization when absent so
        /// legacy files stay byte-shaped as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u32>,
    },
    Confirm {
        key: IdempotencyKey,
        receipt: EffectReceipt,
        /// Provider-side id for this effect, when the provider supplies
        /// one (correlation/audit metadata; the conflict decision stays
        /// digest-based, matching [`IdempotencyLog::confirm`]).
        provider_id: Option<String>,
        /// Lease generation presenting this confirmation, when fenced.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u32>,
    },
}

/// File-backed [`IdempotencyLog`]: every `reserve`/`confirm` is appended
/// to an fsync'd JSONL file before it takes effect in memory.
///
/// Crash semantics (mirroring the host receipt log's torn-tail rule):
/// - A torn FINAL line (crash mid-append) is truncated on reopen: only
///   fully-written records count. Under the guarded protocol this is
///   safe — a torn reservation means the send must not have happened,
///   because callers send only after a durable reserve returns `Ok`.
/// - A complete line that does not parse, or a record that violates the
///   protocol on replay (e.g. confirming a key never reserved in the
///   file), fails the open: corruption fails closed, never silently.
///
/// Concurrency semantics (publication cluster P0 #2 — the reviewer's
/// decisive test is inherently TWO processes, and the pre-cluster log
/// failed it: appends used the handle's stale position, so concurrent
/// writers overwrote each other's records, and each process fenced on
/// its own in-memory state alone):
/// - The file is opened O_APPEND: every append lands at the true end.
/// - Every write path takes an exclusive flock on the file (the same
///   discipline PL's append uses), REFRESHES its in-memory state from
///   records other writers appended since this handle last looked,
///   and only then decides and appends — check-and-append is atomic
///   across processes, so a generation fence seen by one writer is
///   seen by all. [`Self::check`] remains a lock-free read of the
///   in-memory view; the write paths are the authority.
pub struct DurableEffectLog {
    inner: IdempotencyLog,
    file: std::fs::File,
    pub path: std::path::PathBuf,
    /// Bytes of the file this handle has replayed or appended — the
    /// refresh watermark. Advances only under the write lock.
    seen_len: u64,
}

impl DurableEffectLog {
    /// Open (creating) the effect-state file at `path`, replay it, and
    /// leave it positioned for appends.
    pub fn open(path: &std::path::Path) -> Result<Self> {
        use std::io::Read;
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| fabric_types::FabricError::TransportFailure(format!(
                "effect log open {}: {e}",
                path.display()
            )))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| {
            fabric_types::FabricError::TransportFailure(format!(
                "effect log read {}: {e}",
                path.display()
            ))
        })?;
        let mut inner = IdempotencyLog::new();
        let mut offset = 0usize; // byte offset of the current line's start
        let mut good_end = 0usize; // offset just past the last good line
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            let line_start = offset;
            offset += line.len();
            let text = match std::str::from_utf8(line) {
                Ok(t) => t.trim_end_matches(['\n', '\r']),
                Err(_) => {
                    // Same torn-tail rule as the JSON path below (and
                    // as ORL1 after organelle-host c39dd48): only a
                    // partial FINAL line — no trailing newline, at
                    // EOF — is a torn append. A non-UTF-8 line
                    // anywhere else is corruption: fail closed and
                    // leave the file untouched, never truncate away
                    // the valid records that follow it.
                    let is_torn_tail =
                        offset >= bytes.len() && !line.ends_with(b"\n");
                    if is_torn_tail {
                        break;
                    }
                    return Err(fabric_types::FabricError::InvalidInput {
                        field: "effect_log",
                        reason: format!(
                            "non-UTF8 effect record at byte {line_start}"
                        ),
                    });
                }
            };
            if text.is_empty() {
                good_end = offset;
                continue;
            }
            let rec: EffectRecord = match serde_json::from_str(text) {
                Ok(r) => r,
                Err(_) => {
                    // A torn append has no trailing newline (crash
                    // mid-write): truncate it. A newline-terminated line
                    // that still fails to parse is a COMPLETE record that
                    // is corrupt — fail closed, wherever it sits.
                    let is_torn_tail =
                        offset >= bytes.len() && !line.ends_with(b"\n");
                    if is_torn_tail {
                        break;
                    }
                    return Err(fabric_types::FabricError::InvalidInput {
                        field: "effect_log",
                        reason: format!(
                            "unparseable effect record at byte {line_start}"
                        ),
                    });
                }
            };
            match rec {
                EffectRecord::Reserve {
                    key,
                    reserved_ms,
                    generation,
                    ..
                } => {
                    // Replay must not overwrite: a reserve replayed over
                    // an already-PROVEN key would rewind state. Replays
                    // only ever see reserve-before-confirm in file order,
                    // so a PROVEN key here means a corrupt file.
                    match inner.check(&key) {
                        IdempotentOutcome::AlreadyPerformed(_) => {
                            return Err(fabric_types::FabricError::InvalidInput {
                                field: "effect_log",
                                reason: format!(
                                    "reserve replay for already-proven key {key}"
                                ),
                            });
                        }
                        _ => {
                            inner.reserve(key.clone(), reserved_ms)?;
                            inner.apply_reserve_generation(&key, generation);
                        }
                    }
                }
                EffectRecord::Confirm {
                    receipt, generation, ..
                } => {
                    let key = receipt.key.clone();
                    inner.confirm(receipt)?;
                    inner.apply_confirm_generation(&key, generation);
                }
            }
            good_end = offset;
        }
        if good_end < bytes.len() {
            // Torn tail: cut it, fsync the truncation, keep the good prefix.
            file.set_len(good_end as u64).map_err(|e| {
                fabric_types::FabricError::TransportFailure(format!(
                    "effect log truncate {}: {e}",
                    path.display()
                ))
            })?;
            file.sync_all().map_err(|e| {
                fabric_types::FabricError::TransportFailure(format!(
                    "effect log fsync after truncate {}: {e}",
                    path.display()
                ))
            })?;
        }
        Ok(Self {
            inner,
            file,
            path: path.to_path_buf(),
            seen_len: good_end as u64,
        })
    }

    /// Append one record + fsync, BEFORE the in-memory transition it
    /// authorizes. Shared by every durable write path. O_APPEND puts
    /// the bytes at the true end of the file; the caller holds the
    /// write lock, so the append is serialized against every other
    /// writer's refresh-decide-append section.
    fn append_record(&mut self, rec: &EffectRecord) -> Result<()> {
        use std::io::Write;
        let mut line = serde_json::to_vec(rec).map_err(|e| {
            fabric_types::FabricError::InvalidInput {
                field: "effect_log",
                reason: format!("serialize effect record: {e}"),
            }
        })?;
        line.push(b'\n');
        self.file.write_all(&line).map_err(|e| {
            fabric_types::FabricError::TransportFailure(format!(
                "effect log write {}: {e}",
                self.path.display()
            ))
        })?;
        self.file.sync_all().map_err(|e| {
            fabric_types::FabricError::TransportFailure(format!(
                "effect log fsync {}: {e}",
                self.path.display()
            ))
        })?;
        self.seen_len += line.len() as u64;
        Ok(())
    }

    /// Replay any COMPLETE records other writers appended past this
    /// handle's watermark. A trailing partial line is a concurrent
    /// writer mid-append (its lock is held, so this cannot be
    /// observed while WE hold the lock — the check is defensive):
    /// those bytes stay unconsumed for the next refresh. Parse or
    /// protocol failures on complete lines fail closed, exactly as
    /// at open.
    fn refresh(&mut self) -> Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        let len = self.file.metadata().map_err(|e| {
            fabric_types::FabricError::TransportFailure(format!(
                "effect log stat {}: {e}",
                self.path.display()
            ))
        })?.len();
        if len < self.seen_len {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "effect_log",
                reason: format!(
                    "effect log {} shrank below this handle's watermark ({} < {})",
                    self.path.display(),
                    len,
                    self.seen_len
                ),
            });
        }
        if len == self.seen_len {
            return Ok(());
        }
        self.file.seek(SeekFrom::Start(self.seen_len)).map_err(|e| {
            fabric_types::FabricError::TransportFailure(format!(
                "effect log seek {}: {e}",
                self.path.display()
            ))
        })?;
        let mut buf = vec![0u8; (len - self.seen_len) as usize];
        self.file.read_exact(&mut buf).map_err(|e| {
            fabric_types::FabricError::TransportFailure(format!(
                "effect log refresh read {}: {e}",
                self.path.display()
            ))
        })?;
        let Some(last_nl) = buf.iter().rposition(|b| *b == b'\n') else {
            return Ok(()); // nothing complete yet
        };
        let consumed = last_nl + 1;
        let mut offset = 0usize;
        for line in buf[..consumed].split_inclusive(|b| *b == b'\n') {
            let line_start = self.seen_len as usize + offset;
            offset += line.len();
            let text = std::str::from_utf8(line)
                .map(|t| t.trim_end_matches(['\n', '\r']))
                .map_err(|_| fabric_types::FabricError::InvalidInput {
                    field: "effect_log",
                    reason: format!("non-UTF8 effect record at byte {line_start}"),
                })?;
            if text.is_empty() {
                continue;
            }
            let rec: EffectRecord = serde_json::from_str(text).map_err(|_| {
                fabric_types::FabricError::InvalidInput {
                    field: "effect_log",
                    reason: format!("unparseable effect record at byte {line_start}"),
                }
            })?;
            match rec {
                EffectRecord::Reserve {
                    key,
                    reserved_ms,
                    generation,
                    ..
                } => match self.inner.check(&key) {
                    IdempotentOutcome::AlreadyPerformed(_) => {
                        return Err(fabric_types::FabricError::InvalidInput {
                            field: "effect_log",
                            reason: format!("reserve replay for already-proven key {key}"),
                        });
                    }
                    _ => {
                        self.inner.reserve(key.clone(), reserved_ms)?;
                        self.inner.apply_reserve_generation(&key, generation);
                    }
                },
                EffectRecord::Confirm {
                    receipt, generation, ..
                } => {
                    let key = receipt.key.clone();
                    self.inner.confirm(receipt)?;
                    self.inner.apply_confirm_generation(&key, generation);
                }
            }
        }
        self.seen_len += consumed as u64;
        Ok(())
    }

    /// One serialized write section: exclusive flock (PL's append
    /// discipline), refresh from the file's current truth, then the
    /// caller's decide-and-append. This is what makes the generation
    /// fence a DESTINATION property across processes rather than a
    /// per-process belief.
    fn write_section<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        use fs2::FileExt;
        self.file.lock_exclusive().map_err(|e| {
            fabric_types::FabricError::TransportFailure(format!(
                "effect log lock {}: {e}",
                self.path.display()
            ))
        })?;
        let r = self.refresh().and_then(|()| f(self));
        let _ = self.file.unlock();
        r
    }

    /// Durably reserve intent BEFORE attempting the effect. Returns
    /// `FirstTime` only when this reservation is new; re-reserving an
    /// UNKNOWN key returns `ReservedUnknown` without a new file record
    /// (the original reservation is already durable).
    pub fn reserve(
        &mut self,
        key: IdempotencyKey,
        effect: EffectKind,
        task_id: TaskId,
        attempt: u32,
        reserved_ms: u64,
    ) -> Result<IdempotentOutcome> {
        self.write_section(|me| me.reserve_body(key, effect, task_id, attempt, reserved_ms))
    }

    fn reserve_body(
        &mut self,
        key: IdempotencyKey,
        effect: EffectKind,
        task_id: TaskId,
        attempt: u32,
        reserved_ms: u64,
    ) -> Result<IdempotentOutcome> {
        match self.inner.check(&key) {
            IdempotentOutcome::FirstTime => {
                let rec = EffectRecord::Reserve {
                    key: key.clone(),
                    effect,
                    task_id,
                    attempt,
                    reserved_ms,
                    generation: None,
                };
                self.append_record(&rec)?;
                self.inner.reserve(key, reserved_ms)
            }
            other => Ok(other),
        }
    }

    /// Durably reserve under a lease `generation` (publication cluster
    /// P0 #2). Mirrors [`IdempotencyLog::reserve_fenced`]: a stale
    /// generation is refused WITHOUT any file write; a superseding
    /// generation appends a second Reserve record (the takeover is
    /// itself durable evidence) before the in-memory transition; an
    /// equal-generation re-reserve writes nothing.
    pub fn reserve_fenced(
        &mut self,
        key: IdempotencyKey,
        effect: EffectKind,
        task_id: TaskId,
        attempt: u32,
        reserved_ms: u64,
        generation: u32,
    ) -> Result<IdempotentOutcome> {
        self.write_section(|me| {
            me.reserve_fenced_body(key, effect, task_id, attempt, reserved_ms, generation)
        })
    }

    fn reserve_fenced_body(
        &mut self,
        key: IdempotencyKey,
        effect: EffectKind,
        task_id: TaskId,
        attempt: u32,
        reserved_ms: u64,
        generation: u32,
    ) -> Result<IdempotentOutcome> {
        if generation == 0 {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "generation",
                reason: "generations start at 1".to_string(),
            });
        }
        if let Some(f) = self.inner.fence_generation(&key) {
            if generation < f {
                return Err(self.inner.stale_error(&key, generation));
            }
        }
        match self.inner.check(&key) {
            IdempotentOutcome::AlreadyPerformed(r) => Ok(IdempotentOutcome::AlreadyPerformed(r)),
            IdempotentOutcome::ReservedUnknown { .. } => {
                let holder = self.inner.reservation_generation(&key).unwrap_or(0);
                if generation < holder {
                    return Err(self.inner.stale_error(&key, generation));
                }
                if generation == holder && self.inner.reservation_generation(&key).is_some() {
                    // Same generation re-presenting its own reservation:
                    // already durable, no new record.
                    return Ok(self.inner.check(&key));
                }
                // Supersede: durable takeover record, then apply.
                let rec = EffectRecord::Reserve {
                    key: key.clone(),
                    effect,
                    task_id,
                    attempt,
                    reserved_ms,
                    generation: Some(generation),
                };
                self.append_record(&rec)?;
                self.inner.reserve_fenced(key, reserved_ms, generation)
            }
            IdempotentOutcome::FirstTime => {
                let rec = EffectRecord::Reserve {
                    key: key.clone(),
                    effect,
                    task_id,
                    attempt,
                    reserved_ms,
                    generation: Some(generation),
                };
                self.append_record(&rec)?;
                self.inner.reserve_fenced(key, reserved_ms, generation)
            }
        }
    }

    /// Reconcile an UNKNOWN effect with the provider's receipt (and, when
    /// available, its provider-side id). Durably appended + fsync'd before
    /// the in-memory transition. Refuses unreserved keys and conflicting
    /// digests, exactly like [`IdempotencyLog::confirm`].
    pub fn confirm(
        &mut self,
        receipt: EffectReceipt,
        provider_id: Option<String>,
    ) -> Result<()> {
        self.write_section(|me| me.confirm_body(receipt, provider_id))
    }

    fn confirm_body(
        &mut self,
        receipt: EffectReceipt,
        provider_id: Option<String>,
    ) -> Result<()> {
        // Validate first, write only on a transition (or idempotent no-op
        // that needs no record).
        match self.inner.check(&receipt.key) {
            IdempotentOutcome::AlreadyPerformed(prev)
                if prev.result_digest == receipt.result_digest =>
            {
                return Ok(());
            }
            IdempotentOutcome::FirstTime => {
                return Err(fabric_types::FabricError::InvalidInput {
                    field: "idempotency_key",
                    reason: "cannot confirm an effect that was never reserved".to_string(),
                });
            }
            IdempotentOutcome::AlreadyPerformed(_) => {
                return Err(fabric_types::FabricError::Conflict(format!(
                    "idempotency key {} already recorded with a different result digest",
                    receipt.key
                )));
            }
            IdempotentOutcome::ReservedUnknown { .. } => {}
        }
        let rec = EffectRecord::Confirm {
            key: receipt.key.clone(),
            receipt: receipt.clone(),
            provider_id,
            generation: None,
        };
        self.append_record(&rec)?;
        self.inner.confirm(receipt)
    }

    /// Durably confirm under a lease `generation` (publication cluster
    /// P0 #2). THE recipient-side rejection: a generation below the
    /// destination fence is refused BEFORE any file write — the stale
    /// holder's confirmation never lands, even when its receipt digest
    /// matches the proven one. Mirrors [`Self::confirm`]'s validation
    /// order otherwise (unreserved key and conflicting digest refuse;
    /// same-digest under a PROVEN key at a current generation is an
    /// idempotent no-op).
    pub fn confirm_fenced(
        &mut self,
        receipt: EffectReceipt,
        provider_id: Option<String>,
        generation: u32,
    ) -> Result<()> {
        self.write_section(|me| me.confirm_fenced_body(receipt, provider_id, generation))
    }

    fn confirm_fenced_body(
        &mut self,
        receipt: EffectReceipt,
        provider_id: Option<String>,
        generation: u32,
    ) -> Result<()> {
        if generation == 0 {
            return Err(fabric_types::FabricError::InvalidInput {
                field: "generation",
                reason: "generations start at 1".to_string(),
            });
        }
        if let Some(f) = self.inner.fence_generation(&receipt.key) {
            if generation < f {
                return Err(self.inner.stale_error(&receipt.key, generation));
            }
        }
        match self.inner.check(&receipt.key) {
            IdempotentOutcome::AlreadyPerformed(prev)
                if prev.result_digest == receipt.result_digest =>
            {
                // Current-generation idempotent re-confirmation: no
                // new record needed; the fence already covers it.
                return Ok(());
            }
            IdempotentOutcome::FirstTime => {
                return Err(fabric_types::FabricError::InvalidInput {
                    field: "idempotency_key",
                    reason: "cannot confirm an effect that was never reserved".to_string(),
                });
            }
            IdempotentOutcome::AlreadyPerformed(_) => {
                return Err(fabric_types::FabricError::Conflict(format!(
                    "idempotency key {} already recorded with a different result digest",
                    receipt.key
                )));
            }
            IdempotentOutcome::ReservedUnknown { .. } => {}
        }
        let rec = EffectRecord::Confirm {
            key: receipt.key.clone(),
            receipt: receipt.clone(),
            provider_id,
            generation: Some(generation),
        };
        self.append_record(&rec)?;
        self.inner.confirm_fenced(receipt, generation)
    }

    /// Consult the recovered state without mutating it.
    pub fn check(&self, key: &IdempotencyKey) -> IdempotentOutcome {
        self.inner.check(key)
    }

    /// Generation holding the live reservation for `key`, if fenced.
    pub fn reservation_generation(&self, key: &IdempotencyKey) -> Option<u32> {
        self.inner.reservation_generation(key)
    }

    /// Highest generation that has written under `key` (the fence).
    pub fn fence_generation(&self, key: &IdempotencyKey) -> Option<u32> {
        self.inner.fence_generation(key)
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> IdempotencyKey {
        IdempotencyKey::new(s).unwrap()
    }

    fn receipt(k: &str) -> EffectReceipt {
        EffectReceipt::new(
            key(k),
            EffectKind::InferenceCall,
            TaskId::new("T001").unwrap(),
            1,
            1000,
            "sha256:abc",
        )
        .unwrap()
    }

    #[test]
    fn check_before_record_is_first_time() {
        let mut log = IdempotencyLog::new();
        assert_eq!(log.check(&key("k1")), IdempotentOutcome::FirstTime);
        log.record(receipt("k1")).unwrap();
        match log.check(&key("k1")) {
            IdempotentOutcome::AlreadyPerformed(r) => assert_eq!(r.result_digest, "sha256:abc"),
            IdempotentOutcome::FirstTime => panic!("should be already performed"),
            IdempotentOutcome::ReservedUnknown { .. } => {
                panic!("should be performed, not unknown")
            }
        }
    }

    #[test]
    fn duplicate_record_with_same_digest_is_noop() {
        let mut log = IdempotencyLog::new();
        log.record(receipt("k1")).unwrap();
        log.record(receipt("k1")).unwrap(); // idempotent
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn conflicting_digest_is_rejected() {
        let mut log = IdempotencyLog::new();
        log.record(receipt("k1")).unwrap();
        let mut other = receipt("k1");
        other.result_digest = "sha256:different".to_string();
        assert!(log.record(other).is_err());
    }

    #[test]
    fn derive_key_is_deterministic() {
        let a = IdempotencyLog::derive_key("deadbeef", EffectKind::ArtifactWrite, 2).unwrap();
        let b = IdempotencyLog::derive_key("deadbeef", EffectKind::ArtifactWrite, 2).unwrap();
        assert_eq!(a, b);
        let c = IdempotencyLog::derive_key("deadbeef", EffectKind::ArtifactWrite, 3).unwrap();
        assert_ne!(a, c);
        let d = IdempotencyLog::derive_key("deadbeef", EffectKind::InferenceCall, 2).unwrap();
        assert_ne!(a, d);
        // Caller-supplied garbage is rejected, never panicked on.
        assert!(IdempotencyLog::derive_key("not a digest!", EffectKind::InferenceCall, 1).is_err());
    }

    #[test]
    fn reserved_unknown_is_neither_first_time_nor_performed() {
        let mut log = IdempotencyLog::new();
        let k = key("post:1");
        assert_eq!(log.reserve(k.clone(), 1000).unwrap(), IdempotentOutcome::FirstTime);
        // Second reserve does NOT re-arm the effect: still UNKNOWN.
        assert_eq!(
            log.reserve(k.clone(), 1001).unwrap(),
            IdempotentOutcome::ReservedUnknown { reserved_ms: 1000 }
        );
        assert_eq!(
            log.check(&k),
            IdempotentOutcome::ReservedUnknown { reserved_ms: 1000 }
        );
        // Confirming without a reservation is refused.
        assert!(log.confirm(receipt("never-reserved")).is_err());
        // Reconcile with the provider's receipt: UNKNOWN -> PROVEN.
        let mut r = receipt("post:1");
        r.effect = EffectKind::ExternalPost;
        log.confirm(r.clone()).unwrap();
        match log.check(&k) {
            IdempotentOutcome::AlreadyPerformed(got) => {
                assert_eq!(got.result_digest, r.result_digest)
            }
            other => panic!("expected AlreadyPerformed, got {other:?}"),
        }
        // A blind retry with a different digest is a conflict, not a send.
        let mut conflicting = r.clone();
        conflicting.result_digest = "sha256:other".to_string();
        assert!(log.confirm(conflicting).is_err());
    }

    #[test]
    fn durable_crash_recovery_reconciles_instead_of_repeating() {
        // REQUIRED P0 test: an external operation succeeds immediately
        // before a simulated crash; after restart the system must
        // reconcile, never blindly repeat.
        let dir = std::env::temp_dir().join(format!(
            "lucidota-effect-log-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("effects.jsonl");
        let k = key("ext:send-123");
        let mut receipt = receipt("ext:send-123");
        receipt.effect = EffectKind::ExternalPost;
        {
            let mut log = DurableEffectLog::open(&path).unwrap();
            // 1. Reserve durably BEFORE the outbound effect.
            assert_eq!(
                log.reserve(
                    k.clone(),
                    EffectKind::ExternalPost,
                    TaskId::new("T001").unwrap(),
                    1,
                    1000
                )
                .unwrap(),
                IdempotentOutcome::FirstTime
            );
            // 2. The provider SEND SUCCEEDS here (outside this log).
            // 3. SIMULATED CRASH: the log is dropped without confirm.
            //    No confirm record exists; the reservation is durable.
        }
        // 4. RESTART: reopen the same file.
        let mut log = DurableEffectLog::open(&path).unwrap();
        // 5. The effect is UNKNOWN — crucially NOT FirstTime. A caller
        //    that re-executes on FirstTime would send twice.
        assert_eq!(
            log.check(&k),
            IdempotentOutcome::ReservedUnknown { reserved_ms: 1000 }
        );
        // 6. RECONCILE with the provider's receipt (provider id supplied),
        //    instead of repeating the send.
        log.confirm(receipt.clone(), Some("provider:msg-123".to_string()))
            .unwrap();
        match log.check(&k) {
            IdempotentOutcome::AlreadyPerformed(got) => {
                assert_eq!(got.result_digest, receipt.result_digest)
            }
            other => panic!("expected AlreadyPerformed after reconcile, got {other:?}"),
        }
        // 7. A blind retry with a conflicting result is refused.
        let mut conflicting = receipt.clone();
        conflicting.result_digest = "sha256:second-send".to_string();
        assert!(log
            .confirm(conflicting, Some("provider:msg-999".to_string()))
            .is_err());
        // Durability evidence: reserve + confirm records are in the file.
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("\"reserve\""), "reserve record missing");
        assert!(contents.contains("\"confirm\""), "confirm record missing");
        assert!(contents.contains("provider:msg-123"), "provider id missing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn durable_torn_tail_is_truncated_on_reopen() {
        let dir = std::env::temp_dir().join(format!(
            "lucidota-effect-torn-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("effects.jsonl");
        {
            let mut log = DurableEffectLog::open(&path).unwrap();
            log.reserve(
                key("torn:1"),
                EffectKind::ExternalPost,
                TaskId::new("T001").unwrap(),
                1,
                1000,
            )
            .unwrap();
        }
        // Simulate crash mid-append: partial JSON, no trailing newline.
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(b"{\"op\":\"reserve\",\"key\":\"tor").unwrap();
            f.sync_all().unwrap();
        }
        let log = DurableEffectLog::open(&path).unwrap();
        assert_eq!(
            log.check(&key("torn:1")),
            IdempotentOutcome::ReservedUnknown { reserved_ms: 1000 }
        );
        assert_eq!(log.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mid_file_invalid_utf8_refuses_recovery_without_modifying_file() {
        // P2 regression (pattern propagated from the ORL1 fix,
        // organelle-host c39dd48): a non-UTF-8 line in the MIDDLE of
        // the file is corruption, not a torn tail. Open must fail
        // closed and the file must stay byte-identical — truncating
        // here would silently discard every valid record after the
        // bad line.
        let dir = std::env::temp_dir().join(format!(
            "lucidota-effect-midbad-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("effects.jsonl");
        let line1 = serde_json::to_string(&EffectRecord::Reserve {
            key: key("mid:1"),
            effect: EffectKind::ExternalPost,
            task_id: TaskId::new("T001").unwrap(),
            attempt: 1,
            reserved_ms: 1000,
            generation: None,
        })
        .unwrap();
        let line2 = serde_json::to_string(&EffectRecord::Reserve {
            key: key("mid:2"),
            effect: EffectKind::ExternalPost,
            task_id: TaskId::new("T001").unwrap(),
            attempt: 1,
            reserved_ms: 1001,
            generation: None,
        })
        .unwrap();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(line1.as_bytes());
        bytes.push(b'\n');
        bytes.extend_from_slice(b"\xff\xfe\x00bad\n"); // complete line, invalid UTF-8
        bytes.extend_from_slice(line2.as_bytes());
        bytes.push(b'\n');
        std::fs::write(&path, &bytes).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(DurableEffectLog::open(&path).is_err());
        let after = std::fs::read(&path).unwrap();
        assert_eq!(before, after, "refused open must not modify the file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn torn_tail_invalid_utf8_still_recovers_valid_prefix() {
        // The legitimate torn tail: non-UTF-8 bytes as the FINAL
        // line with no trailing newline (crash mid-append) still
        // truncate to the valid prefix on reopen.
        let dir = std::env::temp_dir().join(format!(
            "lucidota-effect-tornutf8-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("effects.jsonl");
        {
            let mut log = DurableEffectLog::open(&path).unwrap();
            log.reserve(
                key("tornutf8:1"),
                EffectKind::ExternalPost,
                TaskId::new("T001").unwrap(),
                1,
                1000,
            )
            .unwrap();
        }
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(b"\xff\xfe partial").unwrap();
            f.sync_all().unwrap();
        }
        let log = DurableEffectLog::open(&path).unwrap();
        assert_eq!(
            log.check(&key("tornutf8:1")),
            IdempotentOutcome::ReservedUnknown { reserved_ms: 1000 }
        );
        assert_eq!(log.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_bad_keys_and_zero_attempt() {
        assert!(IdempotencyKey::new("").is_err());
        assert!(IdempotencyKey::new("has space").is_err());
        assert!(IdempotencyKey::new("ok:key-1.2_3").is_ok());
        assert!(EffectReceipt::new(
            key("k"),
            EffectKind::LedgerAppend,
            TaskId::new("T1").unwrap(),
            0,
            0,
            "sha256:x"
        )
        .is_err());
    }
}
