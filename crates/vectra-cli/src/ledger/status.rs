//! Direct, local status updates.
//!
//! The mutation is delegated to `tools/claims_cli` (`jupdate`, then `verify`)
//! so the Markdown addendum bytes and the JSONL chain are produced by the same
//! code path as `tools/claim.sh record`. This module never writes either store
//! itself.

use std::collections::BTreeMap;
use std::process::Command;

use super::manifest;
use super::model::{self, JsonlStore};
use super::report::Paths;
use super::{CmdError, CmdResult};

pub struct StatusArgs {
    pub id: String,
    pub status: String,
    pub note: Option<String>,
    pub date: Option<String>,
    pub author: Option<String>,
    pub jsonl_only: bool,
    pub markdown_only: bool,
    pub if_status: Option<String>,
    pub dry_run: bool,
    pub no_index: bool,
}

fn resolve_cli(paths: &Paths) -> CmdResult<std::path::PathBuf> {
    if let Ok(p) = std::env::var("CLAIMS_CLI") {
        let p = std::path::PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
        return Err(CmdError::new(
            1,
            format!("$CLAIMS_CLI points at a missing file: {}", p.display()),
        ));
    }
    let p = paths.root.join("tools/claims_cli");
    if p.is_file() {
        return Ok(p);
    }
    Err(CmdError::new(
        1,
        "tools/claims_cli not found; build it with `cd tools && rustc claims_cli.rs -o claims_cli --edition 2021`",
    ))
}

fn archived_ids(paths: &Paths) -> BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let lines = manifest::load(&paths.manifest).unwrap_or_default();
    let mut reverted: Vec<&str> = Vec::new();
    for l in &lines {
        if let Some(r) = &l.revert_of {
            reverted.push(r.as_str());
        }
    }
    for l in &lines {
        if reverted.contains(&l.run.run.as_str()) {
            continue;
        }
        for m in &l.run.moves {
            out.insert(m.id.clone(), l.run.run.clone());
        }
    }
    out
}

fn load_store(paths: &Paths) -> CmdResult<JsonlStore> {
    let store = model::load_jsonl(&paths.jsonl).map_err(|e| CmdError::new(1, e))?;
    model::verify_chain(&store).map_err(|e| CmdError::new(5, format!("JSONL chain FAIL: {}", e)))?;
    Ok(store)
}

fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let (y, m, d) = super::compact::civil_from_days(secs.div_euclid(86_400));
    format!("{:04}-{:02}-{:02}", y, m, d)
}

pub fn run(paths: &Paths, args: StatusArgs, lock_timeout: std::time::Duration) -> CmdResult<i32> {
    let id = args.id.to_ascii_uppercase();
    let status = args.status.to_ascii_uppercase();
    if !matches!(
        status.as_str(),
        "CLAIMED" | "VERIFIED" | "DISPUTED" | "SUPERSEDED"
    ) {
        return Err(CmdError::new(
            1,
            format!(
                "invalid status {}; expected CLAIMED, VERIFIED, DISPUTED or SUPERSEDED",
                status
            ),
        ));
    }
    if args.jsonl_only && args.markdown_only {
        return Err(CmdError::new(1, "--jsonl-only and --markdown-only are exclusive"));
    }
    if args.markdown_only && status != "VERIFIED" {
        return Err(CmdError::new(
            1,
            "--markdown-only is only valid for VERIFIED (other statuses have no Markdown addendum grammar)",
        ));
    }
    if status == "VERIFIED" && args.note.as_deref().unwrap_or("").trim().is_empty() {
        return Err(CmdError::new(
            1,
            "VERIFIED requires --note \"...\" (commands, counts, exit codes)",
        ));
    }

    let _lock = super::lock::LedgerLock::acquire(&paths.root, lock_timeout)?;
    let store = load_store(paths)?;
    let current = store
        .current
        .get(&id)
        .ok_or_else(|| CmdError::new(1, format!("{} not found in {}", id, paths.jsonl.display())))?;
    if let Some(expected) = &args.if_status {
        let actual = model::status_prefix(&current.status);
        if actual != expected.to_ascii_uppercase() {
            return Err(CmdError::new(
                4,
                format!(
                    "{} is {}, not {}; no change made",
                    id, current.status, expected
                ),
            ));
        }
    }
    if archived_ids(paths).contains_key(&id) {
        return Err(CmdError::new(
            1,
            format!(
                "{} is archived; restore it first with `vectra-cli ledger restore --run-id <run>`",
                id
            ),
        ));
    }

    let date = args.date.clone().unwrap_or_else(today);
    let note = args.note.clone().unwrap_or_default();
    let author = args.author.clone();

    if args.dry_run {
        println!(
            "would run: claims_cli jupdate {} --status {} --date {}",
            id, status, date
        );
        if !note.is_empty() {
            println!("  --note {}", note);
        }
        if status == "VERIFIED" && !args.jsonl_only {
            println!("would run: claims_cli verify {} --date {}", id, date);
        }
        return Ok(0);
    }

    let cli = resolve_cli(paths)?;
    let mut jupdate: Vec<String> = vec![
        cli.to_string_lossy().to_string(),
        "jupdate".into(),
        id.clone(),
        "--status".into(),
        status.clone(),
        "--note".into(),
        note.clone(),
        "--date".into(),
        date.clone(),
    ];
    if let Some(a) = &author {
        jupdate.push("--author".into());
        jupdate.push(a.clone());
    }
    let verify: Vec<String> = vec![
        cli.to_string_lossy().to_string(),
        "verify".into(),
        id.clone(),
        "--date".into(),
        date.clone(),
        "--note".into(),
        note.clone(),
    ];

    if !args.markdown_only {
        run_one(&jupdate, &paths.ledger, &paths.jsonl)?;
    }
    if status == "VERIFIED" && !args.jsonl_only {
        run_one(&verify, &paths.ledger, &paths.jsonl)?;
    }

    let store = load_store(paths)?;
    let now = store.current.get(&id);
    println!(
        "{}: {} (jsonl rev {}, date {})",
        id,
        now.map(|r| r.status.as_str()).unwrap_or("?"),
        now.map(|r| r.rev).unwrap_or(0),
        now.map(|r| r.date.as_str()).unwrap_or("?")
    );
    if status != "VERIFIED" || args.jsonl_only {
        println!("  note: JSONL is the current-state authority; Markdown status line unchanged");
    }
    if !args.no_index {
        let a = super::report::audit(paths)?;
        let rendered = super::report::render_index(paths, &a);
        super::lock::atomic_write(&paths.index, rendered.as_bytes())?;
    }
    Ok(0)
}

fn run_one(argv: &[String], ledger: &std::path::Path, jsonl: &std::path::Path) -> CmdResult<()> {
    let out = Command::new(&argv[0])
        .args(&argv[1..])
        .env("CLAIMS_LEDGER", ledger)
        .env("CLAIMS_JSONL", jsonl)
        .output()
        .map_err(|e| CmdError::new(6, format!("cannot run {}: {}", argv[0], e)))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(CmdError::new(
            6,
            format!(
                "{} failed (exit {}): {}{}",
                argv[1],
                out.status.code().unwrap_or(-1),
                stderr.trim(),
                if stdout.trim().is_empty() {
                    String::new()
                } else {
                    format!(" | {}", stdout.trim())
                }
            ),
        ));
    }
    print!("{}", String::from_utf8_lossy(&out.stdout));
    eprint!("{}", String::from_utf8_lossy(&out.stderr));
    Ok(())
}