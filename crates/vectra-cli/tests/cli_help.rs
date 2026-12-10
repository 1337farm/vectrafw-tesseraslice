use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn vectra_cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_vectra-cli")
}

fn fresh_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock must be after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "vectra-cli-help-{}-{}-{}",
        label,
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).expect("temp dir must be created");
    dir
}

#[test]
fn global_help_flags_exit_zero_and_list_commands() {
    for flag in ["--help", "-h", "help"] {
        let out = Command::new(vectra_cli_bin())
            .arg(flag)
            .output()
            .expect("vectra-cli must execute");
        assert!(
            out.status.success(),
            "flag `{}` must exit 0 (got {:?}, stderr={})",
            flag,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stdout.contains("Usage: vectra-cli"),
            "stdout for `{}` missing usage header: {}",
            flag,
            stdout
        );
        assert!(
            stdout.contains("package-fw") && stdout.contains("slice") && stdout.contains("ledger"),
            "stdout for `{}` missing expected subcommands: {}",
            flag,
            stdout
        );
        assert!(
            stderr.is_empty(),
            "stderr for `{}` must be empty, got: {}",
            flag,
            stderr
        );
    }
}

#[test]
fn package_fw_help_is_side_effect_free() {
    let cases: &[(&str, &[&str])] = &[
        ("long-flag", &["package-fw", "--help"]),
        ("short-flag", &["package-fw", "-h"]),
        ("with-path-and-help", &["package-fw", "should_not_exist.ufp", "--help"]),
        ("with-path-and-short-help", &["package-fw", "should_not_exist.ufp", "-h"]),
    ];

    for (label, args) in cases {
        let dir = fresh_temp_dir(label);
        let out = Command::new(vectra_cli_bin())
            .args(*args)
            .current_dir(&dir)
            .output()
            .expect("vectra-cli must execute");
        let entries: Vec<_> = fs::read_dir(&dir)
            .expect("temp dir must be readable")
            .collect();
        fs::remove_dir_all(&dir).expect("temp dir must be removed");

        assert!(
            out.status.success(),
            "case `{}` must exit 0 (got {:?}, stderr={})",
            label,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stdout.contains("Usage: vectra-cli package-fw <output.ufp>"),
            "case `{}` stdout missing usage: {}",
            label,
            stdout
        );
        assert!(
            stderr.is_empty(),
            "case `{}` stderr must be empty, got: {}",
            label,
            stderr
        );
        assert!(
            entries.is_empty(),
            "case `{}` must be side-effect-free (no files written), found {} entries",
            label,
            entries.len()
        );
    }
}

#[test]
fn package_fw_missing_output_exits_nonzero() {
    let dir = fresh_temp_dir("missing-output");
    let out = Command::new(vectra_cli_bin())
        .arg("package-fw")
        .current_dir(&dir)
        .output()
        .expect("vectra-cli must execute");
    let entries: Vec<_> = fs::read_dir(&dir)
        .expect("temp dir must be readable")
        .collect();
    fs::remove_dir_all(&dir).expect("temp dir must be removed");

    assert!(!out.status.success(), "missing output must exit non-zero");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Usage: vectra-cli package-fw <output.ufp>"),
        "stderr missing usage: {}",
        stderr
    );
    assert!(entries.is_empty(), "failed invocation must write no files");
}

#[test]
fn unknown_command_still_exits_nonzero() {
    let out = Command::new(vectra_cli_bin())
        .arg("definitely-not-a-command")
        .output()
        .expect("vectra-cli must execute");
    assert!(!out.status.success(), "unknown command must exit non-zero");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Unknown command: 'definitely-not-a-command'"),
        "stderr missing unknown-command message: {}",
        stderr
    );
}
