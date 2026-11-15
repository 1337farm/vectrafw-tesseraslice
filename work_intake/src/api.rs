//! HTTP API routes

use super::models::{QueueStatusResponse, SubmitWorkResponse};
use super::queue::WorkQueue;
use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Router,
};
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub queue: Arc<WorkQueue>,
    /// Held for the background processor; no route handler reads it.
    #[allow(dead_code)]
    pub ledger: Arc<crate::claims_ledger::ClaimsLedger>,
    /// Held for the background processor; no route handler reads it.
    #[allow(dead_code)]
    pub llm_agent: Arc<crate::llm_agent::LLMAgent>,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health_check))
        .route("/work", post(submit_work))
        .route("/queue", get(get_queue_status))
        .with_state(state)
}

pub async fn submit_work(
    State(state): State<Arc<AppState>>,
    axum::extract::Json(req): axum::extract::Json<crate::models::SubmitWorkRequest>,
) -> Result<axum::response::Json<SubmitWorkResponse>, StatusCode> {
    let item = state.queue.submit(req).await.map_err(|e| {
        tracing::error!("Failed to submit work: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    Ok(axum::response::Json(SubmitWorkResponse {
        id: item.id,
        status: item.status,
        message: "Work item queued for processing".to_string(),
    }))
}

pub async fn get_queue_status(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
) -> Result<axum::response::Json<QueueStatusResponse>, StatusCode> {
    let stats = state
        .queue
        .get_stats()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(axum::response::Json(QueueStatusResponse {
        pending: stats.pending,
        processing: stats.processing,
        completed_today: stats.completed_today,
        failed_today: stats.failed_today,
    }))
}

pub async fn health_check() -> axum::response::Json<serde_json::Value> {
    axum::response::Json(serde_json::json!({ "status": "healthy", "service": "work_intake" }))
}
