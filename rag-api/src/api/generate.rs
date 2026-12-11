use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::stream;
use rag_core::generator::{GenerateRequest, GeneratorEvent};
use serde_json::json;

use super::AppState;
use super::error::ApiError;

pub async fn generate_answer(
    State(state): State<AppState>,
    Json(req): Json<GenerateRequest>,
) -> Result<Response, ApiError> {
    if req.query.trim().is_empty() {
        return Err(ApiError::BadRequest("query must not be empty".into()));
    }

    let wants_stream = req.stream.unwrap_or(true);
    if !wants_stream {
        let resp = state
            .generator
            .generate_sync(req)
            .await
            .map_err(|e| ApiError::ServiceUnavailable(format!("generation failed: {e}")))?;
        return Ok(Json(resp).into_response());
    }

    let rx = state
        .generator
        .generate_stream(req)
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("generation failed: {e}")))?;

    let sse_stream = stream::unfold(rx, |mut rx| async move {
        let ev = rx.recv().await?;
        let sse_event = match ev {
            GeneratorEvent::Sources(sources) => {
                let data = serde_json::to_string(&sources).unwrap_or_else(|_| "[]".to_string());
                Event::default().event("sources").data(data)
            }
            GeneratorEvent::Token { delta } => {
                let data = json!({ "delta": delta }).to_string();
                Event::default().event("token").data(data)
            }
            GeneratorEvent::Done {
                used_citations,
                hallucinated_citations,
                retrieval_ms,
                generation_ms,
                verify_ms,
                reassigned_count,
                refused,
                final_answer,
                final_sources,
            } => {
                let data = json!({
                    "used_citations": used_citations,
                    "hallucinated_citations": hallucinated_citations,
                    "retrieval_ms": retrieval_ms,
                    "generation_ms": generation_ms,
                    "verify_ms": verify_ms,
                    "reassigned_count": reassigned_count,
                    "refused": refused,
                    "final_answer": final_answer,
                    "final_sources": final_sources
                })
                .to_string();
                Event::default().event("done").data(data)
            }
            GeneratorEvent::Error { message } => {
                let data = json!({ "error": message }).to_string();
                Event::default().event("error").data(data)
            }
        };
        Some((Ok::<Event, Infallible>(sse_event), rx))
    });

    Ok(Sse::new(sse_stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response())
}
