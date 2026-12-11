pub mod citations;
pub mod llm;
pub mod prompt;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tiktoken_rs::{CoreBPE, cl100k_base};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::chunker::models::ChunkedDocument;
use crate::retriever::{RetrieveFilters, RetrieveRequest, RetrievedChunk, Retriever};

pub use citations::{CitationCheck, VerifiedCitations, verify_and_renumber_citations, verify_citations};
pub use llm::{LlmClient, OpenAICompatibleLlmClient};
pub use prompt::{SourceCitation, build_system_prompt, build_user_prompt, pack_context};

pub const NO_EVIDENCE_REFUSAL: &str =
    "I cannot answer this based on the indexed documents because no relevant evidence was found.";
pub const LOW_CONFIDENCE_REFUSAL: &str =
    "The indexed documents do not contain high-confidence evidence to answer this question reliably.";

#[derive(Debug, Clone)]
pub struct GeneratorConfig {
    pub llm_base_url: String,
    pub llm_api_key: Option<String>,
    pub llm_model: String,
    pub llm_temperature: f32,
    pub max_context_tokens: usize,
    pub min_rerank_score: f32,
    pub expand_neighbors: bool,
}

impl Default for GeneratorConfig {
    fn default() -> Self {
        Self {
            llm_base_url: "http://localhost:11434/v1".to_string(),
            llm_api_key: Some("ollama".to_string()),
            llm_model: "llama3.2:3b".to_string(),
            llm_temperature: 0.1,
            max_context_tokens: 4096,
            min_rerank_score: 0.30,
            expand_neighbors: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChatHistoryMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GenerateRequest {
    pub query: String,
    pub messages: Option<Vec<ChatHistoryMessage>>,
    pub top_k: Option<usize>,
    pub filters: Option<RetrieveFilters>,
    pub stream: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateResponse {
    pub answer: String,
    pub citations: Vec<SourceCitation>,
    pub used_citations: Vec<usize>,
    pub hallucinated_citations: Vec<usize>,
    pub refused: bool,
    pub retrieval_ms: u64,
    pub generation_ms: u64,
    pub verify_ms: u64,
    pub reassigned_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GeneratorEvent {
    Sources(Vec<SourceCitation>),
    Token { delta: String },
    Done {
        used_citations: Vec<usize>,
        hallucinated_citations: Vec<usize>,
        retrieval_ms: u64,
        generation_ms: u64,
        verify_ms: u64,
        reassigned_count: usize,
        refused: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        final_answer: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        final_sources: Option<Vec<SourceCitation>>,
    },
    Error { message: String },
}

#[derive(Clone)]
pub struct Generator {
    config: GeneratorConfig,
    retriever: Retriever,
    llm: Arc<dyn LlmClient>,
    bpe: Arc<CoreBPE>,
    chunks_dir: Option<PathBuf>,
}

impl Generator {
    pub fn from_config(config: GeneratorConfig, retriever: Retriever) -> Result<Self> {
        let llm = Arc::new(OpenAICompatibleLlmClient::new(
            &config.llm_base_url,
            config.llm_api_key.clone(),
            &config.llm_model,
            config.llm_temperature,
        )?);
        Self::new(config, retriever, llm)
    }

    pub fn new(
        config: GeneratorConfig,
        retriever: Retriever,
        llm: Arc<dyn LlmClient>,
    ) -> Result<Self> {
        let bpe = cl100k_base().context("failed to initialize cl100k_base BPE tokenizer")?;
        Ok(Self {
            config,
            retriever,
            llm,
            bpe: Arc::new(bpe),
            chunks_dir: None,
        })
    }

    pub fn with_chunks_dir(mut self, chunks_dir: impl Into<PathBuf>) -> Self {
        self.chunks_dir = Some(chunks_dir.into());
        self
    }

    pub async fn generate_stream(
        &self,
        req: GenerateRequest,
    ) -> Result<mpsc::Receiver<GeneratorEvent>> {
        let query = req.query.trim().to_string();
        if query.is_empty() {
            bail!("query must not be empty");
        }

        let retrieval_query = build_contextual_query(&query, req.messages.as_deref());

        // Step 1: Evidence Retrieval
        let retrieval = self
            .retriever
            .search(RetrieveRequest {
                query: retrieval_query,
                top_k: req.top_k,
                filters: req.filters,
                rerank: Some(true),
            })
            .await?;
        let retrieval_ms = retrieval.latency_ms;

        let (tx, rx) = mpsc::channel::<GeneratorEvent>(64);

        // Step 2: Pre-Generation Hallucination Guardrail (Confidence Gates)
        if retrieval.results.is_empty() {
            tokio::spawn(async move {
                let _ = tx.send(GeneratorEvent::Sources(Vec::new())).await;
                let _ = tx
                    .send(GeneratorEvent::Token {
                        delta: NO_EVIDENCE_REFUSAL.to_string(),
                    })
                    .await;
                let _ = tx
                    .send(GeneratorEvent::Done {
                        used_citations: Vec::new(),
                        hallucinated_citations: Vec::new(),
                        retrieval_ms,
                        generation_ms: 0,
                        verify_ms: 0,
                        reassigned_count: 0,
                        refused: true,
                        final_answer: None,
                        final_sources: None,
                    })
                    .await;
            });
            return Ok(rx);
        }

        if retrieval.reranked {
            let top_score = retrieval.results[0].rerank_score.unwrap_or(0.0);
            if top_score < self.config.min_rerank_score {
                tokio::spawn(async move {
                    let _ = tx.send(GeneratorEvent::Sources(Vec::new())).await;
                    let _ = tx
                        .send(GeneratorEvent::Token {
                            delta: LOW_CONFIDENCE_REFUSAL.to_string(),
                        })
                        .await;
                    let _ = tx
                        .send(GeneratorEvent::Done {
                            used_citations: Vec::new(),
                            hallucinated_citations: Vec::new(),
                            retrieval_ms,
                            generation_ms: 0,
                            verify_ms: 0,
                            reassigned_count: 0,
                            refused: true,
                            final_answer: None,
                            final_sources: None,
                        })
                        .await;
                });
                return Ok(rx);
            }
        }

        // Step 3 & 4: Optional same-section neighbor expansion + Token-Budgeted Context Packing
        let expanded_results = if self.config.expand_neighbors {
            self.expand_with_neighbors(retrieval.results).await
        } else {
            retrieval.results
        };
        let (packed_context, citations) =
            pack_context(&self.bpe, &expanded_results, self.config.max_context_tokens);
        let system_prompt = build_system_prompt().to_string();
        let history_block = format_history_block(req.messages.as_deref());
        let user_prompt = if history_block.is_empty() {
            build_user_prompt(&query, &packed_context)
        } else {
            format!(
                "Recent Conversation:\n{history_block}\n\n{}",
                build_user_prompt(&query, &packed_context)
            )
        };

        let llm = Arc::clone(&self.llm);
        tokio::spawn(async move {
            if tx
                .send(GeneratorEvent::Sources(citations.clone()))
                .await
                .is_err()
            {
                return;
            }

            let gen_start = Instant::now();
            let mut token_rx = match llm.stream_chat(system_prompt, user_prompt).await {
                Ok(r) => r,
                Err(err) => {
                    let _ = tx
                        .send(GeneratorEvent::Error {
                            message: err.to_string(),
                        })
                        .await;
                    return;
                }
            };

            let mut full_answer = String::new();
            while let Some(delta_res) = token_rx.recv().await {
                match delta_res {
                    Ok(delta) => {
                        full_answer.push_str(&delta);
                        if tx.send(GeneratorEvent::Token { delta }).await.is_err() {
                            return;
                        }
                    }
                    Err(err) => {
                        let _ = tx
                            .send(GeneratorEvent::Error {
                                message: err.to_string(),
                            })
                            .await;
                        return;
                    }
                }
            }

            let generation_ms = gen_start.elapsed().as_millis() as u64;
            let verify_start = Instant::now();
            let verified = verify_and_renumber_citations(&full_answer, &citations);
            let verify_ms = verify_start.elapsed().as_millis() as u64;
            let _ = tx
                .send(GeneratorEvent::Done {
                    used_citations: verified.used_citations,
                    hallucinated_citations: verified.hallucinated_citations,
                    retrieval_ms,
                    generation_ms,
                    verify_ms,
                    reassigned_count: verified.reassigned_count,
                    refused: false,
                    final_answer: Some(verified.answer),
                    final_sources: Some(verified.sources),
                })
                .await;
        });

        Ok(rx)
    }

    pub async fn generate_sync(&self, req: GenerateRequest) -> Result<GenerateResponse> {
        let mut rx = self.generate_stream(req).await?;
        let mut answer = String::new();
        let mut citations = Vec::new();
        let mut used_citations = Vec::new();
        let mut hallucinated_citations = Vec::new();
        let mut refused = false;
        let mut retrieval_ms = 0;
        let mut generation_ms = 0;
        let mut verify_ms = 0;
        let mut reassigned_count = 0;

        while let Some(ev) = rx.recv().await {
            match ev {
                GeneratorEvent::Sources(s) => citations = s,
                GeneratorEvent::Token { delta } => answer.push_str(&delta),
                GeneratorEvent::Done {
                    used_citations: u,
                    hallucinated_citations: h,
                    retrieval_ms: r_ms,
                    generation_ms: g_ms,
                    verify_ms: v_ms,
                    reassigned_count: rc,
                    refused: ref_flag,
                    final_answer,
                    final_sources,
                } => {
                    used_citations = u;
                    hallucinated_citations = h;
                    retrieval_ms = r_ms;
                    generation_ms = g_ms;
                    verify_ms = v_ms;
                    reassigned_count = rc;
                    refused = ref_flag;
                    if let Some(fa) = final_answer {
                        answer = fa;
                    }
                    if let Some(fs) = final_sources {
                        citations = fs;
                    }
                }
                GeneratorEvent::Error { message } => {
                    bail!("generation stream error: {message}");
                }
            }
        }

        Ok(GenerateResponse {
            answer,
            citations,
            used_citations,
            hallucinated_citations,
            refused,
            retrieval_ms,
            generation_ms,
            verify_ms,
            reassigned_count,
        })
    }

    async fn expand_with_neighbors(&self, results: Vec<RetrievedChunk>) -> Vec<RetrievedChunk> {
        let Some(ref chunks_dir) = self.chunks_dir else {
            return results;
        };
        if results.is_empty() {
            return results;
        }

        let selected_ids: HashSet<Uuid> = results.iter().map(|c| c.chunk_id).collect();
        let mut doc_cache: HashMap<Uuid, ChunkedDocument> = HashMap::new();
        let mut total_tokens: usize = results
            .iter()
            .map(|c| self.bpe.encode_ordinary(&c.content).len())
            .sum();

        let mut expanded = Vec::with_capacity(results.len());
        for mut chunk in results {
            let doc_id = chunk.doc_id;
            if !doc_cache.contains_key(&doc_id) {
                let path = chunks_dir.join(format!("{doc_id}.json"));
                if let Ok(raw) = tokio::fs::read_to_string(&path).await
                    && let Ok(parsed) = serde_json::from_str::<ChunkedDocument>(&raw)
                {
                    doc_cache.insert(doc_id, parsed);
                }
            }

            if let Some(doc) = doc_cache.get(&doc_id)
                && let Some(pos) = doc.chunks.iter().position(|c| c.chunk_id == chunk.chunk_id)
            {
                let mut parts: Vec<String> = Vec::new();
                let mut pages: BTreeSet<u32> = chunk.page_numbers.iter().copied().collect();

                if pos > 0 {
                    let prev = &doc.chunks[pos - 1];
                    if prev.section_path == chunk.section_path
                        && !selected_ids.contains(&prev.chunk_id)
                    {
                        let body = strip_breadcrumb(&prev.content);
                        let t = self.bpe.encode_ordinary(body).len();
                        if total_tokens + t <= self.config.max_context_tokens {
                            total_tokens += t;
                            parts.push(body.to_string());
                            pages.extend(prev.page_numbers.iter().copied());
                        }
                    }
                }

                parts.push(chunk.content.clone());

                if pos + 1 < doc.chunks.len() {
                    let next = &doc.chunks[pos + 1];
                    if next.section_path == chunk.section_path
                        && !selected_ids.contains(&next.chunk_id)
                    {
                        let body = strip_breadcrumb(&next.content);
                        let t = self.bpe.encode_ordinary(body).len();
                        if total_tokens + t <= self.config.max_context_tokens {
                            total_tokens += t;
                            parts.push(body.to_string());
                            pages.extend(next.page_numbers.iter().copied());
                        }
                    }
                }

                if parts.len() > 1 {
                    chunk.content = parts.join("\n\n");
                    chunk.page_numbers = pages.into_iter().collect();
                }
            }
            expanded.push(chunk);
        }
        expanded
    }
}

fn strip_breadcrumb(content: &str) -> &str {
    if content.starts_with("Document: ")
        && let Some((_, body)) = content.split_once("\n\n")
    {
        return body;
    }
    content
}

/// Contextualizes short/referential follow-up queries using the most recent
/// user turn so hybrid retrieval finds relevant chunks across multi-turn chats.
pub fn build_contextual_query(
    query: &str,
    messages: Option<&[ChatHistoryMessage]>,
) -> String {
    let Some(msgs) = messages else {
        return query.to_string();
    };
    let last_user = msgs
        .iter()
        .rev()
        .find(|m| m.role.eq_ignore_ascii_case("user") && !m.content.trim().is_empty());
    match last_user {
        Some(prev) => format!("{} {}", prev.content.trim(), query.trim()),
        None => query.to_string(),
    }
}

fn format_history_block(messages: Option<&[ChatHistoryMessage]>) -> String {
    let Some(msgs) = messages else {
        return String::new();
    };
    msgs.iter()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .filter(|m| !m.content.trim().is_empty())
        .map(|m| format!("{}: {}", m.role.to_uppercase(), m.content.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}
