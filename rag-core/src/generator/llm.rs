use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::db::repository::BoxFuture;

pub trait LlmClient: Send + Sync + 'static {
    fn stream_chat(
        &self,
        system_prompt: String,
        user_prompt: String,
    ) -> BoxFuture<'_, Result<mpsc::Receiver<Result<String>>>>;
}

#[derive(Clone)]
pub struct OpenAICompatibleLlmClient {
    client: Client,
    endpoint: String,
    api_key: Option<String>,
    model: String,
    temperature: f32,
}

impl OpenAICompatibleLlmClient {
    pub fn new(
        base_url: &str,
        api_key: Option<String>,
        model: impl Into<String>,
        temperature: f32,
    ) -> Result<Self> {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("failed to build HTTP client for LLM")?;
        let trimmed = base_url.trim_end_matches('/');
        Ok(Self {
            client,
            endpoint: format!("{trimmed}/chat/completions"),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
            model: model.into(),
            temperature,
        })
    }
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    temperature: f32,
    stream: bool,
    messages: Vec<ChatMessage<'a>>,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatCompletionChunk {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    delta: ChatDelta,
}

#[derive(Deserialize)]
struct ChatDelta {
    content: Option<String>,
}

impl LlmClient for OpenAICompatibleLlmClient {
    fn stream_chat(
        &self,
        system_prompt: String,
        user_prompt: String,
    ) -> BoxFuture<'_, Result<mpsc::Receiver<Result<String>>>> {
        Box::pin(async move {
            let mut req = self.client.post(&self.endpoint).json(&ChatCompletionRequest {
                model: &self.model,
                temperature: self.temperature,
                stream: true,
                messages: vec![
                    ChatMessage {
                        role: "system",
                        content: &system_prompt,
                    },
                    ChatMessage {
                        role: "user",
                        content: &user_prompt,
                    },
                ],
            });

            if let Some(ref key) = self.api_key {
                req = req.bearer_auth(key);
            }

            let resp = req
                .send()
                .await
                .with_context(|| format!("LLM request failed to {}", self.endpoint))?;

            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                bail!("LLM HTTP {status}: {body}");
            }

            let (tx, rx) = mpsc::channel::<Result<String>>(64);
            let mut byte_stream = resp.bytes_stream();

            tokio::spawn(async move {
                let mut buffer = String::new();
                while let Some(chunk_res) = byte_stream.next().await {
                    let bytes = match chunk_res {
                        Ok(b) => b,
                        Err(err) => {
                            let _ = tx.send(Err(anyhow::anyhow!("upstream SSE read error: {err}"))).await;
                            return;
                        }
                    };

                    buffer.push_str(&String::from_utf8_lossy(&bytes));

                    while let Some(nl_pos) = buffer.find('\n') {
                        let line = buffer[..nl_pos].trim().to_string();
                        buffer.drain(..=nl_pos);

                        if line.is_empty() || !line.starts_with("data:") {
                            continue;
                        }

                        let payload = line.trim_start_matches("data:").trim();
                        if payload == "[DONE]" {
                            return;
                        }

                        if let Ok(parsed) = serde_json::from_str::<ChatCompletionChunk>(payload) {
                            for choice in parsed.choices {
                                if let Some(content) = choice.delta.content
                                    && !content.is_empty()
                                    && tx.send(Ok(content)).await.is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                }
            });

            Ok(rx)
        })
    }
}
