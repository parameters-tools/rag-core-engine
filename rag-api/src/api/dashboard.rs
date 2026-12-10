use axum::Json;
use axum::extract::State;
use rag_core::db::{RecentJobItem, StatusCounts};
use serde::Serialize;

use super::AppState;
use super::error::ApiError;

#[derive(Serialize)]
pub struct WorkerRuntimeStats {
    pub active_workers: usize,
    pub max_workers: usize,
    pub queued_jobs: usize,
    pub queue_capacity: usize,
    pub max_chunk_tokens: usize,
    pub chunk_overlap_tokens: usize,
    pub uptime_secs: u64,
}

#[derive(Serialize)]
pub struct DashboardSnapshot {
    pub runtime: WorkerRuntimeStats,
    pub counts: StatusCounts,
    pub recent_jobs: Vec<RecentJobItem>,
}

pub async fn get_dashboard(State(state): State<AppState>) -> Result<Json<DashboardSnapshot>, ApiError> {
    let (counts, recent_jobs) = state.repo.get_dashboard_metrics(25).await?;

    let runtime = WorkerRuntimeStats {
        active_workers: state.orchestrator.active_workers(),
        max_workers: state.orchestrator.max_workers(),
        queued_jobs: state.orchestrator.queued_jobs(),
        queue_capacity: state.orchestrator.queue_capacity(),
        max_chunk_tokens: state.chunk_config.max_chunk_tokens,
        chunk_overlap_tokens: state.chunk_config.chunk_overlap_tokens,
        uptime_secs: state.started_at.elapsed().as_secs(),
    };

    Ok(Json(DashboardSnapshot {
        runtime,
        counts,
        recent_jobs,
    }))
}
