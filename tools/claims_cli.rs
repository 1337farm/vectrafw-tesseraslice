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
    let text = fs::read_to_string(path).unwrap_or_else(|e| { eprintln!("cannot read ledger: {e}"); std::process::exit(1); });
    let mut claims = Vec::new();
    let mut current: Option<Claim> = None;

    for line in text.lines() {
        // BROKEN- defect entries share the entry format (CLAIM-1128 era: the
        // md side rejected the prefix while jadd accepted it, wedging the
        // mirrors — jsonl-only row, record refusing "not in the registry").
        let prefix = if line.starts_with("### CLAIM-") {
            Some("CLAIM-")
        } else if line.starts_with("### BROKEN-") {
            Some("BROKEN-")
        } else {
            None
        };
        if let Some(prefix) = prefix {
            if let Some(c) = current.take() {
                claims.push(c);
            }
            let rest = line.trim_start_matches("### ").trim_start_matches(prefix).trim();
            let mut parts = rest.splitn(2, ':');
            let id_num = parts.next().unwrap_or("").trim();
            let title = parts.next().unwrap_or("").trim().to_owned();
            let mut id = String::with_capacity(prefix.len() + id_num.len());
            id.push_str(prefix);
            id.push_str(id_num);
            current = Some(Claim {
                id,
                title,
                status: String::new(),
                date: String::new(),
                author: None,
                files: None,
            });
        } else if line.starts_with("#### CORRECTION:") {
            // A correction block never carries state for the entry above it:
            // end the current claim here. (Other `####` sections are addenda
            // and DO inherit their status to the entry, so only ours break.)
            if let Some(c) = current.take() {
                claims.push(c);
            }
        } else if let Some(ref mut c) = current {
            if line.contains("**Status**") {
                if let Some(v) = extract_value(line) {
                    c.status = v;
                }
            } else if line.contains("**Date**") {
                if let Some(v) = extract_value(line) {
                    c.date = v;
                }
            } else if line.contains("**Author**") {
                if let Some(v) = extract_value(line) {
                    c.author = Some(v);
                }
            } else if line.contains("**Files**") {
                if let Some(v) = extract_value(line) {
                    c.files = Some(v);
                }
            }
        }
    }
    if let Some(c) = current {
        claims.push(c);
    }

    // A recorded claim is VERIFIED even though the entry's own **Status** line
    // still says CLAIMED: the ledger is append-only, so verification lands as an
    // addendum (`### VERIFICATION: <ID> on <date>` from `verify`/`record`, or the
    // older `### CLAIM-<ID> VERIFIED addendum (<date>):` heading). Without this,
    // every recorded claim looks stale forever. Only CLAIMED is upgraded, so a
    // later release (SUPERSEDED/BROKEN) is never overwritten.
    let mut verified: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut released: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut head: Option<String> = None; // verification block awaiting its verdict
    for line in text.lines() {
        if let Some(rest) = line
            .strip_prefix("### VERIFICATION:")
            .or_else(|| line.strip_prefix("#### VERIFICATION:"))
        {
            let id = rest.split_whitespace().next().unwrap_or("").to_uppercase();
            if !id.is_empty() {
                verified.insert(id.to_owned());
                head = Some(id);
            }
        } else if let Some(rest) = line.strip_prefix("### ") {
            if rest.contains(" VERIFIED addendum ") {
                if let Some(id) = rest.split_whitespace().next() {
                    verified.insert(id.to_uppercase());
                }
            }
            head = None;
        } else if line.starts_with('#') {
            head = None;
        } else if let Some(id) = &head {
            // `record --pending` writes the same heading with "**Note**: PENDING
            // — ...": work that is still waiting is not verified.
            let trimmed = line.trim_start();
            if trimmed.starts_with("**Note**: PENDING") {
                verified.remove(id);
                head = None;
            } else if trimmed.starts_with("**Note**: RELEASED") {
                // `release` appends its verdict through the same verify path:
                // released ground is SUPERSEDED, never VERIFIED.
                verified.remove(id);
                if let Some(rel_id) = head.take() {
                    released.insert(rel_id);
                }
            }
        }
    }
    for c in claims.iter_mut() {
        if c.status.eq_ignore_ascii_case("CLAIMED") && released.contains(&c.id) {
            c.status.clear();
            c.status.push_str("SUPERSEDED");
        } else if c.status.eq_ignore_ascii_case("CLAIMED") && verified.contains(&c.id) {
            c.status.clear();
            c.status.push_str("VERIFIED");
        }
    }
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
    println!(
        "  verify <CLAIM-ID> --date DATE [--note NOTE] [--ref REF]"
    );
    println!("                                                Append verification addendum");
    println!("                                                (--ref adds **Verified-against**)");
    println!("  check [--strict]                              Validate ledger integrity + end marker");
    println!("  stale [days]                                  Claims CLAIMED at least <days> days (default 3)");
    println!("  stats                                         Summary counts per status");
    println!("  help                                          Show this help");
    println!();
    println!("Chain-hashed JSONL store (claims/claims.jsonl — one full-snapshot line per claim revision, per-row prev-hash chain, verified on every write):");
    println!(
        "  jimport <ledger.md> [more.md ...]             Backfill store from Markdown ledger files"
    );
    println!("  jadd <ID> <TITLE> --status S --date D [opts]   Append claim as rev 1");
    println!("  jupdate <ID> [--status S] [--note N] [--date D] Append a new chained revision");
    println!("  jshow <ID>                                    All revisions of one claim");
    println!("  jlist [--status=PREFIX]                       Current state of every claim row");
    println!(
        "  jcheck                                        Verify seq order + per-row hash chain"
    );
    println!("  jnext                                         Next seq + next free claim ID");
    println!();
    println!("Examples:");
    println!("  claims add CLAIM-999 'New feature' --status CLAIMED --date 2026-11-04");
    println!("  claims verify CLAIM-022 --date 2026-11-04 --note 'Tests pass'");
    println!("  claims list --status CLAIMED");
}

