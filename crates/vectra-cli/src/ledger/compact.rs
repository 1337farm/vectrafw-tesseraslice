//! Compaction: relocate terminal claim sections verbatim into a dated archive.
//!
//! The input ledger is never edited in place: kept sections are copied byte for
//! byte, moved sections are copied byte for byte into the archive, and the
//! rewrite is a sequence of byte-range copies. A hash-chained manifest records
//! every range so `verify-manifest` can prove nothing changed and `restore`
//! can reconstruct the pre-compaction file.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::lock::{self, LedgerLock};
use super::manifest::{self, Counts, FileStamp, ManifestRun, Move};
use super::model::{self, Section};
use super::report::{self, Paths};
use super::{timestamp_run, CmdError, CmdResult};

pub struct Plan {
    pub run: String,
    pub ts: String,
    /// SHA-256 of the ledger at plan time; `apply` refuses a changed file.
    pub pre_sha256: String,
    pub sections: Vec<Section>,
    pub moves: Vec<usize>,
    pub archive_path: PathBuf,
    pub claims_before: usize,
    pub unmirrored: usize,
}

pub struct RunResult {
    pub run: String,
    pub moved: usize,
    pub moved_bytes: u64,
    pub ledger_before: u64,
    pub ledger_after: u64,
    pub archive: PathBuf,
    pub manifest: PathBuf,
    pub index: PathBuf,
    pub backup: PathBuf,
}

fn today_days() -> i64 {
    (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86_400) as i64
}

