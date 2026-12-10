use std::sync::Arc;

use anyhow::{Result, bail};
use rag_core::db::repository::BoxFuture;
use rag_core::indexer::{Embedder, SparseVector};
use rag_core::retriever::{
    HybridSearcher, Reranker, RerankerProvider, RetrieveFilters, RetrieveRequest, RetrievedChunk,
    Retriever, RetrieverConfig, build_qdrant_filter, reciprocal_rank_fusion,
};
use uuid::Uuid;

fn hit(chunk_id: Uuid, doc_id: Uuid, content: &str) -> RetrievedChunk {
    RetrievedChunk {
        chunk_id,
        doc_id,
        source_filename: "spec.pdf".to_string(),
        section_path: vec!["Sec".to_string()],
        page_numbers: vec![1],
        rrf_score: 0.0,
        rerank_score: None,
        content: content.to_string(),
    }
}

#[test]
fn reciprocal_rank_fusion_combines_ranks_accurately() {
    let doc_id = Uuid::new_v4();
    let c_both = Uuid::new_v4();
    let c_dense_only = Uuid::new_v4();
    let c_sparse_only = Uuid::new_v4();

    let dense = vec![
        hit(c_both, doc_id, "both"),
        hit(c_dense_only, doc_id, "dense"),
    ];
    let sparse = vec![
        hit(c_sparse_only, doc_id, "sparse"),
        hit(c_both, doc_id, "both"),
    ];

    let fused = reciprocal_rank_fusion(&dense, &sparse, 60.0);
    assert_eq!(fused.len(), 3);
    // c_both appears at rank 1 in dense (1/61) and rank 2 in sparse (1/62)
    assert_eq!(fused[0].chunk_id, c_both);
    let expected = (1.0 / 61.0) + (1.0 / 62.0);
    assert!((fused[0].rrf_score - expected).abs() < 1e-6);
}

#[test]
fn build_qdrant_filter_handles_empty_and_populated_filters() {
    assert!(build_qdrant_filter(None).is_none());
    assert!(
        build_qdrant_filter(Some(&RetrieveFilters {
            collection_id: Some("  ".to_string()),
            doc_ids: Some(vec![]),
            source_filenames: Some(vec!["  ".to_string()]),
        }))
        .is_none()
    );

    let filter = build_qdrant_filter(Some(&RetrieveFilters {
        collection_id: Some("architecture".to_string()),
        doc_ids: Some(vec![Uuid::new_v4()]),
        source_filenames: Some(vec!["report.pdf".to_string()]),
    }))
    .expect("should build filter");
    assert_eq!(filter.must.len(), 3);
}

struct StubEmbedder;
impl Embedder for StubEmbedder {
    fn embed_batch<'a>(&'a self, texts: &'a [String]) -> BoxFuture<'a, Result<Vec<Vec<f32>>>> {
        Box::pin(async move { Ok(texts.iter().map(|_| vec![0.1; 4]).collect()) })
    }
}

struct StubSearcher {
    candidates: Vec<RetrievedChunk>,
}

impl HybridSearcher for StubSearcher {
    fn hybrid_search(
        &self,
        _dense: Vec<f32>,
        _sparse: SparseVector,
        _filters: Option<RetrieveFilters>,
        _prefetch_limit: u64,
        _rrf_top_n: u64,
    ) -> BoxFuture<'_, Result<Vec<RetrievedChunk>>> {
        let out = self.candidates.clone();
        Box::pin(async move { Ok(out) })
    }
}

struct ScoringReranker;
impl Reranker for ScoringReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        mut candidates: Vec<RetrievedChunk>,
    ) -> BoxFuture<'a, Result<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            // Assign high score to index 0, below-threshold score to index 1
            if let Some(c0) = candidates.get_mut(0) {
                c0.rerank_score = Some(0.92);
            }
            if let Some(c1) = candidates.get_mut(1) {
                c1.rerank_score = Some(0.05);
            }
            Ok(candidates)
        })
    }
}

struct FailingReranker;
impl Reranker for FailingReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        _candidates: Vec<RetrievedChunk>,
    ) -> BoxFuture<'a, Result<Vec<RetrievedChunk>>> {
        Box::pin(async move { bail!("reranker connection timed out") })
    }
}

#[tokio::test]
async fn filters_chunks_below_reranker_min_score() {
    let doc_id = Uuid::new_v4();
    let mut c0 = hit(Uuid::new_v4(), doc_id, "relevant");
    c0.rrf_score = 0.03;
    let mut c1 = hit(Uuid::new_v4(), doc_id, "noise");
    c1.rrf_score = 0.02;

    let retriever = Retriever::new(
        RetrieverConfig {
            reranker_provider: RerankerProvider::Tei,
            reranker_min_score: 0.20,
            ..RetrieverConfig::default()
        },
        Arc::new(StubEmbedder),
        Arc::new(StubSearcher {
            candidates: vec![c0.clone(), c1],
        }),
        Arc::new(ScoringReranker),
    );

    let resp = retriever
        .search(RetrieveRequest {
            query: "architecture".to_string(),
            top_k: Some(5),
            filters: None,
            rerank: Some(true),
        })
        .await
        .expect("search");

    assert!(resp.reranked);
    assert_eq!(resp.results.len(), 1);
    assert_eq!(resp.results[0].chunk_id, c0.chunk_id);
    assert_eq!(resp.results[0].rerank_score, Some(0.92));
}

#[tokio::test]
async fn falls_back_gracefully_to_rrf_when_reranker_fails() {
    let doc_id = Uuid::new_v4();
    let mut c0 = hit(Uuid::new_v4(), doc_id, "first");
    c0.rrf_score = 0.032;
    let mut c1 = hit(Uuid::new_v4(), doc_id, "second");
    c1.rrf_score = 0.021;

    let retriever = Retriever::new(
        RetrieverConfig {
            reranker_provider: RerankerProvider::Tei,
            ..RetrieverConfig::default()
        },
        Arc::new(StubEmbedder),
        Arc::new(StubSearcher {
            candidates: vec![c0.clone(), c1.clone()],
        }),
        Arc::new(FailingReranker),
    );

    let resp = retriever
        .search(RetrieveRequest {
            query: "fallback test".to_string(),
            top_k: Some(5),
            filters: None,
            rerank: Some(true),
        })
        .await
        .expect("fallback search should succeed");

    assert!(!resp.reranked);
    assert_eq!(resp.results.len(), 2);
    assert_eq!(resp.results[0].chunk_id, c0.chunk_id);
    assert!(resp.results[0].rerank_score.is_none());
}
