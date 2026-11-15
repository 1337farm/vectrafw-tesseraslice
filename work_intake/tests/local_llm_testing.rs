//! Local LLM testing for `work_intake::llm_agent::LLMAgent`.
//!
//! The production agent talks to a local Ollama endpoint
//! (`http://localhost:11434/v1`, OpenAI-compatible `/chat/completions`).
//! This suite exercises that exact code path against a **local stub server**
//! (no external network) implementing the same contract, plus the failure
//! modes: HTTP error, malformed JSON content, missing content, and
//! connection-refused (endpoint down). Latency metrics are printed with
//! `--nocapture` and collected in docs/testing/LOCAL_LLM_TESTING_2026-11-09.md.

use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;

use work_intake::llm_agent::LLMAgent;
use work_intake::models::{Category, Priority, WorkItem, WorkStatus};

fn sample_work_item() -> WorkItem {
    let now = Utc::now();
    WorkItem {
        id: Uuid::new_v4(),
        title: "Add ring-collapse guard to polygon clipper".to_string(),
        description: "Detect self-intersecting offset rings and skip them".to_string(),
        priority: Priority::High,
        category: Category::Bug,
        metadata: json!({}),
        status: WorkStatus::Pending,
        created_at: now,
        updated_at: now,
        error_message: None,
    }
}

/// What the stub should return for POST /v1/chat/completions.
#[derive(Clone, Copy)]
enum StubMode {
    /// Valid DecompositionResponse JSON embedded as message content.
    Happy,
    /// HTTP 500 with a text body.
    HttpError,
    /// 200 but content is not valid JSON.
    MalformedContent,
    /// 200 but choices[0].message.content missing.
    MissingContent,
}

/// Spawn a local stub implementing the Ollama/OpenAI chat contract.
/// Returns the base URL (e.g. http://127.0.0.1:PORT/v1) and an optional delay.
async fn spawn_stub(mode: StubMode, delay: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => continue,
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if delay > Duration::ZERO {
                    tokio::time::sleep(delay).await;
                }
                let body = match mode {
                    StubMode::Happy => {
                        let content = json!({
                            "claims": [
                                {
                                    "title": "Ring collapse guard - self-intersection detection",
                                    "description": "Add polygon_self_intersects() check in offset loop",
                                    "files": ["crates/tessera-slicer/src/polygon_clipper.rs"],
                                    "evidence": ["cargo test ring_collapse -p tessera-slicer passes"],
                                    "depends_on": [],
                                    "priority": "High",
                                    "category": "Bug"
                                },
                                {
                                    "title": "Regression test for collapsing ring",
                                    "description": "Hairpin self-intersection fixture",
                                    "files": ["tests/test_tier2_boundaries.rs"],
                                    "evidence": ["cargo test test_hairpin -p vectra-e2e-tests passes"],
                                    "depends_on": ["Ring collapse guard"],
                                    "priority": "High",
                                    "category": "Bug"
                                }
                            ],
                            "reasoning": "Guard first, then regression test"
                        })
                        .to_string();
                        json!({
                            "id": "chatcmpl-stub",
                            "choices": [{
                                "index": 0,
                                "message": {"role": "assistant", "content": content},
                                "finish_reason": "stop"
                            }],
                            "usage": {"prompt_tokens": 512, "completion_tokens": 180, "total_tokens": 692}
                        })
                        .to_string()
                    }
                    StubMode::HttpError => {
                        let err_body = "model not loaded yet";
                        let resp = format!(
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            err_body.len(),
                            err_body
                        );
                        socket.write_all(resp.as_bytes()).await.unwrap();
                        return;
                    }
                    StubMode::MalformedContent => json!({
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": "sorry, I cannot do that"}, "finish_reason": "stop"}]
                    })
                    .to_string(),
                    StubMode::MissingContent => json!({
                        "choices": [{"index": 0, "message": {"role": "assistant"}, "finish_reason": "length"}]
                    })
                    .to_string(),
                };
                let status = if matches!(mode, StubMode::HttpError) {
                    "500 Internal Server Error"
                } else {
                    "200 OK"
                };
                let resp = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    status,
                    body.len(),
                    body
                );
                let _ = req;
                socket.write_all(resp.as_bytes()).await.unwrap();
            });
        }
    });
    format!("http://127.0.0.1:{}/v1", port)
}

