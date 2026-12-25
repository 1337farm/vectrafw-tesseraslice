//! Task verification routine.
//!
//! Provides [`verify_all_completed`], the check-in routine invoked from the
//! main workflow after any task update. It iterates the task collection,
//! confirms every task's status indicates completion, and returns whether the
//! whole collection is complete.
//!
//! Business rules:
//! - `WorkStatus::Completed` counts as completed.
//! - `WorkStatus::Archived` counts as completed (archived tasks are done per
//!   business rules).
//! - A missing/null status (`None`) or an unrecognized label does **not**
//!   count as completed; the task is reported as incomplete.

use std::fmt;

use crate::models::{WorkItem, WorkStatus};

/// Error raised by the verification routine when one or more tasks are not
/// completed. The message enumerates every incomplete task by its identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationError {
    /// Identifiers of all tasks whose status is not completed, in input order.
    pub incomplete: Vec<String>,
}

impl fmt::Display for VerificationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "verification failed: {} incomplete task(s): {}",
            self.incomplete.len(),
            self.incomplete.join(", ")
        )
    }
}

impl std::error::Error for VerificationError {}

/// Normalize an alternative status label (e.g. from JSON or a DB text column)
/// into a [`WorkStatus`].
///
/// Returns `None` for missing/empty/unknown labels; callers must treat `None`
/// as *not* completed. Recognized labels are matched case-insensitively.
#[allow(dead_code)] // used by tests only
pub fn status_from_label(label: &str) -> Option<WorkStatus> {
    match label.trim().to_ascii_lowercase().as_str() {
        "pending" | "new" | "open" | "queued" => Some(WorkStatus::Pending),
        "processing" | "in_progress" | "in-progress" | "running" => Some(WorkStatus::Processing),
        "completed" | "complete" | "done" | "success" | "ok" => Some(WorkStatus::Completed),
        "failed" | "error" | "err" => Some(WorkStatus::Failed),
        "archived" | "closed" => Some(WorkStatus::Archived),
        _ => None,
    }
}

/// Verify that every task in `tasks` has a completed status.
///
/// # Parameters
/// - `tasks`: an iterator of `(id, Option<status>)` pairs. `None` models a
///   null/missing status and is treated as incomplete.
///
/// # Returns
/// - `Ok(true)` only when every task is completed (`Completed` or `Archived`).
///   An empty collection is vacuously complete and returns `Ok(true)`.
///
/// # Errors
/// - `Err(VerificationError)` when any task is not completed; the error's
///   `incomplete` field (and its `Display` message) lists each incomplete
///   task identifier, so gating callers cannot proceed silently.
fn push_incomplete_id(incomplete: &mut Vec<String>, id: &str) {
    incomplete.push(id.to_string());
}

pub fn verify_statuses<'a, I, S>(tasks: I) -> Result<bool, VerificationError>
where
    I: IntoIterator<Item = (S, Option<WorkStatus>)>,
    S: AsRef<str> + 'a,
{
    let mut incomplete = Vec::new();
    for (id, status) in tasks {
        let completed = matches!(
            status,
            Some(WorkStatus::Completed) | Some(WorkStatus::Archived)
        );
        if !completed {
            push_incomplete_id(&mut incomplete, id.as_ref());
        }
    }
    if incomplete.is_empty() {
        Ok(true)
    } else {
        Err(VerificationError { incomplete })
    }
}

/// Verify a slice of [`WorkItem`]s (the domain task collection).
///
/// Thin wrapper over [`verify_statuses`]: each item's `status` is wrapped in
/// `Some`, so a stored item always has a status; null/missing statuses are
/// covered by [`verify_statuses`] directly.
///
/// # Returns
/// `Ok(true)` iff every item is `Completed` or `Archived`; otherwise
/// `Err(VerificationError)` enumerating the incomplete task IDs.
pub fn verify_all_completed(tasks: &[WorkItem]) -> Result<bool, VerificationError> {
    verify_statuses(
        tasks
            .iter()
            .map(|item| (item.id.to_string(), Some(item.status))),
    )
}

