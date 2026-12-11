pub mod diversity;
pub mod fusion;
pub mod reranker;

use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tracing::warn;
use uuid::Uuid;

use crate::indexer::{
    Embedder, EmbeddingProvider, IndexerConfig, OllamaEmbedder, OpenAICompatibleEmbedder,
    SparseVectorizer, embed_batch_with_retry,
};

pub use fusion::{HybridSearcher, QdrantHybridSearcher, build_qdrant_filter, reciprocal_rank_fusion};
pub use reranker::{CohereCompatibleReranker, NoOpReranker, Reranker, TeiReranker};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RerankerProvider {
    None,
    Tei,
    CohereCompatible,
}

#[derive(Debug, Clone)]
pub struct RetrieverConfig {
    pub qdrant_url: String,
    pub qdrant_collection: String,
    pub prefetch_limit: u64,
    pub rrf_top_n: u64,
    pub candidate_pool: u64,
    pub default_top_k: usize,
    pub mmr_lambda: f32,
    pub dedup_cosine_threshold: f32,
    pub front_matter_penalty: f32,
    pub reranker_provider: RerankerProvider,
    pub reranker_base_url: String,
    pub reranker_model: String,
    pub reranker_api_key: Option<String>,
    pub reranker_min_score: f32,
}

impl Default for RetrieverConfig {
    fn default() -> Self {
        Self {
            qdrant_url: "http://localhost:6334".to_string(),
            qdrant_collection: "rag_chunks".to_string(),
            prefetch_limit: 50,
            rrf_top_n: 25,
            candidate_pool: 20,
            default_top_k: 6,
            mmr_lambda: 0.7,
            dedup_cosine_threshold: 0.92,
            front_matter_penalty: 0.85,
            reranker_provider: RerankerProvider::Tei,
            reranker_base_url: "http://localhost:8081".to_string(),
            reranker_model: "BAAI/bge-reranker-base".to_string(),
            reranker_api_key: None,
            reranker_min_score: 0.20,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RetrieveFilters {
    pub collection_id: Option<String>,
    pub doc_ids: Option<Vec<Uuid>>,
    pub source_filenames: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RetrieveRequest {
    pub query: String,
    pub top_k: Option<usize>,
    pub filters: Option<RetrieveFilters>,
    pub rerank: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrievedChunk {
    pub chunk_id: Uuid,
    pub doc_id: Uuid,
    pub source_filename: String,
    pub section_path: Vec<String>,
    pub page_numbers: Vec<u32>,
    pub rrf_score: f32,
    pub rerank_score: Option<f32>,
    pub content: String,
    #[serde(skip)]
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrieveResponse {
    pub query: String,
    pub latency_ms: u64,
    pub reranked: bool,
    pub results: Vec<RetrievedChunk>,
}

#[derive(Clone)]
pub struct Retriever {
    config: RetrieverConfig,
    embedder: Arc<dyn Embedder>,
    sparse: SparseVectorizer,
    searcher: Arc<dyn HybridSearcher>,
    reranker: Arc<dyn Reranker>,
}

impl Retriever {
    pub fn from_configs(
        indexer_cfg: &IndexerConfig,
        retriever_cfg: RetrieverConfig,
    ) -> Result<Self> {
        let embedder: Arc<dyn Embedder> = match indexer_cfg.provider {
            EmbeddingProvider::Ollama => {
                Arc::new(OllamaEmbedder::new(&indexer_cfg.base_url, &indexer_cfg.model)?)
            }
            EmbeddingProvider::OpenAICompatible => Arc::new(OpenAICompatibleEmbedder::new(
                &indexer_cfg.base_url,
                &indexer_cfg.model,
                indexer_cfg.api_key.clone(),
            )?),
        };

        let searcher = Arc::new(QdrantHybridSearcher::new(
            &retriever_cfg.qdrant_url,
            &retriever_cfg.qdrant_collection,
        )?);

        let reranker: Arc<dyn Reranker> = match retriever_cfg.reranker_provider {
            RerankerProvider::None => Arc::new(NoOpReranker),
            RerankerProvider::Tei => Arc::new(TeiReranker::new(&retriever_cfg.reranker_base_url)?),
            RerankerProvider::CohereCompatible => Arc::new(CohereCompatibleReranker::new(
                &retriever_cfg.reranker_base_url,
                &retriever_cfg.reranker_model,
                retriever_cfg.reranker_api_key.clone(),
            )?),
        };

        Ok(Self::new(retriever_cfg, embedder, searcher, reranker))
    }

    pub fn new(
        config: RetrieverConfig,
        embedder: Arc<dyn Embedder>,
        searcher: Arc<dyn HybridSearcher>,
        reranker: Arc<dyn Reranker>,
    ) -> Self {
        Self {
            config,
            embedder,
            sparse: SparseVectorizer::default(),
            searcher,
            reranker,
        }
    }

    pub async fn search(&self, req: RetrieveRequest) -> Result<RetrieveResponse> {
        let query = req.query.trim().to_string();
        if query.is_empty() {
            bail!("query must not be empty");
        }

        let start = Instant::now();
        let top_k = req.top_k.unwrap_or(self.config.default_top_k).max(1);
        let wants_rerank = req.rerank.unwrap_or(true)
            && self.config.reranker_provider != RerankerProvider::None;

        // Step 1: Dual query vectorization (dense + sparse)
        let query_vec_input = vec![query.clone()];
        let mut dense_vecs = embed_batch_with_retry(self.embedder.as_ref(), &query_vec_input, 2)
            .await?;
        let dense = dense_vecs.pop().unwrap_or_default();
        let sparse = self.sparse.vectorize(&query);

        // Step 2: Hybrid Qdrant prefetch & RRF fusion (fetch candidate pool)
        let pool_limit = self.config.candidate_pool.max(top_k as u64);
        let rrf_candidates = self
            .searcher
            .hybrid_search(
                dense.clone(),
                sparse,
                req.filters,
                self.config.prefetch_limit,
                self.config.rrf_top_n.max(pool_limit),
            )
            .await?;

        // Step 3: Cross-encoder reranking with graceful fallback to RRF
        let (mut candidates, reranked) = if wants_rerank && !rrf_candidates.is_empty() {
            match self.reranker.rerank(&query, rrf_candidates.clone()).await {
                Ok(reranked_hits) => {
                    let filtered: Vec<RetrievedChunk> = reranked_hits
                        .into_iter()
                        .filter(|c| c.rerank_score.unwrap_or(0.0) >= self.config.reranker_min_score)
                        .collect();
                    (filtered, true)
                }
                Err(err) => {
                    warn!(error = %err, "reranker failed or timed out; falling back to RRF results");
                    (rrf_candidates, false)
                }
            }
        } else {
            (rrf_candidates, false)
        };

        // Step 4: Front-matter penalty + Near-duplicate removal + MMR diversity
        diversity::apply_front_matter_penalty(
            &query,
            &mut candidates,
            self.config.front_matter_penalty,
        );
        candidates.truncate(pool_limit as usize);

        let results = if candidates.len() > 1 {
            let has_all_embs = candidates.iter().all(|c| c.embedding.is_some());
            let embs_opt = if has_all_embs {
                Some(
                    candidates
                        .iter()
                        .filter_map(|c| c.embedding.clone())
                        .collect::<Vec<_>>(),
                )
            } else {
                let texts: Vec<String> = candidates.iter().map(|c| c.content.clone()).collect();
                embed_batch_with_retry(self.embedder.as_ref(), &texts, 1)
                    .await
                    .ok()
            };

            match embs_opt {
                Some(embs) if embs.len() == candidates.len() => {
                    let (deduped, deduped_embs) = diversity::dedup_near_duplicates(
                        candidates,
                        &embs,
                        self.config.dedup_cosine_threshold,
                    );
                    diversity::mmr_select(
                        deduped,
                        &deduped_embs,
                        &dense,
                        top_k,
                        self.config.mmr_lambda,
                    )
                }
                _ => {
                    candidates.truncate(top_k);
                    candidates
                }
            }
        } else {
            candidates.truncate(top_k);
            candidates
        };

        let latency_ms = start.elapsed().as_millis() as u64;

        Ok(RetrieveResponse {
            query,
            latency_ms,
            reranked,
            results,
        })
    }
}