fn parse_kv(args: &[String], key: &str) -> Option<String> {
    for i in 0..args.len() {
        if args[i] == key && i + 1 < args.len() {
            return Some(args[i + 1].to_owned());
        }
        if let Some(rest) = args[i].strip_prefix(key).and_then(|s| s.strip_prefix('=')) {
            return Some(rest.to_owned());
        }
    }
    None
}

// Civil-date arithmetic for `stale` (days since 1970-01-01, UTC). std-only
// hosts carry no chrono; this is Howard Hinnant's days_from_civil.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_date_days(s: &str) -> Option<i64> {
    let mut it = s.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

fn today_days() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => (d.as_secs() / 86400) as i64,
        Err(_) => 0,
    }
}

// Insert `block` before the ledger's end marker, leaving the marker as the
// last non-empty line. Entries appended BELOW the marker are invisible to
// readers (and to compaction) that stop there, and the drift only grows with
// every stake. A marker that has already drifted off EOF is moved back; no
// other line is rewritten. A marker-less ledger keeps the historical
// byte-for-byte append shape.
fn append_before_marker(path: &Path, block: &str) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut marker: Option<&str> = None;
    let mut kept: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("*End of Claims Ledger") {
            if marker.is_none() {
                marker = Some(line);
            }
            continue;
        }
        kept.push(line);
    }
    while kept.last().map_or(false, |l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out = String::new();
    if !kept.is_empty() {
        out.push_str(&kept.join("\n"));
        out.push_str("\n\n");
    }
    out.push_str(block.trim_matches('\n'));
    out.push('\n');
    if let Some(m) = marker {
        out.push('\n');
        out.push_str(&m);
        out.push('\n');
    }
    std::fs::write(path, out)
}

// A `#### CORRECTION:` block is the append-only way to resolve a defect in an
// older entry: the entry is never rewritten, so a defect that cannot be fixed
// in place — a duplicate ID from a historical collision, an addendum heading
// that carries its date inside the heading instead of a **Date** line — is
// named by a correction that says which defect it resolves. Entries and
// addenda are `### ` headings, so corrections stay invisible to parse_ledger
// and to JSONL import. The entry parser ends a claim at a correction heading,
// so nothing in a correction can overwrite the entry above it — which matters
// because the parser matches field names as substrings and a note may well talk
// about `**Date**`.
fn parse_corrections(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut target = "";
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("#### CORRECTION:") || l.starts_with("### ") {
            target = "";
        } else if let Some(v) = l.strip_prefix("**Corrects**:") {
            target = v.trim();
        } else if let Some(v) = l.strip_prefix("**Resolves**:") {
            let kind = v.trim().to_lowercase();
            if !target.is_empty() && !kind.is_empty() {
                out.push((target.to_owned(), kind));
            }
        }
    }
    out
}

fn append_claim(path: &Path, claim: &Claim) -> std::io::Result<()> {
    let mut block = String::new();
    let _ = std::fmt::Write::write_fmt(&mut block, format_args!("### {}: {}\n", claim.id, claim.title));
    let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Status**: {}\n", claim.status));
    let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Date**: {}\n", claim.date));
    if let Some(a) = &claim.author {
        let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Author**: {}\n", a));
    }
    if let Some(files) = &claim.files {
        let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Files**: {}\n", files));
    }
    append_before_marker(path, &block)
}

// ---- Chain-hashed JSONL store (claims/claims.jsonl) ----
// Each line is a FULL state snapshot of one claim at one revision. An update
// appends a new line whose `prev` is the previous revision's `hash` for that
// same claim ID (per-row chain); `seq` is globally monotonic. Existing lines
// are never modified, so every operation's diff is exactly one appended line.

const GENESIS: &str = "0000000000000000";

#[derive(Debug, Clone)]
struct JRec {
    seq: u64,
    rev: u64,
    id: String,
    status: String,
    date: String,
    author: String,
    title: String,
    files: String,
    evidence: String,
    depends: String,
    note: String,
    prev: String,
    hash: String,
}

fn jpath() -> PathBuf {
    if let Ok(p) = env::var("CLAIMS_JSONL") {
        return PathBuf::from(p);
    }
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut dir = Some(cwd.as_path());
    while let Some(d) = dir {
        if d.join("claims/claims.jsonl").exists() {
            return d.join("claims/claims.jsonl");
        }
        if d.join(LEDGER_REL).exists() {
            return d.join("claims/claims.jsonl");
        }
        dir = d.parent();
    }
    PathBuf::from("claims/claims.jsonl")
}

fn fnv1a(data: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", h)
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn json_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = (0..4).filter_map(|_| it.next()).collect();
                if let Ok(v) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(v) {
                        out.push(ch);
                    }
                }
            }
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

impl JRec {
    fn canon(&self) -> String {
        format!(
            "\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}",
            self.seq,
            self.id,
            self.rev,
            self.status,
            self.date,
            self.author,
            self.title,
            self.files,
            self.evidence,
            self.depends,
            self.note,
            self.prev
        )
    }
    fn seal(&mut self) {
        self.hash = fnv1a(&self.canon());
    }
    fn to_json(&self) -> String {
        format!(
            "{{\"seq\":{},\"id\":\"{}\",\"rev\":{},\"status\":\"{}\",\"date\":\"{}\",\"author\":\"{}\",\"title\":\"{}\",\"files\":\"{}\",\"evidence\":\"{}\",\"depends\":\"{}\",\"note\":\"{}\",\"prev\":\"{}\",\"hash\":\"{}\"}}",
            self.seq,
            json_escape(&self.id),
            self.rev,
            json_escape(&self.status),
            json_escape(&self.date),
            json_escape(&self.author),
            json_escape(&self.title),
            json_escape(&self.files),
            json_escape(&self.evidence),
            json_escape(&self.depends),
            json_escape(&self.note),
            self.prev,
            self.hash
        )
    }
}

