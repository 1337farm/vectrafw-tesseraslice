//! Claims Ledger - Append-only immutable record

use super::models::DecomposedClaim;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct ClaimsLedger {
    path: String,
    writer: Mutex<BufWriter<File>>,
}

impl ClaimsLedger {
    pub fn new(path: String) -> Arc<Self> {
        // Ensure parent directory exists
        if let Some(parent) = Path::new(&path).parent() {
            std::fs::create_dir_all(parent).ok();
        }

        // Open file for appending
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .expect("Failed to open claims ledger");

        let writer = Mutex::new(BufWriter::new(file));

        Arc::new(Self { path, writer })
    }

    /// Append a new claim to the ledger
    pub async fn append_claim(&self, claim: DecomposedClaim) -> anyhow::Result<()> {
        let claim_id = self.generate_claim_id().await?;
        let _now = chrono::Utc::now();

        let claim_text = format!(
            r#"### CLAIM-{}: {}
**Status**: CLAIMED  // SECURITY (WEB-14): LLM output is never pre-verified; VERIFIED requires gate evidence
**Date**: {}
**Author**: AUTO
**Files**: {}
**Evidence**: 
{}
**Depends**: {}

"#,
            claim_id,
            claim.title,
            chrono::Utc::now().format("%Y-%m-%d"),
            claim.files.join(", "),
            claim
                .evidence
                .iter()
                .map(|e| format!("- {}", e))
                .collect::<Vec<_>>()
                .join("\n"),
            if claim.depends_on.is_empty() {
                "None".to_string()
            } else {
                claim.depends_on.join(", ")
            }
        );

        let mut writer = self.writer.lock().await;
        writer.write_all(claim_text.as_bytes())?;
        writer.flush()?;

        Ok(())
    }

    /// Generate next claim ID by reading last claim
    async fn generate_claim_id(&self) -> anyhow::Result<u32> {
        if !Path::new(&self.path).exists() {
            return Ok(1);
        }

        let file = File::open(&self.path)?;
        let reader = BufReader::new(file);
        let mut max_id = 0;

        for line in reader.lines() {
            let line = line?;
            if line.starts_with("### CLAIM-") {
                let id_str = line
                    .split("CLAIM-")
                    .nth(1)
                    .ok_or_else(|| anyhow::anyhow!("Invalid CLAIM format"))?
                    .split(":")
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Invalid CLAIM format"))?;
                if let Ok(id) = id_str.parse::<u32>() {
                    max_id = max_id.max(id);
                }
            }
        }

        Ok(max_id + 1)
    }

    /// Get all claims (for context)
    #[allow(dead_code)] // public read API; exercised via the processor path
    pub async fn get_all_claims(&self) -> anyhow::Result<Vec<String>> {
        if !Path::new(&self.path).exists() {
            return Ok(vec![]);
        }

        let file = File::open(&self.path)?;
        let reader = BufReader::new(file);
        let mut claims = Vec::new();
        let mut current = String::new();

        for line in reader.lines() {
            let line = line?;
            if line.starts_with("### CLAIM-") && !current.is_empty() {
                claims.push(current.clone());
                current = line;
            } else {
                if !current.is_empty() {
                    current.push('\n');
                }
                current.push_str(&line);
            }
        }
        if !current.is_empty() {
            claims.push(current);
        }

        Ok(claims)
    }
}
