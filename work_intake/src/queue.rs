//! Work queue with SQLite persistence

use super::models::{Category, Priority, SubmitWorkRequest, WorkItem, WorkStatus};
use anyhow::Result;
use chrono::Utc;
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

pub struct WorkQueue {
    pool: SqlitePool,
}

/// Map a `work_items` row to a `WorkItem`. The `id` column is stored as TEXT
/// (`Uuid::to_string`), so it is parsed explicitly — `query_as` with the
/// binary uuid codec fails on the 36-char text form.
fn row_to_work_item(row: &sqlx::sqlite::SqliteRow) -> Result<WorkItem> {
    use sqlx::Row;
    Ok(WorkItem {
        id: Uuid::parse_str(row.try_get::<String, _>("id")?.as_str())?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        priority: match row.try_get::<i32, _>("priority")? {
            0 => Priority::Low,
            2 => Priority::High,
            3 => Priority::Critical,
            _ => Priority::Normal,
        },
        category: match row.try_get::<i32, _>("category")? {
            1 => Category::Bug,
            2 => Category::Research,
            3 => Category::Refactor,
            4 => Category::Documentation,
            5 => Category::Infrastructure,
            6 => Category::Performance,
            7 => Category::Security,
            _ => Category::Feature,
        },
        metadata: serde_json::from_str(row.try_get::<String, _>("metadata")?.as_str())?,
        status: match row.try_get::<i32, _>("status")? {
            1 => WorkStatus::Processing,
            2 => WorkStatus::Completed,
            3 => WorkStatus::Failed,
            4 => WorkStatus::Archived,
            _ => WorkStatus::Pending,
        },
        created_at: chrono::DateTime::parse_from_rfc3339(
            row.try_get::<String, _>("created_at")?.as_str(),
        )?
        .with_timezone(&Utc),
        updated_at: chrono::DateTime::parse_from_rfc3339(
            row.try_get::<String, _>("updated_at")?.as_str(),
        )?
        .with_timezone(&Utc),
        error_message: row.try_get("error_message")?,
    })
}

impl WorkQueue {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Submit new work item
    pub async fn submit(&self, req: SubmitWorkRequest) -> Result<WorkItem> {
        let id = Uuid::new_v4();
        let now = Utc::now();

        let item = WorkItem {
            id,
            title: req.title,
            description: req.description,
            priority: req.priority.unwrap_or(Priority::Normal),
            category: req.category.unwrap_or(Category::Feature),
            metadata: req.metadata.unwrap_or(serde_json::json!({})),
            status: WorkStatus::Pending,
            created_at: now,
            updated_at: now,
            error_message: None,
        };

        sqlx::query(
            r#"
            INSERT INTO work_items (id, title, description, priority, category, metadata, status, created_at, updated_at, error_message)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#
        )
        .bind(item.id.to_string())
        .bind(item.title.clone())
        .bind(item.description.clone())
        .bind(item.priority as i32)
        .bind(item.category as i32)
        .bind(serde_json::to_string(&item.metadata)?)
        .bind(item.status as i32)
        .bind(item.created_at.to_rfc3339())
        .bind(item.updated_at.to_rfc3339())
        .bind(item.error_message.clone())
        .execute(&self.pool)
        .await?;

        Ok(item)
    }

    /// Get all pending work items
    pub async fn get_pending(&self) -> Result<Vec<WorkItem>> {
        let rows = sqlx::query(
            "SELECT * FROM work_items WHERE status = ? ORDER BY priority DESC, created_at ASC",
        )
        .bind(WorkStatus::Pending as i32)
        .fetch_all(&self.pool)
        .await?;

        rows.iter().map(row_to_work_item).collect()
    }

    /// Get all work items for status display
    pub async fn get_all(&self) -> Result<Vec<WorkItem>> {
        let rows = sqlx::query("SELECT * FROM work_items ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await?;

        rows.iter().map(row_to_work_item).collect()
    }

    /// Mark item as processing
    pub async fn mark_processing(&self, id: &Uuid) -> Result<()> {
        let now = Utc::now();
        sqlx::query("UPDATE work_items SET status = ?, updated_at = ? WHERE id = ?")
            .bind(WorkStatus::Processing as i32)
            .bind(now.to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Mark item as completed
    pub async fn mark_completed(&self, id: &Uuid) -> Result<()> {
        let now = Utc::now();
        sqlx::query("UPDATE work_items SET status = ?, updated_at = ? WHERE id = ?")
            .bind(WorkStatus::Completed as i32)
            .bind(now.to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Mark item as failed
    pub async fn mark_failed(&self, id: &Uuid, error: &str) -> Result<()> {
        let now = Utc::now();
        sqlx::query(
            "UPDATE work_items SET status = ?, updated_at = ?, error_message = ? WHERE id = ?",
        )
        .bind(WorkStatus::Failed as i32)
        .bind(now.to_rfc3339())
        .bind(error)
        .bind(id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Mark item as archived (archived counts as completed per business rules)
    #[allow(dead_code)] // public queue API; no current caller
    pub async fn mark_archived(&self, id: &Uuid) -> Result<()> {
        let now = Utc::now();
        sqlx::query("UPDATE work_items SET status = ?, updated_at = ? WHERE id = ?")
            .bind(WorkStatus::Archived as i32)
            .bind(now.to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Verification check-in: load all tasks and run the task_manager routine.
    ///
    /// Returns `Ok(true)` only when every stored task is completed
    /// (`Completed` or `Archived`); otherwise `Err(VerificationError)` whose
    /// message lists each incomplete task ID.
    pub async fn verify_all_completed(
        &self,
    ) -> Result<bool, crate::task_manager::VerificationError> {
        let items = self
            .get_all()
            .await
            .map_err(|e| crate::task_manager::VerificationError {
                incomplete: vec![format!("<queue read error: {}>", e)],
            })?;
        crate::task_manager::verify_all_completed(&items)
    }

    /// Get queue statistics
    pub async fn get_stats(&self) -> Result<QueueStats> {
        let row = sqlx::query(
            "SELECT 
                COUNT(CASE WHEN status = 0 THEN 1 END) as pending,
                COUNT(CASE WHEN status = 1 THEN 1 END) as processing,
                COUNT(CASE WHEN status = 2 AND date(created_at) = date('now') THEN 1 END) as completed_today,
                COUNT(CASE WHEN status = 3 AND date(created_at) = date('now') THEN 1 END) as failed_today
             FROM work_items"
        )
        .fetch_one(&self.pool)
        .await?;

        Ok(QueueStats {
            pending: row.try_get::<i64, _>("pending").unwrap_or(0) as usize,
            processing: row.try_get::<i64, _>("processing").unwrap_or(0) as usize,
            completed_today: row.try_get::<i64, _>("completed_today").unwrap_or(0) as u64,
            failed_today: row.try_get::<i64, _>("failed_today").unwrap_or(0) as u64,
        })
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct QueueStats {
    pub pending: usize,
    pub processing: usize,
    pub completed_today: u64,
    pub failed_today: u64,
}
