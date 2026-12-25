//! Row 55 integration: register_all against the CURRENT organelle_host
//! (organelles/crates/organelle-host), not the old organelle-core that
//! fabric-organelles targets. Rows 53/54 ride along: fv is fabric-verify,
//! fe/fp/fb cover dispatch/spec/driver; adapters (53) remain own-tree.
use fabric_organelle::register_all;
use organelle_host::{CallContext, Host};
use serde_json::json;

#[test]
fn register_all_on_current_host_end_to_end() {
    let host = Host::new();
    let codons = register_all(&host).expect("register_all");
    assert_eq!(codons, vec!["fp", "fe", "fv", "fb"]);
    for c in ["fp", "fe", "fv", "fb"] {
        assert!(host.list_manifests().iter().any(|m| m.codon == c), "codon {c} listed");
    }
    // Duplicate registration must fail loudly, not silently overwrite.
    assert!(register_all(&host).is_err(), "second register_all rejected");

    // Write op without capability: denied by current host grant check.
    let bare = CallContext::new("wave3-8", vec![]);
    assert!(host.call(&bare, "fe", "acquire", json!({"endpoint":"ep1"})).is_err());

    // With capability: acquire/inflight/release roundtrip + receipt chain.
    let w = CallContext::new("wave3-8", vec!["fe.write".to_string()]);
    let a = host.call(&w, "fe", "acquire", json!({"endpoint":"ep1"})).expect("acquire");
    assert_eq!(a.output["count"], 1);
    assert!(!a.receipt_id.is_empty(), "receipt id present");
    let r = host.call(&w, "fe", "release", json!({"endpoint":"ep1"})).expect("release");
    assert_eq!(r.output["count"], 0);
    host.verify_chain().expect("receipt chain verifies");

    // Row 54 surface: fabric-verify parse-only, garbage rejected, and no
    // verified-trust claim is produced from an unverified envelope.
    assert!(host.call(&bare, "fv", "parse_dsse_envelope", json!({"json":"{}"})).is_err());
}

#[test]
fn register_all_is_atomic_when_a_codon_is_taken() {
    use fabric_organelle::FabricSpec;
    use std::sync::Arc;
    let host = Host::new();
    host.register(Arc::new(FabricSpec)).expect("fp alone");
    // register_all must refuse without registering fe/fv/fb.
    assert!(register_all(&host).is_err());
    let codons: Vec<String> = host.list_manifests().iter().map(|m| m.codon.clone()).collect();
    assert_eq!(codons, vec!["fp".to_string()], "no partial registration: {codons:?}");
}
