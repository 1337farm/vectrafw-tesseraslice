//! Work Intake Service Library

pub mod models;
pub mod queue;
pub mod api;
pub mod llm_agent;
pub mod claims_ledger;

// Re-export key types
pub use models::{WorkItem, Priority, Category, WorkStatus, SubmitWorkRequest, SubmitWorkResponse, QueueStatusResponse, DecomposedClaim};
pub use queue::WorkQueue;
pub use claims_ledger::ClaimsLedger;
pub use llm_agent::LLMAgent;