fn jparse(line: &str) -> Option<JRec> {
    let b: Vec<char> = line.chars().collect();
    let mut seq: Option<u64> = None;
    let mut rev: Option<u64> = None;
    let mut id: Option<String> = None;
    let mut status = String::new();
    let mut date = String::new();
    let mut author = String::new();
    let mut title = String::new();
    let mut files = String::new();
    let mut evidence = String::new();
    let mut depends = String::new();
    let mut note = String::new();
    let mut prev = String::new();
    let mut hash = String::new();
    let mut k = String::new();
    let mut v = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != '"' {
            i += 1;
            continue;
        }
        i += 1;
        k.clear();
        while i < b.len() && b[i] != '"' {
            k.push(b[i]);
            i += 1;
        }
        i += 1;
        while i < b.len() && b[i] != ':' {
            i += 1;
        }
        i += 1;
        while i < b.len() && b[i] == ' ' {
            i += 1;
        }
        v.clear();
        let is_quoted = i < b.len() && b[i] == '"';
        if is_quoted {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' && i + 1 < b.len() {
                    v.push(b[i]);
                    v.push(b[i + 1]);
                    i += 2;
                } else {
                    v.push(b[i]);
                    i += 1;
                }
            }
            i += 1;
        } else {
            while i < b.len() && b[i] != ',' && b[i] != '}' {
                v.push(b[i]);
                i += 1;
            }
        }
        match k.as_str() {
            "seq" => seq = v.parse().ok(),
            "rev" => rev = v.parse().ok(),
            _ => {
                let val = if is_quoted { json_unescape(&v) } else { v.to_owned() };
                match k.as_str() {
                    "id" => id = Some(val),
                    "status" => status = val,
                    "date" => date = val,
                    "author" => author = val,
                    "title" => title = val,
                    "files" => files = val,
                    "evidence" => evidence = val,
                    "depends" => depends = val,
                    "note" => note = val,
                    "prev" => prev = val,
                    "hash" => hash = val,
                    _ => {}
                }
            }
        }
    }
    Some(JRec {
        seq: seq?,
        rev: rev?,
        id: id?,
        status,
        date,
        author,
        title,
        files,
        evidence,
        depends,
        note,
        prev,
        hash,
    })
}

fn jload(path: &Path) -> Vec<JRec> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(jparse)
        .collect()
}

fn jappend(path: &Path, r: &JRec) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?;
    writeln!(f, "{}", r.to_json())
}

fn jverify_chain(recs: &[JRec]) -> Result<usize, String> {
    let mut last_seq: u64 = 0;
    let mut cur: std::collections::HashMap<&str, &JRec> = std::collections::HashMap::new();
    for r in recs {
        if r.seq != last_seq + 1 {
            return Err(format!(
                "seq {} follows {} at {} rev {} — chain gap or reorder",
                r.seq, last_seq, r.id, r.rev
            ));
        }
        last_seq = r.seq;
        if r.hash != fnv1a(&r.canon()) {
            return Err(format!(
                "hash mismatch at {} rev {} (seq {}) — line was modified after write",
                r.id, r.rev, r.seq
            ));
        }
        match cur.get(r.id.as_str()) {
            None => {
                if r.rev != 1 {
                    return Err(format!(
                        "{} first revision is rev {}, expected 1",
                        r.id, r.rev
                    ));
                }
                if r.prev != GENESIS {
                    return Err(format!(
                        "{} rev 1 has prev {} — expected genesis",
                        r.id, r.prev
                    ));
                }
            }
            Some(p) => {
                if r.rev != p.rev + 1 {
                    return Err(format!(
                        "{} rev {} follows rev {} — revision gap",
                        r.id, r.rev, p.rev
                    ));
                }
                if r.prev != p.hash {
                    return Err(format!(
                        "{} rev {} prev {} does not match rev {} hash {} — broken row chain",
                        r.id, r.rev, r.prev, p.rev, p.hash
                    ));
                }
            }
        }
        cur.insert(r.id.as_str(), r);
    }
    Ok(recs.len())
}

fn jcheck_cmd(path: &Path) -> bool {
    let recs = jload(path);
    match jverify_chain(&recs) {
        Ok(n) => {
            println!("JSONL chain OK: {} records, {} claim rows", n, {
                let mut s: std::collections::HashSet<&str> = std::collections::HashSet::new();
                recs.iter().for_each(|r| {
                    s.insert(r.id.as_str());
                });
                s.len()
            });
            true
        }
        Err(e) => {
            eprintln!("JSONL chain FAIL: {}", e);
            false
        }
    }
}

