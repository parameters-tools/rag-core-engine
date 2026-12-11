use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use tracing::debug;

use super::prompt::SourceCitation;

static CITATION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(\d+)\]").expect("valid citation regex"));
static ADJACENT_CITES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\[\d+\])+").expect("valid adjacent citations regex"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitationCheck {
    pub used_citations: Vec<usize>,
    pub hallucinated_citations: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct VerifiedCitations {
    pub answer: String,
    pub sources: Vec<SourceCitation>,
    pub used_citations: Vec<usize>,
    pub hallucinated_citations: Vec<usize>,
    pub reassigned_count: usize,
}

/// Extracts `[n]` citation markers from generated text and partitions them into
/// valid citations (`1..=max_source_id`) and out-of-range hallucinated citations.
pub fn verify_citations(answer: &str, max_source_id: usize) -> CitationCheck {
    let mut used = BTreeSet::new();
    let mut hallucinated = BTreeSet::new();

    for cap in CITATION_RE.captures_iter(answer) {
        if let Some(m) = cap.get(1)
            && let Ok(idx) = m.as_str().parse::<usize>()
        {
            if idx >= 1 && idx <= max_source_id {
                used.insert(idx);
            } else {
                hallucinated.insert(idx);
            }
        }
    }

    CitationCheck {
        used_citations: used.into_iter().collect(),
        hallucinated_citations: hallucinated.into_iter().collect(),
    }
}

/// 1. Verifies each cited sentence against its cited chunk by term overlap;
///    reassigns weak citations to a better-matching chunk if one exists.
/// 2. Renumbers citations contiguously as `[1], [2], ...` in order of first appearance.
/// 3. Sorts and deduplicates adjacent markers (`[5][4]` -> `[4][5]`).
/// 4. Filters and reorders `sources` to `[1..=M]` matching the answer.
pub fn verify_and_renumber_citations(
    answer: &str,
    sources: &[SourceCitation],
) -> VerifiedCitations {
    let raw_check = verify_citations(answer, sources.len());
    if sources.is_empty() {
        return VerifiedCitations {
            answer: answer.to_string(),
            sources: Vec::new(),
            used_citations: Vec::new(),
            hallucinated_citations: raw_check.hallucinated_citations,
            reassigned_count: 0,
        };
    }

    // Precompute term sets for each source chunk
    let source_terms: Vec<HashSet<String>> = sources
        .iter()
        .map(|s| content_terms(&s.content))
        .collect();

    // Step 1: Verify and reassign weak citations per sentence
    let (reassigned, reassigned_count) = reassign_weak_citations(answer, sources, &source_terms);

    // Step 2: Renumber contiguously in order of first appearance
    let mut id_map: HashMap<usize, usize> = HashMap::new();
    let mut ordered_old_ids: Vec<usize> = Vec::new();
    for cap in CITATION_RE.captures_iter(&reassigned) {
        if let Some(m) = cap.get(1)
            && let Ok(old_id) = m.as_str().parse::<usize>()
            && old_id >= 1
            && old_id <= sources.len()
            && !id_map.contains_key(&old_id)
        {
            let new_id = ordered_old_ids.len() + 1;
            id_map.insert(old_id, new_id);
            ordered_old_ids.push(old_id);
        }
    }

    let renumbered = CITATION_RE
        .replace_all(&reassigned, |caps: &regex::Captures| {
            let old_id = caps[1].parse::<usize>().unwrap_or(0);
            match id_map.get(&old_id) {
                Some(&new_id) => format!("[{new_id}]"),
                None => String::new(),
            }
        })
        .to_string();

    // Step 3: Sort and deduplicate adjacent markers ([5][4] -> [4][5])
    let sorted_answer = ADJACENT_CITES_RE
        .replace_all(&renumbered, |caps: &regex::Captures| {
            let mut nums: BTreeSet<usize> = BTreeSet::new();
            for c in CITATION_RE.captures_iter(&caps[0]) {
                if let Ok(n) = c[1].parse::<usize>() {
                    nums.insert(n);
                }
            }
            nums.into_iter().map(|n| format!("[{n}]")).collect::<String>()
        })
        .to_string();

    // Step 4: Build reordered sources [1..=M]
    let mut new_sources = Vec::with_capacity(ordered_old_ids.len());
    for (idx, old_id) in ordered_old_ids.iter().enumerate() {
        let mut s = sources[old_id - 1].clone();
        s.id = idx + 1;
        new_sources.push(s);
    }

    let used_citations: Vec<usize> = (1..=new_sources.len()).collect();
    VerifiedCitations {
        answer: sorted_answer,
        sources: new_sources,
        used_citations,
        hallucinated_citations: raw_check.hallucinated_citations,
        reassigned_count,
    }
}

