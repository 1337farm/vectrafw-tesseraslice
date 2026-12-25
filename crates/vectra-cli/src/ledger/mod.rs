//! `vectra-cli ledger` — audit, clean, organize, compact, status, restore and
//! manifest verification for the append-only claims ledger.
//!
//! Design rules:
//!   * `audit` / `clean` / `citations` never write claim history.
//!   * `compact` moves whole sections **verbatim** (byte ranges, SHA-256
//!     verified) and records a hash-chained manifest.
//!   * `status` delegates the mutation to `tools/claims_cli` so Markdown and
//!     JSONL bytes stay identical to `tools/claim.sh record`.
//!   * Everything is host-only; no firmware crate or MCU path is involved.

pub mod compact;
pub mod lock;
pub mod manifest;
pub mod model;
pub mod report;
pub mod status;

use std::path::PathBuf;
use std::time::Duration;

use report::Paths;

#[derive(Debug)]
pub struct CmdError {
    pub code: i32,
    pub msg: String,
}

impl CmdError {
    pub fn new(code: i32, msg: impl Into<String>) -> Self {
        Self {
            code,
            msg: msg.into(),
        }
    }
}

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

pub type CmdResult<T> = Result<T, CmdError>;

pub fn help() -> String {
    let mut s = String::new();
    s.push_str("vectra-cli ledger — claims-ledger maintenance (host-only)\n\n");
    s.push_str("Usage: vectra-cli ledger <command> [options]\n\n");
    s.push_str("Commands:\n");
    s.push_str("  audit    [--json] [--strict]              Read-only analysis + compaction potential\n");
    s.push_str("  clean    [--json] [--apply-quarantine]    Report (or quarantine) malformed sections\n");
    s.push_str("  organize [--check|--dry-run] [--json]     Write/check the derived CLAIMS_INDEX.md\n");
    s.push_str("  compact  [--apply] [--keep-days N] [--max-bytes N] [--json]\n");
    s.push_str("                                          Move terminal sections to a dated archive\n");
    s.push_str("  status   <ID> <STATUS> [--note T] [--date D] [--author A]\n");
    s.push_str("           [--jsonl-only|--markdown-only] [--if-status S] [--dry-run]\n");
    s.push_str("                                          Local status update via tools/claims_cli\n");
    s.push_str("  restore  --run-id <ID> [--apply]        Reinsert a run's sections (hash-checked)\n");
    s.push_str("  verify-manifest [--json]                Replay the hash chain + archive hashes\n");
    s.push_str("  citations [--json]                      Report CLAIMS_LEDGER.md:line references\n");
    s.push_str("  help\n\n");
    s.push_str("Global options:\n");
    s.push_str("  --repo-root DIR   --ledger PATH   --jsonl PATH\n");
    s.push_str("  --json            machine-readable output\n");
    s.push_str("  --lock-timeout S  ledger lock timeout (default 5)\n\n");
    s.push_str("Exit codes:\n");
    s.push_str("  0 ok | 1 usage/unknown ID/dirty tree | 2 anomalies (audit --strict,\n");
    s.push_str("  organize --check) | 3 lock timeout | 4 concurrent modification\n");
    s.push_str("  5 chain/manifest failure | 6 I/O failure | 141 broken pipe\n\n");
    s.push_str("Compaction is dry-run by default; pass --apply to write. `status` writes\n");
    s.push_str("by default (append-only); use --dry-run to preview.\n");
    s
}

pub fn timestamp_run() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let (y, m, d) = compact::civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    let tag = (now.subsec_nanos() ^ (std::process::id() as u32) << 8) & 0xff_ffff;
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z-{:06x}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        tag
    )
}

fn find_root(explicit: Option<String>) -> PathBuf {
    if let Some(p) = explicit {
        return PathBuf::from(p);
    }
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if dir.join("docs/development/CLAIMS_LEDGER.md").exists() {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn resolve_paths(root: PathBuf, ledger: Option<String>, jsonl: Option<String>) -> Paths {
    let ledger = ledger
        .map(PathBuf::from)
        .or_else(|| std::env::var("CLAIMS_LEDGER").ok().map(PathBuf::from))
        .unwrap_or_else(|| root.join("docs/development/CLAIMS_LEDGER.md"));
    let jsonl = jsonl
        .map(PathBuf::from)
        .or_else(|| std::env::var("CLAIMS_JSONL").ok().map(PathBuf::from))
        .unwrap_or_else(|| root.join("claims/claims.jsonl"));
    let manifest = manifest::manifest_path(&root);
    let index = root.join("docs/development/CLAIMS_INDEX.md");
    let backups = root.join("target/ledger-backups");
    Paths {
        root,
        manifest,
        index,
        backups,
        ledger,
        jsonl,
    }
}

pub fn run(args: &[String]) -> i32 {
    let mut json = false;
    let mut repo_root = None;
    let mut ledger = None;
    let mut jsonl = None;
    let mut lock_timeout = 5u64;
    let mut rest: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--json" {
            json = true;
        } else if a == "--no-color" {
            // accepted for symmetry; output is plain text
        } else if a == "--repo-root" {
            i += 1;
            repo_root = args.get(i).cloned();
        } else if let Some(v) = a.strip_prefix("--repo-root=") {
            repo_root = Some(v.to_owned());
        } else if a == "--ledger" {
            i += 1;
            ledger = args.get(i).cloned();
        } else if let Some(v) = a.strip_prefix("--ledger=") {
            ledger = Some(v.to_owned());
        } else if a == "--jsonl" {
            i += 1;
            jsonl = args.get(i).cloned();
        } else if let Some(v) = a.strip_prefix("--jsonl=") {
            jsonl = Some(v.to_owned());
        } else if a == "--lock-timeout" {
            i += 1;
            lock_timeout = args.get(i).and_then(|v| v.parse().ok()).unwrap_or(5);
        } else if let Some(v) = a.strip_prefix("--lock-timeout=") {
            lock_timeout = v.parse().unwrap_or(5);
        } else if a == "--help" || a == "-h" {
            print!("{}", help());
            return 0;
        } else {
            rest.push(a.to_owned());
        }
        i += 1;
    }

    let paths = resolve_paths(find_root(repo_root), ledger, jsonl);
    let code = match std::panic::catch_unwind(|| dispatch(&paths, &rest, json, lock_timeout)) {
        Ok(Ok(code)) => code,
        Ok(Err(e)) => {
            eprintln!("ledger: {}", e.msg);
            e.code
        }
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            if msg.contains("Broken pipe") {
                141
            } else {
                eprintln!("ledger: internal error: {}", msg);
                101
            }
        }
    };
    use std::io::Write as _;
    if let Err(e) = std::io::stdout().flush() {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            return 141;
        }
    }
    code
}

