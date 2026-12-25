//! Read-only analysis (`audit`, `clean`) and derived-index generation
//! (`organize`, `citations`).

use std::fmt::Write as _;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use super::lock;
use super::manifest::{self, ManifestReport};
use super::model::{self, JsonlStore, Section, SectionKind};
use super::{CmdError, CmdResult};

#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
    pub ledger: PathBuf,
    pub jsonl: PathBuf,
    pub manifest: PathBuf,
    pub index: PathBuf,
    pub backups: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Audit {
    pub ledger: PathBuf,
    pub jsonl: PathBuf,
    pub ledger_bytes: u64,
    pub ledger_lines: usize,
    pub sections: usize,
    pub claim_creates: usize,
    pub broken_creates: usize,
    pub update_sections: usize,
    pub verifications: usize,
    pub other_sections: usize,
    pub unique_ids: usize,
    pub duplicate_ids: Vec<String>,
    pub missing_status: Vec<String>,
    pub bad_dates: Vec<(String, String)>,
    pub free_text_status: Vec<(String, String)>,
    pub marker_lines: usize,
    pub unmirrored: Vec<String>,
    pub missing_markdown: Vec<String>,
    pub drift: Vec<(String, String, String)>,
    pub jsonl_records: usize,
    pub jsonl_rows: usize,
    pub chain_ok: bool,
    pub chain_error: Option<String>,
    pub movable_sections: usize,
    pub movable_bytes: u64,
    pub movable_lines: usize,
    pub kept_sections: usize,
    pub projected_bytes: u64,
    pub projected_lines: usize,
    pub blank_lines: usize,
    pub repeated_lines: usize,
    pub unique_lines: usize,
    pub top_repeated: Vec<(usize, String)>,
    pub max_id: Option<u64>,
    pub next_id: Option<u64>,
    pub manifest: ManifestReport,
    pub manifest_ok: bool,
}

fn count_lines(data: &[u8]) -> usize {
    if data.is_empty() {
        return 0;
    }
    let n = data.iter().filter(|b| **b == b'\n').count();
    if data.ends_with(b"\n") {
        n
    } else {
        n + 1
    }
}

fn analyze_lines(data: &[u8]) -> (usize, usize, usize, Vec<(usize, String)>) {
    let text = String::from_utf8_lossy(data);
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut non_blank = 0usize;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        non_blank += 1;
        *counts.entry(line).or_insert(0) += 1;
    }
    let unique = counts.len();
    let repeated = non_blank.saturating_sub(unique);
    let mut top_refs: Vec<(usize, &str)> = counts.into_iter().map(|(k, v)| (v, k)).collect();
    top_refs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    top_refs.truncate(5);
    let top: Vec<(usize, String)> = top_refs
        .into_iter()
        .map(|(v, k)| (v, k.to_owned()))
        .collect();
    let blank = text.lines().filter(|l| l.trim().is_empty()).count();
    (blank, repeated, unique, top)
}

/// Claim IDs already living in a frozen `CLAIMS_LEDGER_ARCHIVE*.md`.
fn archive_ids(root: &Path) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let dir = root.join("docs/development");
    let Ok(rd) = fs::read_dir(&dir) else { return set };
    for e in rd.flatten() {
        let p = e.path();
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with("CLAIMS_LEDGER_ARCHIVE") || !name.ends_with(".md") {
            continue;
        }
        let Ok(data) = fs::read(&p) else { continue };
        for s in model::scan(&data) {
            if s.is_create {
                if let Some(id) = s.id {
                    set.insert(id);
                }
            }
        }
    }
    set
}

