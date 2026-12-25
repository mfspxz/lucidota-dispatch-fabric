//! dispatch-fabric capability organelles (wave-4a migration).
//!
//! Four organelles over the fabric's real capability units. The pre-existing
//! `fabric-organelles` crate targets the OLD organelle-core and is left
//! untouched; this crate targets the current organelle-host.

use fabric_dispatch::dispatch::{ConcurrencyCaps, InFlightLedger};
use fabric_dispatch::envelope::{create_envelope, DispatchEnvelope, EnvelopeLimits};
use fabric_driver::{Driver, DriverConfig};
use fabric_spec::parser::parse_spec;
use fabric_spec::planner::{to_task_contract, PlannedTask};
use fabric_spec::validate::validate_contract;
use fabric_types::contract::TaskContract;
use fabric_types::provider::EndpointId;
use fabric_types::SpecId;
use fabric_verify::attest::{parse_dsse_envelope, parse_statement, statement_digest};
use fabric_verify::verdict::{PredicateVerdict, VerdictBuilder};
use organelle_host::{CallContext, HostRef, Organelle, OrganelleError};
use organelle_manifest::{
    Authority, Contract, MutationClass, OrganelleManifest, ReceiptPolicy, Transport, Valence,
    MANIFEST_SCHEMA_VERSION,
};
use serde_json::Value;
use std::sync::Arc;

fn base_manifest(
    name: &str,
    codon: &str,
    description: &str,
    contracts: Vec<Contract>,
) -> OrganelleManifest {
    OrganelleManifest {
        schema_version: MANIFEST_SCHEMA_VERSION.to_string(),
        name: name.to_string(),
        codon: codon.to_string(),
        version: "0.1.0".to_string(),
        description: description.to_string(),
        contracts,
        authority: Authority {
            mutation_class: MutationClass::ReadOnly,
            declared_valence: Valence::Candidate,
            required_capability: None,
            granted_capabilities: Vec::new(),
        },
        transports: vec![Transport::Native],
        receipt_policy: ReceiptPolicy {
            content_addressed: true,
            algorithm: "sha256".to_string(),
            chain: true,
        },
    }
}

fn contract(op: &str, description: &str, schema: Value) -> Contract {
    Contract {
        op: op.to_string(),
        description: description.to_string(),
        input_schema: schema,
        mutation_class: None,
        required_capability: None,
    }
}

fn wcontract(op: &str, description: &str, schema: Value, cap: &str) -> Contract {
    Contract {
        op: op.to_string(),
        description: description.to_string(),
        input_schema: schema,
        mutation_class: Some(MutationClass::Write),
        required_capability: Some(cap.to_string()),
    }
}

fn get_str(input: &Value, key: &str) -> Result<String, OrganelleError> {
    input
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| OrganelleError::failed(format!("missing '{key}'")))
}

fn jget<T: serde::de::DeserializeOwned>(input: &Value, key: &str) -> Result<T, OrganelleError> {
    input
        .get(key)
        .ok_or_else(|| OrganelleError::failed(format!("missing '{key}'")))
        .and_then(|v| serde_json::from_value(v.clone()).map_err(|e| OrganelleError::failed(format!("bad '{key}': {e}"))))
}

// ---------------------------------------------------------------------------
// fp: fabric-spec — parse / validate / plan work-order specs (pure, Proven)
// ---------------------------------------------------------------------------

pub struct FabricSpec;

pub fn fp_manifest() -> OrganelleManifest {
    base_manifest(
        "fabric-spec",
        "fp",
        "Work-order spec parsing, contract validation, task planning (pure)",
        vec![
            contract("parse_spec", "Parse a master spec text into a ParsedSpec",
                serde_json::json!({"type":"object","required":["text","revision"],"properties":{"text":{"type":"string"},"revision":{"type":"string"}}})),
            contract("validate_contract", "Validate a TaskContract against spec invariants",
                serde_json::json!({"type":"object","required":["contract"],"properties":{"contract":{"type":"object"}}})),
            contract("to_task_contract", "Convert a PlannedTask into a TaskContract",
                serde_json::json!({"type":"object","required":["task","spec_revision"],"properties":{"task":{"type":"object"},"spec_revision":{"type":"string"}}})),
        ],
    )
}

impl Organelle for FabricSpec {
    fn manifest(&self) -> OrganelleManifest {
        fp_manifest()
    }

