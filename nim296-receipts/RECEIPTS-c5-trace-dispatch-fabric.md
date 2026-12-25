# C5 TRACE integration receipt — dispatch-fabric (7 slots, 2026-12-24)

No NIM fired. Source: nim-third-1000 quarantine/results.jsonl usable TRACE, mapped to C5
slots by ledger source_job; binding re-verified per slot by job id across ledger, calls.csv,
binding-manifest (staged sha recomputed), staged prompt Job ID + Registry identity
(row/registry_id/owner), and content job_id/registry_id — see probe. Adjudication vs full
local source (transport/production anchor + source-mechanism anchor per slot); excerpt-bound
CUSTODY_BLOCKED resolved where full source exists. Cargo deferred: MemAvailable <800MB
build floor at probe time; python probe is the test artifact for this lane.

Probe: `nim296-receipts/probe_c5_trace_dispatch_fabric.py --self-test` (negative controls: permuted row, bogus anchor).

| slot | job | adjudication | status | blocker/residual |
|---|---|---|---|---|
| C5-R049 | LUC-NIM-1000-0033 | PROVEN | integrated | ReservedUnknown |
| C5-R050 | LUC-NIM-1000-0024 | PROVEN | integrated | compare_and_swap |
| C5-R051 | LUC-NIM-1000-0023 | PROVEN | integrated | get_receipt |
| C5-R052 | LUC-NIM-1000-0068 | PROVEN | integrated | gate |
| C5-R053 | LUC-NIM-1000-0069 | DISPROVEN | integrated | const MAX: usize = 512 |
| C5-R054 | LUC-NIM-1000-0070 | PROVEN | integrated | application/vnd.in-toto+json |
| C5-R055 | LUC-NIM-1000-0071 | DISPROVEN | integrated | already registered; register_all refused |

Totals: {'integrated': 7} adjudication {'PROVEN': 5, 'DISPROVEN': 2}.