#[tokio::test]
async fn happy_path_decomposes_into_claims_with_metrics() {
    let endpoint = spawn_stub(StubMode::Happy, Duration::from_millis(50)).await;
    let agent = LLMAgent::new(endpoint, "llama3.1:8b".to_string());

    // Warm-up + 5 measured runs.
    let item = sample_work_item();
    let warm = agent.decompose(&item).await.expect("warm-up decompose");
    assert_eq!(warm.len(), 2, "stub returns 2 claims");
    assert_eq!(
        warm[0].title,
        "Ring collapse guard - self-intersection detection"
    );
    assert_eq!(
        warm[0].files,
        vec!["crates/tessera-slicer/src/polygon_clipper.rs".to_string()]
    );
    assert_eq!(warm[1].depends_on, vec!["Ring collapse guard".to_string()]);

    let mut lat = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        let claims = agent.decompose(&item).await.expect("decompose");
        lat.push(t0.elapsed());
        assert_eq!(claims.len(), 2);
    }
    let avg = lat.iter().sum::<Duration>() / lat.len() as u32;
    println!(
        "METRIC happy_path latency_ms min={} avg={:.1} max={} (stub delay 50ms, n=5)",
        lat.iter().min().unwrap().as_millis(),
        avg.as_secs_f64() * 1000.0,
        lat.iter().max().unwrap().as_millis()
    );
    // Stub delay is 50 ms; the agent must add only a small overhead.
    assert!(
        avg < Duration::from_millis(500),
        "agent overhead too large: {:?}",
        avg
    );
}

#[tokio::test]
async fn http_error_is_surfaced_with_status_and_body() {
    let endpoint = spawn_stub(StubMode::HttpError, Duration::ZERO).await;
    let agent = LLMAgent::new(endpoint, "llama3.1:8b".to_string());
    let err = agent.decompose(&sample_work_item()).await.unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("LLM API error"), "unexpected error: {msg}");
    assert!(
        msg.contains("model not loaded yet"),
        "body should be included: {msg}"
    );
}

#[tokio::test]
async fn malformed_json_content_fails_with_parse_error() {
    let endpoint = spawn_stub(StubMode::MalformedContent, Duration::ZERO).await;
    let agent = LLMAgent::new(endpoint, "llama3.1:8b".to_string());
    let err = agent.decompose(&sample_work_item()).await.unwrap_err();
    assert!(
        err.to_string().contains("Failed to parse LLM response"),
        "err: {err}"
    );
}

#[tokio::test]
async fn missing_content_field_fails_cleanly() {
    let endpoint = spawn_stub(StubMode::MissingContent, Duration::ZERO).await;
    let agent = LLMAgent::new(endpoint, "llama3.1:8b".to_string());
    let err = agent.decompose(&sample_work_item()).await.unwrap_err();
    assert!(
        err.to_string().contains("No content in response"),
        "err: {err}"
    );
}

#[tokio::test]
async fn endpoint_down_fails_fast_with_connection_error() {
    // Bind then drop to get a guaranteed-closed port.
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };
    let agent = LLMAgent::new(
        format!("http://127.0.0.1:{}/v1", port),
        "llama3.1:8b".to_string(),
    );
    let t0 = Instant::now();
    let err = agent.decompose(&sample_work_item()).await.unwrap_err();
    let dt = t0.elapsed();
    println!(
        "METRIC endpoint_down error_after_ms={} err={}",
        dt.as_millis(),
        err
    );
    assert!(
        dt < Duration::from_secs(5),
        "connection refused should be immediate, took {dt:?}"
    );
}
