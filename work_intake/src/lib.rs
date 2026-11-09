//! Work Intake Service Library

pub mod models;
pub mod queue;
pub mod api;
pub mod llm_agent;
pub mod claims_ledger;
pub mod task_manager;

// Re-export key types
pub use models::{WorkItem, Priority, Category, WorkStatus, SubmitWorkRequest, SubmitWorkResponse, QueueStatusResponse, DecomposedClaim};
pub use task_manager::{verify_all_completed, verify_statuses, verify_labels, status_from_label, VerificationError};
pub use queue::WorkQueue;
pub use claims_ledger::ClaimsLedger;
pub use llm_agent::LLMAgent;