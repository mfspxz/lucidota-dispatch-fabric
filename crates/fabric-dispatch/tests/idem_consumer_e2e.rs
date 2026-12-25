//! Row 49 integration (nim296 C1 reverify + C2 adversarial): consumer-shaped
//! exercise of DurableEffectLog through the public API only. Two independent
//! handles on one file simulate two processes; the stale handle must never
//! be handed FirstTime for an effect the other handle reserved/confirmed —
//! that is the duplicate-send bug this module exists to prevent.
use fabric_dispatch::idem::{
    DurableEffectLog, EffectKind, EffectReceipt, IdempotencyLog, IdempotentOutcome,
};
use fabric_types::TaskId;

#[test]
fn stale_second_handle_never_gets_first_time() {
    let dir = std::env::temp_dir().join(format!("fabric-idem-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("effects.jsonl");

    // Key derivation is deterministic across processes/restarts.
    let k1 = IdempotencyLog::derive_key("sha256:abc123", EffectKind::ExternalPost, 1).unwrap();
    let k2 = IdempotencyLog::derive_key("sha256:abc123", EffectKind::ExternalPost, 1).unwrap();
    assert_eq!(k1, k2);
    let k_attempt2 =
        IdempotencyLog::derive_key("sha256:abc123", EffectKind::ExternalPost, 2).unwrap();
    assert_ne!(k1, k_attempt2, "attempt is part of the key");

    let mut a = DurableEffectLog::open(&path).unwrap();
    let mut b = DurableEffectLog::open(&path).unwrap(); // opened before A reserves: stale

    assert_eq!(
        a.reserve(k1.clone(), EffectKind::ExternalPost, TaskId::new("T049").unwrap(), 1, 1000)
            .unwrap(),
        IdempotentOutcome::FirstTime
    );
    // Adversarial: stale B reserving the same key gets UNKNOWN, not FirstTime.
    assert_eq!(
        b.reserve(k1.clone(), EffectKind::ExternalPost, TaskId::new("T049").unwrap(), 1, 2000)
            .unwrap(),
        IdempotentOutcome::ReservedUnknown { reserved_ms: 1000 },
        "original reservation stands; B must reconcile, not re-send"
    );

    let receipt = EffectReceipt::new(
        k1.clone(),
        EffectKind::ExternalPost,
        TaskId::new("T049").unwrap(),
        1,
        3000,
        "sha256:result",
    )
    .unwrap();
    a.confirm(receipt.clone(), Some("provider:msg-49".to_string())).unwrap();

    // Stale B again: reserve path refreshes under lock and reports the
    // performed effect with A's receipt — never FirstTime.
    match b
        .reserve(k1.clone(), EffectKind::ExternalPost, TaskId::new("T049").unwrap(), 1, 4000)
        .unwrap()
    {
        IdempotentOutcome::AlreadyPerformed(got) => {
            assert_eq!(got.result_digest, "sha256:result");
        }
        other => panic!("expected AlreadyPerformed for stale handle, got {other:?}"),
    }
    // Conflicting confirm from B (different result = second send) refused.
    let mut conflicting = receipt.clone();
    conflicting.result_digest = "sha256:second-send".to_string();
    assert!(b.confirm(conflicting, None).is_err());

    // Fresh reopen sees exactly one proven effect.
    let c = DurableEffectLog::open(&path).unwrap();
    assert_eq!(c.len(), 1);
    assert!(matches!(c.check(&k1), IdempotentOutcome::AlreadyPerformed(_)));
    let _ = std::fs::remove_dir_all(&dir);
}