pub fn audit(paths: &Paths) -> CmdResult<Audit> {
    let data = fs::read(&paths.ledger)
        .map_err(|e| CmdError::new(1, format!("cannot read {}: {}", paths.ledger.display(), e)))?;
    let sections = model::scan(&data);

    let mut a = Audit {
        ledger: paths.ledger.clone(),
        jsonl: paths.jsonl.clone(),
        ledger_bytes: data.len() as u64,
        ledger_lines: count_lines(&data),
        sections: sections.len(),
        ..Default::default()
    };

    let mut create_ids: HashMap<&str, usize> = HashMap::new();
    let mut all_ids: BTreeSet<&str> = BTreeSet::new();
    for s in &sections {
        match s.kind {
            SectionKind::Claim => {
                a.claim_creates += 1;
                if let Some(id) = &s.id {
                    *create_ids.entry(id.as_str()).or_insert(0) += 1;
                }
                if s.status.is_none() {
                    push_opt_id(&mut a.missing_status, s.id.as_deref());
                }
                if let Some(date) = &s.date {
                    if !is_iso_date(date) {
                        push_id_pair(&mut a.bad_dates, s.id.as_deref(), date);
                    }
                } else {
                    push_id_pair(&mut a.bad_dates, s.id.as_deref(), "");
                }
                if let Some(st) = &s.status {
                    let p = model::status_prefix(st);
                    if !matches!(p.as_str(), "CLAIMED" | "VERIFIED" | "DISPUTED" | "SUPERSEDED") {
                        push_id_pair(&mut a.free_text_status, s.id.as_deref(), st);
                    }
                }
            }
            SectionKind::Broken => {
                a.broken_creates += 1;
                // inserted below for every SectionKind
            }
            SectionKind::Verification => a.verifications += 1,
            SectionKind::Update => a.update_sections += 1,
            SectionKind::Other => a.other_sections += 1,
        }
        if let Some(id) = s.id.as_deref() {
            all_ids.insert(id);
        }
    }

    let text = String::from_utf8_lossy(&data);
    a.marker_lines = text
        .lines()
        .filter(|l| model::is_eof_marker(l))
        .count();

    a.duplicate_ids = create_ids
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(id, _)| (*id).to_owned())
        .collect();
    a.unique_ids = create_ids.len();

    let jsonl = match model::load_jsonl(&paths.jsonl) {
        Ok(s) => s,
        Err(e) => {
            a.chain_ok = false;
            a.chain_error = Some(e);
            JsonlStore {
                records: Vec::new(),
                current: BTreeMap::new(),
            }
        }
    };
    if a.chain_error.is_none() {
        match model::verify_chain(&jsonl) {
            Ok(n) => {
                a.chain_ok = true;
                a.jsonl_records = n;
            }
            Err(e) => {
                a.chain_ok = false;
                a.chain_error = Some(e);
                a.jsonl_records = jsonl.records.len();
            }
        }
    } else {
        a.jsonl_records = jsonl.records.len();
    }
    a.jsonl_rows = jsonl.rows();

    // The manifest is needed before the missing-Markdown check so archived IDs
    // are not reported as "missing" from the active ledger.
    a.manifest = manifest::verify(&paths.manifest, &paths.ledger)?;
    a.manifest_ok = a.manifest.ok();

    // IDs that appear only in one store. Claims already moved to a frozen
    // `CLAIMS_LEDGER_ARCHIVE*.md` are expected to be absent from the active
    // ledger and are not "missing".
    let archived_pre = archive_ids(&paths.root);
    for &id in &all_ids {
        if !jsonl.current.contains_key(id) {
            a.unmirrored.push(id.to_owned());
        }
    }
    for id in jsonl.current.keys() {
        if !all_ids.contains(id.as_str())
            && !a.manifest.archived_ids.contains_key(id)
            && !archived_pre.contains(id)
        {
            a.missing_markdown.push(id.to_owned());
        }
    }

    // Markdown status vs JSONL current status (informational drift).
    for s in &sections {
        if !s.is_create {
            continue;
        }
        let Some(id) = &s.id else { continue };
        let Some(st) = &s.status else { continue };
        if let Some(js) = jsonl.status_of(id) {
            let md = model::status_prefix(st);
            let j = model::status_prefix(js);
            if md != j {
                a.drift.push((id.to_owned(), md, j));
            }
        }
    }

    let max_id = model::max_id(all_ids.iter().copied());
    a.max_id = max_id;
    a.next_id = max_id.map(|m| m + 1);

    // Compaction projection: terminal sections, excluding the highest ID (the
    // allocator invariant), unmirrored claims, and marker-bearing sections.
    let max = max_id;
    for s in &sections {
        let movable = match &s.id {
            Some(id) => {
                jsonl.is_terminal(id)
                    && model::id_number(id) != max
                    && !a.unmirrored.iter().any(|u| u == id)
                    && !s.contains_marker
            }
            None => false,
        };
        if movable {
            a.movable_sections += 1;
            a.movable_bytes += (s.body_end - s.start) as u64;
            a.movable_lines += s.line_end.saturating_sub(s.line_start) + 1;
        }
    }
    a.kept_sections = a.sections.saturating_sub(a.movable_sections);
    a.projected_bytes = a.ledger_bytes.saturating_sub(a.movable_bytes);
    a.projected_lines = a.ledger_lines.saturating_sub(a.movable_lines);

    let (blank, repeated, unique, top) = analyze_lines(&data);
    a.blank_lines = blank;
    a.repeated_lines = repeated;
    a.unique_lines = unique;
    a.top_repeated = top;

    Ok(a)
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..].iter().all(|c| c.is_ascii_digit())
}

