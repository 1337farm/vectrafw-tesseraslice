//! Markdown/JSONL models for the claims ledger.
//!
//! The Markdown ledger is append-only. Compaction therefore never edits a claim
//! body: it slices the file into byte ranges, classifies each `### ` section,
//! and relocates whole sections verbatim. Every offset in this module is a
//! **byte** offset so CRLF files and multi-byte UTF-8 survive a round trip.
//!
//! The JSONL store (`claims/claims.jsonl`) is a hash-chained, append-only
//! revision log. This module only *reads* it: `compact` never writes it, and
//! `status` delegates the actual append to `tools/claims_cli` so the chain
//! format stays single-sourced.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

// ---------------------------------------------------------------------------
// Markdown model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    /// `### CLAIM-n: title` — a claim creation.
    Claim,
    /// `### BROKEN-n: title` — a user-reported defect.
    Broken,
    /// `### VERIFICATION: CLAIM-n on DATE`.
    Verification,
    /// `### CLAIM-n VERIFIED addendum ...` / `#### ...` style update heading.
    Update,
    /// Any other `### ` heading.
    Other,
}

#[derive(Debug, Clone)]
pub struct Section {
    pub kind: SectionKind,
    /// Claim/defect ID this section belongs to, when recognizable.
    pub id: Option<String>,
    /// Full heading text (without the leading `### `).
    pub heading: String,
    /// Byte offset of the first byte of the heading line.
    pub start: usize,
    /// Byte offset just past the last content line (trailing blank lines and
    /// EOF markers belong to `gap`, not to the section body).
    pub body_end: usize,
    /// Byte offset where the next section starts (or EOF). The gap is kept
    /// verbatim when a section is moved.
    pub gap_end: usize,
    /// 1-based line number of the heading.
    pub line_start: usize,
    /// 1-based line number of the last body line.
    pub line_end: usize,
    /// First `**Status**` value in the section, verbatim.
    pub status: Option<String>,
    /// First `**Date**` value in the section.
    pub date: Option<String>,
    /// Title for creation sections (text after the first `:`).
    pub title: Option<String>,
    /// True for `### CLAIM-n: ...` creations and BROKEN reports.
    pub is_create: bool,
    /// True when a mid-body EOF marker prevents safe relocation.
    pub contains_marker: bool,
}

impl Section {
    /// First token of `**Status**`, uppercased: `CLAIMED (plan-first)` -> `CLAIMED`.
    pub fn status_prefix(&self) -> String {
        status_prefix(self.status.as_deref().unwrap_or(""))
    }
}

#[derive(Debug, Clone)]
struct Line {
    start: usize,
    end: usize,
    text_end: usize,
}

impl Line {
    fn text<'a>(&self, data: &'a [u8]) -> &'a str {
        // Non-UTF8 lines classify as empty; their bytes are still preserved by
        // the byte-range compaction path.
        std::str::from_utf8(&data[self.start..self.text_end]).unwrap_or("")
    }
}

