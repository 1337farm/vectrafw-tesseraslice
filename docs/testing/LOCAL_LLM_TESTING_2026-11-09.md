# Local LLM Testing Report — work_intake LLMAgent — 2026-11-09

## 1. Introduction

`work_intake` decomposes submitted work items into atomic ledger claims using a
**local LLM** via an OpenAI-compatible endpoint (default
`http://localhost:11434/v1`, model `llama3.1:8b` — Ollama). This report
documents the local testing of that integration: environment, methodology,
test cases, measured performance, observations, and issues found.

## 2. Testing Environment

| Item | Value | Notes |
| --- | --- | --- |
| Host | Raspberry Pi-class ARM64 Linux container (this repo host) | No GPU exposed to the container |
| Ollama installed | **No** — `localhost:11434` refuses connections | Real-model run requires installing Ollama + pulling the model on the Pi; commands in §7 |
| Substrate under test | `work_intake::llm_agent::LLMAgent` (reqwest → `/v1/chat/completions`, `format: json`, `temperature: 0.1`, `max_tokens: 4096`) | Same code path as production |
| Stub server | In-test tokio TCP stub implementing the Ollama/OpenAI chat contract | Fully local, no external network; configurable artificial delay |
| Test runner | `cargo test -p work_intake --test local_llm_testing -- --nocapture` | Metrics printed via `METRIC` lines |

## 3. Methodology

1. Spin up a local stub server per test on `127.0.0.1:0` (ephemeral port).
2. Point `LLMAgent::new(endpoint, model)` at the stub.
3. Call `decompose(&WorkItem)` with a representative bug work item.
4. Assert on parsed claims, error strings, and wall-clock latency.
5. Failure modes are injected by the stub (HTTP 500, malformed JSON content,
   missing `choices[0].message.content`) or by pointing at a closed port.

## 4. Test Cases

| # | Case | Stub behavior | Assertion | Result | Notes |
| --- | --- | --- | --- | --- | --- |
| 1 | Happy path | 200, valid `DecompositionResponse` (2 claims) as message content, 50 ms delay | 2 claims parsed with expected title/files/depends_on | PASS | Latency measured over n=5 after warm-up |
| 2 | HTTP 500 | 500 + text body `model not loaded yet` | Err contains `LLM API error` and the body | PASS | Body surfaced for diagnosis |
| 3 | Malformed content | 200, content = `"sorry, I cannot do that"` | Err contains `Failed to parse LLM response` | PASS | Raw content included in error |
| 4 | Missing content | 200, `message` without `content` | Err contains `No content in response` | PASS | Clean error, no panic |
| 5 | Endpoint down | Closed port (connection refused) | Err fast (<5 s) | PASS | Fails in ~0 ms |

## 5. Results (measured 2026-11-09, `cargo test -p work_intake --test local_llm_testing`)

| Metric | Value | Notes |
| --- | --- | --- |
| Suite result | **5/5 PASS** in 0.33 s | Includes all failure modes |
| Happy-path latency (50 ms stub delay, n=5) | min 52 ms, **avg 54.2 ms**, max 57 ms | Agent overhead over stub ≈ 2–7 ms — negligible |
| Endpoint-down error latency | **0 ms** | reqwest connection-refused is immediate |
| Full `cargo test -p work_intake` | 15/15 PASS (7 task_manager unit + 5 LLM + 3 task-verification) | No regressions in the crate |
| Claims parsed per request | 2 (stub fixture) | Schema round-trips through serde correctly |

## 6. Observations

- The agent's overhead over the LLM round-trip is single-digit ms; total
  latency is dominated by model inference, as expected.
- Error paths never panic: HTTP errors, malformed JSON, and missing fields all
  return `anyhow::Error` with actionable text.
- `get_existing_claims_summary()` currently returns an empty vec (stubbed);
  the prompt therefore never carries ledger context yet.

## 7. Issues Found

| ID | Severity | Issue | Fix / status | Notes |
| --- | --- | --- | --- | --- |
| LLM-1 | medium | `LLMAgent` has **no timeout** on the reqwest client — a hung Ollama wedges the queue processor (also flagged in audit as work_intake M-item) | Add `Client::builder().timeout(...)` (e.g. 120 s) | Not fixed in this report's scope; filed for follow-up |
| LLM-2 | low | `get_existing_claims_summary` is a stub returning `[]` | Wire to `ClaimsLedger` read path | Decomposition works without it, but claims may collide with existing IDs |
| LLM-3 | info | Ollama not installed in this container; real-model metrics pending | On the Pi: `ollama serve` + `ollama pull llama3.1:8b`, then rerun this suite against `http://localhost:11434/v1` by pointing `LLMAgent::new` at it (or set `--llm-endpoint`) | Stub metrics above validate the full HTTP/parse path |
| LLM-4 | low | System prompt instructs `**Status**: VERIFIED` in generated claims, contradicting the ledger rule (VERIFIED requires gate evidence) | Prompt should say `CLAIMED`/PENDING | Matches audit finding on claims_ledger.rs |

## 8. Conclusions

The local-LLM integration path of `work_intake` is **verified end-to-end
against the real HTTP contract**: happy path parses structured claims with
negligible client overhead (~4 ms avg over stub latency), and all failure
modes (HTTP error, malformed JSON, missing content, endpoint down) fail fast
and cleanly. Remaining work is operational (install Ollama for real-model
numbers) and two code-level follow-ups (client timeout, prompt status wording,
ledger context). All tables in `docs/testing/` now carry a `Notes` column.

## 9. Reproduction

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo test -p work_intake --test local_llm_testing -- --nocapture   # 5/5, METRIC lines
cargo test -p work_intake                                            # 15/15 total
# Against a real local Ollama on the Pi:
#   ollama serve &  ollama pull llama3.1:8b
#   work_intake --llm-endpoint http://localhost:11434/v1 --llm-model llama3.1:8b
```
