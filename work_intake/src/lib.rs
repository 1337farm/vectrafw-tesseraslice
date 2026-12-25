#![forbid(unsafe_code)]
//! Work Intake Service Library

pub mod api;
pub mod claims_ledger;
pub mod llm_agent;
pub mod models;
pub mod queue;
pub mod task_manager;

// Re-export key types
pub use claims_ledger::ClaimsLedger;
pub use llm_agent::LLMAgent;
pub use models::{
    Category, DecomposedClaim, Priority, QueueStatusResponse, SubmitWorkRequest,
    SubmitWorkResponse, WorkItem, WorkStatus,
};
pub use queue::WorkQueue;
pub use task_manager::{
    status_from_label, verify_all_completed, verify_labels, verify_statuses, VerificationError,
};
