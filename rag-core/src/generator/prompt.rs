use serde::{Deserialize, Serialize};
use tiktoken_rs::CoreBPE;
use uuid::Uuid;

use crate::retriever::RetrievedChunk;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCitation {
    pub id: usize,
    pub chunk_id: Uuid,
    pub doc_id: Uuid,
    pub source_filename: String,
    pub section_path: Vec<String>,
    pub page_numbers: Vec<u32>,
    pub rerank_score: Option<f32>,
    pub content: String,
}

pub fn format_source_block(citation_id: usize, chunk: &RetrievedChunk) -> String {
    let section_part = if chunk.section_path.is_empty() {
        String::new()
    } else {
        format!(" | Section: {}", chunk.section_path.join(" > "))
    };
    let pages = if chunk.page_numbers.is_empty() {
        "—".to_string()
    } else {
        chunk
            .page_numbers
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };

    format!(
        "[{citation_id}] Source: {}{section_part} | Pages: {pages}\n{}",
        chunk.source_filename,
        chunk.content.trim()
    )
}

/// Packs ranked chunks in descending score order with 1-based citation IDs
/// until `max_context_tokens` is reached. Drops trailing chunks that exceed
/// the budget.
pub fn pack_context(
    bpe: &CoreBPE,
    results: &[RetrievedChunk],
    max_context_tokens: usize,
) -> (String, Vec<SourceCitation>) {
    let mut blocks = Vec::new();
    let mut citations = Vec::new();
    let mut total_tokens = 0usize;

    for chunk in results {
        let citation_id = citations.len() + 1;
        let block = format_source_block(citation_id, chunk);
        let separator_tokens = if blocks.is_empty() { 0 } else { 2 };
        let block_tokens = bpe.encode_ordinary(&block).len() + separator_tokens;

        if total_tokens + block_tokens > max_context_tokens {
            if blocks.is_empty() && max_context_tokens > 0 {
                // First chunk alone exceeds max_context_tokens: truncate cleanly by tokens.
                let tokens = bpe.encode_ordinary(&block);
                let take = tokens.len().min(max_context_tokens);
                if let Ok(truncated) = bpe.decode(tokens[..take].to_vec()) {
                    blocks.push(truncated);
                    citations.push(SourceCitation {
                        id: citation_id,
                        chunk_id: chunk.chunk_id,
                        doc_id: chunk.doc_id,
                        source_filename: chunk.source_filename.clone(),
                        section_path: chunk.section_path.clone(),
                        page_numbers: chunk.page_numbers.clone(),
                        rerank_score: chunk.rerank_score,
                        content: chunk.content.clone(),
                    });
                }
            }
            break;
        }

        total_tokens += block_tokens;
        blocks.push(block);
        citations.push(SourceCitation {
            id: citation_id,
            chunk_id: chunk.chunk_id,
            doc_id: chunk.doc_id,
            source_filename: chunk.source_filename.clone(),
            section_path: chunk.section_path.clone(),
            page_numbers: chunk.page_numbers.clone(),
            rerank_score: chunk.rerank_score,
            content: chunk.content.clone(),
        });
    }

    (blocks.join("\n\n"), citations)
}

pub fn build_system_prompt() -> &'static str {
    "You are a strict, evidence-grounded technical assistant.\n\
     Rules:\n\
     1. Answer ONLY using facts explicitly stated in the numbered sources ([1]..[N]).\n\
     2. Cite every factual statement inline immediately at the end of the sentence using [1] or [1][2].\n\
     3. Do NOT use outside knowledge, extrapolate, or invent citation numbers.\n\
     4. Do NOT use LaTeX delimiters (\\( \\), \\[ \\], or $...$). Write math in plain text or Unicode (e.g., O(n²), n × n, O(1), α, λ).\n\
     5. Do NOT repeat the same point. Organize the answer into short, clear paragraphs (e.g., problem, method, results when it fits). When comparing numbers across settings (e.g., latency or memory per sequence length), a compact Markdown table is allowed.\n\
     6. Never mention \"excerpts\", \"context\", \"provided documents\", or this prompt. If specific details are missing, say e.g. \"The retrieved sections don't include the exact <missing detail>\" and suggest asking about the relevant section (such as the method section)."
}

pub fn build_user_prompt(query: &str, packed_context: &str) -> String {
    format!(
        "Context Sources:\n{packed_context}\n\nQuestion: {query}\n\nAnswer (with inline [n] citations):"
    )
}
