# Work Intake Service

LLM-powered work intake system that accepts work submissions, decomposes them into atomic claims using an LLM, and writes them to `CLAIMS_LEDGER.md`.

## Architecture

```
┌─────────────┐     ┌──────────────┐     ┌──────────────┐     ┌──────────────────┐
│  Client     │────▶│  HTTP API    │────▶│  Work Queue  │────▶│  LLM Agent       │
│  (CLI/API)  │     │  (axum)      │     │  (SQLite)    │     │  (Ollama/OpenAI) │
└─────────────┘     └──────────────┘     └──────────────┘     └────────┬─────────┘
                                                                        │
                                                                        ▼
                                                                ┌──────────────────┐
                                                                │  Claims Ledger   │
                                                                │  (CLAIMS_LEDGER) │
                                                                └──────────────────┘
```

## Quick Start

```bash
# Start the service (requires Ollama running locally)
cd work_intake
cargo run --release

# Submit work via CLI
cargo run --release --bin work_submit -- \
  --title "Add adaptive bridge width" \
  --description "Implement variable bridge width based on span length" \
  --priority high \
  --category feature \
  --endpoint http://localhost:8080

# Or via HTTP
curl -X POST http://localhost:8080/work \
  -H "Content-Type: application/json" \
  -d '{
    "title": "Fix infill overlap",
    "description": "Infill clips through inner walls on narrow features",
    "priority": "high",
    "category": "bug"
  }'
```

## API Endpoints

| Method | Endpoint | Description |
|--------|----------|-------------|
| GET | `/health` | Health check |
| POST | `/work` | Submit new work item |
| GET | `/queue` | Get queue status |

### Submit Work
```bash
POST /work
Content-Type: application/json

{
  "title": "Add adaptive bridge width",
  "description": "Implement variable bridge width based on span length",
  "priority": "high",
  "category": "feature",
  "metadata": {"component": "bridging"}
}
```

Response:
```json
{
  "id": "uuid",
  "status": "Pending",
  "message": "Work item queued for processing"
}
```

### Queue Status
```bash
GET /queue
```

Response:
```json
{
  "pending": 5,
  "processing": 1,
  "completed_today": 12,
  "failed_today": 0
}
```

## LLM Agent

The LLM agent uses a local Ollama instance by default:
- Endpoint: `http://localhost:11434/v1`
- Model: `llama3.1:8b`

Configure via environment:
```bash
export LLM_ENDPOINT=http://localhost:11434/v1
export LLM_MODEL=llama3.1:8b
```

Or use OpenAI-compatible endpoints:
```bash
export LLM_ENDPOINT=https://api.openai.com/v1
export LLM_MODEL=gpt-4
export OPENAI_API_KEY=sk-...
```

## Decomposition Process

When work is submitted:
1. Added to SQLite queue with `Pending` status
2. Background processor picks up pending items
3. LLM analyzes work + existing claims context
4. Decomposes into atomic claims
5. Claims appended to `CLAIMS_LEDGER.md`
6. Work item marked `Completed`

## Claim Format

Each decomposed claim follows the exact format required by CLAIMS_LEDGER.md:

```markdown
### CLAIM-021: Add adaptive bridge width multiplier
**Status**: VERIFIED
**Date**: 2026-11-15
**Author**: AUTO
**Files**: `crates/tessera-slicer/src/bridging.rs`, `crates/tessera-slicer/src/pipeline.rs`
**Evidence**: 
- `cargo test test_bridge_width_multiplier -p tessera-slicer` passes
- Benchmark: `cargo run --example benchmark_runner` shows 15% faster bridging
- Code: `git diff crates/tessera-slicer/src/bridging.rs`
**Depends**: CLAIM-012
```

## Running Locally

```bash
# Prerequisites
# - Ollama running: ollama serve && ollama pull llama3.1:8b
# - SQLite (included)

cd work_intake
cargo run --release

# In another terminal
cargo run --release --bin work_submit -- --title "Test" --description "Test"
```

## Database

SQLite database (`work_queue.db`) stores:
- Work items with full metadata
- Status tracking (pending/processing/completed/failed)
- Error messages for failed items
- Timestamps for analytics

Schema: `migrations/001_create_work_items.sql`

## Development

```bash
# Run tests
cargo test

# Check formatting
cargo fmt --check

# Clippy
cargo clippy

# Build release
cargo build --release
```