fn reassign_weak_citations(
    answer: &str,
    sources: &[SourceCitation],
    source_terms: &[HashSet<String>],
) -> (String, usize) {
    let mut total_reassigned = 0usize;
    // Process line by line so paragraph breaks are preserved exactly
    let text = answer
        .split('\n')
        .map(|line| {
            if !CITATION_RE.is_match(line) {
                return line.to_string();
            }
            // Split line into sentence-like segments ending with `. `, `? `, `! `
            let mut out = String::with_capacity(line.len());
            let mut start = 0usize;
            let bytes = line.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                let at_end = i + 1 == bytes.len();
                let at_sent_boundary =
                    i + 1 < bytes.len() && matches!(bytes[i], b'.' | b'?' | b'!') && bytes[i + 1] == b' ';
                if at_end || at_sent_boundary {
                    let end = if at_end { bytes.len() } else { i + 2 };
                    let seg = &line[start..end];
                    out.push_str(&verify_sentence_segment(
                        seg,
                        sources,
                        source_terms,
                        &mut total_reassigned,
                    ));
                    start = end;
                    i = end;
                    continue;
                }
                i += 1;
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n");
    (text, total_reassigned)
}

fn verify_sentence_segment(
    seg: &str,
    sources: &[SourceCitation],
    source_terms: &[HashSet<String>],
    reassigned_count: &mut usize,
) -> String {
    if !CITATION_RE.is_match(seg) {
        return seg.to_string();
    }
    let sent_terms = content_terms(&CITATION_RE.replace_all(seg, ""));
    if sent_terms.is_empty() {
        return seg.to_string();
    }

    // Find best matching source for this sentence
    let scores: Vec<f32> = source_terms
        .iter()
        .map(|st| term_overlap(&sent_terms, st))
        .collect();
    let best_idx = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i);
    let best_score = best_idx.map(|i| scores[i]).unwrap_or(0.0);

    CITATION_RE
        .replace_all(seg, |caps: &regex::Captures| {
            let old_id = caps[1].parse::<usize>().unwrap_or(0);
            if old_id == 0 || old_id > sources.len() {
                if let Some(bi) = best_idx
                    && best_score >= 0.15
                {
                    *reassigned_count += 1;
                    debug!(old_id, new_id = bi + 1, best_score, "reassigned out-of-range citation");
                    return format!("[{}]", bi + 1);
                }
                debug!(old_id, "dropped out-of-range citation with no match");
                return String::new();
            }

            let cur_score = scores[old_id - 1];
            if cur_score < 0.10
                && let Some(bi) = best_idx
                && bi != old_id - 1
                && best_score >= 0.18
                && best_score > cur_score * 2.0
            {
                *reassigned_count += 1;
                debug!(
                    old_id,
                    new_id = bi + 1,
                    cur_score,
                    best_score,
                    "reassigned weakly supported citation"
                );
                return format!("[{}]", bi + 1);
            }

            format!("[{old_id}]")
        })
        .to_string()
}

fn term_overlap(sent: &HashSet<String>, chunk: &HashSet<String>) -> f32 {
    if sent.is_empty() || chunk.is_empty() {
        return 0.0;
    }
    let shared = sent.iter().filter(|t| chunk.contains(*t)).count();
    shared as f32 / sent.len() as f32
}

fn content_terms(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| s.len() >= 4 && !is_stopword(s))
        .collect()
}

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "this" | "that" | "with" | "from" | "they" | "their" | "them" | "these" | "those"
            | "have" | "been" | "were" | "will" | "would" | "could" | "should" | "into"
            | "about" | "which" | "where" | "when" | "what" | "also" | "such" | "than"
            | "then" | "only" | "each" | "both" | "some" | "more" | "most" | "very"
    )
}