fn lines_of(data: &[u8]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for i in 0..data.len() {
        if data[i] == b'\n' {
            let mut text_end = i;
            if text_end > start && data[text_end - 1] == b'\r' {
                text_end -= 1;
            }
            out.push(Line {
                start,
                end: i + 1,
                text_end,
            });
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(Line {
            start,
            end: data.len(),
            text_end: data.len(),
        });
    }
    out
}

fn is_fence(text: &str) -> Option<char> {
    let t = text.trim_start();
    let c = t.chars().next()?;
    if (c == '`' || c == '~') && t.chars().take_while(|x| *x == c).count() >= 3 {
        Some(c)
    } else {
        None
    }
}

pub fn is_eof_marker(text: &str) -> bool {
    let t = text.trim();
    t.starts_with("*End of Claims Ledger") || t.starts_with("End of Claims Ledger")
}

/// Classify a `### ` heading (text after the hashes).
///
/// Returns `(kind, id, is_create, title)`.
///
/// The create/update split mirrors `tools/claims_cli.rs::jmd_events` so the two
/// readers agree on the historical ledger:
///   * `CLAIM-123: title`            -> create
///   * `CLAIM-123 [P]: title`        -> create (tag only)
///   * `CLAIM-123-WI: title`         -> create (short alnum suffix)
///   * `CLAIM-123 VERIFIED addendum` -> update (contains ADDENDUM/VERIFIED/NOTE/STATUS)
///   * `VERIFICATION: CLAIM-123 ...` -> verification
pub fn classify_heading(head: &str) -> (SectionKind, Option<String>, bool, Option<String>) {
    let head = head.trim();
    let upper = head.to_ascii_uppercase();

    if upper.starts_with("VERIFICATION") {
        let id = find_id(head);
        return (SectionKind::Verification, id, false, None);
    }

    if let Some(rest) = head.strip_prefix("CLAIM-") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let after = &rest[digits.len()..];
            let mid = match after.find(':') {
                Some(k) => &after[..k],
                None => after,
            };
            let mid_upper = mid.to_ascii_uppercase();
            let is_update = mid_upper.contains("ADDENDUM")
                || mid_upper.contains("VERIFICATION")
                || mid_upper.contains("NOTE")
                || mid_upper.contains("STATUS");
            let tag_only = !mid.is_empty()
                && mid
                    .chars()
                    .all(|c| c == ' ' || c == '[' || c == ']' || c.is_ascii_uppercase());
            let suffix_id = mid.starts_with('-')
                && mid[1..].chars().all(|c| c.is_ascii_alphanumeric());
            let create = !is_update && (mid.trim().is_empty() || tag_only || suffix_id);
            // Match claims_cli jmd_events: preserve an alphanumeric suffix
            // (`CLAIM-041P`, `CLAIM-123-WI`) and drop bracket tags (`[P]`).
            let suffix: String = if create {
                mid.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
            } else {
                String::new()
            };
            let id = Some(format!("CLAIM-{}{}", digits, suffix));
            let title = head.splitn(2, ':').nth(1).map(|s| s.trim().to_string());
            let kind = if create {
                SectionKind::Claim
            } else {
                SectionKind::Update
            };
            return (kind, id, create, title);
        }
    }

    if let Some(rest) = head.strip_prefix("BROKEN-") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let title = head.splitn(2, ':').nth(1).map(|s| s.trim().to_string());
            return (
                SectionKind::Broken,
                Some(format!("BROKEN-{}", digits)),
                true,
                title,
            );
        }
    }

    // Unknown `### ` heading: still try to attribute it to a claim ID so an
    // addendum written with an unusual prefix stays with its claim.
    (SectionKind::Other, find_id(head), false, None)
}

fn find_id(text: &str) -> Option<String> {
    let upper = text.to_ascii_uppercase();
    for (prefix, kind) in [("CLAIM-", 'C'), ("BROKEN-", 'B')] {
        if let Some(pos) = upper.find(prefix) {
            let rest = &text[pos + prefix.len()..];
            let dlen = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            if dlen > 0 {
                return Some(build_prefixed_id(kind, &rest[..dlen]));
            }
        }
    }
    None
}

/// Scan Markdown into sections. Preamble/trailer are the bytes outside the
/// first/last section ranges.
pub fn scan(data: &[u8]) -> Vec<Section> {
    let lines = lines_of(data);
    if lines.is_empty() {
        return Vec::new();
    }

    // Mark heading lines, ignoring fenced code blocks.
    let mut is_heading = vec![false; lines.len()];
    let mut fence: Option<char> = None;
    for (i, line) in lines.iter().enumerate() {
        let text = line.text(data);
        if let Some(c) = is_fence(text) {
            match fence {
                None => fence = Some(c),
                Some(open) if open == c => fence = None,
                _ => {}
            }
            continue;
        }
        if fence.is_none() && text.starts_with("### ") {
            is_heading[i] = true;
        }
    }

    let boundaries: Vec<usize> = (0..lines.len()).filter(|i| is_heading[*i]).collect();
    let mut out = Vec::with_capacity(boundaries.len());

    for (n, &li) in boundaries.iter().enumerate() {
        let next_line = boundaries.get(n + 1).copied().unwrap_or(lines.len());
        let next_start = if next_line < lines.len() {
            lines[next_line].start
        } else {
            data.len()
        };

        // Trim trailing blank lines and EOF markers into the gap.
        let mut body_end_line = next_line;
        while body_end_line > li + 1 {
            let t = lines[body_end_line - 1].text(data);
            if t.trim().is_empty() || is_eof_marker(t) {
                body_end_line -= 1;
            } else {
                break;
            }
        }
        let body_end = if body_end_line > li {
            lines[body_end_line - 1].end
        } else {
            lines[li].end
        };

        let heading = own_str(lines[li].text(data).trim());
        let head = heading.strip_prefix("### ").unwrap_or(&heading);
        let (kind, id, is_create, title) = classify_heading(head);

        let mut status = None;
        let mut date = None;
        let mut contains_marker = false;
        for line in &lines[li + 1..body_end_line] {
            let t = line.text(data);
            let trimmed = t.trim();
            if is_eof_marker(trimmed) {
                contains_marker = true;
            }
            if status.is_none() && trimmed.starts_with("**Status**") {
                status = extract_value(trimmed);
            } else if date.is_none() && trimmed.starts_with("**Date**") {
                date = extract_value(trimmed);
            }
        }

        out.push(Section {
            kind,
            id,
            heading,
            start: lines[li].start,
            body_end,
            gap_end: next_start,
            line_start: li + 1,
            line_end: body_end_line,
            status,
            date,
            title,
            is_create,
            contains_marker,
        });
    }

    out
}

