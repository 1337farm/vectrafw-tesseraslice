use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const LEDGER_REL: &str = "docs/development/CLAIMS_LEDGER.md";
const LEDGER_PATH: &str = "/home/fff/vectrafw-tesseraslice/docs/development/CLAIMS_LEDGER.md";

fn ledger_path() -> PathBuf {
    if let Ok(p) = env::var("CLAIMS_LEDGER") {
        return PathBuf::from(p);
    }
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut dir = Some(cwd.as_path());
    while let Some(d) = dir {
        let candidate = d.join(LEDGER_REL);
        if candidate.exists() {
            return candidate;
        }
        dir = d.parent();
    }
    PathBuf::from(LEDGER_PATH)
}

#[derive(Debug)]
struct Claim {
    id: String,
    title: String,
    status: String,
    date: String,
    author: Option<String>,
    files: Option<String>,
}

fn parse_ledger(path: &Path) -> Vec<Claim> {
    let text = fs::read_to_string(path).expect("cannot read ledger");
    let mut claims = Vec::new();
    let mut current: Option<Claim> = None;

    for line in text.lines() {
        if line.starts_with("### CLAIM-") {
            if let Some(c) = current.take() {
                claims.push(c);
            }
            let rest = line.trim_start_matches("### CLAIM-").trim();
            let mut parts = rest.splitn(2, ':');
            let id_num = parts.next().unwrap_or("").trim().to_string();
            let title = parts.next().unwrap_or("").trim().to_string();
            let id = format!("CLAIM-{}", id_num);
            current = Some(Claim { id, title, status: String::new(), date: String::new(), author: None, files: None });
        } else if let Some(ref mut c) = current {
            if line.contains("**Status**") {
                if let Some(v) = extract_value(line) { c.status = v; }
            } else if line.contains("**Date**") {
                if let Some(v) = extract_value(line) { c.date = v; }
            } else if line.contains("**Author**") {
                if let Some(v) = extract_value(line) { c.author = Some(v); }
            } else if line.contains("**Files**") {
                if let Some(v) = extract_value(line) { c.files = Some(v); }
            }
        }
    }
    if let Some(c) = current { claims.push(c); }
    claims
}

fn extract_value(line: &str) -> Option<String> {
    // **Key**: value   or   **Key**: value
    let parts: Vec<&str> = line.splitn(2, ':').collect();
    if parts.len() == 2 {
        Some(parts[1].trim().trim_matches('*').trim().to_string())
    } else {
        None
    }
}

fn print_help() {
    println!("claims — Query and append to CLAIMS_LEDGER.md append-only ledger");
    println!();
    println!("Usage:");
    println!("  claims <command> [options]");
    println!();
    println!("Commands:");
    println!("  list [--status STATUS] [--since YYYY-MM-DD]   List claims");
    println!("  show <CLAIM-ID>                               Show a single claim");
    println!("  add <ID> <TITLE> --status STATUS --date DATE [--author AUTHOR] [--files FILES]");
    println!("                                                Append a new claim");
    println!("  verify <CLAIM-ID> --date DATE [--note NOTE]   Append verification addendum");
    println!("  check                                         Validate ledger integrity");
    println!("  stale <days>                                  Claims CLAIMED longer than days");
    println!("  stats                                         Summary counts per status");
    println!("  help                                          Show this help");
    println!();
    println!("Examples:");
    println!("  claims add CLAIM-999 'New feature' --status CLAIMED --date 2026-11-04");
    println!("  claims verify CLAIM-022 --date 2026-11-04 --note 'Tests pass'");
    println!("  claims list --status CLAIMED");
}

fn parse_kv(args: &[String], key: &str) -> Option<String> {
    for i in 0..args.len() {
        if args[i] == key && i+1 < args.len() {
            return Some(args[i+1].clone());
        }
        if args[i].starts_with(&format!("{}=", key)) {
            return Some(args[i][key.len()+1..].to_string());
        }
    }
    None
}

