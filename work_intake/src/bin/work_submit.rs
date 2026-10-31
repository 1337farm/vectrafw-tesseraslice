//! CLI tool to submit work items to the intake service

use clap::Parser;
use reqwest::Client;
use serde_json::json;
use uuid::Uuid;
use work_intake::models::{SubmitWorkRequest, Priority, Category};

#[derive(Parser, Debug)]
#[command(name = "work_submit", about = "Submit work to the intake queue")]
struct Args {
    /// Work title
    #[arg(short, long)]
    title: String,

    /// Work description
    #[arg(short, long)]
    description: String,

    /// Priority (low, normal, high, critical)
    #[arg(short, long, default_value = "normal")]
    priority: String,

    /// Category (feature, bug, research, refactor, documentation, infrastructure, performance, security)
    #[arg(short, long, default_value = "feature")]
    category: String,

    /// API endpoint
    #[arg(long, default_value = "http://localhost:8080")]
    endpoint: String,

    /// Additional metadata as JSON
    #[arg(long)]
    metadata: Option<String>,

    /// Output format (json, text)
    #[arg(long, default_value = "text")]
    format: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    let priority = match args.priority.to_lowercase().as_str() {
        "low" => Priority::Low,
        "normal" => Priority::Normal,
        "high" => Priority::High,
        "critical" => Priority::Critical,
        _ => anyhow::bail!("Invalid priority: {}", args.priority),
    };

    let category = match args.category.to_lowercase().as_str() {
        "feature" => Category::Feature,
        "bug" => Category::Bug,
        "research" => Category::Research,
        "refactor" => Category::Refactor,
        "documentation" => Category::Documentation,
        "infrastructure" => Category::Infrastructure,
        "performance" => Category::Performance,
        "security" => Category::Security,
        _ => anyhow::bail!("Invalid category: {}", args.category),
    };

    let metadata = if let Some(m) = args.metadata {
        serde_json::from_str(&m)?
    } else {
        serde_json::json!({})
    };

    let req = work_intake::models::SubmitWorkRequest {
        title: args.title,
        description: args.description,
        priority: Some(priority),
        category: Some(category),
        metadata: Some(metadata),
    };

    let client = reqwest::Client::new();
    let url = format!("{}/work", args.endpoint.trim_end_matches('/'));

    let response = reqwest::Client::new()
        .post(&url)
        .json(&req)
        .send()
        .await?;

    if !response.status().is_success() {
        let error = response.text().await?;
        anyhow::bail!("Failed to submit work: {}", error);
    }

    let response: work_intake::models::SubmitWorkResponse = response.json().await?;

    if args.format == "json" {
        println!("{}", serde_json::to_string_pretty(&response)?);
    } else {
        println!("Submitted work item: {} ({})", response.id, response.message);
    }

    Ok(())
}