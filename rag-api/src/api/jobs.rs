use axum::Json;
use axum::extract::{Path, State};
use uuid::Uuid;

use rag_core::db::JobStatusView;

use super::AppState;
use super::error::ApiError;

pub async fn get_job_status(
    State(state): State<AppState>,
    Path(job_id): Path<Uuid>,
) -> Result<Json<JobStatusView>, ApiError> {
    let job = state
        .repo
        .get_job(job_id)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("job {job_id} not found")))?;

    Ok(Json(job))
}
