//! Production-E2E + wire-consumer evidence for nim296 rows 49–55:
//! the real `fabric-host` binary, fp/fe/fv/fb registered into a live
//! host, one real command traced through two transports (argv and
//! stdin JSONL) with equal stable receipt hashes, comparator mutation,
//! malformed/denied cases receipted, SIGKILL restart over the durable
//! receipt chain, and fabric-adapters consumed against a local fixture
//! server (no provider, no credential, no NIM).

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric-host")
}

fn run_argv(args: &[&str]) -> (bool, Value) {
    let out = Command::new(bin()).args(args).output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("stdout not JSON: {}", String::from_utf8_lossy(&out.stdout)));
    (out.status.success(), v)
}

fn serve(receipt_log: Option<&std::path::Path>) -> Child {
    let mut cmd = Command::new(bin());
    cmd.arg("serve").stdin(Stdio::piped()).stdout(Stdio::piped());
    if let Some(p) = receipt_log {
        cmd.arg("--receipt-log").arg(p);
    }
    cmd.spawn().unwrap()
}

fn serve_roundtrip(child: &mut Child, lines: &[&str]) -> Vec<Value> {
    let stdin = child.stdin.as_mut().unwrap();
    for l in lines {
        writeln!(stdin, "{l}").unwrap();
    }
    stdin.flush().unwrap();
    let stdout = child.stdout.as_mut().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut out = Vec::new();
    for _ in lines {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        out.push(serde_json::from_str(&line).unwrap());
    }
    // Put the buffered reader back is impossible; leak its buffer by
    // returning responses only — callers use one roundtrip per child
    // or read exactly the lines they sent.
    out
}

const FP_INPUT: &str = r##"{"text":"# Heading\n\nREQ: the system must boot\n","revision":"spec-v1"}"##;

#[test]
fn same_command_two_transports_equal_stable_receipt() {
    // Transport 1: argv one-shot.
    let (ok, argv_resp) = run_argv(&[
        "call", "--codon", "fp", "--op", "parse_spec", "--input", FP_INPUT,
    ]);
    assert!(ok, "{argv_resp}");
    assert_eq!(argv_resp["verdict"], "Ok");

    // Transport 2: stdin JSONL serve.
    let mut child = serve(None);
    let req = json!({"codon": "fp", "op": "parse_spec",
                     "input": serde_json::from_str::<Value>(FP_INPUT).unwrap()})
    .to_string();
    let stdin_resp = serve_roundtrip(&mut child, &[&req]).pop().unwrap();
    let _ = child.kill();
    let _ = child.wait();

    assert_eq!(stdin_resp["ok"], true, "{stdin_resp}");
    // Equal stable receipt: same output, same input/output hashes.
    // Receipt ids differ (seq/ts/prev chain) — that is correct.
    assert_eq!(argv_resp["output"], stdin_resp["output"]);
    assert_eq!(argv_resp["input_hash"], stdin_resp["input_hash"]);
    assert_eq!(argv_resp["output_hash"], stdin_resp["output_hash"]);
    assert_ne!(argv_resp["receipt_id"], stdin_resp["receipt_id"]);

    // Comparator mutation: mutated command must not compare equal.
    let (ok, mutated) = run_argv(&[
        "call", "--codon", "fp", "--op", "parse_spec", "--input",
        r##"{"text":"# Heading\n\nREQ: the system must NOT boot\n","revision":"spec-v1"}"##,
    ]);
    assert!(ok, "{mutated}");
    assert_ne!(mutated["input_hash"], argv_resp["input_hash"]);
    assert_ne!(mutated["output_hash"], argv_resp["output_hash"]);
}