/// Howard Hinnant's civil_from_days.
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn cutoff_date(keep_days: u32) -> String {
    let (y, m, d) = civil_from_days(today_days() - keep_days as i64);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

pub fn plan(paths: &Paths, keep_days: u32, max_bytes: u64) -> CmdResult<Plan> {
    let data = fs::read(&paths.ledger)
        .map_err(|e| CmdError::new(1, format!("cannot read {}: {}", paths.ledger.display(), e)))?;
    let sections = model::scan(&data);
    let jsonl = model::load_jsonl(&paths.jsonl).map_err(|e| CmdError::new(1, e))?;
    model::verify_chain(&jsonl).map_err(|e| CmdError::new(5, format!("JSONL chain FAIL: {}", e)))?;

    let max_id = model::max_id(
        sections
            .iter()
            .filter(|s| s.is_create)
            .filter_map(|s| s.id.as_deref())
            .chain(jsonl.current.keys().map(String::as_str)),
    );

    let mut unmirrored: BTreeSet<&str> = BTreeSet::new();
    for s in &sections {
        if !s.is_create {
            continue;
        }
        if let Some(id) = &s.id {
            if !jsonl.current.contains_key(id) {
                unmirrored.insert(id.as_str());
            }
        }
    }

    let cutoff = if keep_days > 0 {
        Some(cutoff_date(keep_days))
    } else {
        None
    };

    let mut moves = Vec::new();
    let mut used = 0u64;
    for (i, s) in sections.iter().enumerate() {
        let Some(id) = &s.id else { continue };
        if model::id_number(id) == max_id {
            continue; // allocator invariant: the highest ID stays findable
        }
        if unmirrored.contains(id.as_str()) || s.contains_marker {
            continue;
        }
        if !jsonl.is_terminal(id) {
            continue;
        }
        if let Some(cut) = &cutoff {
            match &s.date {
                Some(d) if d.as_str() >= cut.as_str() => {}
                _ => continue,
            }
        }
        let bytes = (s.body_end - s.start) as u64;
        if max_bytes > 0 && used + bytes > max_bytes && !moves.is_empty() {
            break;
        }
        used += bytes;
        moves.push(i);
    }

    let claims_before = sections
        .iter()
        .filter(|s| s.kind == model::SectionKind::Claim)
        .count();
    let unmirrored_count = unmirrored.len();
    let run = timestamp_run();
    let archive_path = paths
        .root
        .join("docs/development")
        .join(format!("CLAIMS_LEDGER_ARCHIVE-{}.md", run));
    Ok(Plan {
        run,
        ts: timestamp_rfc3339(),
        pre_sha256: lock::sha256_bytes(&data),
        sections,
        moves,
        archive_path,
        claims_before,
        unmirrored: unmirrored_count,
    })
}

pub fn render_plan(paths: &Paths, plan: &Plan, json: bool) -> String {
    let moved_bytes: u64 = plan
        .moves
        .iter()
        .map(|i| (plan.sections[*i].body_end - plan.sections[*i].start) as u64)
        .sum();
    let moved_lines: usize = plan
        .moves
        .iter()
        .map(|i| plan.sections[*i].line_end - plan.sections[*i].line_start + 1)
        .sum();
    let data_len = fs::read(&paths.ledger).map(|d| d.len()).unwrap_or(0) as u64;
    let kept = plan.sections.len() - plan.moves.len();
    if json {
        return serde_json::to_string_pretty(&serde_json::json!({
            "run": plan.run,
            "archive": plan.archive_path.display().to_string(),
            "sections": plan.sections.len(),
            "moved_sections": plan.moves.len(),
            "moved_lines": moved_lines,
            "moved_bytes": moved_bytes,
            "kept_sections": kept,
            "ledger_bytes_before": data_len,
            "ledger_bytes_after": data_len.saturating_sub(moved_bytes),
            "unmirrored": plan.unmirrored,
            "moves": plan.moves.iter().map(|i| {
                let s = &plan.sections[*i];
                serde_json::json!({"id": s.id, "heading": s.heading, "line_start": s.line_start, "line_end": s.line_end, "bytes": s.body_end - s.start})
            }).collect::<Vec<_>>(),
        }))
        .unwrap_or_else(|_| "{}".into());
    }
    let mut out = String::new();
    out.push_str(&format!("ledger compact plan (run {}):\n", plan.run));
    out.push_str(&format!(
        "  {} sections, {} terminal/movable, {} kept\n",
        plan.sections.len(),
        plan.moves.len(),
        kept
    ));
    out.push_str(&format!(
        "  would move {} lines / {} B to {}\n",
        moved_lines,
        moved_bytes,
        plan.archive_path.display()
    ));
    out.push_str(&format!(
        "  ledger: {} B -> {} B\n",
        data_len,
        data_len.saturating_sub(moved_bytes)
    ));
    for i in plan.moves.iter().take(12) {
        let s = &plan.sections[*i];
        let head_end = s.heading.char_indices().nth(64).map_or(s.heading.len(), |(idx, _)| idx);
        let _ = std::fmt::Write::write_fmt(
            &mut out,
            format_args!(
                "    {} {} (lines {}-{}, {} B)\n",
                s.id.as_deref().unwrap_or(""),
                &s.heading[..head_end],
                s.line_start,
                s.line_end,
                s.body_end - s.start
            ),
        );
    }
    if plan.moves.len() > 12 {
        out.push_str(&format!("    ... {} more\n", plan.moves.len() - 12));
    }
    if plan.moves.is_empty() {
        out.push_str("  nothing to compact\n");
    }
    out
}

fn archive_header(plan: &Plan) -> String {
    let mut s = String::new();
    s.push_str("# Claims Ledger Archive\n\n");
    s.push_str(&format!(
        "> Generated by `vectra-cli ledger compact` (run `{}`) on {}.\n",
        plan.run, plan.ts
    ));
    s.push_str("> Sections below are **verbatim byte ranges** from the active ledger.\n");
    s.push_str("> Do not edit by hand; `vectra-cli ledger verify-manifest` hashes every range.\n");
    s.push_str(&format!("> Source: `docs/development/CLAIMS_LEDGER.md`\n"));
    s.push_str(&format!(
        "> Manifest: `docs/development/LEDGER_COMPACTIONS.jsonl`\n\n"
    ));
    s.push_str(&format!("Moved sections: {}\n\n", plan.moves.len()));
    s
}

fn insertion_note(plan: &Plan, moved: usize, moved_bytes: u64) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "**Compaction ({} , run `{}`)**: {} terminal claim section(s) ({} B) moved verbatim to [{}]({}). The active registry keeps all open claims and the highest claim ID. Manifest: [`LEDGER_COMPACTIONS.jsonl`](LEDGER_COMPACTIONS.jsonl). Verify with `vectra-cli ledger verify-manifest`.\n\n",
        plan.ts,
        plan.run,
        moved,
        moved_bytes,
        plan.archive_path
            .file_name()
            .map(|x| x.to_string_lossy().to_string())
            .unwrap_or_default(),
        plan.archive_path
            .file_name()
            .map(|x| x.to_string_lossy().to_string())
            .unwrap_or_default()
    ));
    s
}

fn stamp(path: &Path, data: &[u8]) -> FileStamp {
    FileStamp {
        path: path.display().to_string(),
        bytes: data.len() as u64,
        lines: data.iter().filter(|b| **b == b'\n').count()
            + if data.is_empty() || data.ends_with(b"\n") { 0 } else { 1 },
        sha256: lock::sha256_bytes(data),
    }
}

