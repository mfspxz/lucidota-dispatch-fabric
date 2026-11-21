# LUCIDOTA: AUTONOMOUS ADVERSARIAL ENGINEERING LOOP
## MASTER WORK ORDER — RESEARCH, ATTACK, REPAIR, REBUILD, VERIFY, REPEAT

Source: Zack, 2026-10-10 ~17:42 PDT ("Worked for 30s" — his rough spec, adopted as the master work order).
Status: STANDING until he says stop.

**Mission:** Transform the existing engineering system into a genuinely automated, headless, evidence-producing research and software-hardening factory. Audit all accessible repositories and existing infrastructure. Discover missing security suites, missing algorithms, dormant tests, false completion claims, broken orchestration, weak graders, integration defects, and unverified deployments. Repair real defects and repeatedly test the repaired system until it meets explicit exit criteria or produces a specific, reproducible blocker.

This is an execution mission, not a brainstorming task. Do not stop after producing an audit report. Inspect, implement, test, attack, repair, rebuild, and verify.

## 0. NON-NEGOTIABLE INVARIANTS

1. **No invented completion.** A plan, prompt, dispatch, model response, successful HTTP status, deployment message, or agent assertion is not proof of completed work.
2. **No fictional installations.** Discover installed binaries, packages, plugins, skills, configuration, suite manifests, executable entry points, and actual invocation paths. Record exact paths, versions, hashes where appropriate, and observed execution evidence.
3. **No fabricated suite inventory.** Locate the expected additional 27 suites and approximately 12 algorithms from existing specifications, manifests, repositories, prior commits, or other available evidence. Determine whether each exists, is executable, is invoked, and produces a trustworthy result. Do not invent historical names or claim historical implementation.
4. **No silent scope reduction.** Missing tests, unavailable tools, excluded cases, timeouts, skipped suites, provider failures, and unsupported environments must be reported individually. A partial run must never be labeled a full pass.
5. **No self-certification.** The implementation agent must not be the sole evaluator of its own patch. Use independently executed checks, deterministic assertions, and separate verification identities or processes.
6. **Fail closed.** Unknown authorization, missing evidence, invalid receipts, stale source versions, failed mandatory gates, and corrupted state block release.
7. **Preserve the user's work.** Inspect before modifying. Use isolated worktrees or equivalent disposable environments. Never overwrite unrelated work, discard uncommitted changes, expose credentials, or perform destructive production operations without explicit authorization.
8. **Everything important is attributable.** Record task ID, parent ID, repository, base commit, agent/tool identity, prompt hash, patch, commands, exit codes, artifact hashes, test results, findings, approvals, and final disposition.
9. **A test pass is scoped evidence.** It proves only the assertions actually executed under the recorded conditions.
10. **Keep going.** A discovered defect creates a repair task and a regression test. An unresolved mandatory blocker remains BLOCKED, not DONE.

## 1. PHASE ZERO — DISCOVER THE REAL SYSTEM

Inventory every accessible repository, worktree, branch, commit, build manifest, CI workflow, test directory, agent harness, orchestration service, security tool, benchmark, algorithm implementation, and result ledger.

Start with the existing LUCIDOTA Governor + Exchange, Proof Ledger, AI router, verifier, OrganEyes/work-order infrastructure, existing red-team suites, and any canonical evaluation lab.

Search for:
- The canonical security-suite installation and its installer or bootstrap procedure.
- The additional 27 expected suites and their original definitions.
- The approximately 12 expected algorithms and their intended inputs, outputs, and cycle frequency.
- Existing security manifests, CI entry points, benchmark runners, test registries, and scheduled jobs.
- The noncanonical `05_OUTPUTS/noter_bench/noter-bench-lab` and its previously identified commit `0a8522117`, if available.
- Smoke-test substitutions, placeholder tests, disabled checks, `TODO` gates, ignored failures, empty assertions, stale reports, and unreferenced test modules.
- Any place where a dispatch or receipt is marked successful without independently checking the resulting repository state.

Produce an inventory with one row per component:

`ID | expected source | observed path | version/commit | executable | invoked | last observed run | evidence | gaps | disposition`

Classify every claim as PROVEN, DISPROVEN, or UNKNOWN. Track operational state separately: DONE, IN-FLIGHT, QUEUED, BLOCKED. Do not confuse QUEUED with UNKNOWN.

If a named suite cannot be found, search available history and manifests before declaring it missing. If its identity remains ambiguous, record the ambiguity and ask for the original definition only when necessary to avoid inventing requirements.

## 2. PHASE ONE — BUILD THE CANONICAL SUITE REGISTRY

Create or repair one machine-readable registry of all required suites, algorithms, gates, and evaluators.