    fn handle(
        &self,
        _ctx: &CallContext,
        _host: &dyn HostRef,
        op: &str,
        input: Value,
    ) -> Result<Value, OrganelleError> {
        match op {
            "parse_spec" => {
                let spec = parse_spec(&get_str(&input, "text")?, SpecId::new(&get_str(&input, "revision")?).map_err(|e| OrganelleError::failed(format!("{e:?}")))?)
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "spec": serde_json::to_value(&spec).unwrap() }))
            }
            "validate_contract" => {
                let c: TaskContract = jget(&input, "contract")?;
                validate_contract(&c).map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "valid": true }))
            }
            "to_task_contract" => {
                let t: PlannedTask = jget(&input, "task")?;
                let c = to_task_contract(&t, &get_str(&input, "spec_revision")?)
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "contract": serde_json::to_value(&c).unwrap() }))
            }
            _ => Err(OrganelleError::not_found(format!("unknown op '{op}'"))),
        }
    }
}

// ---------------------------------------------------------------------------
// fx: fabric-dispatch — envelopes + in-flight concurrency ledger
// ---------------------------------------------------------------------------

pub struct FabricDispatch {
    ledger: std::sync::Mutex<InFlightLedger>,
    #[allow(dead_code)]
    caps: ConcurrencyCaps,
}

impl FabricDispatch {
    pub fn new() -> Self {
        Self {
            ledger: std::sync::Mutex::new(InFlightLedger::new()),
            caps: ConcurrencyCaps::new(8, 2),
        }
    }
}

pub fn fe_manifest() -> OrganelleManifest {
    let mut m = base_manifest(
        "fabric-dispatch",
        "fe",
        "Dispatch envelopes + in-flight concurrency ledger",
        vec![
            contract("create_envelope", "Build a dispatch envelope for one task attempt",
                serde_json::json!({"type":"object","required":["contract","prompt_digest","endpoint","workspace","attempt"],"properties":{"contract":{"type":"object"},"prompt_digest":{"type":"string"},"endpoint":{"type":"string"},"timeout_ms":{"type":"integer"},"max_tokens":{"type":"integer"},"workspace":{"type":"string"},"output_schema":{"type":"object"},"attempt":{"type":"integer"}}})),
            contract("envelope_digest", "Content digest of a dispatch envelope",
                serde_json::json!({"type":"object","required":["envelope"],"properties":{"envelope":{"type":"object"}}})),
            wcontract("acquire", "Acquire an in-flight slot for an endpoint",
                serde_json::json!({"type":"object","required":["endpoint"],"properties":{"endpoint":{"type":"string"}}}), "fe.write"),
            wcontract("release", "Release an in-flight slot",
                serde_json::json!({"type":"object","required":["endpoint"],"properties":{"endpoint":{"type":"string"}}}), "fe.write"),
            contract("inflight", "Current in-flight counts",
                serde_json::json!({"type":"object","properties":{},"required":[]})),
        ],
    );
    m.authority.declared_valence = Valence::Candidate;
    m
}

impl Organelle for FabricDispatch {
    fn manifest(&self) -> OrganelleManifest {
        fe_manifest()
    }

    fn handle(
        &self,
        _ctx: &CallContext,
        _host: &dyn HostRef,
        op: &str,
        input: Value,
    ) -> Result<Value, OrganelleError> {
        match op {
            "create_envelope" => {
                let contract: TaskContract = jget(&input, "contract")?;
                let endpoint = EndpointId::new(&get_str(&input, "endpoint")?)
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                let env = create_envelope(
                    contract,
                    get_str(&input, "prompt_digest")?,
                    endpoint,
                    EnvelopeLimits {
                        timeout_ms: input.get("timeout_ms").and_then(|v| v.as_u64()).unwrap_or(600_000),
                        max_tokens: input.get("max_tokens").and_then(|v| v.as_u64()).unwrap_or(8192) as u32,
                    },
                    get_str(&input, "workspace")?,
                    input.get("output_schema").cloned().unwrap_or(serde_json::json!({"type":"object"})),
                    input.get("attempt").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                )
                .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "envelope": serde_json::to_value(&env).unwrap() }))
            }
            "envelope_digest" => {
                let env: DispatchEnvelope = jget(&input, "envelope")?;
                Ok(serde_json::json!({ "digest": env.envelope_digest() }))
            }
            "acquire" => {
                let ep = EndpointId::new(&get_str(&input, "endpoint")?)
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                let mut l = self.ledger.lock().map_err(|_| OrganelleError::failed("ledger lock poisoned"))?;
                l.acquire(&ep);
                Ok(serde_json::json!({ "count": l.count(&ep) }))
            }
            "release" => {
                let ep = EndpointId::new(&get_str(&input, "endpoint")?)
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                let mut l = self.ledger.lock().map_err(|_| OrganelleError::failed("ledger lock poisoned"))?;
                l.release(&ep).map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "count": l.count(&ep) }))
            }
            "inflight" => {
                let l = self.ledger.lock().map_err(|_| OrganelleError::failed("ledger lock poisoned"))?;
                Ok(serde_json::json!({ "global": l.global() }))
            }
            _ => Err(OrganelleError::not_found(format!("unknown op '{op}'"))),
        }
    }
}

