use axum::Json;
use axum::extract::{Path, State};
use rag_core::chunker::ChunkedDocument;
use rag_core::db::{DocumentStatus, JobStatusView};
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;

pub async fn get_job_status(
    State(state): State<AppState>,
    Path(job_id): Path<Uuid>,
) -> Result<Json<JobStatusView>, ApiError> {
    let mut job = state
        .repo
        .get_job(job_id)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("job {job_id} not found")))?;

    if matches!(
        job.status,
        DocumentStatus::Chunked | DocumentStatus::Indexed
    ) {
        let chunks_path = state.storage.chunks_path(job.doc_id);
        if let Ok(raw) = tokio::fs::read_to_string(&chunks_path).await
            && let Ok(doc) = serde_json::from_str::<ChunkedDocument>(&raw)
        {
            let max_page = doc
                .chunks
                .iter()
                .flat_map(|c| c.page_numbers.iter().copied())
                .max();
            job.page_count = max_page.map(|p| p as i32);
        }
    }

    Ok(Json(job))
}
