use std::path::PathBuf;

use axum::Json;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use uuid::Uuid;

use rag_core::db::{DocumentStatus, IngestDecision, JobStore, ParseTask};
use rag_core::storage::{StreamingFileWriter, promote_temp_file, remove_if_exists};

use super::AppState;
use super::error::ApiError;

const SUPPORTED_EXTENSIONS: &[&str] = &[
    "pdf", "docx", "doc", "html", "htm", "md", "txt", "csv", "pptx", "xlsx", "rtf", "odt",
    "epub", "asciidoc", "latex",
];

#[derive(Serialize)]
pub struct IngestResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<Uuid>,
    pub doc_id: Uuid,
    pub collection_id: String,
    pub sha256: String,
    pub status: DocumentStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_path: Option<String>,
}

pub async fn ingest_document(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Response, ApiError> {
    let upload_id = Uuid::new_v4();
    let temp_path = state.storage.temp_raw_path(upload_id);

    let mut source_filename = None;
    let mut streamed = None;
    let mut collection_id: Option<String> = None;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::BadRequest(format!("invalid multipart payload: {e}")))?
    {
        match field.name() {
            Some("collection_id") => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| ApiError::BadRequest(format!("invalid collection_id: {e}")))?;
                let trimmed = text.trim().to_string();
                if !trimmed.is_empty() {
                    collection_id = Some(trimmed);
                }
            }
            Some("file") if streamed.is_none() => {
                let filename = field
                    .file_name()
                    .map(sanitize_filename)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "upload.bin".to_string());

                let ext = std::path::Path::new(&filename)
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
                    return Err(ApiError::BadRequest(format!(
                        "unsupported file extension '.{ext}'; supported: {}",
                        SUPPORTED_EXTENSIONS.join(", ")
                    )));
                }

                let mut writer = StreamingFileWriter::create(temp_path.clone()).await?;
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|e| ApiError::BadRequest(format!("failed reading upload stream: {e}")))?
                {
                    if let Err(err) = writer.write_chunk(&chunk).await {
                        drop(writer);
                        remove_if_exists(&temp_path).await;
                        return Err(ApiError::Storage(err));
                    }
                }

                let finished = match writer.finish().await {
                    Ok(s) => s,
                    Err(err) => {
                        remove_if_exists(&temp_path).await;
                        return Err(ApiError::Storage(err));
                    }
                };

                source_filename = Some(filename);
                streamed = Some(finished);
            }
            _ => {}
        }
    }

    let source_filename = match source_filename {
        Some(name) => name,
        None => {
            remove_if_exists(&temp_path).await;
            return Err(ApiError::BadRequest(
                "missing 'file' field in multipart/form-data".into(),
            ));
        }
    };
    let streamed = streamed.expect("streamed set alongside source_filename");
    let collection_id = collection_id.unwrap_or_else(|| "default".to_string());

    if streamed.size_bytes == 0 {
        remove_if_exists(&streamed.temp_path).await;
        return Err(ApiError::BadRequest("uploaded file is empty".into()));
    }

    let candidate_doc_id = Uuid::new_v4();
    let candidate_job_id = Uuid::new_v4();
    let candidate_raw_path = state.storage.final_raw_path(candidate_doc_id, &source_filename);
    let candidate_raw_str = candidate_raw_path.to_string_lossy().to_string();

    let sha256 = streamed.sha256.clone();
    let file_size_bytes = i64::try_from(streamed.size_bytes).unwrap_or(i64::MAX);

    let decision = match state
        .repo
        .find_or_create_document_and_job(
            candidate_doc_id,
            candidate_job_id,
            &collection_id,
            &sha256,
            &source_filename,
            &candidate_raw_str,
            file_size_bytes,
        )
        .await
    {
        Ok(d) => d,
        Err(err) => {
            remove_if_exists(&streamed.temp_path).await;
            return Err(ApiError::Database(err));
        }
    };

    match decision {
        IngestDecision::AlreadyCompleted {
            doc_id,
            job_id,
            status,
            artifact_path,
        } => {
            remove_if_exists(&streamed.temp_path).await;
            Ok((
                StatusCode::OK,
                Json(IngestResponse {
                    job_id,
                    doc_id,
                    collection_id,
                    sha256,
                    status,
                    artifact_path: Some(artifact_path),
                }),
            )
                .into_response())
        }
        IngestDecision::AlreadyInProgress {
            doc_id,
            job_id,
            status,
        } => {
            remove_if_exists(&streamed.temp_path).await;
            Ok((
                StatusCode::ACCEPTED,
                Json(IngestResponse {
                    job_id: Some(job_id),
                    doc_id,
                    collection_id,
                    sha256,
                    status,
                    artifact_path: None,
                }),
            )
                .into_response())
        }
        IngestDecision::Enqueued {
            doc_id,
            job_id,
            raw_path,
            is_new_file,
        } => {
            let final_raw_path = PathBuf::from(&raw_path);
            if is_new_file {
                if let Err(err) = promote_temp_file(&streamed.temp_path, &final_raw_path).await {
                    remove_if_exists(&streamed.temp_path).await;
                    let _ = state
                        .repo
                        .mark_failed(job_id, doc_id, &format!("failed to persist raw file: {err}"))
                        .await;
                    return Err(ApiError::Storage(err));
                }
            } else {
                remove_if_exists(&streamed.temp_path).await;
            }

            let task = ParseTask {
                job_id,
                doc_id,
                collection_id: collection_id.clone(),
                source_filename,
                sha256: sha256.clone(),
                raw_path: final_raw_path,
                parsed_path: state.storage.parsed_path(doc_id),
                chunks_path: state.storage.chunks_path(doc_id),
            };

            if let Err(err) = state.orchestrator.try_enqueue(task) {
                let _ = state
                    .repo
                    .mark_failed(job_id, doc_id, &err.to_string())
                    .await;
                return Err(ApiError::ServiceUnavailable(err.to_string()));
            }

            Ok((
                StatusCode::ACCEPTED,
                Json(IngestResponse {
                    job_id: Some(job_id),
                    doc_id,
                    collection_id,
                    sha256,
                    status: DocumentStatus::Pending,
                    artifact_path: None,
                }),
            )
                .into_response())
        }
    }
}

fn sanitize_filename(name: &str) -> String {
    std::path::Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}
