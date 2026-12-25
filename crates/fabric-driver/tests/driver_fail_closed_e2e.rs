//! Row 52 integration (nim296): Driver::new fail-closed contract through the
//! public API. Degraded mode (no verifiers) requires explicit opt-in; a
//! configured-but-unloadable verifiers_path refuses construction instead of
//! silently degrading; unbounded/missing-manifest configs refuse.
use fabric_driver::{Driver, DriverConfig};
use std::path::PathBuf;

fn cfg(root: &std::path::Path) -> DriverConfig {
    let manifest = root.join("manifest.json");
    std::fs::write(&manifest, "{}").unwrap();
    DriverConfig {
        manifest_path: manifest,
        work_root: root.join("work"),
        max_waves: 1,
        wave_timeout_ms: 1000,
        verifiers_path: None,
        allow_degraded: false,
    }
}

#[test]
fn driver_construction_fails_closed() {
    let root = std::env::temp_dir().join(format!("fabric-driver-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // No verifiers + no opt-in: refused (gates would follow unverified claims).
    let err = Driver::new(cfg(&root)).err().expect("degraded refused");
    assert!(format!("{err:?}").contains("allow_degraded"), "{err:?}");

    // Explicit opt-in constructs.
    let mut c = cfg(&root);
    c.allow_degraded = true;
    assert!(Driver::new(c).is_ok());

    // Configured but missing verifiers file: refused, never silent degrade,
    // even with allow_degraded set.
    let mut c = cfg(&root);
    c.allow_degraded = true;
    c.verifiers_path = Some(root.join("absent-verifiers.json"));
    assert!(Driver::new(c).is_err(), "unloadable verifiers_path must refuse");

    // Garbage verifiers file: refused.
    let bad = root.join("verifiers.json");
    std::fs::write(&bad, "not json").unwrap();
    let mut c = cfg(&root);
    c.verifiers_path = Some(bad);
    assert!(Driver::new(c).is_err());

    // No unbounded mode; missing manifest refused.
    let mut c = cfg(&root);
    c.allow_degraded = true;
    c.max_waves = 0;
    assert!(Driver::new(c).is_err());
    let mut c = cfg(&root);
    c.allow_degraded = true;
    c.manifest_path = PathBuf::from("/nonexistent/manifest.json");
    assert!(Driver::new(c).is_err());

    let _ = std::fs::remove_dir_all(&root);
}
