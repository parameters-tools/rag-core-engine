use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::db::repository::BoxFuture;

use super::RetrievedChunk;

const RERANKER_TIMEOUT: Duration = Duration::from_secs(3);

pub trait Reranker: Send + Sync + 'static {
    fn rerank<'a>(
        &'a self,
        query: &'a str,
        candidates: Vec<RetrievedChunk>,
    ) -> BoxFuture<'a, Result<Vec<RetrievedChunk>>>;
}

// ---- No-Op Reranker ----

#[derive(Debug, Default, Clone)]
pub struct NoOpReranker;

impl Reranker for NoOpReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        candidates: Vec<RetrievedChunk>,
    ) -> BoxFuture<'a, Result<Vec<RetrievedChunk>>> {
        Box::pin(async move { Ok(candidates) })
    }
}

// ---- HuggingFace TEI Reranker ----

#[derive(Clone)]
pub struct TeiReranker {
    client: Client,
    endpoint: String,
}

impl TeiReranker {
    pub fn new(base_url: &str) -> Result<Self> {
        let client = Client::builder()
            .timeout(RERANKER_TIMEOUT)
            .build()
            .context("failed to build HTTP client for TeiReranker")?;
        let trimmed = base_url.trim_end_matches('/');
        Ok(Self {
            client,
            endpoint: format!("{trimmed}/rerank"),
        })
    }
}

#[derive(Serialize)]
struct TeiRerankRequest<'a> {
    query: &'a str,
    texts: Vec<&'a str>,
}

#[derive(Deserialize)]
struct TeiRerankItem {
    index: usize,
    score: f32,
}

impl Reranker for TeiReranker {
    fn rerank<'a>(
        &'a self,
        query: &'a str,
        mut candidates: Vec<RetrievedChunk>,
    ) -> BoxFuture<'a, Result<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            if candidates.is_empty() {
                return Ok(candidates);
            }

            let texts: Vec<&str> = candidates.iter().map(|c| c.content.as_str()).collect();
            let resp = self
                .client
                .post(&self.endpoint)
                .json(&TeiRerankRequest { query, texts })
                .send()
                .await
                .with_context(|| format!("TEI rerank request failed to {}", self.endpoint))?;

            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                bail!("TEI rerank HTTP {status}: {body}");
            }

            let items: Vec<TeiRerankItem> = resp
                .json()
                .await
                .context("failed to decode TEI /rerank response")?;

            let mut scored = Vec::with_capacity(items.len());
            for item in items {
                if let Some(chunk) = candidates.get_mut(item.index) {
                    let mut cloned = chunk.clone();
                    cloned.rerank_score = Some(item.score);
                    scored.push(cloned);
                }
            }
            scored.sort_by(|a, b| {
                b.rerank_score
                    .unwrap_or(0.0)
                    .partial_cmp(&a.rerank_score.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            Ok(scored)
        })
    }
}

// ---- Cohere / Jina / vLLM Compatible Reranker ----

#[derive(Clone)]
pub struct CohereCompatibleReranker {
    client: Client,
    endpoint: String,
    model: String,
    api_key: Option<String>,
}

impl CohereCompatibleReranker {
    pub fn new(base_url: &str, model: impl Into<String>, api_key: Option<String>) -> Result<Self> {
        let client = Client::builder()
            .timeout(RERANKER_TIMEOUT)
            .build()
            .context("failed to build HTTP client for CohereCompatibleReranker")?;
        let trimmed = base_url.trim_end_matches('/');
        Ok(Self {
            client,
            endpoint: format!("{trimmed}/v1/rerank"),
            model: model.into(),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
        })
    }
}

#[derive(Serialize)]
struct CohereRerankRequest<'a> {
    model: &'a str,
    query: &'a str,
    documents: Vec<&'a str>,
}

#[derive(Deserialize)]
struct CohereRerankResponse {
    results: Vec<CohereRerankItem>,
}

#[derive(Deserialize)]
struct CohereRerankItem {
    index: usize,
    relevance_score: f32,
}

impl Reranker for CohereCompatibleReranker {
    fn rerank<'a>(
        &'a self,
        query: &'a str,
        candidates: Vec<RetrievedChunk>,
    ) -> BoxFuture<'a, Result<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            if candidates.is_empty() {
                return Ok(candidates);
            }

            let documents: Vec<&str> = candidates.iter().map(|c| c.content.as_str()).collect();
            let mut req = self.client.post(&self.endpoint).json(&CohereRerankRequest {
                model: &self.model,
                query,
                documents,
            });

            if let Some(ref key) = self.api_key {
                req = req.bearer_auth(key);
            }

            let resp = req.send().await.with_context(|| {
                format!("Cohere-compatible rerank request failed to {}", self.endpoint)
            })?;

            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                bail!("Cohere-compatible rerank HTTP {status}: {body}");
            }

            let parsed: CohereRerankResponse = resp
                .json()
                .await
                .context("failed to decode /v1/rerank response")?;

            let mut scored = Vec::with_capacity(parsed.results.len());
            for item in parsed.results {
                if let Some(chunk) = candidates.get(item.index) {
                    let mut cloned = chunk.clone();
                    cloned.rerank_score = Some(item.relevance_score);
                    scored.push(cloned);
                }
            }
            scored.sort_by(|a, b| {
                b.rerank_score
                    .unwrap_or(0.0)
                    .partial_cmp(&a.rerank_score.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            Ok(scored)
        })
    }
}
