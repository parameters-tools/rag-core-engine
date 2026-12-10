use axum::Json;
use axum::extract::State;
use rag_core::db::CollectionSummary;
use serde::Serialize;

use super::AppState;
use super::error::ApiError;

#[derive(Serialize)]
pub struct CollectionsResponse {
    pub collections: Vec<CollectionSummary>,
}

pub async fn list_collections(
    State(state): State<AppState>,
) -> Result<Json<CollectionsResponse>, ApiError> {
    let collections = state.repo.list_collections().await?;
    Ok(Json(CollectionsResponse { collections }))
}
