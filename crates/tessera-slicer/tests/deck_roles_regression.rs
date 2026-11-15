use std::env;
use std::process::Command;

#[test]
fn deck_41_45_role4_frac_and_ds_ok() {
    // Locate the benchy fixture
    let repo_root = env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice".to_string());
    let stl_path = format!("{}/../../tests/fixtures/3d_benchy.stl", repo_root);
    let stl_path = std::path::Path::new(&stl_path);
    assert!(
        stl_path.exists(),
        "benchy fixture not found at {stl_path:?}"
    );

    // Run audit_print with full layer beads
    let output = Command::new("cargo")
        .args(&[
            "run",
            "--release",
            "-p",
            "vectra-cli",
            "--example",
            "audit_print",
        ])
        .env("VECTRA_FULL_LAYER_BEADS", "1")
        .arg(stl_path)
        .arg("fast prototype, structural")
        .output()
        .expect("failed to spawn cargo run");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // The example must exit 0 for OW/DS to pass
    assert!(
        output.status.success(),
        "audit_print failed\nstdout:\n{}\nstderr:\n{}",
        stdout,
        stderr
    );

    // Ensure outer-wall and deck-solid invariants are reported as PASS
    assert!(
        stderr.contains("outer-wall invariant: PASS"),
        "OW invariant not passed: {stderr}"
    );
    assert!(
        stderr.contains("deck-solid invariant: PASS"),
        "DS invariant not passed: {stderr}"
    );
}