fn pct(part: u64, whole: u64) -> String {
    if whole == 0 {
        return "0.0%".into();
    }
    format!("{:.1}%", part as f64 * 100.0 / whole as f64)
}

pub fn audit_json(a: &Audit) -> serde_json::Value {
    serde_json::json!({
        "ledger": a.ledger.display().to_string(),
        "jsonl": a.jsonl.display().to_string(),
        "ledger_bytes": a.ledger_bytes,
        "ledger_lines": a.ledger_lines,
        "sections": a.sections,
        "claim_creates": a.claim_creates,
        "broken_creates": a.broken_creates,
        "update_sections": a.update_sections,
        "verifications": a.verifications,
        "unique_ids": a.unique_ids,
        "duplicate_ids": a.duplicate_ids,
        "missing_status": a.missing_status,
        "bad_dates": a.bad_dates,
        "free_text_status": a.free_text_status,
        "eof_markers": a.marker_lines,
        "unmirrored": a.unmirrored,
        "missing_markdown": a.missing_markdown,
        "drift": a.drift,
        "jsonl_records": a.jsonl_records,
        "jsonl_rows": a.jsonl_rows,
        "chain_ok": a.chain_ok,
        "chain_error": a.chain_error,
        "movable_sections": a.movable_sections,
        "movable_bytes": a.movable_bytes,
        "movable_lines": a.movable_lines,
        "projected_bytes": a.projected_bytes,
        "projected_lines": a.projected_lines,
        "blank_lines": a.blank_lines,
        "repeated_lines": a.repeated_lines,
        "unique_lines": a.unique_lines,
        "top_repeated": a.top_repeated,
        "max_id": a.max_id,
        "next_id": a.next_id,
        "manifest_ok": a.manifest_ok,
        "manifest_errors": a.manifest.errors,
    })
}