fn take_option(rest: &[String], name: &str) -> Option<String> {
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == name {
            return rest.get(i + 1).cloned();
        }
        if let Some(v) = rest[i].strip_prefix(name).and_then(|s| s.strip_prefix('=')) {
            return Some(v.to_owned());
        }
        i += 1;
    }
    None
}

fn has_flag(rest: &[String], name: &str) -> bool {
    rest.iter().any(|a| a == name)
}

fn dispatch(paths: &Paths, rest: &[String], json: bool, lock_timeout: u64) -> CmdResult<i32> {
    let cmd = match rest.first() {
        Some(c) => c.as_str(),
        None => {
            print!("{}", help());
            return Ok(0);
        }
    };
    let args = &rest[1..];
    let result: CmdResult<i32> = match cmd {
        "help" | "-h" | "--help" => {
            print!("{}", help());
            Ok(0)
        }
        "audit" => {
            let a = report::audit(paths)?;
            print!("{}", report::render_audit(&a, json));
            let anomalies = !a.duplicate_ids.is_empty()
                || !a.missing_status.is_empty()
                || !a.bad_dates.is_empty()
                || !a.unmirrored.is_empty()
                || !a.chain_ok
                || !a.manifest_ok;
            Ok(if has_flag(args, "--strict") && anomalies { 2 } else { 0 })
        }
        "clean" => report::clean(paths, has_flag(args, "--apply-quarantine"), json),
        "organize" => report::organize(
            paths,
            has_flag(args, "--check"),
            has_flag(args, "--dry-run"),
            json,
        ),
        "compact" => {
            let keep_days = take_option(args, "--keep-days")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let max_bytes = take_option(args, "--max-bytes")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let plan = compact::plan(paths, keep_days, max_bytes)?;
            if !has_flag(args, "--apply") || plan.moves.is_empty() {
                print!("{}", compact::render_plan(paths, &plan, json));
                return Ok(0);
            }
            let result = compact::apply(paths, plan, Duration::from_secs(lock_timeout))?;
            if !json {
                print!("{}", compact::render_result(&result));
            } else {
                println!(
                    "{}",
                    serde_json::json!({
                        "run": result.run,
                        "moved": result.moved,
                        "moved_bytes": result.moved_bytes,
                        "ledger_before": result.ledger_before,
                        "ledger_after": result.ledger_after,
                        "archive": result.archive.display().to_string(),
                        "manifest": result.manifest.display().to_string(),
                    })
                );
            }
            Ok(0)
        }
        "status" => {
            if args.len() < 2 {
                eprintln!("usage: vectra-cli ledger status <CLAIM-ID> <STATUS> [--note T] [--date D]");
                return Ok(1);
            }
            let id = args[0].clone();
            let st = args[1].clone();
            let sa = status::StatusArgs {
                id,
                status: st,
                note: take_option(args, "--note"),
                date: take_option(args, "--date"),
                author: take_option(args, "--author"),
                jsonl_only: has_flag(args, "--jsonl-only"),
                markdown_only: has_flag(args, "--markdown-only"),
                if_status: take_option(args, "--if-status"),
                dry_run: has_flag(args, "--dry-run"),
                no_index: has_flag(args, "--no-index"),
            };
            status::run(paths, sa, Duration::from_secs(lock_timeout))
        }
        "restore" => {
            let run_id = take_option(args, "--run-id")
                .or_else(|| take_option(args, "--run"))
                .ok_or_else(|| CmdError::new(1, "restore requires --run-id <ID>"))?;
            compact::restore(paths, &run_id, has_flag(args, "--apply"))
        }
        "verify-manifest" => compact::verify_manifest(paths, json),
        "citations" => report::citations(paths, json),
        other => {
            eprintln!("ledger: unknown command '{}'; run `vectra-cli ledger help`", other);
            return Ok(1);
        }
    };

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_run_is_sortable_and_uniqueish() {
        let a = timestamp_run();
        let b = timestamp_run();
        assert!(a.len() >= 22, "{}", a);
        assert!(a.starts_with("20"), "{}", a);
        assert_ne!(a, b);
    }

    #[test]
    fn find_root_discovers_repo_relative_ledger() {
        let root = find_root(None);
        assert!(root.join("docs/development/CLAIMS_LEDGER.md").exists());
    }
}