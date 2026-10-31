//! HTTP API routes

use super::models::{SubmitWorkRequest, SubmitWorkResponse, QueueStatusResponse, WorkStatus, WorkItem};
use super::queue::WorkQueue;
use super::models::QueueStats;
use crate::models::WorkItem;
use crate::queue::WorkQueue;
use crate::claims_ledger::ClaimsLedger;
use crate::llm_agent::LLMAgent;
use axum::{
    extract::{State, Json, Path},
    http::StatusCode,
    response::Json,
    routing::{get, post},
    Router,
};
use axum::extract::Extension;
use crate::models::QueueStats;
use std::sync::Arc;
use sqlx::SqlitePool;

pub struct AppState {
    pub queue: Arc<WorkQueue>,
    pub ledger: Arc<crate::claims_ledger::ClaimsLedger>,
    pub llm_agent: Arc<crate::llm_agent::LLMAgent>,
}

pub fn router() -> Router<Arc<()>> {
    Router::new()
        .route("/health", axum::routing::get(health_check))
        .route("/work", axum::routing::post(submit_work))
        .route("/queue", axum::routing::get(get_queue_status))
}

async fn health_check() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "healthy", "service": "work_intake" }))
}

async fn submit_work(
    State(state): State<AppState>,
    Json(req): Json<crate::models::SubmitWorkRequest>,
) -> Result<Json<SubmitWorkResponse>, StatusCode> {
    let item = state.queue.submit(req).await.map_err(|e| {
        tracing::error!("Failed to submit work: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    Ok(Json(SubmitWorkResponse {
        id: item.id,
        status: item.status,
        message: "Work item queued for processing".to_string(),
    }))
}

async fn get_queue_status(State(state): State<AppState>) -> Result<Json<QueueStatusResponse>, StatusCode> {
    let stats = state.queue.get_stats().await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let pending_count = state.queue.get_pending().await.map(|v| v.len()).unwrap_or(0);
    
    // Count processing items
    let pool = sqlx::SqlitePool::connect("sqlite:work_queue.db").await.unwrap();
    let processing = sqlx::query_scalar!("SELECT COUNT(*) FROM work_items WHERE status = 1")
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

    Ok(Json(crate::models::QueueStatusResponse {
        pending: stats.pending,
        processing: stats.processing,
        completed_today: stats.completed_today,
        failed_today: stats.failed_today,
    }))
}

async fn health_check() -> &'static str {
    "OK"
}

pub async fn submit_work(
    State(state): State<AppState>,
    Json(req): Json<crate::models::SubmitWorkRequest>,
) -> Result<Json<SubmitWorkResponse>, StatusCode> {
    let item = state.queue.submit(req).await.map_err(|e| {
        tracing::error!("Failed to submit work: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    Ok(Json(SubmitWorkResponse {
        id: item.id,
        status: item.status,
        message: "Work item queued for processing".to_string(),
    }))
}

async fn get_queue_status(State(state): State<AppState>) -> Result<Json<QueueStatusResponse>, StatusCode> {
    let stats = state.queue.get_stats().await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let pending_count = state.queue.get_pending().await.map(|v| v.len()).unwrap_or(0);
    
    Ok(Json(crate::models::QueueStatusResponse {
        pending: stats.pending,
        processing: stats.processing,
        completed_today: stats.completed_today,
        failed_today: stats.failed_today,
    }))
}