fn append_claim(path: &Path, claim: &Claim) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(path)?;
    use std::io::Write;
    writeln!(f, "")?;
    writeln!(f, "### {}: {}", claim.id, claim.title)?;
    writeln!(f, "**Status**: {}", claim.status)?;
    writeln!(f, "**Date**: {}", claim.date)?;
    if let Some(a) = &claim.author { writeln!(f, "**Author**: {}", a)?; }
    if let Some(files) = &claim.files { writeln!(f, "**Files**: {}", files)?; }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_help();
        return;
    }
    let cmd = args[1].as_str();
    let ledger_path = ledger_path();

    match cmd {
        "add" => {
            if args.len() < 4 { eprintln!("Usage: claims add <ID> <TITLE> --status STATUS --date DATE"); return; }
            let id = args[2].to_uppercase();
            if !id.starts_with("CLAIM-") { eprintln!("ID must start with CLAIM-"); return; }
            // collect title tokens until first '--'
            let mut title_parts = Vec::new();
            let mut i = 3;
            while i < args.len() && !args[i].starts_with("--") { title_parts.push(args[i].clone()); i += 1; }
            let title = title_parts.join(" ");
            if title.is_empty() { eprintln!("Title required"); return; }
            let rest = &args[i..];
            let status = parse_kv(rest, "--status").unwrap_or_else(|| "CLAIMED".to_string());
            let allowed = ["CLAIMED","VERIFIED","DISPUTED","SUPERSEDED"];
            if !allowed.contains(&status.as_str()) { eprintln!("Invalid status {}", status); return; }
            let date = parse_kv(rest, "--date").unwrap_or_else(|| "1970-01-01".to_string());
            if date.len()!=10 || !date[4..5].eq("-") { eprintln!("Date must be YYYY-MM-DD"); return; }
            let author = parse_kv(rest, "--author");
            let files = parse_kv(rest, "--files");
            // duplicate check
            let existing = parse_ledger(&ledger_path);
            if existing.iter().any(|c| c.id.eq_ignore_ascii_case(&id)) {
                eprintln!("Claim {} already exists – ledger is append-only, use a new ID", id);
                return;
            }
            let claim = Claim { id, title, status, date, author, files };
            if let Err(e) = append_claim(&ledger_path, &claim) { eprintln!("Failed to append: {}", e); return; }
            println!("Appended claim {}", claim.id);
        }
        "verify" => {
            if args.len() < 3 { eprintln!("Usage: claims verify <ID> --date DATE [--note NOTE]"); return; }
            let id = args[2].to_uppercase();
            let date = parse_kv(&args[3..], "--date").unwrap_or_else(|| "1970-01-01".to_string());
            let note = parse_kv(&args[3..], "--note").unwrap_or_default();
            // ensure claim exists
            let existing = parse_ledger(&ledger_path);
            if !existing.iter().any(|c| c.id.eq_ignore_ascii_case(&id)) {
                eprintln!("Claim {} not found", id);
                return;
            }
            let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&ledger_path).expect("open ledger");
            use std::io::Write;
            writeln!(f, "").unwrap();
            writeln!(f, "### VERIFICATION: {} on {}", id, date).unwrap();
            if !note.is_empty() { writeln!(f, "**Note**: {}", note).unwrap(); }
            writeln!(f, "**Verified**: true").unwrap();
            println!("Appended verification for {}", id);
        }
        _ => {
            let claims = parse_ledger(&ledger_path);
            match cmd {
                "list" => {
                    let mut status_filter: Option<String> = None;
                    let mut since_filter: Option<String> = None;
                    for a in args.iter().skip(2) {
                        if a.starts_with("--status=") { status_filter = Some(a["--status=".len()..].to_string()); }
                        if a.starts_with("--since=") { since_filter = Some(a["--since=".len()..].to_string()); }
                    }
                    for c in &claims {
                        if let Some(ref s) = status_filter { if !c.status.eq_ignore_ascii_case(s) { continue; } }
                        if let Some(ref since) = since_filter { if c.date.as_str() < since.as_str() { continue; } }
                        println!("{}  {}  {}  {}", c.id, c.status, c.date, c.title);
                    }
                }
                "show" => {
                    if args.len() < 3 { eprintln!("Missing CLAIM-ID"); return; }
                    let id = args[2].to_uppercase();
                    if let Some(c) = claims.iter().find(|c| c.id.eq_ignore_ascii_case(&id)) {
                        println!("{}: {}", c.id, c.title);
                        println!("Status: {}", c.status);
                        println!("Date: {}", c.date);
                        if let Some(a) = &c.author { println!("Author: {}", a); }
                        if let Some(f) = &c.files { println!("Files: {}", f); }
                    } else { eprintln!("Claim {} not found", id); }
                }
                "stale" => {
                    for c in claims.iter().filter(|c| c.status.eq_ignore_ascii_case("CLAIMED")) {
                        println!("{}  CLAIMED since {}  {}", c.id, c.date, c.title);
                    }
                }
                "check" => {
                    let mut ok = true;
                    let mut seen = std::collections::HashSet::new();
                    for c in &claims {
                        if !c.id.starts_with("CLAIM-") { eprintln!("Bad ID: {}", c.id); ok=false; }
                        if c.status.is_empty() { eprintln!("Missing status for {}", c.id); ok=false; }
                        if c.date.len()!=10 || !c.date.contains('-') { eprintln!("Bad date {} for {}", c.date, c.id); ok=false; }
                        if !seen.insert(c.id.clone()) { eprintln!("Duplicate ID {}", c.id); ok=false; }
                    }
                    if ok { println!("Ledger integrity OK: {} claims", claims.len()); }
                    else { std::process::exit(1); }
                }
                "stats" => {
                    use std::collections::HashMap;
                    let mut map = HashMap::new();
                    for c in &claims { *map.entry(c.status.clone()).or_insert(0usize) += 1; }
                    for (k,v) in map { println!("{}: {}", k, v); }
                }
                "help" => print_help(),
                _ => { eprintln!("Unknown command"); print_help(); }
            }
        }
    }
}
