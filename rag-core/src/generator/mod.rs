pub mod citations;
pub mod llm;
pub mod prompt;

use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tiktoken_rs::{CoreBPE, cl100k_base};
use tokio::sync::mpsc;

use crate::retriever::{RetrieveFilters, RetrieveRequest, Retriever};

pub use citations::{CitationCheck, verify_citations};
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
        refused: bool,
    },
    Error { message: String },
}

#[derive(Clone)]
pub struct Generator {
    config: GeneratorConfig,
    retriever: Retriever,
    llm: Arc<dyn LlmClient>,
    bpe: Arc<CoreBPE>,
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
        })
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
                        refused: true,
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
                            refused: true,
                        })
                        .await;
                });
                return Ok(rx);
            }
        }

        // Step 3 & 4: Token-Budgeted Context Packing & Grounded Prompt
        let (packed_context, citations) =
            pack_context(&self.bpe, &retrieval.results, self.config.max_context_tokens);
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
            let check = verify_citations(&full_answer, citations.len());
            let _ = tx
                .send(GeneratorEvent::Done {
                    used_citations: check.used_citations,
                    hallucinated_citations: check.hallucinated_citations,
                    retrieval_ms,
                    generation_ms,
                    refused: false,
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

        while let Some(ev) = rx.recv().await {
            match ev {
                GeneratorEvent::Sources(s) => citations = s,
                GeneratorEvent::Token { delta } => answer.push_str(&delta),
                GeneratorEvent::Done {
                    used_citations: u,
                    hallucinated_citations: h,
                    retrieval_ms: r_ms,
                    generation_ms: g_ms,
                    refused: ref_flag,
                } => {
                    used_citations = u;
                    hallucinated_citations = h;
                    retrieval_ms = r_ms;
                    generation_ms = g_ms;
                    refused = ref_flag;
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
        })
    }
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
