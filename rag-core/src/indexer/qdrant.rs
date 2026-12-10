use std::collections::HashMap;

use anyhow::{Context, Result};
use qdrant_client::Qdrant;
use qdrant_client::qdrant::{
    Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder,
    Distance, FieldType, Filter, PointStruct, SparseVectorParamsBuilder,
    SparseVectorsConfigBuilder, UpsertPointsBuilder, Value, Vector, VectorParamsBuilder,
    VectorsConfigBuilder,
};
use tracing::info;
use uuid::Uuid;

use crate::chunker::ChunkRecord;
use crate::db::repository::BoxFuture;

use super::sparse::SparseVector;

const UPSERT_BATCH_SIZE: usize = 100;

#[derive(Debug, Clone)]
pub struct HybridPoint {
    pub point_id: Uuid,
    pub doc_id: Uuid,
    pub collection_id: String,
    pub source_filename: String,
    pub chunk: ChunkRecord,
    pub dense: Vec<f32>,
    pub sparse: SparseVector,
}

pub trait VectorStore: Send + Sync + 'static {
    fn ensure_collection(&self) -> BoxFuture<'_, Result<()>>;
    fn delete_document_points(&self, doc_id: Uuid) -> BoxFuture<'_, Result<()>>;
    fn upsert_hybrid_points(&self, points: Vec<HybridPoint>) -> BoxFuture<'_, Result<()>>;
}

#[derive(Clone)]
pub struct QdrantVectorStore {
    client: Qdrant,
    collection: String,
    dimension: u64,
}

impl QdrantVectorStore {
    pub fn new(qdrant_url: &str, collection: impl Into<String>, dimension: u64) -> Result<Self> {
        let client = Qdrant::from_url(qdrant_url)
            .build()
            .with_context(|| format!("failed to create Qdrant client for {qdrant_url}"))?;

        Ok(Self {
            client,
            collection: collection.into(),
            dimension,
        })
    }

    fn to_point_struct(point: HybridPoint) -> PointStruct {
        let mut vectors: HashMap<String, Vector> = HashMap::with_capacity(2);
        vectors.insert("dense".to_string(), Vector::from(point.dense));
        vectors.insert(
            "sparse".to_string(),
            Vector::new_sparse(point.sparse.indices, point.sparse.values),
        );

        let element_types: Vec<Value> = point
            .chunk
            .element_types
            .iter()
            .map(|t| {
                let s = serde_json::to_value(t)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_else(|| format!("{t:?}").to_lowercase());
                Value::from(s)
            })
            .collect();

        let section_path: Vec<Value> = point
            .chunk
            .section_path
            .iter()
            .cloned()
            .map(Value::from)
            .collect();

        let page_numbers: Vec<Value> = point
            .chunk
            .page_numbers
            .iter()
            .map(|&p| Value::from(i64::from(p)))
            .collect();

        let mut payload: HashMap<String, Value> = HashMap::new();
        payload.insert("doc_id".to_string(), Value::from(point.doc_id.to_string()));
        payload.insert(
            "collection_id".to_string(),
            Value::from(point.collection_id),
        );
        payload.insert(
            "chunk_id".to_string(),
            Value::from(point.chunk.chunk_id.to_string()),
        );
        payload.insert(
            "chunk_index".to_string(),
            Value::from(point.chunk.chunk_index as i64),
        );
        payload.insert(
            "source_filename".to_string(),
            Value::from(point.source_filename),
        );
        payload.insert("section_path".to_string(), Value::from(section_path));
        payload.insert("page_numbers".to_string(), Value::from(page_numbers));
        payload.insert("element_types".to_string(), Value::from(element_types));
        payload.insert("content".to_string(), Value::from(point.chunk.content));
        payload.insert(
            "token_count".to_string(),
            Value::from(point.chunk.token_count as i64),
        );

        PointStruct::new(point.point_id.to_string(), vectors, payload)
    }
}

impl VectorStore for QdrantVectorStore {
    fn ensure_collection(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let exists = self
                .client
                .collection_exists(&self.collection)
                .await
                .with_context(|| format!("failed to check Qdrant collection {}", self.collection))?;

            if !exists {
                info!(collection = %self.collection, dimension = self.dimension, "creating Qdrant hybrid collection");
                let mut dense_cfg = VectorsConfigBuilder::default();
                dense_cfg.add_named_vector_params(
                    "dense",
                    VectorParamsBuilder::new(self.dimension, Distance::Cosine),
                );

                let mut sparse_cfg = SparseVectorsConfigBuilder::default();
                sparse_cfg.add_named_vector_params("sparse", SparseVectorParamsBuilder::default());

                self.client
                    .create_collection(
                        CreateCollectionBuilder::new(&self.collection)
                            .vectors_config(dense_cfg)
                            .sparse_vectors_config(sparse_cfg),
                    )
                    .await
                    .with_context(|| format!("failed to create Qdrant collection {}", self.collection))?;

                self.client
                    .create_field_index(CreateFieldIndexCollectionBuilder::new(
                        &self.collection,
                        "doc_id",
                        FieldType::Keyword,
                    ))
                    .await
                    .context("failed to create doc_id payload index")?;

                self.client
                    .create_field_index(CreateFieldIndexCollectionBuilder::new(
                        &self.collection,
                        "source_filename",
                        FieldType::Keyword,
                    ))
                    .await
                    .context("failed to create source_filename payload index")?;

                self.client
                    .create_field_index(CreateFieldIndexCollectionBuilder::new(
                        &self.collection,
                        "collection_id",
                        FieldType::Keyword,
                    ))
                    .await
                    .context("failed to create collection_id payload index")?;
            }

            Ok(())
        })
    }

    fn delete_document_points(&self, doc_id: Uuid) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let filter = Filter::must([Condition::matches("doc_id", doc_id.to_string())]);
            self.client
                .delete_points(
                    DeletePointsBuilder::new(&self.collection)
                        .points(filter)
                        .wait(true),
                )
                .await
                .with_context(|| format!("failed to delete stale Qdrant points for doc {doc_id}"))?;
            Ok(())
        })
    }

    fn upsert_hybrid_points(&self, points: Vec<HybridPoint>) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            if points.is_empty() {
                return Ok(());
            }

            let mut converted: Vec<PointStruct> =
                points.into_iter().map(Self::to_point_struct).collect();

            while !converted.is_empty() {
                let take = converted.len().min(UPSERT_BATCH_SIZE);
                let batch: Vec<PointStruct> = converted.drain(..take).collect();
                self.client
                    .upsert_points(UpsertPointsBuilder::new(&self.collection, batch).wait(true))
                    .await
                    .with_context(|| {
                        format!("failed to upsert hybrid batch into {}", self.collection)
                    })?;
            }

            Ok(())
        })
    }
}
