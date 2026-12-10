use std::sync::Arc;

use thiserror::Error;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::chunker::Chunker;
use crate::db::models::ParseTask;
use crate::db::repository::JobStore;
use crate::indexer::HybridIndexer;

use super::worker_client::ParserRunner;

#[derive(Debug, Error)]
#[error("ingestion job queue is at capacity; retry later")]
pub struct QueueFullError;

#[derive(Clone)]
pub struct IngestionOrchestrator {
    tx: mpsc::Sender<ParseTask>,
    semaphore: Arc<Semaphore>,
    max_workers: usize,
    queue_capacity: usize,
}

impl IngestionOrchestrator {
    /// Creates a bounded queue and spawns the background dispatcher loop that
    /// enforces `max_workers` concurrency via a Semaphore, chaining Block 1
    /// (parsing) directly into Block 2 (structure-aware semantic chunking).
    pub fn start(
        queue_capacity: usize,
        max_workers: usize,
        store: Arc<dyn JobStore>,
        runner: Arc<dyn ParserRunner>,
        chunker: Chunker,
        indexer: HybridIndexer,
        shutdown: CancellationToken,
    ) -> (Self, tokio::task::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel(queue_capacity);
        let semaphore = Arc::new(Semaphore::new(max_workers));

        let handle = tokio::spawn(run_dispatcher(
            rx,
            Arc::clone(&semaphore),
            store,
            runner,
            chunker,
            indexer,
            shutdown,
        ));
        (
            Self {
                tx,
                semaphore,
                max_workers,
                queue_capacity,
            },
            handle,
        )
    }

    pub fn try_enqueue(&self, task: ParseTask) -> Result<(), QueueFullError> {
        self.tx.try_send(task).map_err(|_| QueueFullError)
    }

    pub fn active_workers(&self) -> usize {
        self.max_workers
            .saturating_sub(self.semaphore.available_permits())
    }

    pub fn max_workers(&self) -> usize {
        self.max_workers
    }

    pub fn queued_jobs(&self) -> usize {
        self.queue_capacity.saturating_sub(self.tx.capacity())
    }

    pub fn queue_capacity(&self) -> usize {
        self.queue_capacity
    }
}

async fn run_dispatcher(
    mut rx: mpsc::Receiver<ParseTask>,
    semaphore: Arc<Semaphore>,
    store: Arc<dyn JobStore>,
    runner: Arc<dyn ParserRunner>,
    chunker: Chunker,
    indexer: HybridIndexer,
    shutdown: CancellationToken,
) {
    let mut in_flight = JoinSet::new();

    loop {
        tokio::select! {
            _ = shutdown.cancelled() => {
                info!("orchestrator dispatcher received shutdown signal; draining in-flight jobs");
                break;
            }
            Some(res) = in_flight.join_next(), if !in_flight.is_empty() => {
                if let Err(err) = res {
                    error!(error = %err, "worker task panicked");
                }
            }
            maybe_task = rx.recv() => {
                let Some(task) = maybe_task else {
                    info!("orchestrator channel closed");
                    break;
                };

                let permit = match semaphore.clone().acquire_owned().await {
                    Ok(p) => p,
                    Err(_) => break,
                };

                let store = Arc::clone(&store);
                let runner = Arc::clone(&runner);
                let chunker = chunker.clone();
                let indexer = indexer.clone();

                in_flight.spawn(async move {
                    let _permit = permit;
                    execute_task(task, store, runner, chunker, indexer).await;
                });
            }
        }
    }

    while let Some(res) = in_flight.join_next().await {
        if let Err(err) = res {
            error!(error = %err, "worker task panicked during shutdown drain");
        }
    }
    info!("orchestrator dispatcher stopped");
}

