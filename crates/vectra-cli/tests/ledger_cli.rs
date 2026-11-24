//! End-to-end tests for `vectra-cli ledger`.
//!
//! Every test builds a throwaway repo under `target/ledger-tests/` (never
//! `/tmp`, which is a full tmpfs on the build host) and drives the real binary.
//! The fixtures are small ledgers with the same grammar quirks as the real one:
//! free-text statuses, a non-adjacent VERIFIED addendum, a mid-file EOF marker,
//! a fenced code block, and a duplicate ID.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_vectra-cli");

struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ledger-tests");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = base.join(format!("{}-{}-{}", name, std::process::id(), nanos));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("docs/development")).unwrap();
        fs::create_dir_all(dir.join("claims")).unwrap();
        fs::write(
            dir.join("docs/development/LEDGER_COMPACTIONS.jsonl"),
            b"",
        )
        .unwrap();
        Self { dir }
    }

    fn ledger(&self) -> PathBuf {
        self.dir.join("docs/development/CLAIMS_LEDGER.md")
    }

    fn jsonl(&self) -> PathBuf {
        self.dir.join("claims/claims.jsonl")
    }

    fn write_fixture(&self, ledger: &str, jsonl: &str) {
        fs::write(self.ledger(), ledger).unwrap();
        fs::write(self.jsonl(), jsonl).unwrap();
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(BIN)
            .arg("ledger")
            .args(args)
            .arg("--repo-root")
            .arg(&self.dir)
            .env("CLAIMS_LEDGER", self.ledger())
            .env("CLAIMS_JSONL", self.jsonl())
            .output()
            .expect("run vectra-cli")
    }

    fn run_env(&self, args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
        let mut cmd = Command::new(BIN);
        cmd.arg("ledger")
            .args(args)
            .arg("--repo-root")
            .arg(&self.dir)
            .env("CLAIMS_LEDGER", self.ledger())
            .env("CLAIMS_JSONL", self.jsonl());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.output().expect("run vectra-cli")
    }

    fn run_with_fake_cli(&self, args: &[&str], fake: &Path, log: &Path) -> std::process::Output {
        self.run_env(
            args,
            &[
                ("CLAIMS_CLI", fake.to_str().unwrap()),
                ("CLAIMS_STATUS_LOG", log.to_str().unwrap()),
            ],
        )
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn stdout(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn stderr(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

const LEDGER: &str = r#"# Test Claims Ledger

Preamble line.

### CLAIM-001: open claim
**Status**: CLAIMED
**Date**: 2026-11-01
**Author**: AUTO
**Files**: a.rs

Body with a fenced example:

```
### CLAIM-999: not a heading
```

### CLAIM-002: finished claim
**Status**: CLAIMED
**Date**: 2026-11-02
**Author**: AUTO
**Evidence**: gate green

### CLAIM-003: free text status
**Status**: CLAIMED (plan-first)
**Date**: 2026-11-03
**Author**: AUTO

### CLAIM-004: non-adjacent verification target
**Status**: CLAIMED
**Date**: 2026-11-04
**Author**: AUTO

### CLAIM-005: open claim before the marker
**Status**: CLAIMED
**Date**: 2026-11-05
**Author**: AUTO

*End of Claims Ledger - Append new claims sequentially. Never modify existing entries.*

### CLAIM-006: highest id stays
**Status**: CLAIMED
**Date**: 2026-11-07
**Author**: AUTO

### CLAIM-002 VERIFIED addendum (2026-11-06): done
**Status**: VERIFIED
**Evidence**: 1/1

### VERIFICATION: CLAIM-004 on 2026-11-06
**Note**: 4/4
**Verified**: true

### BROKEN-001: open defect
**Status**: CLAIMED
**Date**: 2026-11-08
**Author**: AUTO
"#;

fn fnv1a(data: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", h)
}

#[allow(clippy::too_many_arguments)]
fn jline(
    seq: u64,
    id: &str,
    rev: u64,
    status: &str,
    date: &str,
    title: &str,
    note: &str,
    prev: &str,
) -> String {
    let canon = format!(
        "\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}",
        seq, id, rev, status, date, "AUTO", title, "", "", "", note, prev
    );
    let hash = fnv1a(&canon);
    format!(
        "{{\"seq\":{},\"id\":\"{}\",\"rev\":{},\"status\":\"{}\",\"date\":\"{}\",\"author\":\"AUTO\",\"title\":\"{}\",\"files\":\"\",\"evidence\":\"\",\"depends\":\"\",\"note\":\"{}\",\"prev\":\"{}\",\"hash\":\"{}\"}}",
        seq, id, rev, status, date, title, note, prev, hash
    )
}

fn fixture_jsonl() -> String {
    let r1 = jline(1, "CLAIM-001", 1, "CLAIMED", "2026-11-01", "open claim", "", "0000000000000000");
    let r2 = jline(2, "CLAIM-002", 1, "CLAIMED", "2026-11-02", "finished claim", "", "0000000000000000");
    let h2 = fnv1a(&format!(
        "\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}",
        2, "CLAIM-002", 1, "CLAIMED", "2026-11-02", "AUTO", "finished claim", "", "", "", "", "0000000000000000"
    ));
    let r3 = jline(3, "CLAIM-002", 2, "VERIFIED", "2026-11-06", "finished claim", "1/1", &h2);
    let r4 = jline(4, "CLAIM-003", 1, "CLAIMED", "2026-11-03", "free text status", "", "0000000000000000");
    let r5 = jline(5, "CLAIM-004", 1, "CLAIMED", "2026-11-04", "verification target", "", "0000000000000000");
    let h5 = fnv1a(&format!(
        "\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}",
        5, "CLAIM-004", 1, "CLAIMED", "2026-11-04", "AUTO", "verification target", "", "", "", "", "0000000000000000"
    ));
    let r6 = jline(6, "CLAIM-004", 2, "VERIFIED", "2026-11-06", "verification target", "4/4", &h5);
    let r7 = jline(7, "CLAIM-005", 1, "CLAIMED", "2026-11-05", "open claim before the marker", "", "0000000000000000");
    let r8 = jline(8, "CLAIM-006", 1, "CLAIMED", "2026-11-07", "highest id stays", "", "0000000000000000");
    let r9 = jline(9, "BROKEN-001", 1, "CLAIMED", "2026-11-08", "open defect", "", "0000000000000000");
    [r1, r2, r3, r4, r5, r6, r7, r8, r9].join("\n") + "\n"
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn audit_reports_sizes_and_potential() {
    let repo = Repo::new("audit");
    repo.write_fixture(LEDGER, &fixture_jsonl());
    let out = repo.run(&["audit"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let s = stdout(&out);
    assert!(s.contains("compaction potential"), "{}", s);
    assert!(s.contains("CLAIM-006"), "{}", s);
    assert!(s.contains("chain OK"), "{}", s);
    let json = repo.run(&["audit", "--json"]);
    assert!(json.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(v["chain_ok"], true);
    assert!(v["movable_sections"].as_u64().unwrap() >= 4);
}

#[test]
fn compact_dry_run_changes_nothing() {
    let repo = Repo::new("dryrun");
    repo.write_fixture(LEDGER, &fixture_jsonl());
    let before = fs::read(repo.ledger()).unwrap();
    let out = repo.run(&["compact"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("would move"), "{}", stdout(&out));
    assert_eq!(fs::read(repo.ledger()).unwrap(), before);
    assert!(!repo.dir.join("docs/development/CLAIMS_INDEX.md").exists());
}

#[test]
fn compact_apply_moves_terminal_sections_and_preserves_open_claims() {
    let repo = Repo::new("apply");
    repo.write_fixture(LEDGER, &fixture_jsonl());
    let original_ledger = fs::read(repo.ledger()).unwrap();
    let original_jsonl = fs::read(repo.jsonl()).unwrap();

    let out = repo.run(&["compact", "--apply"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let s = stdout(&out);
    assert!(s.contains("ledger compacted"), "{}", s);

    let after = fs::read_to_string(repo.ledger()).unwrap();
    // Open claims stay.
    for id in ["CLAIM-001", "CLAIM-003", "CLAIM-005", "CLAIM-006", "BROKEN-001"] {
        assert!(after.contains(&format!("### {}:", id)), "{} missing", id);
    }
    // Terminal claims move.
    for id in ["CLAIM-002", "CLAIM-004"] {
        assert!(!after.contains(&format!("### {}:", id)), "{} still present", id);
    }
    // The highest ID is retained by the allocator invariant.
    assert!(after.contains("### CLAIM-006:"));
    // The fenced example did not become a section.
    assert!(after.contains("### CLAIM-999: not a heading"));
    // The mid-file EOF marker survives.
    assert!(after.contains("*End of Claims Ledger"));

    // Archive contains the exact bytes of the moved sections.
    let archive_path = fs::read_dir(repo.dir.join("docs/development"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("CLAIMS_LEDGER_ARCHIVE-"))
                .unwrap_or(false)
        })
        .expect("archive");
    let archive = fs::read(&archive_path).unwrap();
    let original = String::from_utf8_lossy(&original_ledger).to_string();
    let start = original.find("### CLAIM-002: finished claim").unwrap();
    let end = original[start..].find("### CLAIM-003:").unwrap() + start;
    let body = original[start..end].trim_end();
    assert!(String::from_utf8_lossy(&archive).contains(body));

    // JSONL is untouched by compaction.
    assert_eq!(fs::read(repo.jsonl()).unwrap(), original_jsonl);

    // Manifest + backup exist and verify.
    let manifest = fs::read_to_string(repo.dir.join("docs/development/LEDGER_COMPACTIONS.jsonl")).unwrap();
    assert!(manifest.contains("\"moves\""));
    let backup = fs::read_dir(repo.dir.join("target/ledger-backups"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        fs::read(backup.join("CLAIMS_LEDGER.md.in")).unwrap(),
        original_ledger
    );

    let verify = repo.run(&["verify-manifest"]);
    assert!(verify.status.success(), "{}", stdout(&verify));
    assert!(stdout(&verify).contains("OK"), "{}", stdout(&verify));

    // Idempotent: a second run moves nothing.
    let before_second = fs::read(repo.ledger()).unwrap();
    let second = repo.run(&["compact", "--apply"]);
    assert!(second.status.success(), "{}", stderr(&second));
    assert_eq!(fs::read(repo.ledger()).unwrap(), before_second);
}

#[test]
fn restore_reconstructs_byte_exact_preimage() {
    let repo = Repo::new("restore");
    repo.write_fixture(LEDGER, &fixture_jsonl());
    let original = fs::read(repo.ledger()).unwrap();
    let out = repo.run(&["compact", "--apply"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_ne!(fs::read(repo.ledger()).unwrap(), original);
    let manifest = fs::read_to_string(repo.dir.join("docs/development/LEDGER_COMPACTIONS.jsonl")).unwrap();
    let run = manifest
        .lines()
        .next()
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .and_then(|v| v["run"]["run"].as_str().map(|s| s.to_string()))
        .unwrap();
    let restored = repo.run(&["restore", "--run-id", &run, "--apply"]);
    assert!(restored.status.success(), "{}", stderr(&restored));
    assert_eq!(fs::read(repo.ledger()).unwrap(), original);
    let verify = repo.run(&["verify-manifest"]);
    assert!(verify.status.success(), "{}", stdout(&verify));
}

#[test]
fn status_delegates_to_claims_cli_in_order() {
    let repo = Repo::new("status");
    repo.write_fixture(LEDGER, &fixture_jsonl());
    let log = repo.dir.join("argv.log");
    let fake = repo.dir.join("fake-cli");
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho \"$@\" >> \"{}\"\nexit 0\n",
            log.display()
        ),
    )
    .unwrap();
    make_executable(&fake);

    let out = repo.run_with_fake_cli(
        &[
            "status",
            "CLAIM-005",
            "VERIFIED",
            "--note",
            "gate green",
            "--date",
            "2026-11-09",
        ],
        &fake,
        &log,
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let argv = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = argv.lines().collect();
    assert_eq!(lines.len(), 2, "{}", argv);
    assert!(lines[0].starts_with("jupdate CLAIM-005"), "{}", lines[0]);
    assert!(lines[0].contains("--status VERIFIED"));
    assert!(lines[1].starts_with("verify CLAIM-005"), "{}", lines[1]);
    assert!(lines[1].contains("--date 2026-11-09"));

    // Dry run makes no call.
    let dry = repo.run(&["status", "CLAIM-005", "VERIFIED", "--note", "x", "--dry-run"]);
    assert!(dry.status.success());
    assert!(stdout(&dry).contains("would run:"));
    assert_eq!(fs::read_to_string(&log).unwrap(), argv);
}

#[test]
fn status_rejects_bad_input() {
    let repo = Repo::new("status-bad");
    repo.write_fixture(LEDGER, &fixture_jsonl());
    let missing = repo.run(&["status", "CLAIM-999", "VERIFIED", "--note", "x"]);
    assert_eq!(missing.status.code(), Some(1));
    let bad = repo.run(&["status", "CLAIM-001", "BOGUS"]);
    assert_eq!(bad.status.code(), Some(1));
    let mismatch = repo.run(&["status", "CLAIM-001", "CLAIMED", "--if-status", "VERIFIED"]);
    assert_eq!(mismatch.status.code(), Some(4));
    let no_note = repo.run(&["status", "CLAIM-001", "VERIFIED"]);
    assert_eq!(no_note.status.code(), Some(1));
}

#[test]
fn status_with_real_claims_cli_is_byte_identical() {
    let cli = match std::env::var("CLAIMS_CLI") {
        Ok(p) if Path::new(&p).is_file() => p,
        _ => {
            eprintln!("CLAIMS_CLI not set; skipping real-CLI compatibility test");
            return;
        }
    };
    let a = Repo::new("compat-a");
    a.write_fixture(LEDGER, &fixture_jsonl());
    let b = Repo::new("compat-b");
    b.write_fixture(LEDGER, &fixture_jsonl());

    // Manual path: exactly what tools/claim.sh record does.
    let manual = Command::new(&cli)
        .args([
            "jupdate",
            "CLAIM-002",
            "--status",
            "VERIFIED",
            "--note",
            "compat gate",
            "--date",
            "2026-11-09",
        ])
        .env("CLAIMS_LEDGER", a.ledger())
        .env("CLAIMS_JSONL", a.jsonl())
        .output()
        .unwrap();
    assert!(manual.status.success(), "{}", String::from_utf8_lossy(&manual.stderr));
    let verify = Command::new(&cli)
        .args([
            "verify",
            "CLAIM-002",
            "--date",
            "2026-11-09",
            "--note",
            "compat gate",
        ])
        .env("CLAIMS_LEDGER", a.ledger())
        .env("CLAIMS_JSONL", a.jsonl())
        .output()
        .unwrap();
    assert!(verify.status.success(), "{}", String::from_utf8_lossy(&verify.stderr));

    // New path.
    let out = b.run(&[
        "status",
        "CLAIM-002",
        "VERIFIED",
        "--note",
        "compat gate",
        "--date",
        "2026-11-09",
        "--no-index",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(fs::read(a.ledger()).unwrap(), fs::read(b.ledger()).unwrap());
    assert_eq!(fs::read(a.jsonl()).unwrap(), fs::read(b.jsonl()).unwrap());
}

#[test]
fn empty_and_malformed_inputs_are_safe() {
    let repo = Repo::new("empty");
    repo.write_fixture("", "");
    let audit = repo.run(&["audit"]);
    assert!(audit.status.success(), "{}", stderr(&audit));
    let compact = repo.run(&["compact", "--apply"]);
    assert!(compact.status.success(), "{}", stderr(&compact));
    assert_eq!(fs::read(repo.ledger()).unwrap(), b"");
    let status = repo.run(&["status", "CLAIM-001", "CLAIMED"]);
    assert_eq!(status.status.code(), Some(1));

    // Malformed entries are reported, never silently dropped.
    let bad = r#"### CLAIM-001: missing status
**Date**: not-a-date

### CLAIM-002: ok
**Status**: CLAIMED
**Date**: 2026-11-01
"#;
    let repo = Repo::new("malformed");
    repo.write_fixture(
        bad,
        &jline(
            1,
            "CLAIM-002",
            1,
            "VERIFIED",
            "2026-11-01",
            "ok",
            "",
            "0000000000000000",
        ),
    );
    let out = repo.run(&["audit"]);
    assert!(out.status.success());
    let s = stdout(&out);
    assert!(s.contains("missing **Status**"), "{}", s);
    assert!(s.contains("bad/missing dates"), "{}", s);
    // The malformed claim is not moved.
    let after = fs::read_to_string(repo.ledger()).unwrap();
    assert!(after.contains("### CLAIM-001: missing status"));
}

#[test]
fn crlf_fixture_round_trips() {
    let repo = Repo::new("crlf");
    let ledger = LEDGER.replace('\n', "\r\n");
    repo.write_fixture(&ledger, &fixture_jsonl());
    let out = repo.run(&["compact", "--apply"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let after = fs::read(repo.ledger()).unwrap();
    // No lone LF was introduced.
    let mut lone_lf = 0;
    for (i, b) in after.iter().enumerate() {
        if *b == b'\n' && (i == 0 || after[i - 1] != b'\r') {
            lone_lf += 1;
        }
    }
    assert_eq!(lone_lf, 0, "CRLF ledger gained a lone LF");
    assert!(!String::from_utf8_lossy(&after).contains("### CLAIM-002:"));
    assert!(String::from_utf8_lossy(&after).contains("### CLAIM-001:"));
}

#[test]
fn lock_contention_aborts_without_writing() {
    let repo = Repo::new("lock");
    repo.write_fixture(LEDGER, &fixture_jsonl());
    fs::write(
        repo.dir.join(".ledger.lock"),
        format!("pid={} ts=0", std::process::id()),
    )
    .unwrap();
    let before = fs::read(repo.ledger()).unwrap();
    let out = repo.run(&["compact", "--apply", "--lock-timeout", "0"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert_eq!(fs::read(repo.ledger()).unwrap(), before);
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path).unwrap().permissions();
        perms.set_mode(perms.mode() | 0o755);
        fs::set_permissions(path, perms).unwrap();
    }
}