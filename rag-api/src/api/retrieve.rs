use axum::Json;
use axum::extract::State;
use rag_core::retriever::{RetrieveRequest, RetrieveResponse};

use super::AppState;
use super::error::ApiError;

pub async fn retrieve_chunks(
    State(state): State<AppState>,
    Json(req): Json<RetrieveRequest>,
) -> Result<Json<RetrieveResponse>, ApiError> {
    if req.query.trim().is_empty() {
        return Err(ApiError::BadRequest("query must not be empty".into()));
    }

    let resp = state
        .retriever
        .search(req)
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("retrieval failed: {e}")))?;

    Ok(Json(resp))
}
