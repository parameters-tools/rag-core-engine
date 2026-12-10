use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::db::repository::BoxFuture;

pub trait Embedder: Send + Sync + 'static {
    fn embed_batch<'a>(&'a self, texts: &'a [String]) -> BoxFuture<'a, Result<Vec<Vec<f32>>>>;
}

/// Retries `embed_batch` up to `max_attempts` times with exponential backoff
/// (`200ms`, `400ms`, `800ms`, ...).
pub async fn embed_batch_with_retry(
    embedder: &dyn Embedder,
    texts: &[String],
    max_attempts: usize,
) -> Result<Vec<Vec<f32>>> {
    let attempts = max_attempts.max(1);
    let mut last_err = None;

    for attempt in 1..=attempts {
        match embedder.embed_batch(texts).await {
            Ok(vecs) => {
                if vecs.len() != texts.len() {
                    bail!(
                        "embedder returned {} vectors for {} inputs",
                        vecs.len(),
                        texts.len()
                    );
                }
                return Ok(vecs);
            }
            Err(err) => {
                warn!(
                    attempt,
                    max_attempts = attempts,
                    error = %err,
                    "embedding batch request failed"
                );
                last_err = Some(err);
                if attempt < attempts {
                    let backoff_ms = 200u64.saturating_mul(1u64 << (attempt - 1));
                    tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                }
            }
        }
    }

    Err(last_err.expect("at least one attempt ran"))
}

// ---- Ollama Embedder ----

#[derive(Clone)]
pub struct OllamaEmbedder {
    client: Client,
    endpoint: String,
    model: String,
}

impl OllamaEmbedder {
    pub fn new(base_url: &str, model: impl Into<String>) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .context("failed to build HTTP client for OllamaEmbedder")?;
        let trimmed = base_url.trim_end_matches('/');
        Ok(Self {
            client,
            endpoint: format!("{trimmed}/api/embed"),
            model: model.into(),
        })
    }
}

#[derive(Serialize)]
struct OllamaEmbedRequest<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Deserialize)]
struct OllamaEmbedResponse {
    embeddings: Vec<Vec<f32>>,
}

impl Embedder for OllamaEmbedder {
    fn embed_batch<'a>(&'a self, texts: &'a [String]) -> BoxFuture<'a, Result<Vec<Vec<f32>>>> {
        Box::pin(async move {
            if texts.is_empty() {
                return Ok(Vec::new());
            }

            let resp = self
                .client
                .post(&self.endpoint)
                .json(&OllamaEmbedRequest {
                    model: &self.model,
                    input: texts,
                })
                .send()
                .await
                .with_context(|| format!("Ollama request failed to {}", self.endpoint))?;

            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                bail!("Ollama embed HTTP {status}: {body}");
            }

            let parsed: OllamaEmbedResponse = resp
                .json()
                .await
                .context("failed to decode Ollama /api/embed response")?;
            Ok(parsed.embeddings)
        })
    }
}

// ---- OpenAI-Compatible Embedder ----

#[derive(Clone)]
pub struct OpenAICompatibleEmbedder {
    client: Client,
    endpoint: String,
    model: String,
    api_key: Option<String>,
}

impl OpenAICompatibleEmbedder {
    pub fn new(
        base_url: &str,
        model: impl Into<String>,
        api_key: Option<String>,
    ) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .context("failed to build HTTP client for OpenAICompatibleEmbedder")?;
        let trimmed = base_url.trim_end_matches('/');
        Ok(Self {
            client,
            endpoint: format!("{trimmed}/v1/embeddings"),
            model: model.into(),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
        })
    }
}

#[derive(Serialize)]
struct OpenAIEmbedRequest<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Deserialize)]
struct OpenAIEmbedResponse {
    data: Vec<OpenAIEmbedDatum>,
}

#[derive(Deserialize)]
struct OpenAIEmbedDatum {
    index: usize,
    embedding: Vec<f32>,
}

impl Embedder for OpenAICompatibleEmbedder {
    fn embed_batch<'a>(&'a self, texts: &'a [String]) -> BoxFuture<'a, Result<Vec<Vec<f32>>>> {
        Box::pin(async move {
            if texts.is_empty() {
                return Ok(Vec::new());
            }

            let mut req = self
                .client
                .post(&self.endpoint)
                .json(&OpenAIEmbedRequest {
                    model: &self.model,
                    input: texts,
                });

            if let Some(ref key) = self.api_key {
                req = req.bearer_auth(key);
            }

            let resp = req
                .send()
                .await
                .with_context(|| format!("OpenAI-compatible request failed to {}", self.endpoint))?;

            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                bail!("OpenAI-compatible embed HTTP {status}: {body}");
            }

            let mut parsed: OpenAIEmbedResponse = resp
                .json()
                .await
                .context("failed to decode /v1/embeddings response")?;
            parsed.data.sort_by_key(|d| d.index);
            Ok(parsed.data.into_iter().map(|d| d.embedding).collect())
        })
    }
}
