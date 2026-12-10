use axum::Json;
use axum::extract::{Path, Query, State};
use rag_core::chunker::ChunkedDocument;
use rag_core::db::{DocumentListItem, DocumentsSummary};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;

#[derive(Deserialize)]
pub struct ListDocumentsQuery {
    pub collection_id: Option<String>,
    pub status: Option<String>,
}

#[derive(Serialize)]
pub struct ListDocumentsResponse {
    pub summary: DocumentsSummary,
    pub documents: Vec<DocumentListItem>,
}

#[derive(Serialize)]
pub struct DeleteDocumentResponse {
    pub deleted: bool,
    pub doc_id: Uuid,
}

pub async fn list_documents(
    State(state): State<AppState>,
    Query(query): Query<ListDocumentsQuery>,
) -> Result<Json<ListDocumentsResponse>, ApiError> {
    let collection_id = query
        .collection_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let status = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);

    let (summary, documents) = state
        .repo
        .list_documents(collection_id, status.as_deref())
        .await?;

    Ok(Json(ListDocumentsResponse { summary, documents }))
}

pub async fn delete_document(
    State(state): State<AppState>,
    Path(doc_id): Path<Uuid>,
) -> Result<Json<DeleteDocumentResponse>, ApiError> {
    let deleted = state
        .doc_manager
        .delete_document(doc_id)
        .await
        .map_err(|e| ApiError::Storage(std::io::Error::other(e.to_string())))?;

    if !deleted {
        return Err(ApiError::NotFound(format!("document {doc_id} not found")));
    }

    Ok(Json(DeleteDocumentResponse {
        deleted: true,
        doc_id,
    }))
}

pub async fn get_document_chunks(
    State(state): State<AppState>,
    Path(doc_id): Path<Uuid>,
) -> Result<Json<ChunkedDocument>, ApiError> {
    let chunks_path = state.storage.chunks_path(doc_id);
    if !tokio::fs::try_exists(&chunks_path).await.unwrap_or(false) {
        return Err(ApiError::NotFound(format!(
            "chunks artifact for document {doc_id} not found"
        )));
    }

    let raw = tokio::fs::read_to_string(&chunks_path).await?;
    let parsed: ChunkedDocument = serde_json::from_str(&raw).map_err(|e| {
        ApiError::Storage(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid chunks JSON: {e}"),
        ))
    })?;

    Ok(Json(parsed))
}