#[test]
fn denied_and_malformed_are_receipted_not_silent() {
    // fb run without fb.run capability: host denies before handler.
    let (ok, denied) = run_argv(&[
        "call", "--codon", "fb", "--op", "run", "--input",
        r#"{"manifest_path":"/nonexistent.json","work_root":"/tmp/fabric-host-denied"}"#,
    ]);
    assert!(!ok, "denied call must exit nonzero: {denied}");
    assert_eq!(denied["verdict"], "Denied", "{denied}");
    assert!(denied["receipt_id"].as_str().is_some_and(|s| !s.is_empty()));

    // Malformed organelle input: Failed verdict with receipt.
    let (ok, failed) = run_argv(&[
        "call", "--codon", "fv", "--op", "parse_statement", "--input",
        r#"{"json":"not json"}"#,
    ]);
    assert!(!ok);
    assert_eq!(failed["ok"], false, "{failed}");
    assert!(failed["receipt_id"].as_str().is_some_and(|s| !s.is_empty()));

    // Malformed stdin line: Rejected envelope, serve loop survives and
    // answers the next well-formed line.
    let mut child = serve(None);
    let good = json!({"codon": "fe", "op": "inflight", "input": {}}).to_string();
    let resps = serve_roundtrip(&mut child, &["this is not json", &good]);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(resps[0]["verdict"], "Rejected", "{:?}", resps[0]);
    assert_eq!(resps[1]["ok"], true, "{:?}", resps[1]);
}

#[test]
fn list_registers_all_four_codons() {
    let (ok, v) = run_argv(&["list"]);
    assert!(ok, "{v}");
    let codons: Vec<&str> = v["organelles"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["codon"].as_str())
        .collect();
    for c in ["fp", "fe", "fv", "fb"] {
        assert!(codons.contains(&c), "codon {c} missing from {codons:?}");
    }
}

#[test]
fn sigkill_restart_recovers_receipt_chain() {
    let dir = std::env::temp_dir().join(format!("fabric-host-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("receipts.jsonl");

    // Stateful call (fe acquire under capability), then SIGKILL.
    let mut child = serve(Some(&log));
    let req = json!({"codon": "fe", "op": "acquire",
                     "input": {"endpoint": "ep1"},
                     "capabilities": ["fe.write"]})
    .to_string();
    let resp = serve_roundtrip(&mut child, &[&req]).pop().unwrap();
    assert_eq!(resp["ok"], true, "{resp}");
    child.kill().unwrap(); // SIGKILL on Unix: no graceful shutdown
    child.wait().unwrap();

    // Restart on the same chain: recovery + extension, chain verifies.
    let mut child = serve(Some(&log));
    let req = json!({"codon": "fp", "op": "parse_spec",
                     "input": serde_json::from_str::<Value>(FP_INPUT).unwrap()})
    .to_string();
    let resp = serve_roundtrip(&mut child, &[&req]).pop().unwrap();
    assert_eq!(resp["ok"], true, "{resp}");
    let _ = child.kill();
    let _ = child.wait();

    let (ok, v) = run_argv(&["verify-chain", "--receipt-log", log.to_str().unwrap()]);
    assert!(ok, "{v}");
    assert!(
        v["receipts"].as_u64().unwrap_or(0) >= 2,
        "chain must contain pre- and post-kill receipts: {v}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// One-shot local OpenAI-compatible fixture: health probe + chat.
fn fixture_server() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut sock, _)) = listener.accept() else { return };
            sock.set_read_timeout(Some(std::time::Duration::from_millis(300)))
                .unwrap();
            let mut buf = [0u8; 65536];
            let mut req = Vec::new();
            loop {
                match sock.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&req);
            let body = if text.contains("/models") {
                r#"{"data":[]}"#.to_string()
            } else {
                r#"{"id":"chatcmpl-fixture","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#
                    .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes());
        }
    });
    port
}

#[test]
fn infer_consumes_local_adapter_and_denies_unreachable() {
    let port = fixture_server();
    let (ok, v) = run_argv(&[
        "infer",
        "--base-url", &format!("http://127.0.0.1:{port}/v1"),
        "--model", "fixture-model",
        "--prompt", "hello",
        "--timeout-ms", "5000",
    ]);
    assert!(ok, "{v}");
    assert_eq!(v["request_id"], "chatcmpl-fixture", "{v}");
    assert_eq!(v["usage"]["input_tokens"], 3, "{v}");

    // Unreachable local endpoint: typed failure, nonzero exit, no hang.
    let (ok, v) = run_argv(&[
        "infer",
        "--base-url", "http://127.0.0.1:1/v1",
        "--model", "fixture-model",
        "--prompt", "hello",
        "--timeout-ms", "2000",
    ]);
    assert!(!ok, "{v}");
    assert_eq!(v["ok"], false, "{v}");
}