// Parse a Markdown ledger file into import events: plain `### CLAIM-n:` (or
// `### CLAIM-n [P]:`) headings are claim creations; every other `### ` heading
// referencing a claim (addenda, VERIFICATION, COLLISION NOTE) is an update.
fn jmd_events(
    path: &Path,
) -> Vec<(
    bool,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
)> {
    // (is_create, id, title, status, date, author, files, note, src_file)
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let mut events = Vec::new();
    let mut cur: Option<(bool, String, String)> = None; // (is_create, id, title)
    let mut status = String::new();
    let mut date = String::new();
    let mut author = String::new();
    let mut files = String::new();
    let mut note = String::new();
    let flush = |cur: &mut Option<(bool, String, String)>,
                 events: &mut Vec<_>,
                 status: &mut String,
                 date: &mut String,
                 author: &mut String,
                 files: &mut String,
                 note: &mut String| {
        if let Some((is_create, id, title)) = cur.take() {
            events.push((
                is_create,
                id,
                title,
                status.clone(),
                date.clone(),
                author.clone(),
                files.clone(),
                note.clone(),
            ));
        }
        status.clear();
        date.clear();
        author.clear();
        files.clear();
        note.clear();
    };
    for line in text.lines() {
        if line.starts_with("### ") {
            flush(
                &mut cur,
                &mut events,
                &mut status,
                &mut date,
                &mut author,
                &mut files,
                &mut note,
            );
            let head = &line[4..];
            // create iff the text between the numeric ID and the first ':' is
            // only bracket tags ([P]) and/or a short alnum suffix (-WI, -VERIFY);
            // anything else (addendum/VERIFICATION/COLLISION NOTE/prose) is an update
            let plain = head.strip_prefix("CLAIM-").and_then(|rest| {
                let dlen = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
                let digits = &rest[..dlen];
                if digits.is_empty() {
                    return None;
                }
                let after = &rest[digits.len()..];
                let mid = match after.find(':') {
                    Some(k) => &after[..k],
                    None => return None,
                };
                let tag_ok = mid.is_empty()
                    || mid
                        .chars()
                        .all(|c| c == ' ' || c == '[' || c == ']' || c.is_ascii_uppercase())
                        && !mid.contains("ADDENDUM")
                        && !mid.contains("VERIFICATION")
                        && !mid.contains("NOTE")
                    || (mid.starts_with('-')
                        && mid[1..].chars().all(|c| c.is_ascii_alphanumeric()));
                if tag_ok {
                    let suffix: String =
                        mid.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                    Some(build_claim_id_suffix("CLAIM-", digits, &suffix))
                } else {
                    None
                }
            });
            match plain {
                Some(id) => {
                    let title = head.splitn(2, ':').nth(1).unwrap_or("").trim();
                    cur = Some((true, id, title.to_owned()));
                }
                None => {
                    if let Some(pos) = head.find("CLAIM-") {
                        let seg = &head[pos + 6..];
                        let dlen = seg.bytes().take_while(|b| b.is_ascii_digit()).count();
                        let digits = &seg[..dlen];
                        if !digits.is_empty() {
                            cur = Some((false, build_claim_id_suffix("CLAIM-", digits, ""), String::new()));
                        }
                    } else if head.starts_with("BROKEN-") {
                        let seg = &head[7..];
                        let dlen = seg.bytes().take_while(|b| b.is_ascii_digit()).count();
                        let digits = &seg[..dlen];
                        if !digits.is_empty() {
                            let title = head.splitn(2, ':').nth(1).unwrap_or("").trim();
                            cur = Some((true, build_claim_id_suffix("BROKEN-", digits, ""), title.to_owned()));
                        }
                    }
                }
            }
        } else if cur.is_some() {
            let t = line.trim_start();
            if t.starts_with("**Status") && status.is_empty() {
                if let Some(v) = extract_value(line) {
                    status = v;
                }
            } else if t.starts_with("**Verified") && status.is_empty() {
                if t.contains("true") {
                    status.clear();
                    status.push_str("VERIFIED");
                }
            } else if t.starts_with("**Date") && date.is_empty() {
                if let Some(v) = extract_value(line) {
                    date = v;
                }
            } else if t.starts_with("**Author") && author.is_empty() {
                if let Some(v) = extract_value(line) {
                    author = v;
                }
            } else if t.starts_with("**Files") && files.is_empty() {
                if let Some(v) = extract_value(line) {
                    files = v;
                }
            } else if t.starts_with("**Note") && note.is_empty() {
                if let Some(v) = extract_value(line) {
                    note = v;
                }
            }
        }
    }
    flush(
        &mut cur,
        &mut events,
        &mut status,
        &mut date,
        &mut author,
        &mut files,
        &mut note,
    );
    let src = path.display().to_string();
    events
        .into_iter()
        .map(|(a, b, c, d, e, f, g, h)| (a, b, c, d, e, f, g, h, src.clone()))
        .collect()
}

fn jnext_seq(recs: &[JRec]) -> u64 {
    recs.iter().map(|r| r.seq).max().unwrap_or(0) + 1
}

fn jnext_claim_id(recs: &[JRec]) -> u64 {
    recs.iter()
        .filter_map(|r| r.id.strip_prefix("CLAIM-")?.parse::<u64>().ok())
        .max()
        .unwrap_or(0)
        + 1
}

// Exit 141 (128+SIGPIPE) when a downstream pipe closes (`claims jlist | head`):
// the stdout println! panic is silenced and reported as a normal pipeline
// early-close, not a crash. All other panics keep their message and exit 101.
fn panic_payload_msg(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else {
        String::new()
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let msg = panic_payload_msg(info.payload());
        if msg.contains("Broken pipe") {
            return;
        }
        let loc = info.location().map(|l| l.to_string()).unwrap_or_default();
        eprintln!("panicked at {}: {}", loc, msg);
    }));
    match std::panic::catch_unwind(run) {
        Ok(()) => {}
        Err(p) => {
            if panic_payload_msg(&*p).contains("Broken pipe") {
                std::process::exit(141);
            }
            std::process::exit(101);
        }
    }
}

// Read-only j* commands must not silently succeed on a missing store: an
// empty result from a typo'd path is indistinguishable from "no claims".
fn jrequire_store(path: &Path) {
    if !path.exists() {
        eprintln!(
            "JSONL store not found at {} — set $CLAIMS_JSONL or run inside the repo",
            path.display()
        );
        std::process::exit(1);
    }
}

