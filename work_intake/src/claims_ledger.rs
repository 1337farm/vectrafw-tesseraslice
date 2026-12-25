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
    pub fn new(path: String) -> anyhow::Result<Arc<Self>> {
        // Ensure parent directory exists
        if let Some(parent) = Path::new(&path).parent() {
            std::fs::create_dir_all(parent).ok();
        }

        // Open file for appending
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;

        let writer = Mutex::new(BufWriter::new(file));

        Ok(Arc::new(Self { path, writer }))
    }

    /// Append a new claim to the ledger
    pub async fn append_claim(&self, claim: DecomposedClaim) -> anyhow::Result<()> {
        self.append_claims(&[claim]).await
    }

    /// Append a batch of claims to the ledger under a single lock acquisition and flush.
    pub async fn append_claims(&self, claims: &[DecomposedClaim]) -> anyhow::Result<()> {
        if claims.is_empty() {
            return Ok(());
        }
        let mut writer = self.writer.lock().await;
        let mut next_id = self.generate_claim_id().await?;
        let date = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let mut batch = String::new();
        for claim in claims {
            use std::fmt::Write as _;
            let _ = write!(
                batch,
                "### CLAIM-{}: {}\n**Status**: CLAIMED  // SECURITY (WEB-14): LLM output is never pre-verified; VERIFIED requires gate evidence\n**Date**: {}\n**Author**: AUTO\n**Files**: ",
                next_id, claim.title, date
            );
            for (idx, file) in claim.files.iter().enumerate() {
                if idx > 0 {
                    batch.push_str(", ");
                }
                batch.push_str(file);
            }
            batch.push_str("\n**Evidence**: \n");
            for (idx, ev) in claim.evidence.iter().enumerate() {
                if idx > 0 {
                    batch.push('\n');
                }
                batch.push_str("- ");
                batch.push_str(ev);
            }
            batch.push_str("\n**Depends**: ");
            if claim.depends_on.is_empty() {
                batch.push_str("None");
            } else {
                for (idx, dep) in claim.depends_on.iter().enumerate() {
                    if idx > 0 {
                        batch.push_str(", ");
                    }
                    batch.push_str(dep);
                }
            }
            batch.push_str("\n\n");
            next_id += 1;
        }
        writer.write_all(batch.as_bytes())?;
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
                claims.push(std::mem::replace(&mut current, line));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_claim(title: &str) -> DecomposedClaim {
        DecomposedClaim {
            title: title.to_string(),
            description: "contract test".to_string(),
            category: crate::models::Category::Refactor,
            priority: crate::models::Priority::Normal,
            files: vec!["src/lib.rs".to_string()],
            evidence: vec!["cargo test passed".to_string()],
            depends_on: vec![],
        }
    }

    #[tokio::test]
    async fn contract_append_claims_monotonic_ids_and_persistence() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!("claims_ledger_test_{}", uuid::Uuid::new_v4()));
        let path = dir.join("CLAIMS_LEDGER.md");
        let path_str = path.to_string_lossy().to_string();

        let ledger = ClaimsLedger::new(path_str.clone())?;
        ledger.append_claims(&[]).await?;
        assert!(ledger.get_all_claims().await?.is_empty());

        ledger.append_claim(sample_claim("First")).await?;
        ledger
            .append_claims(&[sample_claim("Second"), sample_claim("Third")])
            .await?;

        let reopened = ClaimsLedger::new(path_str)?;
        reopened.append_claim(sample_claim("Fourth")).await?;

        let all = reopened.get_all_claims().await?;
        assert_eq!(all.len(), 4);
        assert!(all[0].starts_with("### CLAIM-1: First"));
        assert!(all[1].starts_with("### CLAIM-2: Second"));
        assert!(all[2].starts_with("### CLAIM-3: Third"));
        assert!(all[3].starts_with("### CLAIM-4: Fourth"));

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
