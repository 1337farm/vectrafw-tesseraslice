//! Work Intake Service - LLM-powered task decomposition for CLAIMS_LEDGER.md
//!
//! Accepts work submissions via HTTP API, queues them, and uses an LLM agent
//! to decompose into atomic claims for CLAIMS_LEDGER.md

mod api;
mod claims_ledger;
mod llm_agent;
mod models;
mod queue;
mod task_manager;

use axum::serve;
use clap::Parser;
use std::sync::Arc;
use tokio::signal;
use tower::limit::ConcurrencyLimitLayer;
use tower_http::cors::{Any, CorsLayer};
use tracing::{error, info};

use crate::api::{router, AppState};
use crate::claims_ledger::ClaimsLedger;
use crate::llm_agent::LLMAgent;
use crate::queue::WorkQueue;

#[derive(Parser, Debug)]
#[command(
    name = "work_intake",
    about = "Work intake service with LLM task decomposition"
)]
struct Args {
    /// HTTP server port
    #[arg(short, long, default_value = "8080")]
    port: u16,

    /// Database path for queue persistence
    #[arg(long, default_value = "work_queue.db")]
    db_path: String,

    /// Claims ledger path
    #[arg(long, default_value = "../docs/development/CLAIMS_LEDGER.md")]
    ledger_path: String,

    /// LLM API endpoint (OpenAI-compatible)
    #[arg(long, default_value = "http://localhost:11434/v1")]
    llm_endpoint: String,

    /// LLM model to use
    #[arg(long, default_value = "llama3.1:8b")]
    llm_model: String,

    /// Polling interval for queue processing (seconds)
    #[arg(long, default_value = "10")]
    poll_interval: u64,

    /// Enable CORS
    #[arg(long)]
    enable_cors: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let args = Args::parse();

    info!("Starting Work Intake Service");
    info!("Port: {}", args.port);
    info!("DB: {}", args.db_path);
    info!("Ledger: {}", args.ledger_path);
    info!("LLM: {} @ {}", args.llm_model, args.llm_endpoint);

    // Initialize database
    let db_url = format!("sqlite:{}", args.db_path);
    let pool = sqlx::SqlitePool::connect(&db_url).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;

    // Initialize components
    let queue = Arc::new(WorkQueue::new(pool.clone()));
    let ledger = ClaimsLedger::new(args.ledger_path.clone())?;
    let llm_agent = Arc::new(LLMAgent::new(args.llm_endpoint, args.llm_model));

    let state = AppState {
        queue: queue.clone(),
        ledger: ledger.clone(),
        llm_agent: llm_agent.clone(),
    };

    // Start background processor with graceful shutdown signal
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let processor_queue = queue.clone();
    let processor_ledger = ledger.clone();
    let processor_llm = llm_agent.clone();
    let poll_interval = args.poll_interval;

    let processor_handle = tokio::spawn(async move {
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            if let Err(e) = process_queue(
                &processor_queue,
                &processor_ledger,
                &processor_llm,
            )
            .await
            {
                error!("Queue processing error: {}", e);
            }
            tokio::select! {
                _ = tokio::time::sleep(tokio::time::Duration::from_secs(poll_interval)) => {}
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });

    // Build router
    let mut app = router(Arc::new(state.clone())).layer(ConcurrencyLimitLayer::new(100));

    if args.enable_cors {
        app = app.layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );
    }

    // SECURITY (WEB-13): bind loopback by default; the queue API has no auth.
    let bind_host = std::env::var("WORK_INTAKE_BIND").unwrap_or_else(|_| "127.0.0.1".to_string());
    let listener = tokio::net::TcpListener::bind(format!("{}:{}", bind_host, args.port)).await?;
    info!("Server listening on http://{}:{}", bind_host, args.port);

    serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            let _ = shutdown_tx.send(true);
        })
        .await?;

    let _ = processor_handle.await;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = signal::ctrl_c().await {
            error!("failed to install Ctrl+C handler: {}", e);
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(e) => {
                error!("failed to install signal handler: {}", e);
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("Shutdown signal received");
}

async fn process_queue(
    queue: &Arc<WorkQueue>,
    ledger: &Arc<ClaimsLedger>,
    llm: &Arc<LLMAgent>,
) -> anyhow::Result<()> {
    // Get pending work items and dispatch them concurrently via JoinSet.
    let items = queue.get_pending().await?;
    let mut set = tokio::task::JoinSet::new();
    for item in items {
        set.spawn(process_one_item(
            Arc::clone(queue),
            Arc::clone(ledger),
            Arc::clone(llm),
            item,
        ));
    }
    let outcomes = set.join_all().await;
    for outcome in outcomes {
        outcome?;
    }
    Ok(())
}

async fn process_one_item(
    queue: Arc<WorkQueue>,
    ledger: Arc<ClaimsLedger>,
    llm: Arc<LLMAgent>,
    item: crate::models::WorkItem,
) -> anyhow::Result<()> {
    info!("Processing work item: {} - {}", item.id, item.title);

    // Mark as processing
    queue.mark_processing(&item.id).await?;
    check_in_tasks(&queue, "mark_processing", &item.id).await;

    // Decompose with LLM
    match llm.decompose(&item).await {
        Ok(claims) => {
            // Write all decomposed claims to ledger in one batched lock + flush.
            ledger.append_claims(&claims).await?;
            queue.mark_completed(&item.id).await?;
            check_in_tasks(&queue, "mark_completed", &item.id).await;
            info!("Successfully decomposed work item: {}", item.id);
        }
        Err(e) => {
            error!("Failed to decompose {}: {}", item.id, e);
            let mut err_buf = String::new();
            let _ = std::fmt::Write::write_fmt(&mut err_buf, format_args!("{}", e));
            queue.mark_failed(&item.id, &err_buf).await?;
            check_in_tasks(&queue, "mark_failed", &item.id).await;
        }
    }
    Ok(())
}

/// Check in on the task list after a task update: verify every stored task is
/// completed. Logs the verification error (which enumerates the incomplete
/// task IDs) when any task is still open — the workflow must not treat the
/// batch as done in that case.
async fn check_in_tasks(queue: &WorkQueue, op: &str, item_id: &impl std::fmt::Display) {
    match queue.verify_all_completed().await {
        Ok(true) => info!("Task check-in after {} {}: all tasks completed", op, item_id),
        Ok(false) => error!("Task check-in after {} {}: incomplete tasks remain", op, item_id),
        Err(e) => error!("Task check-in after {} {} failed: {}", op, item_id, e),
    }
}
