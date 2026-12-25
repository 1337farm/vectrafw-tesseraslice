//! Hash-chained compaction manifest.
//!
//! One JSON object per line at `docs/development/LEDGER_COMPACTIONS.jsonl`.
//! Each line records a compaction run: before/after file stamps, the archive,
//! and every moved byte range with its SHA-256. `prev` is the previous line's
//! `hash` (SHA-256 of the canonical `run` object), so deleting or reordering a
//! run is detectable.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::lock::sha256_bytes;
use super::{CmdError, CmdResult};

pub const GENESIS: &str = "0000000000000000";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileStamp {
    pub path: String,
    pub bytes: u64,
    pub lines: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveStamp {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub sections: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Move {
    pub id: String,
    pub title: String,
    /// Byte range in the pre-compaction ledger.
    pub from_start: usize,
    pub from_end: usize,
    /// Byte range in the archive.
    pub to_start: usize,
    pub to_end: usize,
    pub sha256: String,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Counts {
    pub claims_before: usize,
    pub claims_after: usize,
    pub terminal: usize,
    pub moved: usize,
    pub kept: usize,
    pub unmirrored: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestRun {
    pub run: String,
    pub ts: String,
    pub git: String,
    pub ledger_before: FileStamp,
    pub ledger_after: FileStamp,
    pub jsonl: FileStamp,
    pub archive: ArchiveStamp,
    pub counts: Counts,
    pub moves: Vec<Move>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestLine {
    pub run: ManifestRun,
    pub prev: String,
    pub hash: String,
    /// When set, this line reverts the run with this ID (restore).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revert_of: Option<String>,
}

pub fn manifest_path(root: &Path) -> PathBuf {
    root.join("docs/development/LEDGER_COMPACTIONS.jsonl")
}

pub fn load(path: &Path) -> CmdResult<Vec<ManifestLine>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let data = fs::read(path)
        .map_err(|e| CmdError::new(6, format!("cannot read {}: {}", path.display(), e)))?;
    let text = String::from_utf8_lossy(&data);
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let parsed: ManifestLine = serde_json::from_str(line)
            .map_err(|e| CmdError::new(5, format!("{} line {}: {}", path.display(), i + 1, e)))?;
        out.push(parsed);
    }
    Ok(out)
}

pub fn canonical_hash(run: &ManifestRun) -> String {
    let text = serde_json::to_string(run).unwrap_or_default();
    sha256_bytes(text.as_bytes())
}

pub fn append(path: &Path, run: ManifestRun) -> CmdResult<ManifestLine> {
    let mut lines = load(path)?;
    let prev = lines
        .last()
        .map(|l| l.hash.clone())
        .unwrap_or_else(|| GENESIS.to_string());
    let hash = canonical_hash(&run);
    let line = ManifestLine {
        run,
        prev,
        hash,
        revert_of: None,
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| CmdError::new(6, format!("cannot create {}: {}", parent.display(), e)))?;
    }
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(|e| CmdError::new(6, format!("cannot open {}: {}", path.display(), e)))?;
    let mut text = serde_json::to_string(&line).unwrap_or_default();
    text.push('\n');
    f.write_all(text.as_bytes())
        .map_err(|e| CmdError::new(6, format!("cannot append {}: {}", path.display(), e)))?;
    f.sync_all()
        .map_err(|e| CmdError::new(6, format!("cannot sync {}: {}", path.display(), e)))?;
    lines.push(line.clone());
    let _ = lines;
    Ok(line)
}

pub fn append_revert(path: &Path, run_id: &str) -> CmdResult<()> {
    let lines = load(path)?;
    let prev = lines
        .last()
        .map(|l| l.hash.clone())
        .unwrap_or_else(|| GENESIS.to_string());
    // A revert has no run payload of its own; reuse a minimal run object so the
    // line remains a valid ManifestLine.
    let run = lines
        .iter()
        .find(|l| l.run.run == run_id)
        .map(|l| l.run.clone())
        .ok_or_else(|| CmdError::new(1, format!("manifest has no run {}", run_id)))?;
    let hash = canonical_hash(&run);
    let line = ManifestLine {
        run,
        prev,
        hash,
        revert_of: Some(run_id.to_string()),
    };
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(|e| CmdError::new(6, format!("cannot open {}: {}", path.display(), e)))?;
    let mut text = serde_json::to_string(&line).unwrap_or_default();
    text.push('\n');
    f.write_all(text.as_bytes())
        .map_err(|e| CmdError::new(6, format!("cannot append {}: {}", path.display(), e)))?;
    Ok(())
}

#[derive(Debug, Default, Clone)]
pub struct ManifestReport {
    pub runs: usize,
    pub active_runs: usize,
    pub reverts: usize,
    pub archived_ids: BTreeMap<String, String>,
    pub errors: Vec<String>,
}

impl ManifestReport {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Replay the manifest chain and return the currently archived IDs.
pub fn verify(path: &Path, ledger_path: &Path) -> CmdResult<ManifestReport> {
    let lines = load(path)?;
    let mut report = ManifestReport::default();
    let mut last_hash: &str = GENESIS;
    let mut reverted: Vec<&str> = Vec::new();

    for (i, line) in lines.iter().enumerate() {
        let n = i + 1;
        if line.prev != last_hash {
            push_manifest_err(
                &mut report.errors,
                format_args!(
                    "line {}: prev {} does not match previous hash {}",
                    n, line.prev, last_hash
                ),
            );
        }
        let computed = canonical_hash(&line.run);
        if computed != line.hash {
            push_manifest_err(
                &mut report.errors,
                format_args!("line {}: run hash mismatch (tampered)", n),
            );
        }
        if let Some(revert) = &line.revert_of {
            reverted.push(revert.as_str());
        }
        last_hash = line.hash.as_str();
    }

    let ledger_text = fs::read_to_string(ledger_path).unwrap_or_default();
    let mut heading_buf = String::new();
    for line in &lines {
        if reverted.contains(&line.run.run.as_str()) {
            continue;
        }
        report.runs += 1;
        report.active_runs += 1;
        let archive = PathBuf::from(&line.run.archive.path);
        let data = match fs::read(&archive) {
            Ok(d) => d,
            Err(e) => {
                push_manifest_err(
                    &mut report.errors,
                    format_args!(
                        "run {}: cannot read archive {}: {}",
                        line.run.run,
                        archive.display(),
                        e
                    ),
                );
                continue;
            }
        };
        let actual = sha256_bytes(&data);
        if actual != line.run.archive.sha256 {
            push_manifest_err(
                &mut report.errors,
                format_args!("run {}: archive hash mismatch", line.run.run),
            );
        }
        for m in &line.run.moves {
            let range = m.to_start..m.to_end;
            if range.end > data.len() {
                push_manifest_err(
                    &mut report.errors,
                    format_args!(
                        "run {}: {} archive range {}..{} out of bounds",
                        line.run.run, m.id, m.to_start, m.to_end
                    ),
                );
                continue;
            }
            if sha256_bytes(&data[range]) != m.sha256 {
                push_manifest_err(
                    &mut report.errors,
                    format_args!("run {}: {} archive range hash mismatch", line.run.run, m.id),
                );
            }
            heading_buf.clear();
            let _ = std::fmt::Write::write_fmt(&mut heading_buf, format_args!("### {}:", m.id));
            let has_colon = ledger_text.contains(&heading_buf);
            heading_buf.clear();
            let _ = std::fmt::Write::write_fmt(&mut heading_buf, format_args!("### {} ", m.id));
            if has_colon || ledger_text.contains(&heading_buf) {
                push_manifest_err(
                    &mut report.errors,
                    format_args!(
                        "run {}: {} is archived but still present in {}",
                        line.run.run,
                        m.id,
                        ledger_path.display()
                    ),
                );
            }
            record_archived_move(&mut report.archived_ids, &m.id, &line.run.run);
        }
    }
    report.runs = lines.len();
    report.reverts = reverted.len();
    Ok(report)
}

/// Latest run's `ledger_after` hash, used to detect a ledger that changed after
/// the last compaction (e.g. new claims appended — expected — or a dropped
/// compaction — an error).
pub fn latest_ledger_after(path: &Path) -> Option<String> {
    let lines = load(path).ok()?;
    lines
        .iter()
        .rev()
        .find(|l| l.revert_of.is_none())
        .map(|l| l.run.ledger_after.sha256.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(path: &str, sha: &str) -> FileStamp {
        FileStamp {
            path: path.into(),
            bytes: 1,
            lines: 1,
            sha256: sha.into(),
        }
    }

    fn run(id: &str) -> ManifestRun {
        ManifestRun {
            run: id.into(),
            ts: "2026-01-01T00:00:00Z".into(),
            git: "deadbeef".into(),
            ledger_before: stamp("l", "a"),
            ledger_after: stamp("l", "b"),
            jsonl: stamp("j", "c"),
            archive: ArchiveStamp {
                path: "a".into(),
                bytes: 1,
                sha256: "d".into(),
                sections: 0,
            },
            counts: Counts {
                claims_before: 0,
                claims_after: 0,
                terminal: 0,
                moved: 0,
                kept: 0,
                unmirrored: 0,
            },
            moves: vec![],
        }
    }

    #[test]
    fn chain_links_and_detects_tamper() {
        let dir = std::env::temp_dir().join(format!(
            "vectra-manifest-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.jsonl");
        let a = append(&path, run("r1")).unwrap();
        let b = append(&path, run("r2")).unwrap();
        assert_eq!(b.prev, a.hash);
        let lines = load(&path).unwrap();
        assert_eq!(lines.len(), 2);
        // Tamper: change the second line's run id without rehashing.
        let mut text = fs::read_to_string(&path).unwrap();
        text = text.replace("\"r2\"", "\"rX\"");
        fs::write(&path, text).unwrap();
        let report = verify(&path, &dir.join("missing-ledger")).unwrap();
        assert!(!report.ok());
        fs::remove_dir_all(&dir).unwrap();
    }
}
fn push_manifest_err(errors: &mut Vec<String>, args: std::fmt::Arguments<'_>) {
    let mut msg = String::new();
    let _ = std::fmt::Write::write_fmt(&mut msg, args);
    errors.push(msg);
}

#[inline]
fn record_archived_move(
    archived_ids: &mut std::collections::BTreeMap<String, String>,
    id: &str,
    run: &str,
) {
    archived_ids.insert(id.to_owned(), run.to_owned());
}
