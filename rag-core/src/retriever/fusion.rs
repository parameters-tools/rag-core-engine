use std::collections::HashMap;

use anyhow::{Context, Result};
use qdrant_client::Qdrant;
use qdrant_client::qdrant::value::Kind;
use qdrant_client::qdrant::vector_output::Vector as OutputVector;
use qdrant_client::qdrant::vectors_output::VectorsOptions;
use qdrant_client::qdrant::{
    Condition, Filter, Fusion, PrefetchQueryBuilder, Query, QueryPointsBuilder, ScoredPoint,
    Value, VectorInput,
};
use uuid::Uuid;

use crate::db::repository::BoxFuture;
use crate::indexer::SparseVector;

use super::{RetrieveFilters, RetrievedChunk};

pub trait HybridSearcher: Send + Sync + 'static {
    fn hybrid_search(
        &self,
        dense: Vec<f32>,
        sparse: SparseVector,
        filters: Option<RetrieveFilters>,
        prefetch_limit: u64,
        rrf_top_n: u64,
    ) -> BoxFuture<'_, Result<Vec<RetrievedChunk>>>;
}

/// Pure-Rust Reciprocal Rank Fusion (`score += 1 / (k + rank)`), 1-indexed rank.
/// Useful for unit-testing RRF math in isolation and for non-Qdrant backends.
pub fn reciprocal_rank_fusion(
    dense_hits: &[RetrievedChunk],
    sparse_hits: &[RetrievedChunk],
    k: f32,
) -> Vec<RetrievedChunk> {
    let mut fused: HashMap<Uuid, RetrievedChunk> = HashMap::new();

    for (rank, hit) in dense_hits.iter().enumerate() {
        let contrib = 1.0 / (k + (rank as f32) + 1.0);
        fused
            .entry(hit.chunk_id)
            .and_modify(|existing| existing.rrf_score += contrib)
            .or_insert_with(|| {
                let mut cloned = hit.clone();
                cloned.rrf_score = contrib;
                cloned
            });
    }

    for (rank, hit) in sparse_hits.iter().enumerate() {
        let contrib = 1.0 / (k + (rank as f32) + 1.0);
        fused
            .entry(hit.chunk_id)
            .and_modify(|existing| existing.rrf_score += contrib)
            .or_insert_with(|| {
                let mut cloned = hit.clone();
                cloned.rrf_score = contrib;
                cloned
            });
    }

    let mut out: Vec<RetrievedChunk> = fused.into_values().collect();
    out.sort_by(|a, b| {
        b.rrf_score
            .partial_cmp(&a.rrf_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

pub fn build_qdrant_filter(filters: Option<&RetrieveFilters>) -> Option<Filter> {
    let filters = filters?;
    let mut must_conditions: Vec<Condition> = Vec::new();

    if let Some(ref collection_id) = filters.collection_id {
        let trimmed = collection_id.trim();
        if !trimmed.is_empty() {
            must_conditions.push(Condition::matches("collection_id", trimmed.to_string()));
        }
    }

    if let Some(ref doc_ids) = filters.doc_ids
        && !doc_ids.is_empty()
    {
        let ids: Vec<String> = doc_ids.iter().map(Uuid::to_string).collect();
        must_conditions.push(Condition::matches("doc_id", ids));
    }

    if let Some(ref filenames) = filters.source_filenames {
        let clean: Vec<String> = filenames
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !clean.is_empty() {
            must_conditions.push(Condition::matches("source_filename", clean));
        }
    }

    if must_conditions.is_empty() {
        None
    } else {
        Some(Filter::must(must_conditions))
    }
}

#[derive(Clone)]
pub struct QdrantHybridSearcher {
    client: Qdrant,
    collection: String,
}

impl QdrantHybridSearcher {
    pub fn new(qdrant_url: &str, collection: impl Into<String>) -> Result<Self> {
        let client = Qdrant::from_url(qdrant_url)
            .build()
            .with_context(|| format!("failed to create Qdrant client for {qdrant_url}"))?;
        Ok(Self {
            client,
            collection: collection.into(),
        })
    }

    fn map_scored_point(point: ScoredPoint) -> Option<RetrievedChunk> {
        let payload = point.payload;
        let chunk_id = payload_str(&payload, "chunk_id")
            .and_then(|s| Uuid::parse_str(&s).ok())
            .unwrap_or_else(Uuid::new_v4);
        let doc_id = payload_str(&payload, "doc_id")
            .and_then(|s| Uuid::parse_str(&s).ok())?;
        let source_filename = payload_str(&payload, "source_filename").unwrap_or_default();
        let section_path = payload_str_list(&payload, "section_path");
        let page_numbers = payload_u32_list(&payload, "page_numbers");
        let content = payload_str(&payload, "content").unwrap_or_default();

        let embedding = extract_dense_vector(point.vectors.as_ref());

        Some(RetrievedChunk {
            chunk_id,
            doc_id,
            source_filename,
            section_path,
            page_numbers,
            rrf_score: point.score,
            rerank_score: None,
            content,
            embedding,
        })
    }
}

impl HybridSearcher for QdrantHybridSearcher {
    fn hybrid_search(
        &self,
        dense: Vec<f32>,
        sparse: SparseVector,
        filters: Option<RetrieveFilters>,
        prefetch_limit: u64,
        rrf_top_n: u64,
    ) -> BoxFuture<'_, Result<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            let filter = build_qdrant_filter(filters.as_ref());

            let mut dense_prefetch = PrefetchQueryBuilder::default()
                .query(Query::new_nearest(dense))
                .using("dense")
                .limit(prefetch_limit);
            if let Some(ref f) = filter {
                dense_prefetch = dense_prefetch.filter(f.clone());
            }

            let mut sparse_prefetch = PrefetchQueryBuilder::default()
                .query(Query::new_nearest(VectorInput::new_sparse(
                    sparse.indices,
                    sparse.values,
                )))
                .using("sparse")
                .limit(prefetch_limit);
            if let Some(ref f) = filter {
                sparse_prefetch = sparse_prefetch.filter(f.clone());
            }

            let query = QueryPointsBuilder::new(&self.collection)
                .add_prefetch(dense_prefetch)
                .add_prefetch(sparse_prefetch)
                .query(Query::new_fusion(Fusion::Rrf))
                .limit(rrf_top_n)
                .with_payload(true)
                .with_vectors(true);

            let resp = self
                .client
                .query(query)
                .await
                .with_context(|| format!("Qdrant hybrid query failed on {}", self.collection))?;

            Ok(resp
                .result
                .into_iter()
                .filter_map(Self::map_scored_point)
                .collect())
        })
    }
}

fn extract_dense_vector(vectors: Option<&qdrant_client::qdrant::VectorsOutput>) -> Option<Vec<f32>> {
    let opts = vectors?.vectors_options.as_ref()?;
    match opts {
        VectorsOptions::Vectors(named) => {
            let v = named.vectors.get("dense")?;
            match v.vector.as_ref()? {
                OutputVector::Dense(d) => Some(d.data.clone()),
                _ => None,
            }
        }
        VectorsOptions::Vector(v) => match v.vector.as_ref()? {
            OutputVector::Dense(d) => Some(d.data.clone()),
            _ => None,
        },
    }
}

fn payload_str(payload: &HashMap<String, Value>, key: &str) -> Option<String> {
    match payload.get(key)?.kind.as_ref()? {
        Kind::StringValue(s) => Some(s.clone()),
        _ => None,
    }
}

fn payload_str_list(payload: &HashMap<String, Value>, key: &str) -> Vec<String> {
    let Some(Value {
        kind: Some(Kind::ListValue(list)),
    }) = payload.get(key)
    else {
        return Vec::new();
    };
    list.values
        .iter()
        .filter_map(|v| match v.kind.as_ref()? {
            Kind::StringValue(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

fn payload_u32_list(payload: &HashMap<String, Value>, key: &str) -> Vec<u32> {
    let Some(Value {
        kind: Some(Kind::ListValue(list)),
    }) = payload.get(key)
    else {
        return Vec::new();
    };
    list.values
        .iter()
        .filter_map(|v| match v.kind.as_ref()? {
            Kind::IntegerValue(n) => u32::try_from(*n).ok(),
            _ => None,
        })
        .collect()
}