fn extract_value(line: &str) -> Option<String> {
    let (_, v) = line.split_once(':')?;
    Some(v.trim().trim_matches('*').trim().to_string())
}

/// First token of a status string, uppercased.
pub fn status_prefix(s: &str) -> String {
    let t = s.trim();
    let end = t
        .find(|c: char| c.is_whitespace() || c == '(')
        .unwrap_or(t.len());
    t[..end].to_ascii_uppercase()
}

// ---------------------------------------------------------------------------
// JSONL chain store
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct JRec {
    pub seq: u64,
    pub id: String,
    pub rev: u64,
    pub status: String,
    pub date: String,
    pub author: String,
    pub title: String,
    pub files: String,
    pub evidence: String,
    pub depends: String,
    pub note: String,
    pub prev: String,
    pub hash: String,
}

impl JRec {
    pub fn canon(&self) -> String {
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

}

pub const GENESIS: &str = "0000000000000000";

/// FNV-1a 64-bit, identical to `tools/claims_cli.rs::fnv1a`.
pub fn fnv1a(data: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", h)
}

#[derive(Debug, Clone)]
pub struct JsonlStore {
    pub records: Vec<JRec>,
    /// Current state per ID: the last revision wins.
    pub current: BTreeMap<String, JRec>,
}

impl JsonlStore {
    pub fn rows(&self) -> usize {
        self.current.len()
    }

    pub fn status_of(&self, id: &str) -> Option<&str> {
        self.current.get(id).map(|r| r.status.as_str())
    }

