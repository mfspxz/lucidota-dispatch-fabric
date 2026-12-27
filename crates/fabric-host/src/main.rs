//! `fabric-host` — production entrypoint for the dispatch fabric.
//!
//! ```text
//! fabric-host list [--receipt-log PATH]
//! fabric-host call --codon fp --op parse_spec --input '{"text":"...","revision":"v1"}'
//!                  [--cap CAP]... [--caller NAME] [--receipt-log PATH]
//! fabric-host serve [--receipt-log PATH]        # stdin JSONL -> stdout JSONL
//! fabric-host verify-chain --receipt-log PATH
//! fabric-host infer --base-url http://127.0.0.1:11434/v1 --model M --prompt P
//!                   [--max-tokens N] [--timeout-ms N]
//! ```
//!
//! Every response is one JSON object on stdout. `call` exits 1 on a
//! denied/failed verdict (the receipted response is still printed),
//! 2 on usage errors. `serve` never dies on a malformed line: it
//! answers with a Rejected envelope and keeps serving.

use fabric_adapters::local::{LocalAdapter, LocalAdapterConfig};
use fabric_adapters::traits::{CancellationToken, InferenceAdapter, InferenceRequest};
use fabric_host::{build_host, dispatch, dispatch_line};
use fabric_types::{EndpointId, ModelId};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  fabric-host list [--receipt-log PATH]\n  \
         fabric-host call --codon C --op OP --input JSON [--cap CAP]... [--caller NAME] [--receipt-log PATH]\n  \
         fabric-host serve [--receipt-log PATH]\n  \
         fabric-host verify-chain --receipt-log PATH\n  \
         fabric-host infer --base-url URL --model M --prompt P [--max-tokens N] [--timeout-ms N]"
    );
    ExitCode::from(2)
}

/// Minimal flag reader: `--name value` pairs, `--cap` repeatable.
struct Args {
    rest: Vec<String>,
}
impl Args {
    fn take(&mut self, name: &str) -> Option<String> {
        let pos = self.rest.iter().position(|a| a == name)?;
        if pos + 1 >= self.rest.len() {
            return None;
        }
        let value = self.rest.remove(pos + 1);
        self.rest.remove(pos);
        Some(value)
    }
    fn take_all(&mut self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        while let Some(v) = self.take(name) {
            out.push(v);
        }
        out
    }
}

fn print_json(v: &Value) {
    println!("{}", serde_json::to_string(v).expect("response serializes"));
}

fn main() -> ExitCode {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        return usage();
    }
    let cmd = argv.remove(0);
    let mut args = Args { rest: argv };
    match cmd.as_str() {
        "list" | "call" | "serve" | "verify-chain" => {
            let receipt_log = args.take("--receipt-log").map(PathBuf::from);
            if cmd == "verify-chain" && receipt_log.is_none() {
                return usage();
            }
            let host = match build_host(receipt_log.as_deref()) {
                Ok(h) => h,
                Err(e) => {
                    print_json(&json!({"ok": false, "verdict": "Rejected", "error": e}));
                    return ExitCode::FAILURE;
                }
            };
            match cmd.as_str() {
                "list" => {
                    let codons: Vec<Value> = host
                        .list_manifests()
                        .iter()
                        .map(|m| {
                            json!({"codon": m.codon, "name": m.name,
                                   "version": m.version,
                                   "ops": m.contracts.iter().map(|c| c.op.clone()).collect::<Vec<_>>()})
                        })
                        .collect();
                    print_json(&json!({"ok": true, "organelles": codons}));
                    ExitCode::SUCCESS
                }
                "verify-chain" => match host.verify_chain() {
                    Ok(n) => {
                        print_json(&json!({"ok": true, "receipts": n}));
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        print_json(&json!({"ok": false, "error": e}));
                        ExitCode::FAILURE
                    }
                },
                "call" => {
                    let (Some(codon), Some(op), Some(input_raw)) = (
                        args.take("--codon"),
                        args.take("--op"),
                        args.take("--input"),
                    ) else {
                        return usage();
                    };
                    let input: Value = match serde_json::from_str(&input_raw) {
                        Ok(v) => v,
                        Err(e) => {
                            print_json(&json!({"ok": false, "verdict": "Rejected",
                                                "error": format!("--input is not JSON: {e}")}));
                            return ExitCode::FAILURE;
                        }
                    };
                    let caps = args.take_all("--cap");
                    let caller = args
                        .take("--caller")
                        .unwrap_or_else(|| "fabric-host-argv".to_string());
                    let resp = dispatch(&host, &caller, caps, &codon, &op, input);
                    let ok = resp["ok"].as_bool().unwrap_or(false);
                    print_json(&resp);
                    if ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    }
                }
                _ => {
                    // serve: stdin JSONL, one response line per request.
                    let stdin = std::io::stdin();
                    let mut out = std::io::stdout().lock();
                    for line in stdin.lock().lines() {
                        let Ok(line) = line else { break };
                        if line.trim().is_empty() {
                            continue;
                        }
                        let resp = dispatch_line(&host, &line);
                        let _ = writeln!(out, "{}", serde_json::to_string(&resp).unwrap());
                        let _ = out.flush();
                    }
                    ExitCode::SUCCESS
                }
            }
        }
        "infer" => {
            let (Some(base_url), Some(model), Some(prompt)) = (
                args.take("--base-url"),
                args.take("--model"),
                args.take("--prompt"),
            ) else {
                return usage();
            };
            let max_tokens = args
                .take("--max-tokens")
                .and_then(|v| v.parse::<u32>().ok());
            let timeout_ms = args
                .take("--timeout-ms")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(60_000);
            let run = async move {
                let endpoint = EndpointId::new("fabric-host-local")
                    .map_err(|e| format!("endpoint id: {e:?}"))?;
                let model_id =
                    ModelId::new(model.clone()).map_err(|e| format!("model id: {e:?}"))?;
                let config = LocalAdapterConfig::new(base_url, endpoint, model_id.clone())
                    .map_err(|e| e.to_string())?;
                let adapter = LocalAdapter::new(config).map_err(|e| e.to_string())?;
                adapter.health_probe().await.map_err(|e| e.to_string())?;
                let resp = adapter
                    .infer(
                        InferenceRequest {
                            prompt,
                            model: model_id,
                            max_tokens,
                            structured_output: false,
                            timeout_ms,
                            credential: None,
                        },
                        &CancellationToken::new(),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                Ok::<Value, String>(json!({
                    "ok": true,
                    "endpoint": adapter.endpoint_id().as_str(),
                    "request_id": resp.request_id,
                    "raw_body": resp.raw_body,
                    "finish_reason": resp.finish_reason,
                    "usage": resp.usage.map(|u| json!({
                        "input_tokens": u.input_tokens,
                        "output_tokens": u.output_tokens,
                    })),
                }))
            };
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    print_json(&json!({"ok": false, "error": format!("runtime: {e}")}));
                    return ExitCode::FAILURE;
                }
            };
            match runtime.block_on(run) {
                Ok(v) => {
                    print_json(&v);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    print_json(&json!({"ok": false, "error": e}));
                    ExitCode::FAILURE
                }
            }
        }
        _ => usage(),
    }
}
