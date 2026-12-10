use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Result, bail};
use rag_core::chunker::{ChunkRecord, ChunkedDocument, ElementType};
use rag_core::db::repository::BoxFuture;
use rag_core::indexer::{
    Embedder, HybridIndexer, HybridPoint, IndexerConfig, SparseVectorizer, VectorStore,
    deterministic_point_id, embed_batch_with_retry,
};
use tokio::sync::Mutex;
use uuid::Uuid;

#[test]
fn deterministic_uuidv5_is_stable_and_sensitive_to_content_and_index() {
    let doc_id = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    let id1 = deterministic_point_id(doc_id, 0, "hello world");
    let id2 = deterministic_point_id(doc_id, 0, "hello world");
    let id_diff_idx = deterministic_point_id(doc_id, 1, "hello world");
    let id_diff_content = deterministic_point_id(doc_id, 0, "hello world!");

    assert_eq!(id1, id2);
    assert_eq!(id1.get_version_num(), 5);
    assert_ne!(id1, id_diff_idx);
    assert_ne!(id1, id_diff_content);
}

#[test]
fn sparse_vectorizer_filters_stopwords_and_computes_sublinear_tf() {
    let vec_gen = SparseVectorizer::default();
    let sv = vec_gen.vectorize("The rust engine and the rust parser! Rust.");

    // "the" and "and" are stopwords; "rust" appears 3 times, "engine" 1, "parser" 1.
    assert_eq!(sv.indices.len(), 3);
    assert!(sv.indices.windows(2).all(|w| w[0] < w[1]), "indices must be sorted");

    let expected_rust_weight = 1.0 + 3.0_f32.ln();
    assert!(
        sv.values
            .iter()
            .any(|&v| (v - expected_rust_weight).abs() < 1e-5),
        "expected sublinear tf weight {expected_rust_weight}, got {:?}",
        sv.values
    );

    // Deterministic across invocations
    let sv2 = vec_gen.vectorize("The rust engine and the rust parser! Rust.");
    assert_eq!(sv, sv2);
}

struct FlakyMockEmbedder {
    attempts: AtomicUsize,
    fail_first_n: usize,
    batch_sizes: Mutex<Vec<usize>>,
}

impl Embedder for FlakyMockEmbedder {
    fn embed_batch<'a>(&'a self, texts: &'a [String]) -> BoxFuture<'a, Result<Vec<Vec<f32>>>> {
        Box::pin(async move {
            let attempt = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt <= self.fail_first_n {
                bail!("transient 503");
            }
            self.batch_sizes.lock().await.push(texts.len());
            Ok(texts.iter().map(|_| vec![0.25_f32; 8]).collect())
        })
    }
}

#[derive(Default)]
struct RecordingVectorStore {
    events: Mutex<Vec<String>>,
    points: Mutex<Vec<HybridPoint>>,
}

impl VectorStore for RecordingVectorStore {
    fn ensure_collection(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            self.events.lock().await.push("ensure".to_string());
            Ok(())
        })
    }

    fn delete_document_points(&self, doc_id: Uuid) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            self.events.lock().await.push(format!("delete:{doc_id}"));
            Ok(())
        })
    }

    fn upsert_hybrid_points(&self, points: Vec<HybridPoint>) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let count = points.len();
            self.points.lock().await.extend(points);
            self.events.lock().await.push(format!("upsert:{count}"));
            Ok(())
        })
    }
}

#[tokio::test]
async fn embed_batch_retries_transient_failures() {
    let embedder = FlakyMockEmbedder {
        attempts: AtomicUsize::new(0),
        fail_first_n: 2,
        batch_sizes: Mutex::new(Vec::new()),
    };
    let inputs = vec!["chunk a".to_string(), "chunk b".to_string()];
    let res = embed_batch_with_retry(&embedder, &inputs, 3)
        .await
        .expect("should succeed on 3rd attempt");

    assert_eq!(res.len(), 2);
    assert_eq!(embedder.attempts.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn indexer_batches_embeds_deletes_stale_and_upserts_hybrid_points() {
    let doc_id = Uuid::new_v4();
    let chunks: Vec<ChunkRecord> = (0..5)
        .map(|i| ChunkRecord {
            chunk_id: Uuid::new_v4(),
            doc_id,
            chunk_index: i,
            content: format!("Document: spec.pdf | Section: S{i}\n\nChunk content {i}"),
            token_count: 12,
            page_numbers: vec![1],
            section_path: vec![format!("S{i}")],
            element_types: vec![ElementType::Paragraph],
        })
        .collect();

    let doc = ChunkedDocument {
        doc_id,
        source_filename: "spec.pdf".to_string(),
        chunk_count: chunks.len(),
        chunks,
    };

    let embedder = Arc::new(FlakyMockEmbedder {
        attempts: AtomicUsize::new(0),
        fail_first_n: 0,
        batch_sizes: Mutex::new(Vec::new()),
    });
    let store = Arc::new(RecordingVectorStore::default());

    let indexer = HybridIndexer::new(
        IndexerConfig {
            dimension: 8,
            batch_size: 2,
            ..IndexerConfig::default()
        },
        embedder.clone(),
        store.clone(),
    );

    let indexed_count = indexer
        .index_document(&doc, "default")
        .await
        .expect("index_document");
    assert_eq!(indexed_count, 5);

    // 5 chunks with batch_size=2 -> [2, 2, 1]
    assert_eq!(&*embedder.batch_sizes.lock().await, &[2, 2, 1]);

    // Delete-before-upsert ordering
    let events = store.events.lock().await.clone();
    assert_eq!(events, vec![format!("delete:{doc_id}"), "upsert:5".to_string()]);

    let points = store.points.lock().await;
    assert_eq!(points.len(), 5);
    assert_eq!(points[0].dense.len(), 8);
    assert!(!points[0].sparse.indices.is_empty());
}
