use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use reqwest::Client;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SourceCitation {
    pub id: usize,
    pub source_filename: String,
    pub section_path: Vec<String>,
    pub page_numbers: Vec<u32>,
    pub rerank_score: Option<f32>,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DoneEvent {
    pub used_citations: Vec<usize>,
    pub hallucinated_citations: Vec<usize>,
    pub retrieval_ms: u64,
    pub generation_ms: u64,
    #[serde(default)]
    pub verify_ms: u64,
    #[serde(default)]
    pub reassigned_count: usize,
    pub refused: bool,
    pub final_answer: Option<String>,
    pub final_sources: Option<Vec<SourceCitation>>,
}

#[derive(Debug, Clone)]
pub enum SseEvent {
    Sources(Vec<SourceCitation>),
    Token(String),
    Done(DoneEvent),
    Error(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct IngestResponse {
    pub job_id: Option<String>,
    pub doc_id: String,
    pub status: String,
    pub chunk_count: Option<i32>,
    pub page_count: Option<i32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct JobStatus {
    pub status: String,
    pub chunk_count: Option<i32>,
    pub page_count: Option<i32>,
    pub error_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DocumentItem {
    pub source_filename: String,
    pub status: String,
    pub chunk_count: Option<i32>,
    pub file_size_bytes: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListDocumentsResponse {
    pub documents: Vec<DocumentItem>,
}

#[derive(Clone)]
pub struct RagClient {
    http: Client,
    base_url: String,
}

impl RagClient {
    pub fn new(base_url: &str) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
        })
    }

    pub async fn health(&self) -> bool {
        self.http
            .get(format!("{}/health", self.base_url))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    }

    pub async fn ingest_file(
        &self,
        path: &Path,
        collection_id: &str,
        force: bool,
    ) -> Result<(u16, IngestResponse)> {
        let bytes = tokio::fs::read(path)
            .await
            .with_context(|| format!("failed to read {}", path.display()))?;
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("upload.bin")
            .to_string();

        let part = Part::bytes(bytes).file_name(filename);
        let form = Form::new()
            .text("collection_id", collection_id.to_string())
            .text("force", if force { "true" } else { "false" })
            .part("file", part);

        let resp = self
            .http
            .post(format!("{}/v1/ingest", self.base_url))
            .multipart(form)
            .send()
            .await
            .context("upload request failed")?;

        let code = resp.status().as_u16();
        if !resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            bail!("HTTP {code}: {body}");
        }
        let parsed: IngestResponse = resp.json().await?;
        Ok((code, parsed))
    }

    pub async fn get_job(&self, job_id: &str) -> Result<JobStatus> {
        let resp = self
            .http
            .get(format!("{}/v1/jobs/{job_id}", self.base_url))
            .send()
            .await?;
        if !resp.status().is_success() {
            let code = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("HTTP {code}: {body}");
        }
        Ok(resp.json().await?)
    }

    pub async fn list_documents(&self, collection_id: &str) -> Result<Vec<DocumentItem>> {
        let resp = self
            .http
            .get(format!(
                "{}/v1/documents?collection_id={collection_id}",
                self.base_url
            ))
            .send()
            .await?;
        if !resp.status().is_success() {
            let code = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("HTTP {code}: {body}");
        }
        let parsed: ListDocumentsResponse = resp.json().await?;
        Ok(parsed.documents)
    }

    pub async fn stream_generate(
        &self,
        query: &str,
        messages: &[ChatMessage],
        collection_id: &str,
        top_k: usize,
    ) -> Result<mpsc::Receiver<SseEvent>> {
        let body = serde_json::json!({
            "query": query,
            "messages": messages,
            "top_k": top_k,
            "filters": { "collection_id": collection_id },
            "stream": true
        });

        let resp = self
            .http
            .post(format!("{}/v1/generate", self.base_url))
            .json(&body)
            .send()
            .await
            .context("failed to reach /v1/generate")?;

        if !resp.status().is_success() {
            let code = resp.status();
            let text = resp.text().await.unwrap_or_default();
            bail!("HTTP {code}: {text}");
        }

        let (tx, rx) = mpsc::channel::<SseEvent>(64);
        let mut bytes_stream = resp.bytes_stream();

        tokio::spawn(async move {
            let mut buffer = String::new();
            let mut event_name = String::from("message");

            while let Some(chunk_res) = bytes_stream.next().await {
                let bytes = match chunk_res {
                    Ok(b) => b,
                    Err(err) => {
                        let _ = tx.send(SseEvent::Error(err.to_string())).await;
                        return;
                    }
                };
                buffer.push_str(&String::from_utf8_lossy(&bytes));

                while let Some(nl) = buffer.find('\n') {
                    let line = buffer[..nl].trim_end_matches('\r').to_string();
                    buffer.drain(..=nl);

                    if line.is_empty() {
                        event_name = String::from("message");
                    } else if let Some(ev) = line.strip_prefix("event:") {
                        event_name = ev.trim().to_string();
                    } else if let Some(raw_data) = line.strip_prefix("data:") {
                        let data = raw_data.trim();
                        if data.is_empty() {
                            continue;
                        }
                        match event_name.as_str() {
                            "sources" => {
                                if let Ok(sources) = serde_json::from_str::<Vec<SourceCitation>>(data) {
                                    let _ = tx.send(SseEvent::Sources(sources)).await;
                                }
                            }
                            "token" => {
                                #[derive(Deserialize)]
                                struct Tok {
                                    delta: String,
                                }
                                if let Ok(t) = serde_json::from_str::<Tok>(data) {
                                    let _ = tx.send(SseEvent::Token(t.delta)).await;
                                }
                            }
                            "done" => {
                                if let Ok(done) = serde_json::from_str::<DoneEvent>(data) {
                                    let _ = tx.send(SseEvent::Done(done)).await;
                                }
                            }
                            "error" => {
                                #[derive(Deserialize)]
                                struct ErrPayload {
                                    error: String,
                                }
                                let msg = serde_json::from_str::<ErrPayload>(data)
                                    .map(|e| e.error)
                                    .unwrap_or_else(|_| data.to_string());
                                let _ = tx.send(SseEvent::Error(msg)).await;
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        Ok(rx)
    }
}
