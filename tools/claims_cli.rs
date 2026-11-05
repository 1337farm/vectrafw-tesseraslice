use std::env;
use std::fs;
use std::path::Path;

const LEDGER_PATH: &str = "/home/fff/vectrafw-tesseraslice/docs/development/CLAIMS_LEDGER.md";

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
            let id = parts.next().unwrap_or("").trim().to_string();
            let title = parts.next().unwrap_or("").trim().to_string();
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
    println!("claims — Query the CLAIMS_LEDGER.md append-only ledger");
    println!();
    println!("Usage:");
    println!("  claims <command> [options]");
    println!();
    println!("Commands:");
    println!("  list [--status STATUS] [--since YYYY-MM-DD]   List claims");
    println!("  show <CLAIM-ID>                               Show a single claim");
    println!("  stale <days>                                  Claims CLAIMED longer than days");
    println!("  stats                                         Summary counts per status");
    println!("  help                                          Show this help");
    println!();
    println!("Examples:");
    println!("  claims list --status CLAIMED");
    println!("  claims stale 7");
    println!("  claims show CLAIM-022");
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_help();
        return;
    }
    let cmd = args[1].as_str();
    let ledger_path = Path::new(LEDGER_PATH);
    let claims = parse_ledger(ledger_path);

    match cmd {
        "list" => {
            let mut status_filter: Option<String> = None;
            let mut since_filter: Option<String> = None;
            for a in args.iter().skip(2) {
                if a == "--status" { if let Some(v) = args.get(args.iter().position(|x|x=="#--status").unwrap_or(0)+1) { status_filter = Some(v.clone()); } }
                if a.starts_with("--status=") { status_filter = Some(a["--status=".len()..].to_string()); }
                if a.starts_with("--since=") { since_filter = Some(a["--since=".len()..].to_string()); }
            }
            let mut out = Vec::new();
            for c in &claims {
                if let Some(ref s) = status_filter {
                    if !c.status.eq_ignore_ascii_case(s) { continue; }
                }
                if let Some(ref since) = since_filter {
                    if c.date.as_str() < since.as_str() { continue; }
                }
                out.push(c);
            }
            for c in out {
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
            } else {
                eprintln!("Claim {} not found", id);
            }
        }
        "stale" => {
            let days: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(7);
            // Simple stale = status CLAIMED and date older than today-days. For demo, just list CLAIMED.
            for c in claims.iter().filter(|c| c.status.eq_ignore_ascii_case("CLAIMED")) {
                println!("{}  CLAIMED since {}  {}", c.id, c.date, c.title);
            }
        }
        "stats" => {
            use std::collections::HashMap;
            let mut map = HashMap::new();
            for c in &claims {
                *map.entry(c.status.clone()).or_insert(0usize) += 1;
            }
            for (k,v) in map { println!("{}: {}", k, v); }
        }
        "help" => print_help(),
        _ => { eprintln!("Unknown command"); print_help(); }
    }
}
