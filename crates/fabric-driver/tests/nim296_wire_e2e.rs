//! nim296 rows 49–52/54 production-E2E: one real task through the
//! production Driver entrypoint — envelope outbox (guarded effect log),
//! worker receipt inbox, verifier-mode gate (fabric-verify), durable
//! attempt state settled, transactional attempt receipt committed with
//! evidence. Denial leg: malformed worker receipt quarantines, gate
//! fails, no attempt receipt is minted, attempt state settles Failed.
//! Restart leg: a crashed RUNNING attempt with an expired lease is
//! orphan-recovered at startup and reported.

use fabric_dispatch::orphan::{AttemptRecord, DurableState, FileDurableState};
use fabric_driver::{Driver, DriverConfig};
use fabric_records::receipts::ReceiptStore;
use fabric_types::{TaskId, TaskState};
use std::path::{Path, PathBuf};

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fabric-wire-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn manifest(dir: &Path) -> PathBuf {
    let m = serde_json::json!({ "leaf_tasks": [{
        "stable_id": "T001", "objective": "write out.txt",
        "versioned_spec_reference": "rev-1",
        "allowed_scope": ["out.txt"], "inputs": ["in"], "outputs": ["out.txt"],
        "dependencies": [], "acceptance_predicates": ["file-exists:out.txt"],
        "verifier_ids": ["v"],
    }]});
    let p = dir.join("manifest.json");
    std::fs::write(&p, serde_json::to_vec(&m).unwrap()).unwrap();
    p
}

/// Verifier registration: `test -f` capability file-exists, argv gets
/// the predicate parameter appended (out.txt) in the workspace.
fn verifiers(dir: &Path) -> PathBuf {
    let regs = serde_json::json!([{
        "id": "file-exists-v1",
        "classes": ["IMPLEMENT"],
        "capability": "file-exists",
        "command": ["/usr/bin/test", "-f"],
        "version": "1",
        "timeout_ms": 5000,
        "max_output_bytes": 65536,
    }]);
    let p = dir.join("verifiers.json");
    std::fs::write(&p, serde_json::to_vec(&regs).unwrap()).unwrap();
    p
}

fn config(dir: &Path, manifest: &Path) -> DriverConfig {
    DriverConfig {
        manifest_path: manifest.to_path_buf(),
        work_root: dir.join("run"),
        max_waves: 3,
        wave_timeout_ms: 15_000,
        verifiers_path: Some(verifiers(dir)),
        allow_degraded: false,
    }
}

/// Worker thread: answer every envelope. `mode`: "pass" writes out.txt
/// in the envelope workspace + pass receipt; "malformed" drops a
/// corrupt receipt file (quarantine path).
fn spawn_worker(run_dir: PathBuf, mode: &'static str) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut done = std::collections::HashSet::new();
        loop {
            let outbox = run_dir.join("outbox");
            if outbox.is_dir() {
                for entry in std::fs::read_dir(&outbox).unwrap() {
                    let name = entry.unwrap().file_name().to_str().unwrap().to_string();
                    if !name.ends_with(".json") || done.contains(&name) {
                        continue;
                    }
                    let digest = name.trim_end_matches(".json").to_string();
                    let rp = run_dir
                        .join("inbox")
                        .join(format!("{digest}.receipt.json"));
                    if rp.exists() {
                        done.insert(name);
                        continue;
                    }
                    if mode == "malformed" {
                        let tmp = rp.with_extension("tmp");
                        std::fs::write(&tmp, b"not json").unwrap();
                        std::fs::rename(&tmp, &rp).unwrap();
                    } else {
                        // Envelope names the workspace; worker writes the
                        // in-scope output there, then receipts by digest.
                        let env: serde_json::Value = serde_json::from_slice(
                            &std::fs::read(outbox.join(&name)).unwrap(),
                        )
                        .unwrap();
                        let ws = env["workspace"].as_str().unwrap().to_string();
                        let ws_path = run_dir.join("workspaces").join(&ws);
                        std::fs::write(ws_path.join("out.txt"), b"done\n").unwrap();
                        let body = serde_json::json!({
                            "envelope_digest": digest,
                            "verdict": "pass",
                        });
                        let tmp = rp.with_extension("tmp");
                        std::fs::write(&tmp, serde_json::to_vec(&body).unwrap()).unwrap();
                        std::fs::rename(&tmp, &rp).unwrap();
                    }
                    done.insert(name);
                }
            }
            if std::time::Instant::now() > deadline || run_dir.join("DONE").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    })
}