// ---------------------------------------------------------------------------
// fv: fabric-verify — attestation parsing + verdict receipts
// ---------------------------------------------------------------------------

pub struct FabricVerify;

pub fn fv_manifest() -> OrganelleManifest {
    base_manifest(
        "fabric-verify",
        "fv",
        "Evidence verification: in-toto/DSSE attestation parsing + predicate verdicts",
        vec![
            contract("parse_statement", "Parse an in-toto statement from JSON bytes",
                serde_json::json!({"type":"object","required":["json"],"properties":{"json":{"type":"string"}}})),
            contract("parse_dsse_envelope", "Parse a DSSE envelope from JSON",
                serde_json::json!({"type":"object","required":["json"],"properties":{"json":{"type":"string"}}})),
            contract("statement_digest", "Content digest of an in-toto statement",
                serde_json::json!({"type":"object","required":["statement"],"properties":{"statement":{"type":"object"}}})),
            contract("verdict", "Record predicate verdicts and finalize a VerdictReceipt",
                serde_json::json!({"type":"object","required":["requirement_id","predicate_ids","records"],"properties":{"requirement_id":{"type":"string"},"predicate_ids":{"type":"array","items":{"type":"string"}},"records":{"type":"array","items":{"type":"object"}}}})),
        ],
    )
}

impl Organelle for FabricVerify {
    fn manifest(&self) -> OrganelleManifest {
        fv_manifest()
    }

    fn handle(
        &self,
        _ctx: &CallContext,
        _host: &dyn HostRef,
        op: &str,
        input: Value,
    ) -> Result<Value, OrganelleError> {
        match op {
            "parse_statement" => {
                let stmt = parse_statement(get_str(&input, "json")?.as_bytes())
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "statement": serde_json::to_value(&stmt).unwrap() }))
            }
            "parse_dsse_envelope" => {
                let env = parse_dsse_envelope(get_str(&input, "json")?.as_bytes())
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "envelope": serde_json::to_value(&env).unwrap() }))
            }
            "statement_digest" => {
                let stmt: fabric_verify::attest::IntotoStatement = jget(&input, "statement")?;
                Ok(serde_json::json!({ "digest": statement_digest(&stmt) }))
            }
            "verdict" => {
                let mut b = VerdictBuilder::expect_predicates(
                    get_str(&input, "requirement_id")?,
                    input.get("predicate_ids")
                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                        .unwrap_or_default(),
                )
                .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                let records: Vec<PredicateVerdict> = input.get("records")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                for r in records {
                    b.record(r).map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                }
                let receipt = b.finalize().map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "receipt": serde_json::to_value(&receipt).unwrap() }))
            }
            _ => Err(OrganelleError::not_found(format!("unknown op '{op}'"))),
        }
    }
}

// ---------------------------------------------------------------------------
// fw: fabric-driver — work-order execution driver (heavyweight)
// ---------------------------------------------------------------------------

pub struct FabricDriver;

pub fn fb_manifest() -> OrganelleManifest {
    let mut m = base_manifest(
        "fabric-driver",
        "fb",
        "Work-order execution driver: validate config, run waves (heavyweight)",
        vec![
            contract("validate", "Validate a driver config (manifest exists, DAG builds)",
                serde_json::json!({"type":"object","required":["manifest_path","work_root"],"properties":{"manifest_path":{"type":"string"},"work_root":{"type":"string"},"max_waves":{"type":"integer"},"wave_timeout_ms":{"type":"integer"}}})),
            wcontract("run", "Execute the full driver run: workspaces, waves, receipts (heavyweight)",
                serde_json::json!({"type":"object","required":["manifest_path","work_root"],"properties":{"manifest_path":{"type":"string"},"work_root":{"type":"string"},"max_waves":{"type":"integer"},"wave_timeout_ms":{"type":"integer"}}}), "fb.run"),
        ],
    );
    m.authority.declared_valence = Valence::Candidate;
    m
}

