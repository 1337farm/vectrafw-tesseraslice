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
    /// Archived tasks are treated as completed per business rules
    /// (see task_manager::is_completed).
    Archived,
}

impl WorkStatus {
    /// Whether this status counts as completed for verification purposes.
    pub fn is_completed(&self) -> bool {
        matches!(self, WorkStatus::Completed | WorkStatus::Archived)
    }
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
    pub completed_today: u64,
    pub failed_today: u64,
}

/// Decomposed claim ready for ledger
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecomposedClaim {
    pub title: String,
    pub description: String,
    pub files: Vec<String>,
    pub evidence: Vec<String>,
    pub depends_on: Vec<String>, // Other claim IDs this depends on
    pub priority: Priority,
    pub category: Category,
}

/// LLM decomposition request
#[derive(Debug, Serialize, Deserialize)]
pub struct DecompositionRequest {
    pub work_item: WorkItem,
    pub existing_claims: Vec<ClaimSummary>,
}

/// LLM decomposition response
#[derive(Debug, Serialize, Deserialize)]
pub struct DecompositionResponse {
    pub claims: Vec<DecomposedClaim>,
    pub reasoning: String,
}

/// Summary of existing claim for context
#[derive(Debug, Serialize, Deserialize)]
pub struct ClaimSummary {
    id: String,
    title: String,
    status: String,
    files: Vec<String>,
}

/// Queue statistics
#[derive(Debug, Serialize, Deserialize)]
pub struct QueueStats {
    pub pending: usize,
    pub processing: usize,
    pub completed_today: u64,
    pub failed_today: u64,
}