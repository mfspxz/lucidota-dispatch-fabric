//! Production composition root for the dispatch fabric (nim296 rows
//! 49–55 wire/production-E2E tranche).
//!
//! This crate is the non-test consumer the fabric was missing:
//! - it registers the four fabric organelles (`fp` spec, `fe` dispatch,
//!   `fv` verify, `fb` driver) into a live [`organelle_host::Host`]
//!   (row 55: previously `register_all` had only test callers);
//! - it serves one real command through two transports — one-shot argv
//!   and stdin JSONL — both landing on the same host dispatch, so the
//!   same command yields the same output and the same stable
//!   input/output receipt hashes on either transport (receipt ids
//!   themselves differ: they chain seq/ts/prev by design);
//! - it consumes `fabric-adapters` (row 53: previously no non-test
//!   consumer crate) via the local OpenAI-compatible adapter. The base
//!   URL is always operator-supplied; no provider is hardcoded and no
//!   credential is accepted on the command line.
//!
//! Authority: capabilities are explicit per invocation (`--cap` /
//! `"capabilities"`), defaulting to none. A write op without its
//! capability is denied by the host before the handler runs, and the
//! denial itself is receipted — refusal without a receipt is a bug.

use organelle_host::{CallContext, Host};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// Build a live host with fp/fe/fv/fb registered. When `receipt_log`
/// is given, the durable receipt chain is attached first (write root =
/// the log's parent directory) so every invocation — including
/// denials — is fsync'd before its receipt id is returned, and a
/// restarted process recovers and extends the same chain.
pub fn build_host(receipt_log: Option<&Path>) -> Result<Arc<Host>, String> {
    let host = Host::new();
    if let Some(path) = receipt_log {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let parent = std::fs::canonicalize(&parent).unwrap_or(parent);
        host.set_write_roots(vec![parent])?;
        let raw = path.to_string_lossy().to_string();
        host.enable_receipt_log(&raw)?;
    }
    fabric_organelle::register_all(&host)?;
    Ok(host)
}

/// Dispatch one command on the host and render the transport-neutral
/// response envelope. Both transports (argv, stdin JSONL) call exactly
/// this, which is what makes their receipts comparable.
pub fn dispatch(
    host: &Arc<Host>,
    caller: &str,
    capabilities: Vec<String>,
    codon: &str,
    op: &str,
    input: Value,
) -> Value {
    let ctx = CallContext::new(caller.to_string(), capabilities);
    match host.call(&ctx, codon, op, input) {
        Ok(ok) => {
            let receipt = host.receipt_by_id(&ok.receipt_id);
            json!({
                "ok": true,
                "verdict": "Ok",
                "codon": codon,
                "op": op,
                "receipt_id": ok.receipt_id,
                "input_hash": receipt.as_ref().map(|r| r.input_hash.clone()),
                "output_hash": receipt.as_ref().map(|r| r.output_hash.clone()),
                "output": ok.output,
            })
        }
        Err(e) => {
            let receipt = host.receipt_by_id(&e.receipt_id);
            json!({
                "ok": false,
                "verdict": format!("{:?}", e.verdict),
                "codon": codon,
                "op": op,
                "receipt_id": e.receipt_id,
                "input_hash": receipt.as_ref().map(|r| r.input_hash.clone()),
                "output_hash": receipt.as_ref().map(|r| r.output_hash.clone()),
                "error": e.reason,
            })
        }
    }
}

/// Parse one stdin-JSONL request line:
/// `{"codon":"fp","op":"parse_spec","input":{...},
///   "capabilities":["fe.write"],"caller":"operator"}`
/// Malformed lines are a typed rejection, never a silent skip and
/// never fatal to the serve loop.
pub fn dispatch_line(host: &Arc<Host>, line: &str) -> Value {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return json!({"ok": false, "verdict": "Rejected",
                          "error": format!("malformed JSON line: {e}")})
        }
    };
    let (Some(codon), Some(op)) = (
        req.get("codon").and_then(Value::as_str),
        req.get("op").and_then(Value::as_str),
    ) else {
        return json!({"ok": false, "verdict": "Rejected",
                      "error": "request requires string codon and op"});
    };
    let input = req.get("input").cloned().unwrap_or_else(|| json!({}));
    let capabilities = req
        .get("capabilities")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let caller = req
        .get("caller")
        .and_then(Value::as_str)
        .unwrap_or("fabric-host-stdin");
    dispatch(host, caller, capabilities, codon, op, input)
}
