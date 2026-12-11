use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::models::{
    CollectionSummary, DocumentListItem, DocumentStatus, DocumentsSummary, IngestDecision,
    JobStatusView, ParseTask, RecentJobItem, StatusCounts,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Persistence abstraction used by the API and orchestrator so core logic
/// remains decoupled from PostgreSQL during unit testing.
pub trait JobStore: Send + Sync + 'static {
    fn mark_processing(&self, job_id: Uuid, doc_id: Uuid) -> BoxFuture<'_, Result<(), sqlx::Error>>;
    fn mark_parsed(
        &self,
        job_id: Uuid,
        doc_id: Uuid,
        parsed_path: &str,
    ) -> BoxFuture<'_, Result<(), sqlx::Error>>;
    fn mark_chunked(
        &self,
        job_id: Uuid,
        doc_id: Uuid,
        chunks_path: &str,
        chunk_count: i32,
    ) -> BoxFuture<'_, Result<(), sqlx::Error>>;
    fn mark_indexed(&self, job_id: Uuid, doc_id: Uuid) -> BoxFuture<'_, Result<(), sqlx::Error>>;
    fn mark_failed(
        &self,
        job_id: Uuid,
        doc_id: Uuid,
        error_reason: &str,
    ) -> BoxFuture<'_, Result<(), sqlx::Error>>;
}

#[derive(Clone)]
pub struct PgRepository {
    pool: PgPool,
}