/// Verify a collection of labeled statuses, e.g. raw `(id, status_string)`
/// pairs from a JSON payload. Unknown or missing labels map to `None` and
/// are treated as incomplete.
#[allow(dead_code)] // used by tests only
pub fn verify_labels<'a, I, S>(tasks: I) -> Result<bool, VerificationError>
where
    I: IntoIterator<Item = (S, Option<&'a str>)>,
    S: AsRef<str> + 'a,
{
    verify_statuses(
        tasks
            .into_iter()
            .map(|(id, label)| (id, label.and_then(status_from_label))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn work_item(id: &str, status: WorkStatus) -> WorkItem {
        let now = Utc::now();
        WorkItem {
            id: Uuid::parse_str(id).unwrap(),
            title: "t".to_string(),
            description: "d".to_string(),
            priority: crate::models::Priority::Normal,
            category: crate::models::Category::Feature,
            metadata: serde_json::json!({}),
            status,
            created_at: now,
            updated_at: now,
            error_message: None,
        }
    }

    const ID_A: &str = "00000000-0000-0000-0000-00000000000a";
    const ID_B: &str = "00000000-0000-0000-0000-00000000000b";
    const ID_C: &str = "00000000-0000-0000-0000-00000000000c";

    #[test]
    fn empty_collection_is_vacuously_complete() {
        assert_eq!(
            verify_statuses(Vec::<(String, Option<WorkStatus>)>::new()),
            Ok(true)
        );
        assert_eq!(verify_all_completed(&[]), Ok(true));
    }

    #[test]
    fn all_completed_returns_true() {
        let items = vec![
            work_item(ID_A, WorkStatus::Completed),
            work_item(ID_B, WorkStatus::Completed),
        ];
        assert_eq!(verify_all_completed(&items), Ok(true));
    }

    #[test]
    fn every_non_completed_status_is_reported() {
        for status in [
            WorkStatus::Pending,
            WorkStatus::Processing,
            WorkStatus::Failed,
        ] {
            let items = vec![
                work_item(ID_A, WorkStatus::Completed),
                work_item(ID_B, status),
            ];
            let err = verify_all_completed(&items).unwrap_err();
            assert_eq!(err.incomplete, vec![ID_B.to_string()]);
            assert!(
                err.to_string().contains(ID_B),
                "message must list the incomplete id: {err}"
            );
        }
    }

    #[test]
    fn archived_counts_as_completed_per_business_rule() {
        let items = vec![
            work_item(ID_A, WorkStatus::Completed),
            work_item(ID_B, WorkStatus::Archived),
        ];
        assert_eq!(verify_all_completed(&items), Ok(true));
        assert!(WorkStatus::Archived.is_completed());
        assert!(WorkStatus::Completed.is_completed());
        assert!(!WorkStatus::Pending.is_completed());
        assert!(!WorkStatus::Processing.is_completed());
        assert!(!WorkStatus::Failed.is_completed());
    }

    #[test]
    fn null_or_missing_status_is_incomplete_and_listed() {
        let err = verify_statuses(vec![
            ("task-1".to_string(), Some(WorkStatus::Completed)),
            ("task-2".to_string(), None),
        ])
        .unwrap_err();
        assert_eq!(err.incomplete, vec!["task-2".to_string()]);
        assert!(err.to_string().contains("task-2"));
    }

    #[test]
    fn mixed_collection_lists_only_incomplete_ids_in_order() {
        let items = vec![
            work_item(ID_A, WorkStatus::Pending),
            work_item(ID_B, WorkStatus::Completed),
            work_item(ID_C, WorkStatus::Failed),
        ];
        let err = verify_all_completed(&items).unwrap_err();
        assert_eq!(err.incomplete, vec![ID_A.to_string(), ID_C.to_string()]);
        let msg = err.to_string();
        assert!(msg.contains(ID_A) && msg.contains(ID_C) && !msg.contains(ID_B));
    }

    #[test]
    fn alternative_status_labels_are_normalized() {
        // Completed-ish labels
        for label in ["completed", "Done", "COMPLETE", "ok", "success"] {
            assert_eq!(
                status_from_label(label),
                Some(WorkStatus::Completed),
                "label {label}"
            );
        }
        assert_eq!(status_from_label("archived"), Some(WorkStatus::Archived));
        assert_eq!(status_from_label("Closed"), Some(WorkStatus::Archived));
        // Non-completed labels
        assert_eq!(status_from_label("pending"), Some(WorkStatus::Pending));
        assert_eq!(
            status_from_label("in_progress"),
            Some(WorkStatus::Processing)
        );
        assert_eq!(status_from_label("failed"), Some(WorkStatus::Failed));
        // Unknown / empty / missing -> None (treated as incomplete)
        assert_eq!(status_from_label(""), None);
        assert_eq!(status_from_label("banana"), None);

        // Labeled verification: only unknown/missing labels block completion.
        let result = verify_labels(vec![
            ("t1", Some("done")),
            ("t2", Some("archived")),
            ("t3", Some("in_progress")),
            ("t4", None),
            ("t5", Some("nonsense")),
        ]);
        let err = result.unwrap_err();
        assert_eq!(err.incomplete, vec!["t3", "t4", "t5"]);
    }
}
