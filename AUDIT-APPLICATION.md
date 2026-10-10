# Brutal-audit application — dispatch-fabric (slice 2/8, 2026-10-10)

## 1. Scope + commit

Repo `~/workspace/dispatch-fabric`; commit `981c3f6` (R-10: DOGFOOD-REPORT.md declared archival). No code changes this pass (doc-only).

## 2. R-1

`evidence/receipts/*.json` carry verdict `PASS` — instance-only, one attempt each (e.g. T083 hash-chained event log, DRV-01 driver, FIX-1 scope enforcement). FIX-1 notes claim "verified deterministic over 5 isolated + 2 full-suite runs" — instance-only, no re-attack wave on the fixes. DOGFOOD-REPORT.md run-1 claims are instance-only.

## 3. R-2

Honest bounds pre-existing and kept; no new bounds needed.

- `chain.rs` documents "Detection, not prevention" at length: tripwire, not lock; anyone with write access can recompute a valid chain; independent anchor required.
- `provenance.rs` declares capture best-effort and read-only.
- `gitpolicy.rs` declares read-only git inspection, never destructive.
- DOGFOOD-REPORT.md's trust-boundary section is honest: the driver checks receipt shape and digest linkage only; deep verification is fabric-verify's job, not the driver's.

## 4. R-3

`oob-heads/dispatch-fabric.json` created. Measured 2026-10-10:

- `run5b/events.jsonl` = 9 records, seq 8, head `sha256:39bb0e830c40ff82be06737f3c5f3158e63e7772f5b20ea57b6cc24fb53f7f6e`
- `run5/events.jsonl` = 4 records, seq 3, head `sha256:74db03abce86f6f4b2d5a845ac8f2ebcebeba87914dedc93ba1f35d55d343c4f`

Both chains VERIFIED by independent python3 recomputation of `sha256(seq_le || prev_hash_bytes || canonical_event)` over every record BEFORE the copy. Same-VM limitation documented.

## 5. R-4

Backlog triage. No standing defect register in this repo. The dogfood "What's next" items are planned feature work, not defects:

1. Wire fabric-verify into the driver loop so worker errors become VERIFY failures instead of passes.
2. A real worker backend for the outbox/inbox dead drop.

Both accepted as planned work with complexity budgets (verifier wiring ~1 lane; worker backend ~2 lanes), not filed defects. The backlog is not growing — no new defects filed since the dogfood runs.

## 6. R-5

N/A. No signature/denylist/strip games in dispatch-fabric.

## 7. R-6

Enforcement present; no detector-without-consumer found.

- `GitPolicy::check_operation` returns `PolicyDenied` for gated operations (push, protected merge, tag) — a gate, not advisory.
- fabric-verify `ExecOutcome` distinguishes `TestFailed` vs `InfraFailed` as typed outcomes consumed by the driver.
- `attest.rs` parses in-toto statements and DSSE envelopes as data: records key IDs, does not verify signatures (documented, R-8).

## 8. R-7

All tests are inline unit tests; no integration test directories. `chain.rs` tamper-detection tests are property-style (security invariants); most other unit tests pin behavior (change-detection character). Policy documented: property expectations must never be rewritten to match behavior changes without adversarial sign-off. Explicit per-module labeling deferred to the second sweep.

## 9. R-8

`attest.rs` documents "Signature verification is NOT done here — signatures are recorded, not verified here" and "Key IDs that signed; signatures are recorded, not verified here". `provenance.rs` captures git state best-effort with no signature claims. No unsigned-provenance misreading is possible.

## 10. R-9

Schemas frozen in Rust types: `EventRecord` (seq/prev_hash/event/record_hash), `FabricEvent` typed payloads for the nine lifecycle operations, `GitOperation` enum, `AttemptProvenance`. Evidence receipt JSONs use verdict fields (`PASS`) — they are worker receipts, not claim-log entries; the pipeline's one-book claim/defeat log lives in `~/workspace/compute` (falsification ledger), not in this repo.

## 11. R-10

DOGFOOD-REPORT.md declared ARCHIVAL this pass (commit `981c3f6`): it covers run 1 only; runs 2a, 2b, 3, 4a, 4b, 5, 5b completed (DRIVER-DONE markers) with no report updates — record-keeping lagged the loop. The live record is each run's `driver.log` plus its hash-chained `events.jsonl`. Evidence receipts are per-task post-hoc records, archival by `task_id`.

## 12. R-11

UNKNOWN list:

- (a) whether fabric-verify is wired into any driver loop yet (the dogfood "What's next" item — UNKNOWN from this repo's files);
- (b) the content of runs 2a–5b beyond DRIVER-DONE markers and `events.jsonl` (never summarized);
- (c) whether any worker receipt was ever challenged by a re-attack (no re-attack machinery in this repo).

## 13. R-12

No unsourced footnotes. The only "probably" hit in repo docs was the phrase 'There is no "probably done."' — contract prose, not an evidence claim.

## 14. Commits + tests

Commits: `981c3f6` (doc-only). Tests: no code changed this pass, no test run needed. Last measured per evidence receipts (e.g. T083: `cargo test -p fabric-records` plus clippy, exit codes 0).

## 15. Wont-fix list

None. No standing defects; planned work accepted with complexity budgets.
