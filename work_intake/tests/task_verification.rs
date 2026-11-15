//! Integration test for the task verification routine against a real
//! (in-memory) WorkQueue: the routine must prevent progression while any
//! task is incomplete, and pass only when every task is completed/archived.

use work_intake::models::{SubmitWorkRequest, WorkItem, WorkStatus};
use work_intake::queue::WorkQueue;
use work_intake::task_manager::{verify_all_completed, VerificationError};

async fn fresh_queue() -> WorkQueue {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    WorkQueue::new(pool)
}

async fn submit(queue: &WorkQueue, title: &str) -> uuid::Uuid {
    queue
        .submit(SubmitWorkRequest {
            title: title.to_string(),
            description: "integration test task".to_string(),
            priority: None,
            category: None,
            metadata: None,
        })
        .await
        .unwrap()
        .id
}

/// Simulated workflow gate: progression is allowed only when verification passes.
fn gate_progression(tasks: &[WorkItem]) -> Result<(), VerificationError> {
    verify_all_completed(tasks)?;
    Ok(())
}

#[tokio::test]
async fn verification_blocks_progression_while_tasks_incomplete() {
    let queue = fresh_queue().await;
    let a = submit(&queue, "task A").await;
    let b = submit(&queue, "task B").await;
    let c = submit(&queue, "task C").await;

    // All pending -> routine fails and the gate blocks, listing all three IDs.
    let items = queue.get_all().await.unwrap();
    let err = queue.verify_all_completed().await.unwrap_err();
    assert_eq!(err.incomplete.len(), 3);
    for id in [a, b, c] {
        assert!(
            err.incomplete.contains(&id.to_string()),
            "missing {id}: {err}"
        );
        assert!(err.to_string().contains(&id.to_string()));
    }
    assert!(
        gate_progression(&items).is_err(),
        "progression must be blocked"
    );

    // Complete one -> still blocked, error lists only the remaining two.
    queue.mark_completed(&a).await.unwrap();
    let err = queue.verify_all_completed().await.unwrap_err();
    assert_eq!(err.incomplete.len(), 2);
    assert!(!err.incomplete.contains(&a.to_string()));
    assert!(err.incomplete.contains(&b.to_string()) && err.incomplete.contains(&c.to_string()));
    assert!(gate_progression(&queue.get_all().await.unwrap()).is_err());

    // Archive one (business rule: archived == completed) -> only C remains.
    queue.mark_archived(&b).await.unwrap();
    let err = queue.verify_all_completed().await.unwrap_err();
    assert_eq!(err.incomplete, vec![c.to_string()]);

    // Fail one -> still not completed.
    queue.mark_failed(&c, "boom").await.unwrap();
    assert!(queue.verify_all_completed().await.is_err());

    // Complete the last -> Ok(true), gate opens.
    queue.mark_completed(&c).await.unwrap();
    assert_eq!(queue.verify_all_completed().await, Ok(true));
    let items = queue.get_all().await.unwrap();
    assert_eq!(verify_all_completed(&items), Ok(true));
    assert!(
        gate_progression(&items).is_ok(),
        "progression must be allowed when all tasks completed"
    );
}

#[tokio::test]
async fn archived_only_collection_is_completed() {
    let queue = fresh_queue().await;
    let a = submit(&queue, "old task").await;
    queue.mark_archived(&a).await.unwrap();
    assert_eq!(queue.verify_all_completed().await, Ok(true));
    let items = queue.get_all().await.unwrap();
    assert_eq!(items[0].status, WorkStatus::Archived);
    assert!(WorkStatus::Archived.is_completed());
}

#[tokio::test]
async fn empty_queue_is_vacuously_completed() {
    let queue = fresh_queue().await;
    assert_eq!(queue.verify_all_completed().await, Ok(true));
    assert_eq!(
        verify_all_completed(&queue.get_all().await.unwrap()),
        Ok(true)
    );
}