fn run() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_help();
        return;
    }
    let cmd = args[1].as_str();
    let ledger_path = ledger_path();

    match cmd {
        "add" => {
            if args.len() < 4 {
                eprintln!("Usage: claims add <ID> <TITLE> --status STATUS --date DATE");
                return;
            }
            let id = args[2].to_uppercase();
            if !id.starts_with("CLAIM-") && !id.starts_with("BROKEN-") {
                eprintln!("ID must start with CLAIM- or BROKEN-");
                return;
            }
            // collect title tokens until first '--'
            let mut title_parts: Vec<&str> = Vec::new();
            let mut i = 3;
            while i < args.len() && !args[i].starts_with("--") {
                title_parts.push(args[i].as_str());
                i += 1;
            }
            let title = title_parts.join(" ");
            if title.is_empty() {
                eprintln!("Title required");
                return;
            }
            let rest = &args[i..];
            let status = parse_kv(rest, "--status").unwrap_or_else(|| "CLAIMED".to_string());
            let allowed = ["CLAIMED", "VERIFIED", "DISPUTED", "SUPERSEDED"];
            if !allowed.contains(&status.as_str()) {
                eprintln!("Invalid status {}", status);
                return;
            }
            let date = parse_kv(rest, "--date").unwrap_or_else(|| "1970-01-01".to_string());
            if date.len() != 10 || !date[4..5].eq("-") {
                eprintln!("Date must be YYYY-MM-DD");
                return;
            }
            let author = parse_kv(rest, "--author");
            let files = parse_kv(rest, "--files");
            // duplicate check
            let existing = parse_ledger(&ledger_path);
            if existing.iter().any(|c| c.id.eq_ignore_ascii_case(&id)) {
                eprintln!(
                    "Claim {} already exists – ledger is append-only, use a new ID",
                    id
                );
                return;
            }
            let claim = Claim {
                id,
                title,
                status,
                date,
                author,
                files,
            };
            if let Err(e) = append_claim(&ledger_path, &claim) {
                eprintln!("Failed to append: {}", e);
                return;
            }
            println!("Appended claim {}", claim.id);
        }
        "verify" => {
            if args.len() < 3 {
                eprintln!("Usage: claims verify <ID> --date DATE [--note NOTE]");
                return;
            }
            let id = args[2].to_uppercase();
            let date = parse_kv(&args[3..], "--date").unwrap_or_else(|| "1970-01-01".to_string());
            let note = parse_kv(&args[3..], "--note").unwrap_or_default();
            let refn = parse_kv(&args[3..], "--ref").unwrap_or_default();
            // ensure claim exists
            let existing = parse_ledger(&ledger_path);
            if !existing.iter().any(|c| c.id.eq_ignore_ascii_case(&id)) {
                eprintln!("Claim {} not found", id);
                return;
            }
            let mut block = String::new();
            let _ = std::fmt::Write::write_fmt(&mut block, format_args!("### VERIFICATION: {} on {}\n", id, date));
            if !note.is_empty() {
                let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Note**: {}\n", note));
            }
            // Optional provenance line (claim.sh record): which upstream
            // commit the entry was verified against.
            if !refn.is_empty() {
                let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Verified-against**: {}\n", refn));
            }
            block.push_str("**Verified**: true\n");
            if let Err(e) = append_before_marker(&ledger_path, &block) {
                eprintln!("Failed to append: {}", e);
                return;
            }
            println!("Appended verification for {}", id);
        }
        "correct" => {
            if args.len() < 3 {
                eprintln!("Usage: claims_cli correct <TARGET> --date DATE --resolves duplicate|date [--note NOTE]");
                return;
            }
            let target = args[2].trim().to_string();
            let date = parse_kv(&args[3..], "--date").unwrap_or_default();
            let kind = parse_kv(&args[3..], "--resolves")
                .unwrap_or_default()
                .to_lowercase();
            let note = parse_kv(&args[3..], "--note").unwrap_or_default();
            if date.is_empty() || kind.is_empty() {
                eprintln!("Usage: claims_cli correct <TARGET> --date DATE --resolves duplicate|date [--note NOTE]");
                std::process::exit(1);
            }
            if kind != "duplicate" && kind != "date" {
                eprintln!("--resolves must be 'duplicate' or 'date'");
                std::process::exit(1);
            }
            // Refuse to correct something that is not in the ledger: a typo
            // would silently resolve nothing and leave the defect in place.
            let text = std::fs::read_to_string(&ledger_path).unwrap_or_default();
            let known = text.lines().any(|l| match l.strip_prefix("### ") {
                Some(subject) => {
                    let subject = subject.trim();
                    subject
                        .strip_prefix(target.as_str())
                        .is_some_and(|r| r.is_empty() || r.starts_with(':') || r.starts_with(' '))
                }
                None => false,
            });
            if !known {
                eprintln!(
                    "No ledger heading matches '{}' — refusing to correct an unknown target",
                    target
                );
                std::process::exit(1);
            }
            let mut block = String::new();
            let _ = std::fmt::Write::write_fmt(&mut block, format_args!("#### CORRECTION: {} on {}\n", target, date));
            let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Corrects**: {}\n", target));
            let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Resolves**: {}\n", kind));
            let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Corrected-on**: {}\n", date));
            if !note.is_empty() {
                let _ = std::fmt::Write::write_fmt(&mut block, format_args!("**Note**: {}\n", note));
            }
            if let Err(e) = append_before_marker(&ledger_path, &block) {
                eprintln!("Failed to append: {}", e);
                return;
            }
            println!("Appended correction for {} ({})", target, kind);
        }
        "jimport" => {
            if args.len() < 3 {
                eprintln!("Usage: claims jimport <ledger.md> [more.md ...]");
                return;
            }
            let jp = jpath();
            let mut recs = jload(&jp);
            if let Err(e) = jverify_chain(&recs) {
                eprintln!("JSONL chain FAIL: {}", e);
                std::process::exit(1);
            }
            let mut events = Vec::new();
            for file in &args[2..] {
                let p = Path::new(file);
                if !p.exists() {
                    eprintln!("ledger file not found: {}", file);
                    std::process::exit(1);
                }
                events.extend(jmd_events(p));
            }
            let mut imported = 0u32;
            // pass 1: creations (files are not strictly chronological, so all
            // rev-1 rows land before any update chains onto them)
            for (is_create, id, title, status, date, author, files, _note, src) in &events {
                if *is_create && !recs.iter().any(|r| r.id == *id) {
                    let mut r = build_import_create_jrec(
                        jnext_seq(&recs),
                        id,
                        status,
                        date,
                        author,
                        title,
                        files,
                        src,
                    );
                    r.seal();
                    if let Err(e) = jappend(&jp, &r) {
                        eprintln!("write failed: {}", e);
                        std::process::exit(1);
                    }
                    recs.push(r);
                    imported += 1;
                }
            }
            // pass 2: updates in file order; a duplicate create (same ID twice
            // in the historical ledger) chains as a revision of the first row
            let mut seen_create: std::collections::HashSet<&str> =
                std::collections::HashSet::new();
            for (is_create, id, title, status, date, author, _files, note, _src) in &events {
                let duplicate_create = *is_create && !seen_create.insert(id.as_str());
                if (!*is_create || duplicate_create) && (!status.is_empty() || !note.is_empty()) {
                    let prev = match recs.iter().rev().find(|r| r.id == *id) {
                        Some(p) => p,
                        None => {
                            eprintln!("update for unknown claim {} — skipped", id);
                            continue;
                        }
                    };
                    let mut r = build_import_update_jrec(
                        jnext_seq(&recs),
                        prev,
                        id,
                        status,
                        date,
                        author,
                        title,
                        note,
                    );
                    r.seal();
                    if let Err(e) = jappend(&jp, &r) {
                        eprintln!("write failed: {}", e);
                        std::process::exit(1);
                    }
                    recs.push(r);
                    imported += 1;
                }
            }
            println!("Imported {} records into {}", imported, jp.display());
            jcheck_cmd(&jp);
        }
        "jadd" => {
            if args.len() < 4 {
                eprintln!("Usage: claims jadd <ID> <TITLE> --status STATUS --date DATE [--author A] [--files F] [--depends D]");
                return;
            }
            let jp = jpath();
            let recs = jload(&jp);
            if let Err(e) = jverify_chain(&recs) {
                eprintln!("refusing to write — JSONL chain FAIL: {}", e);
                std::process::exit(1);
            }
            let id = args[2].to_uppercase();
            if !id.starts_with("CLAIM-") && !id.starts_with("BROKEN-") {
                eprintln!("ID must start with CLAIM- or BROKEN-");
                return;
            }
            if recs.iter().any(|r| r.id == id) {
                eprintln!("{} already exists in the store — duplicate IDs are structurally impossible; use jupdate", id);
                return;
            }
            let mut title_parts: Vec<&str> = Vec::new();
            let mut i = 3;
            while i < args.len() && !args[i].starts_with("--") {
                title_parts.push(args[i].as_str());
                i += 1;
            }
            let title = title_parts.join(" ");
            if title.is_empty() {
                eprintln!("Title required");
                return;
            }
            let rest = &args[i..];
            let status = parse_kv(rest, "--status").unwrap_or_else(|| "CLAIMED".to_string());
            let date = parse_kv(rest, "--date").unwrap_or_else(|| "1970-01-01".to_string());
            let mut r = JRec {
                seq: jnext_seq(&recs),
                rev: 1,
                id,
                status,
                date,
                author: parse_kv(rest, "--author").unwrap_or_default(),
                title,
                files: parse_kv(rest, "--files").unwrap_or_default(),
                evidence: parse_kv(rest, "--evidence").unwrap_or_default(),
                depends: parse_kv(rest, "--depends").unwrap_or_default(),
                note: String::new(),
                prev: GENESIS.to_string(),
                hash: String::new(),
            };
            r.seal();
            if let Err(e) = jappend(&jp, &r) {
                eprintln!("write failed: {}", e);
                std::process::exit(1);
            }
            println!("Appended {} rev 1 (seq {}, hash {})", r.id, r.seq, r.hash);
        }
        "jupdate" => {
            if args.len() < 3 {
                eprintln!(
                    "Usage: claims jupdate <ID> [--status S] [--note N] [--date D] [--author A]"
                );
                return;
            }
            let jp = jpath();
            let recs = jload(&jp);
            if let Err(e) = jverify_chain(&recs) {
                eprintln!("refusing to write — JSONL chain FAIL: {}", e);
                std::process::exit(1);
            }
            let id = args[2].to_uppercase();
            let prev = match recs.iter().filter(|r| r.id == id).last() {
                Some(p) => p.clone(),
                None => {
                    eprintln!("{} not found in store", id);
                    std::process::exit(1);
                }
            };
            let rest = &args[3..];
            let mut r = JRec {
                seq: jnext_seq(&recs),
                rev: prev.rev + 1,
                id: prev.id.clone(),
                status: parse_kv(rest, "--status").unwrap_or_else(|| prev.status.clone()),
                date: parse_kv(rest, "--date").unwrap_or_else(|| prev.date.clone()),
                author: parse_kv(rest, "--author").unwrap_or_else(|| prev.author.clone()),
                title: prev.title.clone(),
                files: prev.files.clone(),
                evidence: prev.evidence.clone(),
                depends: prev.depends.clone(),
                note: parse_kv(rest, "--note").unwrap_or_default(),
                prev: prev.hash.clone(),
                hash: String::new(),
            };
            r.seal();
            if let Err(e) = jappend(&jp, &r) {
                eprintln!("write failed: {}", e);
                std::process::exit(1);
            }
            println!(
                "Appended {} rev {} (seq {}, prev {}, hash {})",
                r.id, r.rev, r.seq, r.prev, r.hash
            );
        }
        "jshow" => {
            if args.len() < 3 {
                eprintln!("Usage: claims jshow <ID>");
                std::process::exit(1);
            }
            let id = args[2].to_uppercase();
            let jp = jpath();
            jrequire_store(&jp);
            let recs = jload(&jp);
            let mut found = false;
            for r in recs.iter().filter(|r| r.id == id) {
                found = true;
                println!(
                    "rev {} (seq {}) [{}] {} — {}",
                    r.rev, r.seq, r.status, r.date, r.title
                );
                if !r.note.is_empty() {
                    println!("  note: {}", r.note);
                }
                println!("  prev {} -> hash {}", r.prev, r.hash);
            }
            if !found {
                eprintln!("{} not found in store", id);
                std::process::exit(1);
            }
        }
        "jlist" => {
            let mut status_filter: Option<&str> = None;
            for a in args.iter().skip(2) {
                if let Some(s) = a.strip_prefix("--status=") {
                    status_filter = Some(s);
                } else if a == "--status" {
                    eprintln!("Usage: claims jlist [--status=PREFIX]");
                    std::process::exit(1);
                } else {
                    eprintln!(
                        "Unknown argument '{}' — Usage: claims jlist [--status=PREFIX]",
                        a
                    );
                    std::process::exit(1);
                }
            }
            let jp = jpath();
            jrequire_store(&jp);
            let recs = jload(&jp);
            let mut cur: std::collections::HashMap<&str, &JRec> =
                std::collections::HashMap::new();
            for r in &recs {
                cur.insert(r.id.as_str(), r);
            }
            let mut rows: Vec<&&JRec> = cur.values().collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r.seq));
            for r in rows {
                if let Some(s) = status_filter {
                    if !r.status.starts_with(s) {
                        continue;
                    }
                }
                println!(
                    "{}  rev{}  {}  {}  {}",
                    r.id, r.rev, r.status, r.date, r.title
                );
            }
        }
        "jcheck" => {
            if args.len() > 2 {
                eprintln!("Usage: claims jcheck — no arguments; the store path resolves via $CLAIMS_JSONL or repo discovery");
                std::process::exit(1);
            }
            let jp = jpath();
            jrequire_store(&jp);
            if !jcheck_cmd(&jp) {
                std::process::exit(1);
            }
        }
        "jnext" => {
            let recs = jload(&jpath());
            println!("next seq: {}", jnext_seq(&recs));
            println!("next free claim ID: CLAIM-{}", jnext_claim_id(&recs));
        }
        _ => {
            let claims = parse_ledger(&ledger_path);
            match cmd {
                "list" => {
                    let mut status_filter: Option<&str> = None;
                    let mut since_filter: Option<&str> = None;
                    for a in args.iter().skip(2) {
                        if let Some(s) = a.strip_prefix("--status=") {
                            status_filter = Some(s);
                        }
                        if let Some(s) = a.strip_prefix("--since=") {
                            since_filter = Some(s);
                        }
                    }
                    for c in &claims {
                        if let Some(s) = status_filter {
                            if !c.status.eq_ignore_ascii_case(s) {
                                continue;
                            }
                        }
                        if let Some(since) = since_filter {
                            if c.date.as_str() < since {
                                continue;
                            }
                        }
                        println!("{}  {}  {}  {}", c.id, c.status, c.date, c.title);
                    }
                }
                "show" => {
                    if args.len() < 3 {
                        eprintln!("Missing CLAIM-ID");
                        return;
                    }
                    let id = args[2].to_uppercase();
                    if let Some(c) = claims.iter().find(|c| c.id.eq_ignore_ascii_case(&id)) {
                        println!("{}: {}", c.id, c.title);
                        println!("Status: {}", c.status);
                        println!("Date: {}", c.date);
                        if let Some(a) = &c.author {
                            println!("Author: {}", a);
                        }
                        if let Some(f) = &c.files {
                            println!("Files: {}", f);
                        }
                    } else {
                        eprintln!("Claim {} not found", id);
                    }
                }
                "stale" => {
                    let days: i64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3);
                    let today = today_days();
                    for c in claims
                        .iter()
                        .filter(|c| c.status.eq_ignore_ascii_case("CLAIMED"))
                    {
                        match parse_date_days(&c.date) {
                            Some(d) if today - d >= days => {
                                println!(
                                    "{}  CLAIMED since {}  {} ({}d)",
                                    c.id,
                                    c.date,
                                    c.title,
                                    today - d
                                );
                            }
                            Some(_) => {}
                            None => eprintln!(
                                "skipping {}: unparseable date '{}'",
                                c.id, c.date
                            ),
                        }
                    }
                }
                "check" => {
                    // Historical defects are not rewritten in place: a
                    // `#### CORRECTION:` block names the defect it resolves and
                    // check accepts exactly what is named. Unresolved defects
                    // still fail, so the tolerance cannot go stale silently.
                    let mut bad_dates: Vec<(&str, &str)> = Vec::new();
                    let mut dupes: Vec<&str> = Vec::new();
                    let mut ok = true;
                    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
                    for c in &claims {
                        if !c.id.starts_with("CLAIM-") {
                            eprintln!("Bad ID: {}", c.id);
                            ok = false;
                        }
                        if c.status.is_empty() {
                            eprintln!("Missing status for {}", c.id);
                            ok = false;
                        }
                        if c.date.len() != 10 || !c.date.contains('-') {
                            bad_dates.push((c.id.as_str(), c.date.as_str()));
                        }
                        if !seen.insert(c.id.as_str()) {
                            dupes.push(c.id.as_str());
                        }
                    }
                    let raw = std::fs::read_to_string(&ledger_path).unwrap_or_default();
                    let corrections = parse_corrections(&raw);
                    let corrected = |id: &str, kind: &str| {
                        corrections.iter().any(|(t, k)| t == id && k == kind)
                    };
                    let mut resolved = 0usize;
                    for (id, date) in &bad_dates {
                        if corrected(id, "date") {
                            resolved += 1;
                        } else {
                            eprintln!("Bad date {} for {}", date, id);
                            ok = false;
                        }
                    }
                    for id in &dupes {
                        if corrected(id, "duplicate") {
                            resolved += 1;
                        } else {
                            eprintln!("Duplicate ID {}", id);
                            ok = false;
                        }
                    }
                    // The end marker is the registry's append boundary: entries
                    // after it are invisible to the compaction manifest and to
                    // readers that stop there. A missing marker is fatal always;
                    // a marker that has drifted off EOF is reported as a warning
                    // (pre-existing in shipped ledgers) and fails only --strict.
                    let strict = args.iter().any(|a| a == "--strict");
                    let text = std::fs::read_to_string(&ledger_path).unwrap_or_default();
                    let has_marker = text
                        .lines()
                        .any(|l| l.trim_start().starts_with("*End of Claims Ledger"));
                    let last_nonempty = text
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("")
                        .trim_start();
                    let mut after_marker: Option<usize> = None;
                    if has_marker && !last_nonempty.starts_with("*End of Claims Ledger") {
                        let mut n = 0usize;
                        let mut seen_marker = false;
                        for l in text.lines() {
                            if seen_marker && !l.trim().is_empty() {
                                n += 1;
                            }
                            if l.trim_start().starts_with("*End of Claims Ledger") {
                                seen_marker = true;
                            }
                        }
                        after_marker = Some(n);
                    }
                    if !has_marker {
                        eprintln!(
                            "Bad marker: {} (no *End of Claims Ledger line)",
                            ledger_path.display()
                        );
                        ok = false;
                    } else if let Some(n) = after_marker {
                        if strict {
                            eprintln!(
                                "Bad marker: {} ({} non-empty lines after it)",
                                ledger_path.display(),
                                n
                            );
                            ok = false;
                        } else {
                            eprintln!(
                                "warn: end marker is not the last non-empty line ({} lines after it) — pass --strict to fail",
                                n
                            );
                        }
                    }
                    if ok {
                        if resolved > 0 {
                            println!(
                                "Ledger integrity OK: {} claims ({} defect(s) resolved by appended corrections)",
                                claims.len(),
                                resolved
                            );
                        } else {
                            println!("Ledger integrity OK: {} claims", claims.len());
                        }
                    } else {
                        std::process::exit(1);
                    }
                }
                "stats" => {
                    use std::collections::HashMap;
                    let mut map: HashMap<&str, usize> = HashMap::new();
                    for c in &claims {
                        *map.entry(c.status.as_str()).or_insert(0usize) += 1;
                    }
                    for (k, v) in map {
                        println!("{}: {}", k, v);
                    }
                }
                "help" => print_help(),
                _ => {
                    eprintln!("Unknown command");
                    print_help();
                }
            }
        }
    }
    // Flush inside the catch_unwind scope: piped stdout is block-buffered, so
    // the EPIPE for `jlist | head` often surfaces only on this final flush —
    // handle it here as a clean 141 instead of an exit-time panic.
    use std::io::Write as _;
    if let Err(e) = std::io::stdout().flush() {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(141);
        }
        eprintln!("stdout flush failed: {}", e);
        std::process::exit(1);
    }
}

