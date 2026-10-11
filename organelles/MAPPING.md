# dispatch-fabric — organelle mapping decisions

3.8 GB work-order execution fabric (spec → dispatch → verify → driver).
12 crates in the main tree. Migration reviewed 2026-10-11 under the
corrected doctrine (decompose ACTUAL capabilities; map-or-design per unit,
justified). **Main tree only — the 38 `wt-*` worktree dirs are EXCLUDED.**

## Capability units found (from crate layout + actual code)

| Unit | Source | Codon | Ops | Decision |
|---|---|---|---|---|
| Spec parsing / validation / planning | `fabric-spec` (`parse_spec`, `validate_contract`, `planner::to_task_contract` — pure) | `fp` | `parse_spec`, `validate_contract`, `to_task_contract` | **Bespoke** (`fp`). Justification: work-order spec grammar (master spec → ParsedSpec → PlannedTask → TaskContract). `ref-json-validate` checks schema conformance; this *parses a domain language* and *derives* contracts. Different computation. |
| Dispatch envelopes + concurrency | `fabric-dispatch` (`envelope::create_envelope`, `envelope_digest`; `dispatch::{ConcurrencyCaps, InFlightLedger}`) | `fe` | `create_envelope`, `envelope_digest` (ReadOnly), `acquire`, `release` (Write, `fe.write`), `inflight` (ReadOnly) | **Bespoke** (`fe`). Justification: the fabric's dispatch mechanics — attempt envelopes pinned to policy digests, per-endpoint in-flight accounting. No ref organelle dispatches work. (Codon renamed `fx`→`fe` 2026-10-11; factory owns `fx`.) |
| Evidence verification | `fabric-verify` (`attest::{parse_statement, parse_dsse_envelope, statement_digest}` — pure; `verdict::VerdictBuilder::{expect_predicates, record, finalize}`) | `fv` | `parse_statement`, `parse_dsse_envelope`, `statement_digest`, `verdict` | **Bespoke** (`fv`). Justification: in-toto/DSSE attestation parsing + predicate-verdict receipts. `ref-hash-seal` seals blobs; this *parses attestations* and *adjudicates predicates* into a VerdictReceipt. |
| Work-order driver | `fabric-driver` (`Driver::new` config validation, `Driver::run` full execution: workspaces, waves, receipts) | `fb` | `validate` (ReadOnly), `run` (Write, `fb.run`) | **Bespoke** (`fb`). Justification: the fabric's execution engine. `run` is heavyweight by design (spawns workspaces, executes waves) — declared in execution.json. No ref organelle runs work orders. (Codon renamed `fw`→`fb` 2026-10-11; factory owns `fw`.) |

## Why four organelles, not one

The pipeline stages are the seams: spec (pure language work), dispatch
(stateful mechanics), verify (evidence adjudication), driver (execution).
Different mutation classes (pure vs ledger-state vs heavyweight execution),
different failure modes, different resource envelopes. One organelle would
merge a pure parser with a process-spawning driver.

## Deliberate exclusions

- **`fabric-organelles` (old)**: targets the OLD organelle-core, not the
  current organelle-host. Left untouched — not migrated, not deleted.
- **`fabric-graph`, `fabric-workspace`, `fabric-records`, `fabric-registry`,
  `fabric-quota`, `fabric-adapters`, `fabric-types`**: supporting libraries
  (graph utils, workspace git ops, record stores, registries, quota math,
  adapters, types). Consumed *through* the four organelles, not standalone
  surfaces.
- **38 `wt-*` worktree dirs**: excluded per task scope (main tree only).
- **`tools/`, `dogfood/`, `spec/`, `work-order/`, `evidence/`**: docs,
  tooling, and evidence dirs — not code capabilities.

## Reference-organelle check (all 12 considered)

- `ref-json-validate`: validates against a schema; `fp` parses a domain
  language and derives contracts. Different → bespoke.
- `ref-hash-seal`: seals a blob; `fv` parses attestations and adjudicates
  predicate verdicts. Different → bespoke.
- `ref-ledger-append`: appends; `fx`'s ledger is concurrency accounting,
  not an append log. Different → bespoke.
- Others: no overlap.
- Verdict: four bespoke organelles. Nothing reinvented that already existed.

## Codon collision check

New: `fp`, `fx`, `fv`, `fw`. Checked against the reserved set (refs:
fc,gp,hs,hf,jv,kv,la,mc,nt,se,tt,to; migrated: ad,at,ay,bc,bd,be,bg,bi,
bk,bm,br,bs,bv,ce,cm,co,dg,ex,fd,fs,ip,ir,lc,ld,lg,lt,lx,or,pa,pc,pj,pv,
rt,sl,sm,sy,tj,tm,up,va,vf,vm,vp,yp,no,ca,wg,wp,ne,na,ai,lv,lq,me,af,ge,
gj,gi,ks,kd,ke,ak,as,mx,kx,kn,iv,ig,im,ia,ie). No collisions.

## Execution facts

- `fp`: ReadOnly, Proven (pure parse/validate). No fs, no network.
- `fe`: `create_envelope`/`envelope_digest`/`inflight` ReadOnly;
  `acquire`/`release` Write (`fe.write`), owns `Mutex<InFlightLedger>`.
- `fv`: ReadOnly, Proven (pure attestation parsing; verdict builder is
  a pure state machine over supplied records).
- `fb`: `validate` ReadOnly; `run` Write (`fb.run`), heavyweight —
  process spawn, filesystem read-write under the supplied work_root,
  wall-time up to 600s per envelope limits. The capability IS execution.
- No secrets in manifests (capability names only).
- Receipts: content-addressed sha256, chained; `verify_chain` green in tests.

## Tests

- `fabric-organelle`: 5 tests green (register→call→verify_chain across
  all four, dispatch ledger roundtrip, attestation rejection, manifest
  validation, static-JSON match).
- Full workspace suite: 76 passed, 1 failed —
  `fabric-adapters::copilot::tests::documented_non_interactive_mode_is_supported`
  (fake-`gh`-binary probe; pre-existing/environmental, in a crate this
  migration does not touch).