fn driver_config(input: &Value) -> Result<DriverConfig, OrganelleError> {
    Ok(DriverConfig {
        manifest_path: get_str(input, "manifest_path")?.into(),
        work_root: get_str(input, "work_root")?.into(),
        max_waves: input.get("max_waves").and_then(|v| v.as_u64()).unwrap_or(10) as u32,
        wave_timeout_ms: input.get("wave_timeout_ms").and_then(|v| v.as_u64()).unwrap_or(0),
        verifiers_path: input.get("verifiers_path").and_then(|v| v.as_str()).map(|s| s.into()),
        allow_degraded: input.get("allow_degraded").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

impl Organelle for FabricDriver {
    fn manifest(&self) -> OrganelleManifest {
        fb_manifest()
    }

    fn handle(
        &self,
        _ctx: &CallContext,
        _host: &dyn HostRef,
        op: &str,
        input: Value,
    ) -> Result<Value, OrganelleError> {
        match op {
            "validate" => {
                Driver::new(driver_config(&input)?)
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "valid": true }))
            }
            "run" => {
                let driver = Driver::new(driver_config(&input)?)
                    .map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                let report = driver.run().map_err(|e| OrganelleError::failed(format!("{e:?}")))?;
                Ok(serde_json::json!({ "report": serde_json::to_value(&report).unwrap() }))
            }
            _ => Err(OrganelleError::not_found(format!("unknown op '{op}'"))),
        }
    }
}

// ---------------------------------------------------------------------------
// registration
// ---------------------------------------------------------------------------