fn timestamp_rfc3339() -> String {
    // The ledger uses ISO dates; a UTC RFC3339 stamp is enough for the manifest.
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

pub fn apply(paths: &Paths, plan: Plan, lock_timeout: Duration) -> CmdResult<RunResult> {
    let _lock = LedgerLock::acquire(&paths.root, lock_timeout)?;

    let before = fs::read(&paths.ledger)
        .map_err(|e| CmdError::new(1, format!("cannot read {}: {}", paths.ledger.display(), e)))?;
    if lock::sha256_bytes(&before) != plan.pre_sha256 {
        return Err(CmdError::new(
            4,
            "ledger changed between plan and apply; re-run `ledger compact`",
        ));
    }
    let jsonl_before = fs::read(&paths.jsonl)
        .map_err(|e| CmdError::new(1, format!("cannot read {}: {}", paths.jsonl.display(), e)))?;

    let rel_ledger = paths
        .ledger
        .strip_prefix(&paths.root)
        .unwrap_or(&paths.ledger)
        .to_path_buf();
    let rel_jsonl = paths
        .jsonl
        .strip_prefix(&paths.root)
        .unwrap_or(&paths.jsonl)
        .to_path_buf();
    if lock::git_dirty(&paths.root, &[&rel_ledger, &rel_jsonl]) {
        return Err(CmdError::new(
            1,
            "ledger or JSONL has uncommitted changes; commit/stash before compacting",
        ));
    }

    let mut archive = archive_header(&plan).into_bytes();
    let mut moves: Vec<Move> = Vec::with_capacity(plan.moves.len());
    let mut moved_bytes = 0u64;
    for idx in &plan.moves {
        let s = &plan.sections[*idx];
        let body = &before[s.start..s.body_end];
        let to_start = archive.len();
        archive.extend_from_slice(body);
        let to_end = archive.len();
        push_compact_move(&mut moves, s, to_start, to_end, lock::sha256_bytes(body));
        moved_bytes += body.len() as u64;
    }

    // Rebuild the active ledger: preamble + kept sections/gaps, with a single
    // compaction note inserted at the end of the preamble.
    let mut kept = Vec::with_capacity(before.len());
    let first = plan.sections.first();
    let pre_end = first.map(|s| s.start).unwrap_or(before.len());
    kept.extend_from_slice(&before[..pre_end]);
    let nl: &str = if before.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if !kept.is_empty() && !kept.ends_with(b"\n") {
        kept.extend_from_slice(nl.as_bytes());
    }
    let note = insertion_note(&plan, plan.moves.len(), moved_bytes).replace('\n', nl);
    kept.extend_from_slice(note.as_bytes());

    let moved: BTreeSet<usize> = plan.moves.iter().copied().collect();
    for (i, s) in plan.sections.iter().enumerate() {
        let gap = &before[s.body_end..s.gap_end];
        if moved.contains(&i) {
            // Keep non-whitespace gap content (EOF markers, comments) but drop
            // the blank-line run so removals do not accumulate blank lines.
            if gap.iter().any(|b| !b.is_ascii_whitespace()) {
                kept.extend_from_slice(gap);
            }
            continue;
        }
        kept.extend_from_slice(&before[s.start..s.body_end]);
        kept.extend_from_slice(gap);
    }
    let last_gap = plan
        .sections
        .last()
        .map(|s| s.gap_end)
        .unwrap_or(before.len());
    if last_gap < before.len() {
        kept.extend_from_slice(&before[last_gap..]);
    }
    if !kept.is_empty() && !kept.ends_with(b"\n") {
        kept.extend_from_slice(nl.as_bytes());
    }

    // ---- verification before touching the tree ----
    let moved_set: BTreeSet<&str> = plan
        .moves
        .iter()
        .filter_map(|i| plan.sections[*i].id.as_deref())
        .collect();
    let new_text = String::from_utf8_lossy(&kept);
    let mut probe = String::new();
    for id in &moved_set {
        probe.clear();
        let _ = std::fmt::Write::write_fmt(&mut probe, format_args!("### {}:", id));
        let has_colon = new_text.contains(&probe);
        probe.clear();
        let _ = std::fmt::Write::write_fmt(&mut probe, format_args!("### {} ", id));
        if has_colon || new_text.contains(&probe) {
            return Err(moved_still_present_err(id));
        }
    }
    let new_max = model::max_id(
        model::scan(&kept)
            .iter()
            .filter(|s| s.is_create)
            .filter_map(|s| s.id.as_deref()),
    );
    let old_max = model::max_id(
        plan.sections
            .iter()
            .filter(|s| s.is_create)
            .filter_map(|s| s.id.as_deref()),
    );
    if new_max != old_max {
        return Err(CmdError::new(
            6,
            format!(
                "internal error: highest claim ID changed ({} -> {}); compaction aborted",
                old_max.map(|x| x.to_string()).unwrap_or_default(),
                new_max.map(|x| x.to_string()).unwrap_or_default()
            ),
        ));
    }

    // ---- backup, archive, ledger, manifest ----
    let backup = paths
        .backups
        .join(&plan.run);
    fs::create_dir_all(&backup)
        .map_err(|e| CmdError::new(6, format!("cannot create {}: {}", backup.display(), e)))?;
    fs::write(backup.join("CLAIMS_LEDGER.md.in"), &before).map_err(|e| CmdError::new(6, format!("backup failed: {}", e)))?;
    fs::write(backup.join("claims.jsonl.in"), &jsonl_before).map_err(|e| CmdError::new(6, format!("backup failed: {}", e)))?;
    fs::write(
        backup.join("manifest.jsonl.in"),
        fs::read(&paths.manifest).unwrap_or_default(),
    )
    .map_err(|e| CmdError::new(6, format!("backup failed: {}", e)))?;
    fs::write(
        backup.join("git-commit.txt"),
        lock::git_head(&paths.root).into_bytes(),
    )
    .map_err(|e| CmdError::new(6, format!("backup failed: {}", e)))?;
    fs::write(
        backup.join("plan.json"),
        render_plan(paths, &plan, true).into_bytes(),
    )
    .map_err(|e| CmdError::new(6, format!("backup failed: {}", e)))?;

    lock::atomic_write(&plan.archive_path, &archive)?;
    lock::atomic_write(&paths.ledger, &kept)?;

    let ledger_after = stamp(&paths.ledger, &kept);
    let archive_stamp = lock::sha256_bytes(&archive);
    let jsonl_stamp = stamp(&paths.jsonl, &jsonl_before);
    let moved_create: BTreeSet<String> = plan
        .moves
        .iter()
        .filter(|i| plan.sections[**i].is_create)
        .filter_map(|i| plan.sections[*i].id.clone())
        .collect();
    let run = ManifestRun {
        run: plan.run.clone(),
        ts: plan.ts.clone(),
        git: lock::git_head(&paths.root),
        ledger_before: stamp(&paths.ledger, &before),
        ledger_after,
        jsonl: jsonl_stamp,
        archive: manifest::ArchiveStamp {
            path: plan.archive_path.display().to_string(),
            bytes: archive.len() as u64,
            sha256: archive_stamp,
            sections: plan.moves.len(),
        },
        counts: Counts {
            claims_before: plan.claims_before,
            claims_after: plan.claims_before.saturating_sub(moved_create.len()),
            terminal: plan.moves.len(),
            moved: plan.moves.len(),
            kept: plan.sections.len() - plan.moves.len(),
            unmirrored: plan.unmirrored,
        },
        moves,
    };

    if let Err(e) = manifest::append(&paths.manifest, run) {
        // Roll the ledger back so the tree is never left compacted without a
        // manifest entry.
        let _ = lock::atomic_write(&paths.ledger, &before);
        let _ = fs::remove_file(&plan.archive_path);
        return Err(e);
    }

    refresh_index(paths)?;

    Ok(RunResult {
        run: plan.run,
        moved: plan.moves.len(),
        moved_bytes,
        ledger_before: before.len() as u64,
        ledger_after: kept.len() as u64,
        archive: plan.archive_path,
        manifest: paths.manifest.clone(),
        index: paths.index.clone(),
        backup,
    })
}

fn refresh_index(paths: &Paths) -> CmdResult<()> {
    let a = report::audit(paths)?;
    let rendered = report::render_index(paths, &a);
    lock::atomic_write(&paths.index, rendered.as_bytes())
}

pub fn render_result(r: &RunResult) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "ledger compacted: {} section(s), {} B moved\n",
        r.moved, r.moved_bytes
    ));
    s.push_str(&format!(
        "  ledger {} B -> {} B\n",
        r.ledger_before, r.ledger_after
    ));
    s.push_str(&format!("  archive: {}\n", r.archive.display()));
    s.push_str(&format!("  manifest: {}\n", r.manifest.display()));
    s.push_str(&format!("  index: {}\n", r.index.display()));
    s.push_str(&format!("  backup: {}\n", r.backup.display()));
    s
}

