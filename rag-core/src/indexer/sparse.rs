use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

const DEFAULT_VOCAB_SIZE: u32 = 65_536;

static STOPWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "a", "an", "and", "are", "as", "at", "be", "been", "being", "but", "by", "can", "could",
        "did", "do", "does", "for", "from", "had", "has", "have", "he", "her", "his", "if", "in",
        "into", "is", "it", "its", "may", "might", "must", "no", "not", "of", "on", "or", "our",
        "shall", "she", "should", "that", "the", "their", "there", "these", "they", "this",
        "those", "to", "was", "we", "were", "will", "with", "would", "you", "your",
    ]
    .into_iter()
    .collect()
});

#[derive(Debug, Clone, PartialEq)]
pub struct SparseVector {
    pub indices: Vec<u32>,
    pub values: Vec<f32>,
}

/// Deterministic native Rust BM25/sublinear-TF sparse vectorizer.
#[derive(Debug, Clone)]
pub struct SparseVectorizer {
    vocab_size: u32,
}

impl Default for SparseVectorizer {
    fn default() -> Self {
        Self {
            vocab_size: DEFAULT_VOCAB_SIZE,
        }
    }
}

impl SparseVectorizer {
    pub fn new(vocab_size: u32) -> Self {
        Self {
            vocab_size: vocab_size.max(1),
        }
    }

    pub fn vectorize(&self, text: &str) -> SparseVector {
        let mut bucket_tfs: BTreeMap<u32, u32> = BTreeMap::new();

        for token in tokenize(text) {
            let idx = fnv1a_hash(&token) % self.vocab_size;
            *bucket_tfs.entry(idx).or_insert(0) += 1;
        }

        let mut indices = Vec::with_capacity(bucket_tfs.len());
        let mut values = Vec::with_capacity(bucket_tfs.len());

        for (idx, tf) in bucket_tfs {
            indices.push(idx);
            values.push(1.0 + (tf as f32).ln());
        }

        SparseVector { indices, values }
    }
}

pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .filter(|tok| tok.len() > 1 && !STOPWORDS.contains(tok.as_str()))
        .collect()
}

/// Deterministic 64-bit FNV-1a hash folded to u32.
fn fnv1a_hash(token: &str) -> u32 {
    const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;

    let mut hash = FNV_OFFSET_BASIS;
    for byte in token.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    ((hash >> 32) ^ hash) as u32
}
