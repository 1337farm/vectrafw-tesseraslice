//! Data models for work intake system

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use chrono::{DateTime, Utc};
use serde_json::Value;

/// Work item submitted for processing
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct WorkItem {
    pub id: Uuid,
    pub title: String,
    pub description: String,
    pub priority: Priority,
    pub category: Category,
    #[serde(flatten)]
    pub metadata: Value,
    pub status: WorkStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub error_message: Option<String>,
}

/// Priority levels
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT")]
pub enum Priority {
    Low,
    Normal,
    High,
    Critical,
}

/// Work categories
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT")]
pub enum Category {
    Feature,
    Bug,
    Research,
    Refactor,
    Documentation,
    Infrastructure,
    Performance,
    Security,
}

/// Work item status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT")]
pub enum WorkStatus {
    Pending,
    Processing,
    Completed,
    Failed,
}

/// Request to submit new work
#[derive(Debug, Serialize, Deserialize)]
pub struct SubmitWorkRequest {
    pub title: String,
    pub description: String,
    pub priority: Option<Priority>,
    pub category: Option<Category>,
    #[serde(flatten)]
    pub metadata: Option<Value>,
}

/// Response for submit work
#[derive(Debug, Serialize, Deserialize)]
pub struct SubmitWorkResponse {
    pub id: Uuid,
    pub status: WorkStatus,
    pub message: String,
}

/// Queue status response
#[derive(Debug, Serialize, Deserialize)]
pub struct QueueStatusResponse {
    pub pending: usize,
    pub processing: usize,
    completed_today: u64,
    failed_today: u64,
}

/// Decomposed claim ready for ledger
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecomposedClaim {
    pub title: String,
    description: String,
    files: Vec<String>,
    evidence: Vec<String>,
    depends_on: Vec<String>, // Other claim IDs this depends on
    priority: Priority,
    category: Category,
}

/// LLM decomposition request
#[derive(Debug, Serialize, Deserialize)]
pub struct DecompositionRequest {
    work_item: WorkItem,
    existing_claims: Vec<ClaimSummary>,
}

/// LLM decomposition response
#[derive(Debug, Serialize, Deserialize)]
pub struct DecompositionResponse {
    claims: Vec<DecomposedClaim>,
    reasoning: String,
}

/// Summary of existing claim for context
#[derive(Debug, Serialize, Deserialize)]
pub struct ClaimSummary {
    id: String,
    title: String,
    status: String,
    files: Vec<String>,
}