pub fn render_audit(a: &Audit, json: bool) -> String {
    if json {
        return serde_json::to_string_pretty(&audit_json(a)).unwrap_or_else(|_| "{}".into());
    }

    let mut s = String::new();
    let _ = write!(s, "ledger audit: {}\n", a.ledger.display());
    let _ = write!(s, 
        "  size {} B, {} lines, {} sections ({} claim creates, {} BROKEN, {} updates, {} VERIFICATION, {} other)\n",
        a.ledger_bytes, a.ledger_lines, a.sections, a.claim_creates, a.broken_creates,
        a.update_sections, a.verifications, a.other_sections
    );
    let _ = write!(s, 
        "  unique claim IDs: {} (duplicates: {})\n",
        a.unique_ids,
        if a.duplicate_ids.is_empty() {
            "none".to_string()
        } else {
            a.duplicate_ids.join(", ")
        }
    );
    let _ = write!(s, 
        "  JSONL: {} records, {} rows, chain {}\n",
        a.jsonl_records,
        a.jsonl_rows,
        if a.chain_ok { "OK" } else { "FAIL" }
    );
    if let Some(e) = &a.chain_error {
        let _ = write!(s, "    chain error: {}\n", e);
    }
    let _ = write!(s, 
        "  blank lines: {} ({}), repeated: {} ({}), unique: {}\n",
        a.blank_lines,
        pct(a.blank_lines as u64, a.ledger_lines as u64),
        a.repeated_lines,
        pct(a.repeated_lines as u64, a.ledger_lines as u64),
        a.unique_lines
    );
    for (n, line) in a.top_repeated.iter().take(3) {
        let short: String = line.chars().take(60).collect();
        let _ = writeln!(s, "    x{} {}", n, short);
    }
    if !a.unmirrored.is_empty() {
        let _ = write!(s, "  Markdown-only IDs: {}\n", a.unmirrored.join(", "));
    }
    if !a.missing_markdown.is_empty() {
        let _ = write!(s, 
            "  JSONL-only IDs ({}): {}\n",
            a.missing_markdown.len(),
            a.missing_markdown
                .iter()
                .take(8)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !a.drift.is_empty() {
        let _ = write!(s, 
            "  Markdown vs JSONL status drift: {} claims (informational; JSONL is current)\n",
            a.drift.len()
        );
    }
    if !a.missing_status.is_empty() {
        let _ = write!(s, 
            "  missing **Status**: {} claim(s)\n",
            a.missing_status.len()
        );
    }
    if !a.bad_dates.is_empty() {
        let _ = write!(s, "  bad/missing dates: {}\n", a.bad_dates.len());
    }
    if !a.free_text_status.is_empty() {
        let _ = write!(s, 
            "  free-text statuses: {} (classified by first token)\n",
            a.free_text_status.len()
        );
    }
    if a.marker_lines > 0 {
        let _ = write!(s, 
            "  EOF markers: {} (kept in place; not moved)\n",
            a.marker_lines
        );
    }
    let _ = write!(s, 
        "  compaction potential: {} sections, {} lines, {} B ({} of file)\n",
        a.movable_sections,
        a.movable_lines,
        a.movable_bytes,
        pct(a.movable_bytes, a.ledger_bytes)
    );
    let _ = write!(s, 
        "  projected after compaction: {} lines, {} B\n",
        a.projected_lines, a.projected_bytes
    );
    let _ = write!(s, 
        "  manifest: {} ({} active runs, {} reverts)\n",
        if a.manifest_ok { "OK" } else { "FAIL" },
        a.manifest.active_runs,
        a.manifest.reverts
    );
    for e in a.manifest.errors.iter().take(5) {
        let _ = writeln!(s, "    manifest error: {}", e);
    }
    if let Some(m) = a.max_id {
        let _ = writeln!(
            s,
            "  highest claim ID: CLAIM-{:03} (kept by the allocator invariant)",
            m
        );
    }
    if let Some(next_id) = a.next_id {
        let _ = writeln!(s, "  next free claim ID: CLAIM-{:03}", next_id);
    }
    s
}

// ---------------------------------------------------------------------------
// clean
// ---------------------------------------------------------------------------

/// Sections with no recognizable claim ID and non-empty bodies are
/// quarantine candidates. They are never removed without `--apply-quarantine`.
pub fn quarantine_candidates(data: &[u8], sections: &[Section]) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    for s in sections {
        if s.kind == SectionKind::Other && s.id.is_none() && s.body_end > s.start {
            let body = String::from_utf8_lossy(&data[s.start..s.body_end]);
            if body.trim().is_empty() {
                continue;
            }
            out.push((s.start, s.body_end, s.heading.to_owned()));
        }
    }
    out
}

pub fn clean(paths: &Paths, apply: bool, json: bool) -> CmdResult<i32> {
    let a = audit(paths)?;
    let data = fs::read(&paths.ledger)
        .map_err(|e| CmdError::new(1, format!("cannot read {}: {}", paths.ledger.display(), e)))?;
    let sections = model::scan(&data);
    let candidates = quarantine_candidates(&data, &sections);

    if json {
        let payload = serde_json::json!({
            "audit": audit_json(&a),
            "quarantine_candidates": candidates.iter().map(|(s, e, h)| serde_json::json!({
                "start": s, "end": e, "heading": h,
            })).collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
        );
    } else {
        print!("{}", render_audit(&a, false));
        println!("  quarantine candidates (no claim ID): {}", candidates.len());
        for (_, _, h) in candidates.iter().take(10) {
            println!("    {}", h.chars().take(80).collect::<String>());
        }
        if !apply && !candidates.is_empty() {
            println!("  dry-run only; pass --apply-quarantine to move them verbatim");
        }
    }

    if apply && !candidates.is_empty() {
        let _lock = lock::LedgerLock::acquire(&paths.root, std::time::Duration::from_secs(5))?;
        let run = super::timestamp_run();
        let dir = paths.root.join("docs/development");
        let qpath = dir.join(format!("CLAIMS_LEDGER_QUARANTINE-{}.md", run));
        let mut out = String::new();
        out.push_str("# Quarantined ledger sections\n\n");
        let _ = write!(out, "Run `{}` — moved verbatim by `vectra-cli ledger clean`.\n\n", run);
        let mut ranges: Vec<(usize, usize, String)> = candidates;
        ranges.sort_by_key(|(s, _, _)| *s);
        let mut keep = Vec::with_capacity(data.len());
        let mut cursor = 0usize;
        for (start, end, heading) in &ranges {
            if *start < cursor || *end > data.len() {
                continue;
            }
            keep.extend_from_slice(&data[cursor..*start]);
            let body = &data[*start..*end];
            let _ = write!(out, "## {}\n\n", heading);
            out.push_str(&String::from_utf8_lossy(body));
            if !body.ends_with(b"\n") {
                out.push('\n');
            }
            out.push('\n');
            cursor = *end;
        }
        keep.extend_from_slice(&data[cursor..]);
        let qbytes = out.as_bytes();
        lock::atomic_write(&qpath, qbytes)?;
        lock::atomic_write(&paths.ledger, &keep)?;
        println!(
            "  moved {} section(s) to {} ({} B)",
            ranges.len(),
            qpath.display(),
            qbytes.len()
        );
    }

    Ok(if !a.manifest_ok || !a.chain_ok { 2 } else { 0 })
}

// ---------------------------------------------------------------------------
// organize
// ---------------------------------------------------------------------------

pub fn render_index(paths: &Paths, a: &Audit) -> String {
    let data = fs::read(&paths.ledger).unwrap_or_default();
    let sections = model::scan(&data);
    let mut creates: BTreeMap<&str, &Section> = BTreeMap::new();
    for s in &sections {
        if s.is_create {
            if let Some(id) = s.id.as_deref() {
                creates.insert(id, s);
            }
        }
    }
    let jsonl = model::load_jsonl(&paths.jsonl).ok();
    let mut active: Vec<(&str, String, &str, &str, Option<(usize, usize)>)> = Vec::new();
    if let Some(store) = &jsonl {
        for (id, r) in &store.current {
            let p = model::status_prefix(&r.status);
            if matches!(p.as_str(), "VERIFIED" | "SUPERSEDED") {
                continue;
            }
            let sec = creates.get(id.as_str()).copied();
            let title = sec
                .and_then(|s| s.title.as_deref())
                .unwrap_or(r.title.as_str());
            let lines = sec.map(|s| (s.line_start, s.line_end));
            active.push((id.as_str(), p, r.date.as_str(), title, lines));
        }
    }
    for id in &a.unmirrored {
        if let Some(s) = creates.get(id.as_str()).copied() {
            active.push((
                id.as_str(),
                s.status_prefix(),
                s.date.as_deref().unwrap_or(""),
                s.title.as_deref().unwrap_or(""),
                Some((s.line_start, s.line_end)),
            ));
        }
    }
    active.sort_by(|x, y| x.1.cmp(&y.1).then_with(|| x.0.cmp(&y.0)));

    let mut s = String::new();
    s.push_str("# Claims Index (derived — do not edit)\n\n");
    s.push_str("Generated by `vectra-cli ledger organize` from `CLAIMS_LEDGER.md` and `claims/claims.jsonl`.\n");
    s.push_str("This file is a navigation aid. The ledger and JSONL store are authoritative.\n\n");
    let _ = write!(s, "- Ledger: `{}`\n", paths.ledger.display());
    let _ = write!(s, "- JSONL: `{}`\n", paths.jsonl.display());
    let _ = write!(s, "- Manifest: `{}`\n\n", paths.manifest.display());
    let _ = write!(s, 
        "**Counts**: {} sections; {} claim creates; {} active claims; {} archived runs.\n\n",
        a.sections, a.claim_creates, active.len(), a.manifest.active_runs
    );
    s.push_str("## Active claims (not yet VERIFIED/SUPERSEDED)\n\n");
    s.push_str("| ID | Status | Date | Title / ledger lines |\n|---|---|---|---|\n");
    for (id, st, date, title, lines) in &active {
        let _ = write!(s, "| {} | {} | {} | ", id, st, date);
        for ch in title.chars() {
            if ch == '|' {
                s.push_str("\\|");
            } else {
                s.push(ch);
            }
        }
        match lines {
            Some((ls, le)) => {
                let _ = writeln!(s, " \\| {}-{} |", ls, le);
            }
            None => {
                s.push_str(" \\| - |\n");
            }
        }
    }
    s.push_str("\n## Archive runs\n\n");
    s.push_str("| Run | Sections | Bytes | Archive | Manifest |\n|---|---|---|---|---|\n");
    for line in manifest::load(&paths.manifest).unwrap_or_default() {
        if line.revert_of.is_some() {
            continue;
        }
        let _ = writeln!(
            s,
            "| {} | {} | {} | `{}` | `{}` |",
            line.run.run,
            line.run.moves.len(),
            line.run.archive.bytes,
            line.run.archive.path,
            paths.manifest.display()
        );
    }
    s
}

pub fn organize(paths: &Paths, check: bool, dry_run: bool, json: bool) -> CmdResult<i32> {
    let a = audit(paths)?;
    let rendered = render_index(paths, &a);
    let existing = fs::read_to_string(&paths.index).unwrap_or_default();
    if check {
        if existing == rendered {
            if json {
                println!("{{\"index\":\"fresh\"}}");
            } else {
                println!("index fresh: {}", paths.index.display());
            }
            return Ok(0);
        }
        if !json {
            eprintln!("index stale: {} (run `vectra-cli ledger organize`)", paths.index.display());
        }
        return Ok(2);
    }
    if dry_run {
        if json {
            println!("{}", serde_json::json!({"would_write": paths.index.display().to_string(), "bytes": rendered.len()}));
        } else {
            println!(
                "would write {} ({} B, {} active claims)",
                paths.index.display(),
                rendered.len(),
                rendered.matches("| CLAIM-").count()
            );
        }
        return Ok(0);
    }
    lock::atomic_write(&paths.index, rendered.as_bytes())?;
    if json {
        println!(
            "{}",
            serde_json::json!({"wrote": paths.index.display().to_string(), "bytes": rendered.len()})
        );
    } else {
        println!("wrote {} ({} B)", paths.index.display(), rendered.len());
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// citations
// ---------------------------------------------------------------------------

pub fn citations(paths: &Paths, json: bool) -> CmdResult<i32> {
    let ledger_name = paths
        .ledger
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "CLAIMS_LEDGER.md".into());
    let needle = format!("{}:", ledger_name);
    let mut files = Vec::new();
    for dir in [paths.root.join("docs/development"), paths.root.join("docs")] {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("md") {
                    files.push(p);
                }
            }
        }
    }
    files.sort();
    files.dedup();

    let mut refs = Vec::new();
    let mut rel_buf = String::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_default();
        if !text.contains(&needle) {
            continue;
        }
        rel_buf.clear();
        let _ = std::fmt::Write::write_fmt(
            &mut rel_buf,
            format_args!("{}", file.strip_prefix(&paths.root).unwrap_or(&file).display()),
        );
        for (i, line) in text.lines().enumerate() {
            if line.contains(&needle) {
                push_citation_ref(&mut refs, &rel_buf, i + 1, line.trim());
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ledger": ledger_name,
                "references": refs,
            }))
            .unwrap_or_else(|_| "[]".into())
        );
    } else {
        println!("ledger line references: {}", refs.len());
        for (f, l, t) in refs.iter().take(30) {
            println!("  {}:{} {}", f, l, t.chars().take(100).collect::<String>());
        }
        println!("note: line numbers are snapshots; use the manifest for old->new mapping");
    }
    Ok(0)
}
#[inline]
fn push_opt_id(dst: &mut Vec<String>, id: Option<&str>) {
    dst.push(id.unwrap_or("").to_owned());
}

#[inline]
fn push_id_pair(dst: &mut Vec<(String, String)>, id: Option<&str>, val: &str) {
    dst.push((id.unwrap_or("").to_owned(), val.to_owned()));
}

#[inline]
fn push_citation_ref(dst: &mut Vec<(String, usize, String)>, rel: &str, line_no: usize, line: &str) {
    dst.push((rel.to_owned(), line_no, line.to_owned()));
}