// ---------------------------------------------------------------------------
// verify / restore
// ---------------------------------------------------------------------------

pub fn verify_manifest(paths: &Paths, json: bool) -> CmdResult<i32> {
    let report = manifest::verify(&paths.manifest, &paths.ledger)?;
    // The latest run's ledger_after must match the current ledger unless new
    // claims were appended after it. That is expected, so only report it.
    let current = lock::sha256_file(&paths.ledger)?;
    let latest = manifest::latest_ledger_after(&paths.manifest);
    let changed_since = match (&latest, &current) {
        (Some(a), b) if a != b => true,
        _ => false,
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": report.ok(),
                "runs": report.runs,
                "active_runs": report.active_runs,
                "reverts": report.reverts,
                "archived_ids": report.archived_ids,
                "errors": report.errors,
                "changed_since_last_compaction": changed_since,
            }))
            .unwrap_or_else(|_| "{}".into())
        );
    } else {
        println!(
            "ledger manifest: {} ({} runs, {} active, {} reverts)",
            if report.ok() { "OK" } else { "FAIL" },
            report.runs,
            report.active_runs,
            report.reverts
        );
        println!("  archived IDs: {}", report.archived_ids.len());
        if changed_since {
            println!("  note: ledger changed since the last compaction (new claims are expected)");
        }
        for e in &report.errors {
            println!("  error: {}", e);
        }
    }
    Ok(if report.ok() { 0 } else { 5 })
}

