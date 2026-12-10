pub mod embedder;
pub mod qdrant;
pub mod sparse;

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use tokio::fs;
use uuid::Uuid;

use crate::chunker::ChunkedDocument;

pub use embedder::{
    Embedder, OllamaEmbedder, OpenAICompatibleEmbedder, embed_batch_with_retry,
};
pub use qdrant::{HybridPoint, QdrantVectorStore, VectorStore};
pub use sparse::{SparseVector, SparseVectorizer};

const MAX_EMBED_ATTEMPTS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbeddingProvider {
    Ollama,
    OpenAICompatible,
}

#[derive(Debug, Clone)]
pub struct IndexerConfig {
    pub provider: EmbeddingProvider,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub dimension: u64,
    pub batch_size: usize,
    pub qdrant_url: String,
    pub qdrant_collection: String,
}

impl Default for IndexerConfig {
    fn default() -> Self {
        Self {
            provider: EmbeddingProvider::Ollama,
            base_url: "http://localhost:11434".to_string(),
            api_key: None,
            model: "nomic-embed-text".to_string(),
            dimension: 768,
            batch_size: 32,
            qdrant_url: "http://localhost:6334".to_string(),
            qdrant_collection: "rag_chunks".to_string(),
        }
    }
}

/// Computes a deterministic UUIDv5 from `{doc_id}:{chunk_index}:{sha256(content)}`
/// so retries and re-indexing overwrite the exact same point IDs in Qdrant.
pub fn deterministic_point_id(doc_id: Uuid, chunk_index: usize, content: &str) -> Uuid {
    let content_hash = hex::encode(Sha256::digest(content.as_bytes()));
    let key = format!("{doc_id}:{chunk_index}:{content_hash}");
    Uuid::new_v5(&Uuid::NAMESPACE_OID, key.as_bytes())
}

#[derive(Clone)]
pub struct HybridIndexer {
    config: IndexerConfig,
    embedder: Arc<dyn Embedder>,
    sparse: SparseVectorizer,
    vector_store: Arc<dyn VectorStore>,
}

impl HybridIndexer {
    pub fn from_config(config: IndexerConfig) -> Result<Self> {
        let embedder: Arc<dyn Embedder> = match config.provider {
            EmbeddingProvider::Ollama => {
                Arc::new(OllamaEmbedder::new(&config.base_url, &config.model)?)
            }
            EmbeddingProvider::OpenAICompatible => Arc::new(OpenAICompatibleEmbedder::new(
                &config.base_url,
                &config.model,
                config.api_key.clone(),
            )?),
        };

        let vector_store = Arc::new(QdrantVectorStore::new(
            &config.qdrant_url,
            &config.qdrant_collection,
            config.dimension,
        )?);

        Ok(Self::new(config, embedder, vector_store))
    }

    pub fn new(
        config: IndexerConfig,
        embedder: Arc<dyn Embedder>,
        vector_store: Arc<dyn VectorStore>,
    ) -> Self {
        Self {
            config,
            embedder,
            sparse: SparseVectorizer::default(),
            vector_store,
        }
    }

    pub async fn vector_store(&self) -> &Arc<dyn VectorStore> {
        &self.vector_store
    }

    pub fn store(&self) -> Arc<dyn VectorStore> {
        Arc::clone(&self.vector_store)
    }

    pub async fn ensure_collection(&self) -> Result<()> {
        self.vector_store.ensure_collection().await
    }

    pub async fn index_file(&self, chunks_path: &Path, collection_id: &str) -> Result<usize> {
        let raw = fs::read_to_string(chunks_path).await.with_context(|| {
            format!("failed to read chunks artifact {}", chunks_path.display())
        })?;
        let chunked: ChunkedDocument = serde_json::from_str(&raw).with_context(|| {
            format!(
                "failed to deserialize chunks artifact {}",
                chunks_path.display()
            )
        })?;

        self.index_document(&chunked, collection_id).await
    }

    pub async fn index_document(&self, doc: &ChunkedDocument, collection_id: &str) -> Result<usize> {
        if doc.chunks.is_empty() {
            self.vector_store.delete_document_points(doc.doc_id).await?;
            return Ok(0);
        }

        let batch_size = self.config.batch_size.max(1);
        let mut points = Vec::with_capacity(doc.chunks.len());

        for batch in doc.chunks.chunks(batch_size) {
            let texts: Vec<String> = batch.iter().map(|c| c.content.clone()).collect();
            let dense_vecs =
                embed_batch_with_retry(self.embedder.as_ref(), &texts, MAX_EMBED_ATTEMPTS)
                    .await?;

            for (chunk, dense) in batch.iter().zip(dense_vecs.into_iter()) {
                if dense.len() as u64 != self.config.dimension {
                    bail!(
                        "embedding dimension mismatch for doc {} chunk {}: expected {}, got {}",
                        doc.doc_id,
                        chunk.chunk_index,
                        self.config.dimension,
                        dense.len()
                    );
                }

                let sparse = self.sparse.vectorize(&chunk.content);
                let point_id = deterministic_point_id(doc.doc_id, chunk.chunk_index, &chunk.content);

                points.push(HybridPoint {
                    point_id,
                    doc_id: doc.doc_id,
                    collection_id: collection_id.to_string(),
                    source_filename: doc.source_filename.clone(),
                    chunk: chunk.clone(),
                    dense,
                    sparse,
                });
            }
        }

        // Delete stale points for this doc_id before upserting so updated docs
        // never leave orphaned tail chunks behind.
        self.vector_store.delete_document_points(doc.doc_id).await?;
        let total = points.len();
        self.vector_store.upsert_hybrid_points(points).await?;
        Ok(total)
    }
}