async fn execute_task(
    task: ParseTask,
    store: Arc<dyn JobStore>,
    runner: Arc<dyn ParserRunner>,
    chunker: Chunker,
    indexer: HybridIndexer,
) {
    info!(job_id = %task.job_id, doc_id = %task.doc_id, filename = %task.source_filename, "starting parse job");

    if let Err(err) = store.mark_processing(task.job_id, task.doc_id).await {
        error!(job_id = %task.job_id, error = %err, "failed to mark job PROCESSING");
        return;
    }

    let ext = task
        .raw_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let parse_res = match ext.as_str() {
        "csv" => {
            crate::parser::parse_csv_to_file(
                &task.raw_path,
                &task.parsed_path,
                task.doc_id,
                &task.source_filename,
                &task.sha256,
            )
            .await
        }
        "txt" => {
            crate::parser::parse_txt_to_file(
                &task.raw_path,
                &task.parsed_path,
                task.doc_id,
                &task.source_filename,
                &task.sha256,
            )
            .await
        }
        _ => runner.run_parse(&task).await.map_err(anyhow::Error::from),
    };

    if let Err(err) = parse_res {
        let reason = err.to_string();
        warn!(job_id = %task.job_id, doc_id = %task.doc_id, reason = %reason, "parse job failed");
        if let Err(db_err) = store.mark_failed(task.job_id, task.doc_id, &reason).await {
            error!(job_id = %task.job_id, error = %db_err, "failed to mark job FAILED");
        }
        return;
    }

    let parsed_str = task.parsed_path.to_string_lossy().to_string();
    if let Err(err) = store.mark_parsed(task.job_id, task.doc_id, &parsed_str).await {
        error!(job_id = %task.job_id, error = %err, "failed to mark job PARSED");
        return;
    }
    info!(job_id = %task.job_id, doc_id = %task.doc_id, artifact = %parsed_str, "parse job completed; starting chunking");

    match chunker.chunk_file(&task.parsed_path, &task.chunks_path).await {
        Ok(chunked) => {
            let chunks_str = task.chunks_path.to_string_lossy().to_string();
            let chunk_count = i32::try_from(chunked.chunk_count).unwrap_or(i32::MAX);
            if let Err(err) = store
                .mark_chunked(task.job_id, task.doc_id, &chunks_str, chunk_count)
                .await
            {
                error!(job_id = %task.job_id, error = %err, "failed to mark job CHUNKED");
                return;
            }
            info!(
                job_id = %task.job_id,
                doc_id = %task.doc_id,
                chunk_count = chunk_count,
                artifact = %chunks_str,
                "chunking completed; starting hybrid indexing"
            );
        }
        Err(err) => {
            let reason = format!("chunking failed: {err}");
            warn!(job_id = %task.job_id, doc_id = %task.doc_id, reason = %reason, "chunking job failed");
            if let Err(db_err) = store.mark_failed(task.job_id, task.doc_id, &reason).await {
                error!(job_id = %task.job_id, error = %db_err, "failed to mark job FAILED");
            }
            return;
        }
    }

    match indexer.index_file(&task.chunks_path, &task.collection_id).await {
        Ok(indexed_points) => {
            if let Err(err) = store.mark_indexed(task.job_id, task.doc_id).await {
                error!(job_id = %task.job_id, error = %err, "failed to mark job INDEXED");
            } else {
                info!(
                    job_id = %task.job_id,
                    doc_id = %task.doc_id,
                    indexed_points = indexed_points,
                    "hybrid indexing completed"
                );
            }
        }
        Err(err) => {
            let reason = format!("indexing failed: {err}");
            warn!(job_id = %task.job_id, doc_id = %task.doc_id, reason = %reason, "indexing job failed");
            if let Err(db_err) = store.mark_failed(task.job_id, task.doc_id, &reason).await {
                error!(job_id = %task.job_id, error = %db_err, "failed to mark job FAILED");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::sync::Mutex;
    use uuid::Uuid;

    use crate::chunker::models::{ElementType, ParsedDocument, ParsedElement};
    use crate::chunker::ChunkConfig;
    use crate::db::models::DocumentStatus;
    use crate::db::repository::BoxFuture;
    use crate::worker_client::WorkerError;

    #[derive(Default)]
    struct MockStore {
        statuses: Mutex<HashMap<Uuid, (DocumentStatus, Option<String>)>>,
    }

    impl JobStore for MockStore {
        fn mark_processing(&self, job_id: Uuid, _doc_id: Uuid) -> BoxFuture<'_, Result<(), sqlx::Error>> {
            Box::pin(async move {
                self.statuses
                    .lock()
                    .await
                    .insert(job_id, (DocumentStatus::Processing, None));
                Ok(())
            })
        }

        fn mark_parsed(
            &self,
            job_id: Uuid,
            _doc_id: Uuid,
            parsed_path: &str,
        ) -> BoxFuture<'_, Result<(), sqlx::Error>> {
            let parsed_path = parsed_path.to_string();
            Box::pin(async move {
                self.statuses
                    .lock()
                    .await
                    .insert(job_id, (DocumentStatus::Parsed, Some(parsed_path)));
                Ok(())
            })
        }

        fn mark_chunked(
            &self,
            job_id: Uuid,
            _doc_id: Uuid,
            chunks_path: &str,
            _chunk_count: i32,
        ) -> BoxFuture<'_, Result<(), sqlx::Error>> {
            let chunks_path = chunks_path.to_string();
            Box::pin(async move {
                self.statuses
                    .lock()
                    .await
                    .insert(job_id, (DocumentStatus::Chunked, Some(chunks_path)));
                Ok(())
            })
        }

        fn mark_indexed(
            &self,
            job_id: Uuid,
            _doc_id: Uuid,
        ) -> BoxFuture<'_, Result<(), sqlx::Error>> {
            Box::pin(async move {
                self.statuses
                    .lock()
                    .await
                    .insert(job_id, (DocumentStatus::Indexed, None));
                Ok(())
            })
        }

        fn mark_failed(
            &self,
            job_id: Uuid,
            _doc_id: Uuid,
            error_reason: &str,
        ) -> BoxFuture<'_, Result<(), sqlx::Error>> {
            let error_reason = error_reason.to_string();
            Box::pin(async move {
                self.statuses
                    .lock()
                    .await
                    .insert(job_id, (DocumentStatus::Failed, Some(error_reason)));
                Ok(())
            })
        }
    }

    struct MockRunner {
        active: AtomicUsize,
        peak: AtomicUsize,
        fail_doc_id: Option<Uuid>,
    }

    impl ParserRunner for MockRunner {
        fn run_parse<'a>(&'a self, task: &'a ParseTask) -> BoxFuture<'a, Result<(), WorkerError>> {
            Box::pin(async move {
                let current = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(current, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                self.active.fetch_sub(1, Ordering::SeqCst);

                if self.fail_doc_id == Some(task.doc_id) {
                    return Err(WorkerError::NonZeroExit {
                        code: 1,
                        stderr: "corrupt pdf".to_string(),
                    });
                }

                let parsed = ParsedDocument {
                    doc_id: task.doc_id,
                    source_filename: task.source_filename.clone(),
                    sha256: task.sha256.clone(),
                    elements: vec![ParsedElement {
                        element_id: format!("{}:0", task.doc_id),
                        element_type: ElementType::Paragraph,
                        content: "Sample parsed paragraph.".to_string(),
                        page_number: 1,
                        section_path: vec!["Intro".to_string()],
                    }],
                };
                if let Some(parent) = task.parsed_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&task.parsed_path, serde_json::to_vec(&parsed).unwrap()).await?;
                Ok(())
            })
        }
    }

    use crate::indexer::{Embedder, HybridPoint, IndexerConfig, VectorStore};

    struct MockEmbedder;
    impl Embedder for MockEmbedder {
        fn embed_batch<'a>(
            &'a self,
            texts: &'a [String],
        ) -> BoxFuture<'a, anyhow::Result<Vec<Vec<f32>>>> {
            Box::pin(async move { Ok(texts.iter().map(|_| vec![0.1; 4]).collect()) })
        }
    }

    #[derive(Default)]
    struct MockVectorStore {
        upserted: Mutex<usize>,
    }

    impl VectorStore for MockVectorStore {
        fn ensure_collection(&self) -> BoxFuture<'_, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn delete_document_points(&self, _doc_id: Uuid) -> BoxFuture<'_, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn upsert_hybrid_points(
            &self,
            points: Vec<HybridPoint>,
        ) -> BoxFuture<'_, anyhow::Result<()>> {
            Box::pin(async move {
                *self.upserted.lock().await += points.len();
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn enforces_max_workers_chains_chunking_and_indexing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(MockStore::default());
        let fail_doc_id = Uuid::new_v4();
        let runner = Arc::new(MockRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            fail_doc_id: Some(fail_doc_id),
        });
        let chunker = Chunker::new(ChunkConfig::default()).expect("chunker");
        let vector_store = Arc::new(MockVectorStore::default());
        let indexer = HybridIndexer::new(
            IndexerConfig {
                dimension: 4,
                ..IndexerConfig::default()
            },
            Arc::new(MockEmbedder),
            vector_store.clone(),
        );
        let shutdown = CancellationToken::new();

        let (orch, handle) = IngestionOrchestrator::start(
            16,
            2,
            store.clone(),
            runner.clone(),
            chunker,
            indexer,
            shutdown.clone(),
        );

        let mut job_ids = Vec::new();
        for i in 0..5 {
            let doc_id = if i == 2 { fail_doc_id } else { Uuid::new_v4() };
            let job_id = Uuid::new_v4();
            job_ids.push((job_id, doc_id));
            orch.try_enqueue(ParseTask {
                job_id,
                doc_id,
                collection_id: "default".to_string(),
                source_filename: format!("doc-{i}.pdf"),
                sha256: format!("hash-{i}"),
                raw_path: dir.path().join(format!("raw-{i}.pdf")),
                parsed_path: dir.path().join("parsed").join(format!("{doc_id}.json")),
                chunks_path: dir.path().join("chunks").join(format!("{doc_id}.json")),
            })
            .expect("enqueue");
        }

        tokio::time::sleep(Duration::from_millis(250)).await;
        shutdown.cancel();
        handle.await.expect("dispatcher join");

        assert!(
            runner.peak.load(Ordering::SeqCst) <= 2,
            "peak concurrency exceeded MAX_WORKERS=2"
        );
        assert_eq!(*vector_store.upserted.lock().await, 4);

        let statuses = store.statuses.lock().await;
        for (job_id, doc_id) in job_ids {
            let (status, detail) = statuses.get(&job_id).expect("status recorded");
            if doc_id == fail_doc_id {
                assert_eq!(*status, DocumentStatus::Failed);
                assert!(detail.as_deref().unwrap_or("").contains("corrupt pdf"));
            } else {
                assert_eq!(*status, DocumentStatus::Indexed);
                let chunk_file = dir.path().join("chunks").join(format!("{doc_id}.json"));
                assert!(chunk_file.exists(), "chunks file should exist");
            }
        }
    }
}