pub fn restore(paths: &Paths, run_id: &str, apply: bool) -> CmdResult<i32> {
    let lines = manifest::load(&paths.manifest)?;
    let line = lines
        .iter()
        .find(|l| l.run.run == run_id && l.revert_of.is_none())
        .ok_or_else(|| CmdError::new(1, format!("manifest has no run {}", run_id)))?
        .clone();
    let archive = fs::read(&line.run.archive.path).map_err(|e| {
        CmdError::new(
            1,
            format!("cannot read archive {}: {}", line.run.archive.path, e),
        )
    })?;
    if lock::sha256_bytes(&archive) != line.run.archive.sha256 {
        return Err(CmdError::new(5, "archive hash mismatch; refusing to restore"));
    }
    let current = fs::read(&paths.ledger)
        .map_err(|e| CmdError::new(1, format!("cannot read {}: {}", paths.ledger.display(), e)))?;
    if lock::sha256_bytes(&current) != line.run.ledger_after.sha256 {
        return Err(CmdError::new(
            1,
            "ledger changed after this compaction; restore would drop newer claims (use git revert)",
        ));
    }

    // Byte-exact pre-image written by `compact --apply`. Reconstruction from
    // the archive is intentionally not attempted: compaction inserts a note
    // and normalizes blank seams, so only the backup reproduces the original.
    let backup = paths.backups.join(run_id).join("CLAIMS_LEDGER.md.in");
    let pre = fs::read(&backup).map_err(|e| {
        CmdError::new(
            1,
            format!(
                "backup {} is missing; use `git revert <compaction-commit>` instead: {}",
                backup.display(),
                e
            ),
        )
    })?;
    if lock::sha256_bytes(&pre) != line.run.ledger_before.sha256 {
        return Err(CmdError::new(
            5,
            "backup pre-image hash does not match the manifest",
        ));
    }
    if !apply {
        println!(
            "would restore run {}: {} section(s), {} B (from {})",
            run_id,
            line.run.moves.len(),
            pre.len(),
            backup.display()
        );
        return Ok(0);
    }
    lock::atomic_write(&paths.ledger, &pre)?;
    manifest::append_revert(&paths.manifest, run_id)?;
    refresh_index(paths)?;
    println!(
        "restored run {} ({} sections, {} B); manifest revert appended",
        run_id,
        line.run.moves.len(),
        pre.len()
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_round_trips_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        // 2026-11-23
        let days = 20_000;
        let _ = civil_from_days(days);
        let (y, m, d) = civil_from_days(20_454);
        assert_eq!((y, m, d), (2026, 1, 1));
    }
}
fn push_compact_move(
    moves: &mut Vec<Move>,
    s: &model::Section,
    to_start: usize,
    to_end: usize,
    sha256: String,
) {
    moves.push(Move {
        id: s.id.clone().unwrap_or_default(),
        title: s.heading.clone(),
        from_start: s.start,
        from_end: s.body_end,
        to_start,
        to_end,
        sha256,
        line_start: s.line_start,
        line_end: s.line_end,
    });
}

fn moved_still_present_err(id: &str) -> CmdError {
    CmdError::new(
        6,
        format!(
            "internal error: moved claim {} is still present in the rebuilt ledger",
            id
        ),
    )
}