Every registered suite must declare: stable ID and version; purpose and threat/failure class; source location and executable entry point; dependencies and prerequisites; input schema and output schema; deterministic versus stochastic behavior; timeout, resource budget, and retry policy; expected result and failure semantics; evidence and receipt requirements; required execution cadence; severity and release-blocking policy; known limitations and platform exclusions.

Every registered algorithm must additionally declare its mathematical or operational contract, parameter bounds, expected complexity where meaningful, correctness properties, reference cases, invariants, and comparison strategy.

Reject duplicate IDs, missing entry points, unresolved dependencies, malformed schemas, invalid version references, undeclared skips, and suites without meaningful assertions.

The registry must distinguish: Installed. Registered. Runnable. Invoked. Completed. Independently verified. These are different states.

## 3. PHASE TWO — ENFORCE THE EVERY-CYCLE REQUIREMENT

Define the canonical cycle as:

DISCOVER → SNAPSHOT → PLAN → IMPLEMENT → BUILD → DETERMINISTIC TESTS → SECURITY SUITES → ALGORITHM SUITES → ADVERSARIAL GENERATION → INDEPENDENT VERIFICATION → INTEGRATION → FAULT/RECOVERY → REPLAY → BENCHMARK COMPARISON → RECEIPT → RELEASE GATE → LEARN/REPLAN

The full mandatory suite inventory must execute at every designated full cycle. Fast inner-loop checks may run more frequently; they must never substitute for the required full cycle.

For each cycle: resolve the registry to an immutable execution plan; calculate the expected suite and algorithm counts; record the exact required execution set before running anything; dispatch all eligible jobs through bounded, headless workers; capture an execution receipt for every job, including failures; reconcile expected jobs against actual jobs and results; detect missing, duplicated, skipped, stale, or fabricated results; verify that each result corresponds to the correct source commit and test configuration; block release if any mandatory job lacks valid evidence.

If the historical requirement is 27 additional suites plus approximately 12 algorithms, first recover the authoritative inventory. Do not assume that 27 means 27 total suites, or that the algorithms are separate suites, until the source specification establishes that.

Never satisfy a count requirement by creating empty test files or duplicating tests under new IDs.

## 4. PHASE THREE — HEADLESS ONE-SHOT WORK ORDERS

Every task dispatched to an agent must be a self-contained, machine-readable work order with: `task_id`, `parent_task_id`, `mission`, `repository`, `base_commit`, `allowed_paths`, `read_only_inputs`, `dependencies`, `acceptance_criteria`, `required_commands`, `negative_tests`, `security_constraints`, `resource_budget`, `timeout`, `required_artifacts`, `receipt_schema`, `verification_plan`, `retry_policy`, `failure_disposition`.

Each task must contain enough context to run without an interactive conversation, hidden session history, or manual interpretation of missing parameters. The prompt is compiled once from the work order. Its hash is recorded. The worker executes the task in an isolated workspace, emits structured results, and exits.

The worker must not expand its own permissions, modify the canonical registry without review, change its own acceptance criteria, or certify its own output. The controller validates the returned schema, inspects the patch, checks repository cleanliness and scope, runs required tests, and independently evaluates the result. A worker that times out, returns malformed output, produces no patch, exceeds scope, or fails verification cannot return DONE.

Retries must be bounded, idempotent where possible, and recorded as separate attempts. Repeated failure escalates to a new diagnostic task rather than looping forever.

## 5. PHASE FOUR — SECURITY AND AUTHORITY RED TEAM

Map the system against the OWASP Top 10 for Agentic Applications (2026), applicable secure-development controls, dependency and supply-chain risks, and the actual permissions of each worker. Attack only authorized repositories and isolated test environments.

At minimum, test:

A. **Identity and authorization** — a model attempts to grant itself authority; a worker attempts to bypass governor approval; a stale/revoked/expired/mis-scoped capability is accepted; a forged receipt or fabricated witness is treated as trusted evidence; a valid identity is incorrectly treated as sufficient authorization.

B. **Prompt and goal integrity** — malicious repository instructions attempt to override the work order; conflicting instructions in issues/docs/dependencies/tool output; a task's acceptance criteria are silently weakened; an agent claims success while leaving a required behavior unimplemented.

C. **Tool and execution safety** — unexpected commands, path traversal, symlink escapes, writes outside allowed paths; malicious/malformed tool arguments; unauthorized network egress and secret access; dependency/plugin/MCP/build-script tampering; unbounded subprocesses, resource exhaustion, unsafe retries.

D. **State, receipts, and replay** — duplicate dispatch, replayed completion, stale receipts, altered artifacts, mismatched commit hashes; concurrent workers racing shared state; ledger truncation, hash-chain discontinuity, missing events, conflicting final states; a success receipt accepted after the source commit changes.