    pub fn is_terminal(&self, id: &str) -> bool {
        matches!(
            self.status_of(id).map(status_prefix).as_deref(),
            Some("VERIFIED") | Some("SUPERSEDED")
        )
    }
}

pub fn load_jsonl(path: &Path) -> Result<JsonlStore, String> {
    let data = fs::read(path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
    let text = String::from_utf8_lossy(&data);
    let mut records = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let rec: JRec = serde_json::from_str(line)
            .map_err(|e| format!("{} line {}: {}", path.display(), i + 1, e))?;
        records.push(rec);
    }
    let mut current = BTreeMap::new();
    for r in &records {
        insert_current_jrec(&mut current, r);
    }
    Ok(JsonlStore { records, current })
}

fn build_prefixed_id(kind: char, digits: &str) -> String {
    let prefix = if kind == 'C' { "CLAIM-" } else { "BROKEN-" };
    let mut out = String::with_capacity(prefix.len() + digits.len());
    out.push_str(prefix);
    out.push_str(digits);
    out
}

#[inline]
fn own_str(s: &str) -> String {
    s.to_owned()
}

#[inline]
fn insert_current_jrec(current: &mut BTreeMap<String, JRec>, r: &JRec) {
    current.insert(r.id.clone(), r.clone());
}

/// Replay the chain exactly like `claims_cli jcheck`.
pub fn verify_chain(store: &JsonlStore) -> Result<usize, String> {
    let mut last_seq = 0u64;
    let mut cur: BTreeMap<&str, &JRec> = BTreeMap::new();
    for r in &store.records {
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
                    return Err(format!("{} first revision is rev {}, expected 1", r.id, r.rev));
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
    Ok(store.records.len())
}

/// Highest numeric claim/defect ID in a set of IDs.
pub fn max_id<'a>(ids: impl Iterator<Item = &'a str>) -> Option<u64> {
    ids.filter_map(id_number).max()
}

/// Numeric part of a `CLAIM-n` / `BROKEN-n` identifier.
pub fn id_number(id: &str) -> Option<u64> {
    let digits = id.split_once('-').map(|(_, n)| n).unwrap_or(id);
    let digits: String = digits.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u64>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sec(head: &str) -> Section {
        let (kind, id, is_create, title) = classify_heading(head);
        Section {
            kind,
            id,
            heading: head.to_string(),
            start: 0,
            body_end: 0,
            gap_end: 0,
            line_start: 1,
            line_end: 1,
            status: None,
            date: None,
            title,
            is_create,
            contains_marker: false,
        }
    }

    #[test]
    fn classifies_create_update_and_verification_headings() {
        assert_eq!(sec("CLAIM-123: hello").kind, SectionKind::Claim);
        assert!(sec("CLAIM-123: hello").is_create);
        assert_eq!(sec("CLAIM-123 [P]: hi").kind, SectionKind::Claim);
        assert_eq!(sec("CLAIM-123-WI: hi").kind, SectionKind::Claim);
        assert_eq!(
            sec("CLAIM-317 VERIFIED addendum (2026-11-15): done").kind,
            SectionKind::Update
        );
        assert_eq!(
            sec("CLAIM-271 ADDENDUM: notes").kind,
            SectionKind::Update
        );
        assert_eq!(
            sec("VERIFICATION: CLAIM-9 on 2026-11-01").kind,
            SectionKind::Verification
        );
        assert_eq!(sec("BROKEN-004: deck").kind, SectionKind::Broken);
        assert_eq!(sec("Random note").kind, SectionKind::Other);
    }

    #[test]
    fn scan_trims_trailing_blanks_and_keeps_eof_marker_in_gap() {
        let data = b"preamble\n\n### CLAIM-1: one\n**Status**: CLAIMED\n**Date**: 2026-01-01\n\n\n*End of Claims Ledger*\n\n### CLAIM-2: two\n**Status**: VERIFIED\n";
        let secs = scan(data);
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0].id.as_deref(), Some("CLAIM-1"));
        assert_eq!(secs[0].status.as_deref(), Some("CLAIMED"));
        // The blank lines + EOF marker are in the gap, not the body.
        assert!(!secs[0].contains_marker);
        assert_eq!(&data[secs[0].start..secs[0].body_end], b"### CLAIM-1: one\n**Status**: CLAIMED\n**Date**: 2026-01-01\n");
        assert_eq!(secs[1].status.as_deref(), Some("VERIFIED"));
        assert_eq!(secs[1].line_start, 10);
    }

    #[test]
    fn scan_ignores_headings_inside_fences() {
        let data = b"### CLAIM-1: one\n```\n### CLAIM-2: not a heading\n```\n### CLAIM-3: three\n";
        let secs = scan(data);
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0].id.as_deref(), Some("CLAIM-1"));
        assert_eq!(secs[1].id.as_deref(), Some("CLAIM-3"));
    }

    #[test]
    fn scan_handles_crlf_and_no_trailing_newline() {
        let data = b"### CLAIM-1: one\r\n**Status**: CLAIMED\r\n";
        let secs = scan(data);
        assert_eq!(secs.len(), 1);
        assert_eq!(secs[0].status.as_deref(), Some("CLAIMED"));
        assert_eq!(&data[secs[0].start..secs[0].body_end], data);
    }

    #[test]
    fn scan_empty_input_is_empty() {
        assert!(scan(b"").is_empty());
        assert!(scan(b"\n\n").is_empty());
    }

    #[test]
    fn status_prefix_strips_annotations() {
        assert_eq!(status_prefix("CLAIMED (plan-first)"), "CLAIMED");
        assert_eq!(status_prefix("VERIFIED (fixed)"), "VERIFIED");
        assert_eq!(status_prefix(""), "");
    }

    #[test]
    fn fnv1a_matches_known_value() {
        // FNV-1a 64 of the empty string.
        assert_eq!(fnv1a(""), "cbf29ce484222325");
    }

    #[test]
    fn chain_verify_accepts_and_rejects() {
        let mut r = JRec {
            seq: 1,
            id: "CLAIM-1".into(),
            rev: 1,
            status: "CLAIMED".into(),
            date: "2026-01-01".into(),
            author: String::new(),
            title: "t".into(),
            files: String::new(),
            evidence: String::new(),
            depends: String::new(),
            note: String::new(),
            prev: GENESIS.into(),
            hash: String::new(),
        };
        r.hash = fnv1a(&r.canon());
        let store = JsonlStore {
            records: vec![r.clone()],
            current: BTreeMap::from([(r.id.clone(), r.clone())]),
        };
        assert!(verify_chain(&store).is_ok());
        let mut bad = r.clone();
        bad.hash = "deadbeef".into();
        let store = JsonlStore {
            records: vec![bad],
            current: BTreeMap::new(),
        };
        assert!(verify_chain(&store).is_err());
    }

    #[test]
    fn max_id_parses_only_numeric_suffixes() {
        let ids = ["CLAIM-9", "CLAIM-10", "BROKEN-3"];
        assert_eq!(max_id(ids.iter().copied()), Some(10));
    }
}