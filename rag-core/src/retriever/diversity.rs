use std::collections::HashSet;

use crate::retriever::RetrievedChunk;

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0_f32;
    let mut na = 0.0_f32;
    let mut nb = 0.0_f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom > 1e-12 { dot / denom } else { 0.0 }
}

pub fn is_method_query(query: &str) -> bool {
    let q = query.to_ascii_lowercase();
    [
        "how",
        "method",
        "mechanism",
        "equation",
        "formula",
        "algorithm",
        "optimize",
        "update",
        "derive",
        "architecture",
    ]
    .iter()
    .any(|kw| q.contains(kw))
}

pub fn is_front_matter(section_path: &[String]) -> bool {
    if section_path.is_empty() {
        return false;
    }
    let joined = section_path.join(" ").to_ascii_lowercase();
    joined.contains("title / abstract")
        || joined.contains("abstract")
        || joined.contains("introduction")
        || joined.contains("related work")
}

/// Applies a mild score multiplier to front-matter chunks when the query asks
/// about methods, mechanisms, or equations, then re-sorts descending.
pub fn apply_front_matter_penalty(
    query: &str,
    chunks: &mut [RetrievedChunk],
    penalty: f32,
) {
    if !is_method_query(query) || penalty >= 1.0 {
        return;
    }
    for c in chunks.iter_mut() {
        if is_front_matter(&c.section_path) {
            if let Some(ref mut rs) = c.rerank_score {
                *rs *= penalty;
            }
            c.rrf_score *= penalty;
        }
    }
    chunks.sort_by(|a, b| {
        let sa = a.rerank_score.unwrap_or(a.rrf_score);
        let sb = b.rerank_score.unwrap_or(b.rrf_score);
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Drops near-duplicate chunks whose embedding cosine similarity exceeds
/// `threshold` (keeping the higher-scored chunk).
pub fn dedup_near_duplicates(
    chunks: Vec<RetrievedChunk>,
    embeddings: &[Vec<f32>],
    threshold: f32,
) -> (Vec<RetrievedChunk>, Vec<Vec<f32>>) {
    if chunks.len() != embeddings.len() {
        return (chunks, embeddings.to_vec());
    }
    let mut kept_chunks: Vec<RetrievedChunk> = Vec::with_capacity(chunks.len());
    let mut kept_embs: Vec<Vec<f32>> = Vec::with_capacity(chunks.len());

    for (chunk, emb) in chunks.into_iter().zip(embeddings.iter()) {
        let is_dup = kept_embs
            .iter()
            .any(|prev| cosine_similarity(prev, emb) > threshold);
        if !is_dup {
            kept_chunks.push(chunk);
            kept_embs.push(emb.clone());
        }
    }
    (kept_chunks, kept_embs)
}

/// Maximal Marginal Relevance (MMR) selection balancing query relevance and
/// diversity among selected chunks.
pub fn mmr_select(
    chunks: Vec<RetrievedChunk>,
    embeddings: &[Vec<f32>],
    query_vec: &[f32],
    final_k: usize,
    lambda: f32,
) -> Vec<RetrievedChunk> {
    if chunks.len() <= final_k || chunks.len() != embeddings.len() {
        return chunks.into_iter().take(final_k).collect();
    }

    let lambda = lambda.clamp(0.0, 1.0);
    let mut selected_indices: Vec<usize> = Vec::with_capacity(final_k);
    let mut used: HashSet<usize> = HashSet::with_capacity(final_k);

    // Precompute normalized relevance from chunk scores (or cosine to query)
    let raw_scores: Vec<f32> = chunks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            c.rerank_score
                .unwrap_or_else(|| cosine_similarity(query_vec, &embeddings[i]).max(c.rrf_score))
        })
        .collect();
    let max_s = raw_scores
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max)
        .max(1e-6);

    while selected_indices.len() < final_k && used.len() < chunks.len() {
        let mut best_idx = None;
        let mut best_mmr = f32::NEG_INFINITY;

        for i in 0..chunks.len() {
            if used.contains(&i) {
                continue;
            }
            let rel = raw_scores[i] / max_s;
            let max_sim = selected_indices
                .iter()
                .map(|&sel| cosine_similarity(&embeddings[i], &embeddings[sel]))
                .fold(0.0_f32, f32::max);

            let mmr = lambda * rel - (1.0 - lambda) * max_sim;
            if mmr > best_mmr {
                best_mmr = mmr;
                best_idx = Some(i);
            }
        }

        if let Some(idx) = best_idx {
            used.insert(idx);
            selected_indices.push(idx);
        } else {
            break;
        }
    }

    // Return in selection order
    let mut opt_chunks: Vec<Option<RetrievedChunk>> = chunks.into_iter().map(Some).collect();
    selected_indices
        .into_iter()
        .filter_map(|i| opt_chunks[i].take())
        .collect()
}