E. **Cascading and recovery failures** — provider outage, timeout, rate limit, malformed model output, partial response; worker death mid-execution; controller restart mid-task; interrupted integration, failed rollback, duplicate retry, corrupted intermediate state; one failed task incorrectly marking dependents successful.

F. **Evaluator integrity** — tests pass for the wrong reason; empty/vacuous assertions; a patch deletes or weakens its own detecting test; the evaluator runs against the wrong checkout; the same process controls implementation, expected outcomes, and final certification; a grader accepts hard-coded answers, fixture-specific hacks, or incomplete implementations.

For every attack, record the precondition, attack procedure, expected rejection, observed behavior, evidence, severity, reproducibility, and regression test. Do not count a threat category as tested merely because its name appears in the report.

## 6. PHASE FIVE — ADVERSARIAL TEST GENERATION

Generate targeted negative tests from actual code paths, contracts, prior defects, and uncovered branches. Use mutation testing to deliberately introduce representative faults and confirm that the test suite detects them. Use property-based and fuzz testing for parsers, serialization, state transitions, schemas, and other suitable components. Use differential testing where an independent implementation or reference oracle exists. Use metamorphic tests where no direct oracle exists but relationships between outputs can be specified.

For every mutation: identify the changed behavior; execute the relevant tests; record whether the mutation was killed or survived; classify surviving mutations as a testing gap, equivalent mutation, or unresolved case; add a regression test for confirmed defects.

Track line and branch coverage, but do not equate coverage with correctness. Track mutation score and known uncovered risk as separate metrics. All generated cases must be reproducible from recorded seeds and inputs when the underlying tool permits deterministic replay.

## 7. PHASE SIX — RESEARCH, PATCH, REBUILD

Use the research loop: RESEARCH → EVIDENCE → FINDING → HYPOTHESIS → IMPLEMENTABLE CHANGE → PATCH → TARGETED TEST → FULL REGRESSION → ADVERSARIAL RECHECK → BENCHMARK → INDEPENDENT VERDICT → KEEP / REVISE / REVERT.

Each finding receives a stable ID, severity, evidence references, affected commits, root-cause hypothesis, reproduction procedure, proposed fix, regression test, and disposition.

Before changing code: reproduce the defect; establish a baseline; identify affected contracts and dependents; create an isolated branch or worktree. After changing code: run the smallest relevant test first; run affected module tests; run the mandatory full cycle; run the original attack again; run regression and mutation checks; compare performance and resource use against baseline; independently inspect the patch and final state.

A fix is not accepted merely because the original test passes. Confirm that the fix does not weaken policy, remove coverage, break unrelated behavior, or introduce a new failure. Keep only evidence-backed improvements. Revert regressions in the isolated worktree. Preserve findings and failed attempts in the append-only audit record.

## 8. PHASE SEVEN — BENCHMARK AND ALGORITHM VALIDATION

Establish baseline performance before optimization. Measure, where relevant: correctness and task success; latency distributions, throughput, and resource consumption; cost per completed and independently verified task; retry rate and recovery time; integration failure rate; regression rate; security attack detection and rejection; false-positive and false-negative rates; mutation score and verifier reliability.

Run algorithm-specific reference cases, boundary cases, invariants, and comparative tests. Use independent implementations or known mathematical properties where available. For model-based graders, validate agreement against adjudicated cases, test sensitivity to irrelevant wording and prompt injection, and measure false acceptance of incorrect solutions.

Freeze benchmark datasets and evaluation versions for comparisons. Separate exploratory results from confirmatory runs. Record uncertainty and sample sizes for stochastic systems. Do not claim a performance improvement unless the comparison is reproducible and the measured change exceeds noise under the stated methodology.

## 9. PHASE EIGHT — OUTER LOOP AND AUTOMATIC REGRESSION

Continuously collect eligible engineering failures from local runs, CI, authorized production traces, and prior receipts. Bind every failure to the exact source revision, execution environment, configuration, and relevant trace. Cluster related failures, identify the likely owning component, and convert confirmed failures into reproducible regression work orders. Prioritize by severity, recurrence, affected users, security impact, and confidence in the diagnosis.

The system may autonomously investigate and patch within explicitly granted boundaries. Production deployment, privilege escalation, destructive migrations, secret rotation, external spending, and other high-impact side effects require the appropriate preauthorized policy or explicit approval. Keep the optimizer and evaluator independent. New fixes must pass the same regression and security gates as all other changes.

## 10. PHASE NINE — RECEIPTS, COURT, AND RELEASE

Emit append-only, integrity-protected receipts for: discovery and inventory; work-order creation and dispatch; worker execution; patch creation; test and security-suite execution; independent verification; integration and recovery; benchmark comparison; release decision.