#[test]
fn production_e2e_pass_commits_receipt_and_settles_state() {
    let dir = tmpdir("pass");
    let manifest = manifest(&dir);
    let driver = Driver::new(config(&dir, &manifest)).unwrap();
    let run_dir = dir.join("run");
    let worker = spawn_worker(run_dir.clone(), "pass");
    let report = driver.run().unwrap();
    std::fs::write(run_dir.join("DONE"), b"1").unwrap();
    worker.join().unwrap();

    assert_eq!(format!("{:?}", report.outcome), "Complete", "{report:?}");
    assert!(!report.verification_degraded);
    let task = &report.tasks[0];
    assert_eq!(task.gate, "pass", "{task:?}");
    assert!(task.verified, "verifier-mode gate: {task:?}");
    assert!(task.verdict_digest.is_some());
    let committed = task
        .attempt_receipt_digest
        .clone()
        .expect("passing gate commits transactional attempt receipt");
    assert!(committed.starts_with("sha256:"));

    // Durable records on disk, reopened fresh (restart view):
    let state = FileDurableState::open(&run_dir.join("records/attempts.jsonl")).unwrap();
    let rec = state
        .get_attempt(&TaskId::new("T001").unwrap(), 1)
        .expect("attempt record durable");
    assert_eq!(rec.state, TaskState::Succeeded);
    let receipts = ReceiptStore::open(&run_dir.join("records/receipts")).unwrap();
    let receipt = receipts
        .get_receipt(&TaskId::new("T001").unwrap(), 1)
        .expect("committed receipt visible after reopen");
    assert_eq!(receipt.receipt_digest.as_deref(), Some(committed.as_str()));
    assert_eq!(receipt.evidence.len(), 1);
    // Guarded effect log: reserve+confirm pair for the envelope write.
    let effects = std::fs::read_to_string(run_dir.join("records/effects.jsonl")).unwrap();
    assert_eq!(effects.lines().count(), 2, "{effects}");
    assert!(effects.contains("ARTIFACT_WRITE"), "{effects}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn production_e2e_malformed_receipt_denied_no_receipt_minted() {
    let dir = tmpdir("denied");
    let manifest = manifest(&dir);
    let mut cfg = config(&dir, &manifest);
    cfg.max_waves = 1;
    let driver = Driver::new(cfg).unwrap();
    let run_dir = dir.join("run");
    let worker = spawn_worker(run_dir.clone(), "malformed");
    let report = driver.run().unwrap();
    std::fs::write(run_dir.join("DONE"), b"1").unwrap();
    worker.join().unwrap();

    let task = &report.tasks[0];
    assert_eq!(task.gate, "fail", "{task:?}");
    assert!(task.receipt_error.is_some(), "{task:?}");
    assert!(
        task.attempt_receipt_digest.is_none(),
        "denied attempt mints no receipt: {task:?}"
    );
    let state = FileDurableState::open(&run_dir.join("records/attempts.jsonl")).unwrap();
    assert_eq!(
        state.get_attempt(&TaskId::new("T001").unwrap(), 1).unwrap().state,
        TaskState::Failed
    );
    let receipts = ReceiptStore::open(&run_dir.join("records/receipts")).unwrap();
    assert!(receipts.get_receipt(&TaskId::new("T001").unwrap(), 1).is_none());
    // Denial is chained in the event log.
    let events = std::fs::read_to_string(run_dir.join("events.jsonl")).unwrap();
    assert!(events.contains("RECEIPT_REJECTED"), "{events}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn startup_recovers_expired_orphan_from_crashed_process() {
    let dir = tmpdir("orphan");
    let manifest = manifest(&dir);
    let run_dir = dir.join("run");
    // Pre-seed durable state as a crashed driver left it: T001 attempt 1
    // RUNNING with a long-expired lease.
    let mut state = FileDurableState::open(&run_dir.join("records/attempts.jsonl")).unwrap();
    state
        .put_attempt(&AttemptRecord {
            task_id: TaskId::new("T001").unwrap(),
            attempt: 1,
            state: TaskState::Running,
            lease_holder: "crashed-driver".to_string(),
            lease_expires_ms: 1,
            version: 0,
        })
        .unwrap();
    drop(state);

    let mut cfg = config(&dir, &manifest);
    cfg.wave_timeout_ms = 300; // no worker: recovery is the assertion
    cfg.max_waves = 1;
    let driver = Driver::new(cfg).unwrap();
    let report = driver.run().unwrap();
    assert!(
        report
            .recovered_orphans
            .iter()
            .any(|r| r.contains("requeued:1->2")),
        "{:?}",
        report.recovered_orphans
    );
    let events = std::fs::read_to_string(run_dir.join("events.jsonl")).unwrap();
    assert!(events.contains("RECOVER"), "{events}");
    let _ = std::fs::remove_dir_all(&dir);
}