/// Register all four organelles on a host. Returns the codons registered.
pub fn register_all(host: &Arc<organelle_host::Host>) -> Result<Vec<String>, String> {
    // Atomicity guard: refuse before registering anything if any codon is
    // already taken, so a failed register_all never leaves a partial set
    // (fp live, fe/fv/fb missing) that a retry then cannot repair.
    let existing: Vec<String> = host.list_manifests().iter().map(|m| m.codon.clone()).collect();
    for codon in ["fp", "fe", "fv", "fb"] {
        if existing.iter().any(|c| c == codon) {
            return Err(format!("{codon} already registered; register_all refused, nothing registered"));
        }
    }
    for (org, codon) in [
        (Arc::new(FabricSpec) as Arc<dyn Organelle>, "fp"),
        (Arc::new(FabricDispatch::new()) as Arc<dyn Organelle>, "fe"),
        (Arc::new(FabricVerify) as Arc<dyn Organelle>, "fv"),
        (Arc::new(FabricDriver) as Arc<dyn Organelle>, "fb"),
    ] {
        host.register(org)
            .map_err(|e| format!("{codon} registration failed: {e:?}"))?;
    }
    Ok(vec!["fp".to_string(), "fe".to_string(), "fv".to_string(), "fb".to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use organelle_host::Host;

    struct NullHost;
    impl HostRef for NullHost {
        fn call_organelle(
            &self,
            _caller_codon: &str,
            _caller_trace: &str,
            _codon: &str,
            _op: &str,
            _input: Value,
        ) -> Result<Value, OrganelleError> {
            Err(OrganelleError::denied("null host"))
        }
        fn approve_write_path(&self, _raw: &str) -> Result<std::path::PathBuf, OrganelleError> {
            Err(OrganelleError::denied("null host"))
        }
        fn approve_egress(&self, _url: &str) -> Result<(), OrganelleError> {
            Err(OrganelleError::denied("null host"))
        }
    }

    fn ctx() -> CallContext {
        CallContext::new("test", vec![])
    }

    fn wctx(caps: &[&str]) -> CallContext {
        CallContext::new("test", caps.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn registers_all_four_on_real_host() {
        let host = Host::new();
        let codons = register_all(&host).expect("register");
        assert_eq!(codons, vec!["fp", "fe", "fv", "fb"]);
        for c in ["fp", "fe", "fv", "fb"] {
            assert!(host.list_manifests().iter().any(|m| m.codon == c), "codon {c}");
        }
    }

    #[test]
    fn dispatch_ledger_roundtrip() {
        let host = Host::new();
        register_all(&host).expect("register");
        let w = wctx(&["fe.write"]);
        let a = host.call(&w, "fe", "acquire", serde_json::json!({"endpoint":"ep1"})).expect("acquire").output;
        assert_eq!(a["count"], 1);
        let i = host.call(&w, "fe", "inflight", serde_json::json!({})).expect("inflight").output;
        assert_eq!(i["global"], 1);
        let r = host.call(&w, "fe", "release", serde_json::json!({"endpoint":"ep1"})).expect("release").output;
        assert_eq!(r["count"], 0);
        assert!(host.verify_chain().is_ok());
    }

    #[test]
    fn verify_rejects_garbage_attestation() {
        let host = Host::new();
        register_all(&host).expect("register");
        assert!(host.call(&ctx(), "fv", "parse_statement", serde_json::json!({"json":"not json"})).is_err());
        assert!(host.call(&ctx(), "fv", "parse_dsse_envelope", serde_json::json!({"json":"{}"})).is_err());
    }

    // WAVE4-4: fp/fb dispatch coverage (fe/fv already had it).
    #[test]
    fn fp_dispatch_parse_plan_validate() {
        let host = Host::new();
        register_all(&host).expect("register");
        let spec = host.call(&ctx(), "fp", "parse_spec", serde_json::json!({
            "text": "# Heading\n\nREQ: the system must boot\n", "revision": "spec-v1"}))
            .expect("parse_spec").output;
        assert!(spec["spec"].is_object(), "{spec}");
        // Negative controls: missing field and malformed revision refuse.
        assert!(host.call(&ctx(), "fp", "parse_spec",
            serde_json::json!({"text": "REQ: x\n"})).is_err());
        assert!(host.call(&ctx(), "fp", "parse_spec", serde_json::json!({
            "text": "REQ: x\n", "revision": "1bad id"})).is_err());
        // PlannedTask -> TaskContract through dispatch, then validate it.
        let task = serde_json::json!({
            "id": "T001", "class": "IMPLEMENT", "objective": "implement T001",
            "requirement_ids": ["REQ-0000000000000001"],
            "inputs": ["spec"], "outputs": ["T001.out"], "dependencies": [],
            "scope_paths": ["crates/x"],
            "acceptance": [{"description": "it works", "evidence_required": true}],
            "verifiers": ["cargo-test"]});
        let contract = host.call(&ctx(), "fp", "to_task_contract", serde_json::json!({
            "task": task, "spec_revision": "spec-v1"}))
            .expect("to_task_contract").output["contract"].clone();
        let valid = host.call(&ctx(), "fp", "validate_contract",
            serde_json::json!({"contract": contract})).expect("validate").output;
        assert_eq!(valid["valid"], true);
        // Garbage contract and unknown op refuse, never valid:true.
        assert!(host.call(&ctx(), "fp", "validate_contract",
            serde_json::json!({"contract": {"nope": 1}})).is_err());
        assert!(host.call(&ctx(), "fp", "no_such_op", serde_json::json!({})).is_err());
        assert!(host.verify_chain().is_ok());
    }

    #[test]
    fn fb_dispatch_validate_and_run_gate() {
        let host = Host::new();
        register_all(&host).expect("register");
        let root = std::env::temp_dir().join(format!("fabric-fb-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let manifest = root.join("manifest.json");
        std::fs::write(&manifest, "{}").unwrap();
        let base = serde_json::json!({
            "manifest_path": manifest.to_string_lossy(),
            "work_root": root.join("work").to_string_lossy()});
        // Degraded mode fails closed without verifiers/allow_degraded.
        assert!(host.call(&ctx(), "fb", "validate", base.clone()).is_err());
        // Explicit allow_degraded validates.
        let mut degraded = base.clone();
        degraded["allow_degraded"] = serde_json::json!(true);
        let out = host.call(&ctx(), "fb", "validate", degraded).expect("validate").output;
        assert_eq!(out["valid"], true);
        // Missing manifest refuses.
        assert!(host.call(&ctx(), "fb", "validate", serde_json::json!({
            "manifest_path": root.join("absent.json").to_string_lossy(),
            "work_root": root.join("work").to_string_lossy(),
            "allow_degraded": true})).is_err());
        // run is capability-gated by the host before the handler runs.
        let e = host.call(&ctx(), "fb", "run", base.clone()).unwrap_err();
        assert_eq!(e.verdict, organelle_host::CallVerdict::Denied);
        assert!(host.call(&ctx(), "fb", "no_such_op", serde_json::json!({})).is_err());
        assert!(host.verify_chain().is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn all_manifests_validate() {
        for m in [fp_manifest(), fe_manifest(), fv_manifest(), fb_manifest()] {
            let v = serde_json::to_value(&m).unwrap();
            organelle_manifest::validate_manifest_json(&v).expect("manifest validates");
        }
    }

    #[test]
    fn rust_manifest_matches_static_json() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../organelles");
        for (codon, m) in [("fp", fp_manifest()), ("fe", fe_manifest()), ("fv", fv_manifest()), ("fb", fb_manifest())] {
            let path = dir.join(format!("dispatch-fabric-{codon}.manifest.json"));
            let raw = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("missing static manifest {}: {e}", path.display()));
            let static_v: serde_json::Value = serde_json::from_str(&raw).expect("static JSON parses");
            assert_eq!(serde_json::to_value(&m).unwrap(), static_v, "static manifest {codon} matches");
        }
    }
}