The receipt must bind to the exact task, source revision, execution plan, artifact hashes, suite versions, actual results, and verifier identity. Validate the receipt chain independently. A hash proves integrity relative to the recorded data; it does not by itself prove that the test was meaningful or the observation truthful.

The release court must reconcile every required gate against evidence. Missing evidence, a failed mandatory gate, a mismatched commit, an unapproved scope change, or an unresolved critical finding blocks release.

## 11. PHASE TEN — FINAL AUDIT REPORT

Produce: (1) canonical repository and component inventory; (2) security-suite installation and invocation map; (3) expected-versus-observed suite matrix; (4) expected-versus-observed algorithm matrix; (5) full-cycle execution receipts; (6) confirmed defects ranked by severity; (7) reproduction steps and regression tests; (8) patches and changed-file summaries; (9) baseline-versus-final benchmark report; (10) mutation-testing results and surviving-mutation analysis; (11) independent verification report; (12) outstanding risks, blockers, and unsupported claims; (13) exact commands for reproducing the final run; (14) a machine-readable summary for the Governor.

Report PROVEN, DISPROVEN, and UNKNOWN separately from DONE, IN-FLIGHT, QUEUED, and BLOCKED.

## 12. TERMINATION CONDITIONS

Continue the research/fix/red-team/rebuild cycle until all of the following are true:
- The canonical inventory is reconciled.
- Every mandatory suite and algorithm has an established identity and execution contract.
- Every mandatory full cycle executes the complete required inventory or explicitly records a blocking failure.
- Every critical and high-severity finding is fixed and independently retested, or remains explicitly blocking release.
- Mandatory regression, security, recovery, and integration checks pass with valid evidence.
- The evaluator is demonstrably independent of the implementation agent.
- The final benchmark comparison is reproducible.
- The receipt chain and final source state reconcile.
- No unsupported DONE or RELEASED state remains.

Use bounded execution budgets and checkpoints. If a prerequisite cannot be recovered, report exactly what is missing, what was attempted, what evidence exists, and the smallest action required to unblock the mission.

**Final instruction:** Do not optimize for the appearance of a successful audit. Optimize for discovering true defects, repairing them, and producing evidence that survives an independent hostile review. The report is an artifact of execution, not a substitute for execution.

---

## Make the one-shot automation real

A giant prompt can request full automation; it cannot create it. The control plane must enforce it.

```mermaid
flowchart TD
    A[Goal or observed failure] --> B[Compile typed work order]
    B --> C[Governor validates scope and policy]
    C -->|Rejected| X[Receipt: blocked]
    C -->|Authorized| D[Headless worker in isolated workspace]
    D --> E[Build and targeted tests]
    E --> F[Mandatory full-cycle registry]
    F --> G[Independent verifier]
    G -->|Failure| H[Finding and regression task]
    H --> I[Research, patch, rebuild]
    I --> D
    G -->|Pass| J[Receipt and evidence reconciliation]
    J --> K{All release gates satisfied?}
    K -->|No| H
    K -->|Yes| L[Release eligible]
    L --> M[Outer loop: monitor, cluster, replan]
```

The work-order compiler is the key interface. Every agent receives one bounded, complete task. Every result comes back through the same controller. No agent gets to declare itself finished and bypass the verifier. The full security suite and the algorithms must be enforced by the controller's registry, not left as optional instructions inside an agent prompt.

## Execution order (first, in actual order)

* Recover the suite definitions. Search the canonical lab, repository history, work orders, manifests, and old receipts. Establish the identity of the 27 suites and the dozen algorithms before writing replacements.
* Trace one task end to end. Follow a real work order from prompt compilation through dispatch, worktree, tests, receipt, verification, and final state. Identify every point where a claim can become DONE without evidence.
* Prove the full-cycle gate. Intentionally make a mandatory test fail or remove one required suite from the execution plan. Verify that the controller detects the discrepancy and blocks release.
* Build the smallest independent verifier. It should reconcile expected jobs, observed execution, source commits, result artifacts, and receipt integrity without trusting the implementation worker.
* Run the security campaign. Execute the attack matrix, fix confirmed defects, add regression tests, and repeat the original attacks against the patched revision.
* Automate the outer loop. Only after the inner loop is trustworthy should recurring failures automatically become headless repair work orders.

Reference designs (external, not replacements): Google's Agent Quality Flywheel and the AQuA outer-loop project — useful current reference designs for the outer loop, not substitutes for the independent control plane.

## Hardest conclusion (the governing milestone)

The next milestone isn't 27 more tests or 12 more algorithms. It's proving that the system cannot claim to have run them when it didn't. Once that invariant is enforced, the entire research → attack → fix → rebuild process becomes automatable instead of another ambitious instruction agents can ignore.