impl PgRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn run_migrations(&self) -> Result<(), sqlx::migrate::MigrateError> {
        sqlx::migrate!("../migrations").run(&self.pool).await
    }

    /// Atomically checks for an existing document by `(sha256, collection_id)`
    /// and either returns the existing state or creates a new PENDING document + job.
    pub async fn find_or_create_document_and_job(
        &self,
        candidate_doc_id: Uuid,
        candidate_job_id: Uuid,
        collection_id: &str,
        sha256: &str,
        source_filename: &str,
        candidate_raw_path: &str,
        file_size_bytes: i64,
    ) -> Result<IngestDecision, sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let inserted = sqlx::query(
            r#"
            INSERT INTO documents (doc_id, collection_id, sha256, source_filename, raw_path, file_size_bytes, status)
            VALUES ($1, $2, $3, $4, $5, $6, 'PENDING')
            ON CONFLICT (sha256, collection_id) DO NOTHING
            "#,
        )
        .bind(candidate_doc_id)
        .bind(collection_id)
        .bind(sha256)
        .bind(source_filename)
        .bind(candidate_raw_path)
        .bind(file_size_bytes)
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() == 1 {
            sqlx::query(
                r#"
                INSERT INTO jobs (job_id, doc_id, status)
                VALUES ($1, $2, 'PENDING')
                "#,
            )
            .bind(candidate_job_id)
            .bind(candidate_doc_id)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            return Ok(IngestDecision::Enqueued {
                doc_id: candidate_doc_id,
                job_id: candidate_job_id,
                raw_path: candidate_raw_path.to_string(),
                is_new_file: true,
            });
        }

        let existing = sqlx::query(
            r#"
            SELECT doc_id, raw_path, parsed_path, chunks_path, status
            FROM documents
            WHERE sha256 = $1 AND collection_id = $2
            FOR UPDATE
            "#,
        )
        .bind(sha256)
        .bind(collection_id)
        .fetch_one(&mut *tx)
        .await?;

        let existing_doc_id: Uuid = existing.try_get("doc_id")?;
        let existing_raw_path: String = existing.try_get("raw_path")?;
        let existing_parsed_path: Option<String> = existing.try_get("parsed_path")?;
        let existing_chunks_path: Option<String> = existing.try_get("chunks_path")?;
        let status: DocumentStatus = existing.try_get("status")?;

        let latest_job = sqlx::query(
            r#"
            SELECT job_id
            FROM jobs
            WHERE doc_id = $1
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(existing_doc_id)
        .fetch_optional(&mut *tx)
        .await?;

        let latest_job_id: Option<Uuid> = latest_job.and_then(|r| r.try_get("job_id").ok());

        match status {
            DocumentStatus::Indexed => {
                tx.commit().await?;
                Ok(IngestDecision::AlreadyCompleted {
                    doc_id: existing_doc_id,
                    job_id: latest_job_id,
                    status: DocumentStatus::Indexed,
                    artifact_path: existing_chunks_path
                        .or(existing_parsed_path)
                        .unwrap_or_default(),
                })
            }
            DocumentStatus::Chunked
            | DocumentStatus::Parsed
            | DocumentStatus::Pending
            | DocumentStatus::Processing => {
                let active_job_id = match latest_job_id {
                    Some(id) => id,
                    None => {
                        sqlx::query(
                            r#"
                            INSERT INTO jobs (job_id, doc_id, status)
                            VALUES ($1, $2, $3)
                            "#,
                        )
                        .bind(candidate_job_id)
                        .bind(existing_doc_id)
                        .bind(status)
                        .execute(&mut *tx)
                        .await?;
                        candidate_job_id
                    }
                };
                tx.commit().await?;
                Ok(IngestDecision::AlreadyInProgress {
                    doc_id: existing_doc_id,
                    job_id: active_job_id,
                    status,
                })
            }
            DocumentStatus::Failed => {
                sqlx::query(
                    r#"
                    UPDATE documents
                    SET status = 'PENDING', error_reason = NULL, updated_at = NOW()
                    WHERE doc_id = $1
                    "#,
                )
                .bind(existing_doc_id)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT INTO jobs (job_id, doc_id, status)
                    VALUES ($1, $2, 'PENDING')
                    "#,
                )
                .bind(candidate_job_id)
                .bind(existing_doc_id)
                .execute(&mut *tx)
                .await?;

                tx.commit().await?;
                Ok(IngestDecision::Enqueued {
                    doc_id: existing_doc_id,
                    job_id: candidate_job_id,
                    raw_path: existing_raw_path,
                    is_new_file: false,
                })
            }
        }
    }

    pub async fn get_job(&self, job_id: Uuid) -> Result<Option<JobStatusView>, sqlx::Error> {
        let row = sqlx::query(
            r#"
            SELECT
                j.job_id,
                j.doc_id,
                d.sha256,
                j.status,
                d.parsed_path,
                d.chunks_path,
                d.chunk_count,
                COALESCE(j.error_reason, d.error_reason) AS error_reason,
                j.created_at,
                j.updated_at
            FROM jobs j
            JOIN documents d ON d.doc_id = j.doc_id
            WHERE j.job_id = $1
            "#,
        )
        .bind(job_id)
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let status: DocumentStatus = row.try_get("status")?;
        let parsed_path: Option<String> = row.try_get("parsed_path")?;
        let chunks_path: Option<String> = row.try_get("chunks_path")?;
        let chunk_count: Option<i32> = row.try_get("chunk_count")?;

        let artifact_path = match status {
            DocumentStatus::Indexed | DocumentStatus::Chunked => chunks_path.or(parsed_path),
            DocumentStatus::Parsed => parsed_path,
            _ => None,
        };

        let created_at: DateTime<Utc> = row.try_get("created_at")?;
        let updated_at: DateTime<Utc> = row.try_get("updated_at")?;

        Ok(Some(JobStatusView {
            job_id: row.try_get("job_id")?,
            doc_id: row.try_get("doc_id")?,
            sha256: row.try_get("sha256")?,
            status,
            artifact_path,
            chunk_count,
            page_count: None,
            error_reason: row.try_get("error_reason")?,
            created_at,
            updated_at,
        }))
    }

    pub async fn find_doc_id_by_sha256(
        &self,
        sha256: &str,
        collection_id: &str,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let row = sqlx::query(
            r#"
            SELECT doc_id
            FROM documents
            WHERE sha256 = $1 AND collection_id = $2
            "#,
        )
        .bind(sha256)
        .bind(collection_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.and_then(|r| r.try_get("doc_id").ok()))
    }

    pub async fn get_dashboard_metrics(
        &self,
        recent_limit: i64,
    ) -> Result<(StatusCounts, Vec<RecentJobItem>), sqlx::Error> {
        let counts_row = sqlx::query(
            r#"
            SELECT
                COUNT(*)::BIGINT AS total_documents,
                COUNT(*) FILTER (WHERE status = 'PENDING')::BIGINT AS pending,
                COUNT(*) FILTER (WHERE status = 'PROCESSING')::BIGINT AS processing,
                COUNT(*) FILTER (WHERE status = 'PARSED')::BIGINT AS parsed,
                COUNT(*) FILTER (WHERE status = 'CHUNKED')::BIGINT AS chunked,
                COUNT(*) FILTER (WHERE status = 'INDEXED')::BIGINT AS indexed,
                COUNT(*) FILTER (WHERE status = 'FAILED')::BIGINT AS failed,
                COALESCE(SUM(chunk_count), 0)::BIGINT AS total_chunks
            FROM documents
            "#,
        )
        .fetch_one(&self.pool)
        .await?;

        let counts = StatusCounts {
            total_documents: counts_row.try_get("total_documents")?,
            pending: counts_row.try_get("pending")?,
            processing: counts_row.try_get("processing")?,
            parsed: counts_row.try_get("parsed")?,
            chunked: counts_row.try_get("chunked")?,
            indexed: counts_row.try_get("indexed")?,
            failed: counts_row.try_get("failed")?,
            total_chunks: counts_row.try_get("total_chunks")?,
        };

        let job_rows = sqlx::query(
            r#"
            SELECT
                j.job_id,
                j.doc_id,
                d.source_filename,
                d.sha256,
                j.status,
                d.chunk_count,
                COALESCE(j.error_reason, d.error_reason) AS error_reason,
                (EXTRACT(EPOCH FROM (j.updated_at - j.created_at)) * 1000)::BIGINT AS duration_ms,
                j.created_at,
                j.updated_at
            FROM jobs j
            JOIN documents d ON d.doc_id = j.doc_id
            ORDER BY j.created_at DESC
            LIMIT $1
            "#,
        )
        .bind(recent_limit)
        .fetch_all(&self.pool)
        .await?;

        let mut recent_jobs = Vec::with_capacity(job_rows.len());
        for row in job_rows {
            recent_jobs.push(RecentJobItem {
                job_id: row.try_get("job_id")?,
                doc_id: row.try_get("doc_id")?,
                source_filename: row.try_get("source_filename")?,
                sha256: row.try_get("sha256")?,
                status: row.try_get("status")?,
                chunk_count: row.try_get("chunk_count")?,
                error_reason: row.try_get("error_reason")?,
                duration_ms: row.try_get("duration_ms")?,
                created_at: row.try_get("created_at")?,
                updated_at: row.try_get("updated_at")?,
            });
        }

        Ok((counts, recent_jobs))
    }

    pub async fn list_collections(&self) -> Result<Vec<CollectionSummary>, sqlx::Error> {
        let rows = sqlx::query(
            r#"
            SELECT
                collection_id,
                COUNT(*)::BIGINT AS total_docs,
                COUNT(*) FILTER (WHERE status = 'INDEXED')::BIGINT AS indexed_docs,
                COUNT(*) FILTER (WHERE status IN ('PENDING', 'PROCESSING', 'PARSED', 'CHUNKED'))::BIGINT AS processing_docs
            FROM documents
            GROUP BY collection_id
            ORDER BY collection_id ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(CollectionSummary {
                collection_id: row.try_get("collection_id")?,
                total_docs: row.try_get("total_docs")?,
                indexed_docs: row.try_get("indexed_docs")?,
                processing_docs: row.try_get("processing_docs")?,
            });
        }
        Ok(out)
    }

    pub async fn list_documents(
        &self,
        collection_id: Option<&str>,
        status: Option<&str>,
    ) -> Result<(DocumentsSummary, Vec<DocumentListItem>), sqlx::Error> {
        let summary_row = sqlx::query(
            r#"
            SELECT
                COUNT(*)::BIGINT AS total,
                COUNT(*) FILTER (WHERE status = 'INDEXED')::BIGINT AS indexed,
                COUNT(*) FILTER (WHERE status IN ('PENDING', 'PROCESSING', 'PARSED', 'CHUNKED'))::BIGINT AS processing,
                COUNT(*) FILTER (WHERE status = 'FAILED')::BIGINT AS failed
            FROM documents
            WHERE ($1::TEXT IS NULL OR collection_id = $1)
            "#,
        )
        .bind(collection_id)
        .fetch_one(&self.pool)
        .await?;

        let summary = DocumentsSummary {
            total: summary_row.try_get("total")?,
            indexed: summary_row.try_get("indexed")?,
            processing: summary_row.try_get("processing")?,
            failed: summary_row.try_get("failed")?,
        };

        let doc_rows = sqlx::query(
            r#"
            SELECT
                doc_id,
                collection_id,
                source_filename,
                status,
                chunk_count,
                file_size_bytes,
                created_at,
                error_reason
            FROM documents
            WHERE ($1::TEXT IS NULL OR collection_id = $1)
              AND ($2::TEXT IS NULL OR status = $2)
            ORDER BY created_at DESC
            "#,
        )
        .bind(collection_id)
        .bind(status)
        .fetch_all(&self.pool)
        .await?;

        let mut documents = Vec::with_capacity(doc_rows.len());
        for row in doc_rows {
            documents.push(DocumentListItem {
                doc_id: row.try_get("doc_id")?,
                collection_id: row.try_get("collection_id")?,
                source_filename: row.try_get("source_filename")?,
                status: row.try_get("status")?,
                chunk_count: row.try_get("chunk_count")?,
                file_size_bytes: row.try_get("file_size_bytes")?,
                created_at: row.try_get("created_at")?,
                error_message: row.try_get("error_reason")?,
            });
        }

        Ok((summary, documents))
    }

    pub async fn delete_document_records(
        &self,
        doc_id: Uuid,
    ) -> Result<Option<String>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let row = sqlx::query(
            r#"
            SELECT raw_path
            FROM documents
            WHERE doc_id = $1
            FOR UPDATE
            "#,
        )
        .bind(doc_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(row) = row else {
            tx.rollback().await?;
            return Ok(None);
        };

        let raw_path: String = row.try_get("raw_path")?;

        sqlx::query("DELETE FROM jobs WHERE doc_id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await?;

        sqlx::query("DELETE FROM documents WHERE doc_id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(Some(raw_path))
    }

    /// Recovers jobs left in PENDING, PROCESSING, or PARSED (not yet CHUNKED) state.
    pub async fn list_recoverable_tasks(
        &self,
        parsed_dir: &Path,
        chunks_dir: &Path,
    ) -> Result<Vec<ParseTask>, sqlx::Error> {
        let rows = sqlx::query(
            r#"
            SELECT DISTINCT ON (d.doc_id)
                j.job_id,
                d.doc_id,
                d.collection_id,
                d.source_filename,
                d.sha256,
                d.raw_path
            FROM jobs j
            JOIN documents d ON d.doc_id = j.doc_id
            WHERE d.status IN ('PENDING', 'PROCESSING', 'PARSED', 'CHUNKED')
              AND j.status IN ('PENDING', 'PROCESSING', 'PARSED', 'CHUNKED')
            ORDER BY d.doc_id, j.created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await?;

        let mut tasks = Vec::with_capacity(rows.len());
        for row in rows {
            let doc_id: Uuid = row.try_get("doc_id")?;
            let raw_path: String = row.try_get("raw_path")?;
            tasks.push(ParseTask {
                job_id: row.try_get("job_id")?,
                doc_id,
                collection_id: row.try_get("collection_id")?,
                source_filename: row.try_get("source_filename")?,
                sha256: row.try_get("sha256")?,
                raw_path: raw_path.into(),
                parsed_path: parsed_dir.join(format!("{doc_id}.json")),
                chunks_path: chunks_dir.join(format!("{doc_id}.json")),
            });
        }
        Ok(tasks)
    }

    async fn update_status_pair(
        &self,
        job_id: Uuid,
        doc_id: Uuid,
        status: DocumentStatus,
        parsed_path: Option<&str>,
        chunks_path: Option<&str>,
        chunk_count: Option<i32>,
        error_reason: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        sqlx::query(
            r#"
            UPDATE jobs
            SET status = $2, error_reason = $3, updated_at = NOW()
            WHERE job_id = $1
            "#,
        )
        .bind(job_id)
        .bind(status)
        .bind(error_reason)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            UPDATE documents
            SET status = $2,
                parsed_path = COALESCE($3, parsed_path),
                chunks_path = COALESCE($4, chunks_path),
                chunk_count = COALESCE($5, chunk_count),
                error_reason = $6,
                indexed_at = CASE WHEN $2 = 'INDEXED' THEN NOW() ELSE indexed_at END,
                updated_at = NOW()
            WHERE doc_id = $1
            "#,
        )
        .bind(doc_id)
        .bind(status)
        .bind(parsed_path)
        .bind(chunks_path)
        .bind(chunk_count)
        .bind(error_reason)
        .execute(&mut *tx)
        .await?;

        tx.commit().await
    }
}

impl JobStore for PgRepository {
    fn mark_processing(&self, job_id: Uuid, doc_id: Uuid) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        Box::pin(async move {
            self.update_status_pair(
                job_id,
                doc_id,
                DocumentStatus::Processing,
                None,
                None,
                None,
                None,
            )
            .await
        })
    }

    fn mark_parsed(
        &self,
        job_id: Uuid,
        doc_id: Uuid,
        parsed_path: &str,
    ) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        let parsed_path = parsed_path.to_string();
        Box::pin(async move {
            self.update_status_pair(
                job_id,
                doc_id,
                DocumentStatus::Parsed,
                Some(&parsed_path),
                None,
                None,
                None,
            )
            .await
        })
    }

    fn mark_chunked(
        &self,
        job_id: Uuid,
        doc_id: Uuid,
        chunks_path: &str,
        chunk_count: i32,
    ) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        let chunks_path = chunks_path.to_string();
        Box::pin(async move {
            self.update_status_pair(
                job_id,
                doc_id,
                DocumentStatus::Chunked,
                None,
                Some(&chunks_path),
                Some(chunk_count),
                None,
            )
            .await
        })
    }

    fn mark_indexed(&self, job_id: Uuid, doc_id: Uuid) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        Box::pin(async move {
            self.update_status_pair(
                job_id,
                doc_id,
                DocumentStatus::Indexed,
                None,
                None,
                None,
                None,
            )
            .await
        })
    }

    fn mark_failed(
        &self,
        job_id: Uuid,
        doc_id: Uuid,
        error_reason: &str,
    ) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        let error_reason = error_reason.to_string();
        Box::pin(async move {
            self.update_status_pair(
                job_id,
                doc_id,
                DocumentStatus::Failed,
                None,
                None,
                None,
                Some(&error_reason),
            )
            .await
        })
    }
}
