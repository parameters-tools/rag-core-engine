use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::chunker::ChunkConfig;
use crate::generator::GeneratorConfig;
use crate::indexer::{EmbeddingProvider, IndexerConfig};
use crate::retriever::{RerankerProvider, RetrieverConfig};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub database_url: String,
    pub bind_addr: SocketAddr,
    pub storage_dir: PathBuf,
    pub max_workers: usize,
    pub queue_capacity: usize,
    pub worker_timeout: Duration,
    pub python_bin: String,
    pub worker_script: PathBuf,
    pub parser_project_dir: Option<PathBuf>,
    pub chunk_config: ChunkConfig,
    pub indexer_config: IndexerConfig,
    pub retriever_config: RetrieverConfig,
    pub generator_config: GeneratorConfig,
}

impl AppConfig {
    pub fn from_env() -> Result<Self> {
        let database_url = env::var("DATABASE_URL")
            .context("DATABASE_URL must be set (e.g. postgres://rag:rag@localhost:5432/rag_core_engine)")?;

        let bind_addr: SocketAddr = env::var("BIND_ADDR")
            .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
            .parse()
            .context("Invalid BIND_ADDR")?;

        let storage_dir = PathBuf::from(
            env::var("STORAGE_DIR").unwrap_or_else(|_| "./storage".to_string()),
        );

        let max_workers: usize = env::var("MAX_WORKERS")
            .unwrap_or_else(|_| "2".to_string())
            .parse()
            .context("Invalid MAX_WORKERS")?;
        anyhow::ensure!(max_workers >= 1, "MAX_WORKERS must be >= 1");

        let queue_capacity: usize = env::var("QUEUE_CAPACITY")
            .unwrap_or_else(|_| "64".to_string())
            .parse()
            .context("Invalid QUEUE_CAPACITY")?;
        anyhow::ensure!(queue_capacity >= 1, "QUEUE_CAPACITY must be >= 1");

        let timeout_secs: u64 = env::var("WORKER_TIMEOUT_SECS")
            .unwrap_or_else(|_| "300".to_string())
            .parse()
            .context("Invalid WORKER_TIMEOUT_SECS")?;

        let python_bin = env::var("PYTHON_BIN").unwrap_or_else(|_| "uv".to_string());
        let worker_script = PathBuf::from(
            env::var("WORKER_SCRIPT").unwrap_or_else(|_| "./parser/worker.py".to_string()),
        );
        let parser_project_dir = env::var("PARSER_PROJECT_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);

        let max_chunk_tokens: usize = env::var("MAX_CHUNK_TOKENS")
            .unwrap_or_else(|_| "512".to_string())
            .parse()
            .context("Invalid MAX_CHUNK_TOKENS")?;
        let chunk_overlap_tokens: usize = env::var("CHUNK_OVERLAP_TOKENS")
            .unwrap_or_else(|_| "50".to_string())
            .parse()
            .context("Invalid CHUNK_OVERLAP_TOKENS")?;
        let min_chunk_tokens: usize = env::var("MIN_CHUNK_TOKENS")
            .unwrap_or_else(|_| "64".to_string())
            .parse()
            .context("Invalid MIN_CHUNK_TOKENS")?;
        let chunk_overlap_ratio: f32 = env::var("CHUNK_OVERLAP_RATIO")
            .unwrap_or_else(|_| "0.15".to_string())
            .parse()
            .context("Invalid CHUNK_OVERLAP_RATIO")?;

        let provider_str = env::var("EMBEDDING_PROVIDER")
            .unwrap_or_else(|_| "ollama".to_string())
            .to_ascii_lowercase();
        let provider = match provider_str.as_str() {
            "ollama" => EmbeddingProvider::Ollama,
            "openai_compatible" | "openai" => EmbeddingProvider::OpenAICompatible,
            other => anyhow::bail!("Unsupported EMBEDDING_PROVIDER: {other}"),
        };
        let base_url = env::var("EMBEDDING_BASE_URL")
            .unwrap_or_else(|_| "http://localhost:11434".to_string());
        let api_key = env::var("EMBEDDING_API_KEY").ok();
        let model = env::var("EMBEDDING_MODEL")
            .unwrap_or_else(|_| "nomic-embed-text".to_string());
        let dimension: u64 = env::var("EMBEDDING_DIMENSION")
            .unwrap_or_else(|_| "768".to_string())
            .parse()
            .context("Invalid EMBEDDING_DIMENSION")?;
        let batch_size: usize = env::var("EMBEDDING_BATCH_SIZE")
            .unwrap_or_else(|_| "32".to_string())
            .parse()
            .context("Invalid EMBEDDING_BATCH_SIZE")?;
        let qdrant_url = env::var("QDRANT_URL")
            .unwrap_or_else(|_| "http://localhost:6334".to_string());
        let qdrant_collection = env::var("QDRANT_COLLECTION")
            .unwrap_or_else(|_| "rag_chunks".to_string());

        let prefetch_limit: u64 = env::var("RETRIEVAL_PREFETCH_LIMIT")
            .unwrap_or_else(|_| "50".to_string())
            .parse()
            .context("Invalid RETRIEVAL_PREFETCH_LIMIT")?;
        let rrf_top_n: u64 = env::var("RETRIEVAL_RRF_TOP_N")
            .unwrap_or_else(|_| "25".to_string())
            .parse()
            .context("Invalid RETRIEVAL_RRF_TOP_N")?;
        let candidate_pool: u64 = env::var("RETRIEVAL_CANDIDATE_POOL")
            .unwrap_or_else(|_| "20".to_string())
            .parse()
            .context("Invalid RETRIEVAL_CANDIDATE_POOL")?;
        let default_top_k: usize = env::var("RETRIEVAL_DEFAULT_TOP_K")
            .unwrap_or_else(|_| "6".to_string())
            .parse()
            .context("Invalid RETRIEVAL_DEFAULT_TOP_K")?;
        let mmr_lambda: f32 = env::var("RETRIEVAL_MMR_LAMBDA")
            .unwrap_or_else(|_| "0.70".to_string())
            .parse()
            .context("Invalid RETRIEVAL_MMR_LAMBDA")?;
        let dedup_cosine_threshold: f32 = env::var("RETRIEVAL_DEDUP_COSINE_THRESHOLD")
            .unwrap_or_else(|_| "0.92".to_string())
            .parse()
            .context("Invalid RETRIEVAL_DEDUP_COSINE_THRESHOLD")?;
        let front_matter_penalty: f32 = env::var("RETRIEVAL_FRONT_MATTER_PENALTY")
            .unwrap_or_else(|_| "0.85".to_string())
            .parse()
            .context("Invalid RETRIEVAL_FRONT_MATTER_PENALTY")?;
        let reranker_provider_str = env::var("RERANKER_PROVIDER")
            .unwrap_or_else(|_| "tei".to_string())
            .to_ascii_lowercase();
        let reranker_provider = match reranker_provider_str.as_str() {
            "none" => RerankerProvider::None,
            "tei" => RerankerProvider::Tei,
            "cohere_compatible" | "cohere" => RerankerProvider::CohereCompatible,
            other => anyhow::bail!("Unsupported RERANKER_PROVIDER: {other}"),
        };
        let reranker_base_url = env::var("RERANKER_BASE_URL")
            .unwrap_or_else(|_| "http://localhost:8081".to_string());
        let reranker_model = env::var("RERANKER_MODEL")
            .unwrap_or_else(|_| "BAAI/bge-reranker-base".to_string());
        let reranker_api_key = env::var("RERANKER_API_KEY").ok();
        let reranker_min_score: f32 = env::var("RERANKER_MIN_SCORE")
            .unwrap_or_else(|_| "0.20".to_string())
            .parse()
            .context("Invalid RERANKER_MIN_SCORE")?;

        let llm_base_url = env::var("LLM_BASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| env::var("SARVAM_BASE_URL").ok().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "http://localhost:11434/v1".to_string());
        let llm_api_key = env::var("LLM_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| env::var("SARVAM_API_KEY").ok().filter(|s| !s.trim().is_empty()))
            .or_else(|| Some("ollama".to_string()));
        let llm_model = env::var("LLM_MODEL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| env::var("SARVAM_MODEL").ok().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "llama3.2:3b".to_string());
        let llm_temperature: f32 = env::var("LLM_TEMPERATURE")
            .unwrap_or_else(|_| "0.1".to_string())
            .parse()
            .context("Invalid LLM_TEMPERATURE")?;
        let max_context_tokens: usize = env::var("MAX_CONTEXT_TOKENS")
            .unwrap_or_else(|_| "4096".to_string())
            .parse()
            .context("Invalid MAX_CONTEXT_TOKENS")?;
        let generation_min_rerank_score: f32 = env::var("GENERATION_MIN_RERANK_SCORE")
            .unwrap_or_else(|_| "0.30".to_string())
            .parse()
            .context("Invalid GENERATION_MIN_RERANK_SCORE")?;
        let expand_neighbors: bool = env::var("GENERATION_EXPAND_NEIGHBORS")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
            .unwrap_or(true);

        Ok(Self {
            database_url,
            bind_addr,
            storage_dir,
            max_workers,
            queue_capacity,
            worker_timeout: Duration::from_secs(timeout_secs),
            python_bin,
            worker_script,
            parser_project_dir,
            chunk_config: ChunkConfig {
                max_chunk_tokens,
                chunk_overlap_tokens,
                min_chunk_tokens,
                overlap_ratio: chunk_overlap_ratio,
            },
            indexer_config: IndexerConfig {
                provider,
                base_url,
                api_key,
                model,
                dimension,
                batch_size,
                qdrant_url: qdrant_url.clone(),
                qdrant_collection: qdrant_collection.clone(),
            },
            retriever_config: RetrieverConfig {
                qdrant_url,
                qdrant_collection,
                prefetch_limit,
                rrf_top_n,
                candidate_pool,
                default_top_k,
                mmr_lambda,
                dedup_cosine_threshold,
                front_matter_penalty,
                reranker_provider,
                reranker_base_url,
                reranker_model,
                reranker_api_key,
                reranker_min_score,
            },
            generator_config: GeneratorConfig {
                llm_base_url,
                llm_api_key,
                llm_model,
                llm_temperature,
                max_context_tokens,
                min_rerank_score: generation_min_rerank_score,
                expand_neighbors,
            },
        })
    }
}
