//! LLM Agent for task decomposition

use super::models::{
    ClaimSummary, DecomposedClaim, DecompositionRequest, DecompositionResponse, WorkItem,
};
use anyhow::Result;
use reqwest::Client;
use serde_json::json;
use tracing::info;

pub struct LLMAgent {
    client: Client,
    endpoint: String,
    model: String,
}

impl LLMAgent {
    pub fn new(endpoint: String, model: String) -> Self {
        Self {
            // SECURITY (WEB-15): without a timeout a hung LLM endpoint wedges
            // the single queue processor forever.
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .unwrap_or_else(|_| Client::new()),
            endpoint: endpoint.trim_end_matches('/').to_string(),
            model,
        }
    }

    /// Decompose a work item into atomic claims
    pub async fn decompose(&self, item: &WorkItem) -> Result<Vec<DecomposedClaim>> {
        // Get existing claims for context
        let existing_claims = self.get_existing_claims_summary().await?;

        let request = DecompositionRequest {
            work_item: item.clone(),
            existing_claims,
        };

        let response = self.call_llm(&request).await?;

        info!(
            "Decomposed work item {} into {} claims",
            request.work_item.id,
            response.claims.len()
        );

        Ok(response.claims)
    }

    async fn get_existing_claims_summary(&self) -> Result<Vec<ClaimSummary>> {
        // In production, this would query the actual ledger
        // For now, return empty - in production would query the actual ledger file
        Ok(vec![])
    }

    async fn call_llm(
        &self,
        request: &crate::models::DecompositionRequest,
    ) -> Result<DecompositionResponse> {
        let prompt = self.build_decomposition_prompt(request);

        let request_body = json!({
            "model": self.model,
            "messages": [
                {
                    "role": "system",
                    "content": self.get_system_prompt()
                },
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "temperature": 0.1,
            "max_tokens": 4096,
            "format": "json"
        });

        let response = self
            .client
            .post(format!("{}/chat/completions", self.endpoint))
            .json(&request_body)
            .send()
            .await?;

        if !response.status().is_success() {
            let error_text = response.text().await?;
            anyhow::bail!("LLM API error: {}", error_text);
        }

        let json: serde_json::Value = response.json().await?;

        // Parse response
        let content = json["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("No content in response"))?;

        // Parse JSON from response
        let decomposition: DecompositionResponse = serde_json::from_str(content).map_err(|e| {
            anyhow::anyhow!("Failed to parse LLM response: {}\nContent: {}", e, content)
        })?;

        Ok(decomposition)
    }

    fn get_system_prompt(&self) -> String {
        r#"You are a senior software architect specializing in task decomposition for a Rust-based firmware and slicer project (VectraFW/TesseraSlice).

Your task: Decompose work items into ATOMIC, VERIFIABLE claims for a CLAIMS_LEDGER.md

## CLAIM FORMAT (exact format required):
```
### CLAIM-XXX: [Title]
**Status**: VERIFIED
**Date**: YYYY-MM-DD
**Author**: [INITIALS]
**Files**: `path/to/file1.rs`, `path/to/file2.rs`
**Evidence**: 
- `cargo test test_name -p crate` passes
- Benchmark: `cargo run --example benchmark_runner` shows X improvement
- Code: `git diff path/to/file.rs`
**Depends**: CLAIM-XXX
```

## DECOMPOSITION RULES:
1. **Atomic**: Each claim = ONE verifiable change
2. **Verifiable**: Must have runnable test/benchmark evidence
3. **File-specific**: List exact files modified
3. **Dependencies**: Use `Depends` for ordering
4. **Evidence**: Must include runnable test command
4. **Status**: Use VERIFIED only when evidence exists

## PROJECT CONTEXT:
- Rust workspace: vectrafw-tesseraslice
- Crates: tessera-slicer, vectra-cli, vectra-motion, vectra-core, etc.
- Target: Flashforge Adventurer 5M (ARM Cortex-A7/M4F)
- Tests: `cargo test -p tessera-slicer -p vectra-cli` (900+ tests)
- Key crates: tessera-slicer (slicer), vectra-cli (CLI), vectra-motion (firmware)

## DECOMPOSITION GUIDELINES:
- Break features into smallest testable units
- Each claim = ONE testable change
- Include exact file paths
- Include exact test commands
- Reference existing claims via Depends
- Max 5-7 claims per work item
- Focus on testable outcomes

## OUTPUT FORMAT (JSON only):
{
  "claims": [
    {
      "title": "Ring collapse guard - self-intersection detection",
      "description": "Add polygon_self_intersects() to detect collapsing rings",
      "files": ["crates/tessera-slicer/src/polygon_clipper.rs"],
      "evidence": ["cargo test test_generate_multiwall_perimeters_ring_collapse -p tessera-slicer passes"],
      "depends_on": [],
      "priority": "High",
      "category": "Feature"
    }
  ],
  "reasoning": "Brief explanation of decomposition strategy"
}

Output ONLY valid JSON. No markdown, no extra text.
"#.to_string()
    }

    fn build_decomposition_prompt(&self, request: &crate::models::DecompositionRequest) -> String {
        let item = &request.work_item;
        let existing = serde_json::to_string_pretty(&request.existing_claims).unwrap_or_default();

        format!(
            r#"
WORK ITEM TO DECOMPOSE:
- ID: {}
- Title: {}
- Description: {}
- Priority: {:?}
- Category: {:?}
- Metadata: {}

EXISTING CLAIMS (for dependency context):
{}

Decompose this work item into atomic, verifiable claims following the exact format specified in the system prompt.
Return ONLY valid JSON matching the DecompositionResponse schema.
"#,
            item.id,
            item.title,
            item.description,
            item.priority,
            item.category,
            serde_json::to_string(&item.metadata).unwrap_or_default(),
            existing
        )
    }
}
