use std::fmt;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT", rename_all = "SCREAMING_SNAKE_CASE")]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DocumentStatus {
    Pending,
    Processing,
    Parsed,
    Chunked,
    Indexed,
    Failed,
}

impl DocumentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Processing => "PROCESSING",
            Self::Parsed => "PARSED",
            Self::Chunked => "CHUNKED",
            Self::Indexed => "INDEXED",
            Self::Failed => "FAILED",
        }
    }
}

impl fmt::Display for DocumentStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone)]
pub enum IngestDecision {
    AlreadyCompleted {
        doc_id: Uuid,
        job_id: Option<Uuid>,
        status: DocumentStatus,
        artifact_path: String,
    },
    AlreadyInProgress {
        doc_id: Uuid,
        job_id: Uuid,
        status: DocumentStatus,
    },
    Enqueued {
        doc_id: Uuid,
        job_id: Uuid,
        raw_path: String,
        is_new_file: bool,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct JobStatusView {
    pub job_id: Uuid,
    pub doc_id: Uuid,
    pub sha256: String,
    pub status: DocumentStatus,
    pub artifact_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunk_count: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_count: Option<i32>,
    pub error_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ParseTask {
    pub job_id: Uuid,
    pub doc_id: Uuid,
    pub collection_id: String,
    pub source_filename: String,
    pub sha256: String,
    pub raw_path: PathBuf,
    pub parsed_path: PathBuf,
    pub chunks_path: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct CollectionSummary {
    pub collection_id: String,
    pub total_docs: i64,
    pub indexed_docs: i64,
    pub processing_docs: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentsSummary {
    pub total: i64,
    pub indexed: i64,
    pub processing: i64,
    pub failed: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentListItem {
    pub doc_id: Uuid,
    pub collection_id: String,
    pub source_filename: String,
    pub status: DocumentStatus,
    pub chunk_count: Option<i32>,
    pub file_size_bytes: i64,
    pub created_at: DateTime<Utc>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusCounts {
    pub total_documents: i64,
    pub pending: i64,
    pub processing: i64,
    pub parsed: i64,
    pub chunked: i64,
    pub indexed: i64,
    pub failed: i64,
    pub total_chunks: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecentJobItem {
    pub job_id: Uuid,
    pub doc_id: Uuid,
    pub source_filename: String,
    pub sha256: String,
    pub status: DocumentStatus,
    pub chunk_count: Option<i32>,
    pub error_reason: Option<String>,
    pub duration_ms: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