fn build_claim_id_suffix(prefix: &str, digits: &str, suffix: &str) -> String {
    let mut out = String::with_capacity(prefix.len() + digits.len() + suffix.len());
    out.push_str(prefix);
    out.push_str(digits);
    out.push_str(suffix);
    out
}

#[allow(clippy::too_many_arguments)]
fn build_import_create_jrec(
    seq: u64,
    id: &str,
    status: &str,
    date: &str,
    author: &str,
    title: &str,
    files: &str,
    src: &str,
) -> JRec {
    JRec {
        seq,
        rev: 1,
        id: id.to_owned(),
        status: if status.is_empty() {
            "CLAIMED".to_owned()
        } else {
            status.to_owned()
        },
        date: date.to_owned(),
        author: author.to_owned(),
        title: title.to_owned(),
        files: files.to_owned(),
        evidence: format!("{}#{}", src, id),
        depends: String::new(),
        note: String::new(),
        prev: GENESIS.to_owned(),
        hash: String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_import_update_jrec(
    seq: u64,
    prev: &JRec,
    id: &str,
    status: &str,
    date: &str,
    author: &str,
    title: &str,
    note: &str,
) -> JRec {
    JRec {
        seq,
        rev: prev.rev + 1,
        id: id.to_owned(),
        status: if status.is_empty() {
            prev.status.clone()
        } else {
            status.to_owned()
        },
        date: if date.is_empty() {
            prev.date.clone()
        } else {
            date.to_owned()
        },
        author: if author.is_empty() {
            prev.author.clone()
        } else {
            author.to_owned()
        },
        title: if title.is_empty() {
            prev.title.clone()
        } else {
            title.to_owned()
        },
        files: prev.files.clone(),
        evidence: prev.evidence.clone(),
        depends: prev.depends.clone(),
        note: if note.is_empty() {
            title.to_owned()
        } else {
            note.to_owned()
        },
        prev: prev.hash.clone(),
        hash: String::new(),
    }
}
