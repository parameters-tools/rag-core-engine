use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

static CITATION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(\d+)\]").expect("valid citation regex"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitationCheck {
    pub used_citations: Vec<usize>,
    pub hallucinated_citations: Vec<usize>,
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
