pub mod collections;
pub mod dashboard;
pub mod documents;
pub mod error;
pub mod generate;
pub mod ingest;
pub mod jobs;
pub mod retrieve;

use std::sync::Arc;
use std::time::Instant;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rag_core::db::PgRepository;
use rag_core::{
    ChunkConfig, DocumentManager, Generator, IngestionOrchestrator, Retriever, StorageLayout,
};
use serde_json::json;
use tower_http::cors::CorsLayer;

#[derive(Clone)]
pub struct AppState {
    pub repo: PgRepository,
    pub orchestrator: IngestionOrchestrator,
    pub retriever: Retriever,
    pub generator: Generator,
    pub doc_manager: DocumentManager,
    pub storage: Arc<StorageLayout>,
    pub chunk_config: ChunkConfig,
    pub started_at: Instant,
}

pub fn build_router(state: AppState) -> Router {
    let ingest_route = Router::new()
        .route("/v1/ingest", post(ingest::ingest_document))
        // Allow large document uploads without buffering in RAM.
        .layer(DefaultBodyLimit::disable());

    Router::new()
        .route("/health", get(|| async { Json(json!({ "status": "ok" })) }))
        .merge(ingest_route)
        .route("/v1/jobs/{job_id}", get(jobs::get_job_status))
        .route("/v1/collections", get(collections::list_collections))
        .route("/v1/documents", get(documents::list_documents))
        .route("/v1/documents/{doc_id}", delete(documents::delete_document))
        .route(
            "/v1/documents/{doc_id}/chunks",
            get(documents::get_document_chunks),
        )
        .route("/v1/dashboard", get(dashboard::get_dashboard))
        .route("/v1/retrieve", post(retrieve::retrieve_chunks))
        .route("/v1/generate", post(generate::generate_answer))
        .layer(CorsLayer::permissive())
        .with_state(state)
}
