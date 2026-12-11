use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use rag_core::db::repository::BoxFuture;
use rag_core::generator::{
    ChatHistoryMessage, GenerateRequest, Generator, GeneratorConfig, LOW_CONFIDENCE_REFUSAL,
    LlmClient, NO_EVIDENCE_REFUSAL, build_contextual_query, pack_context, verify_citations,
};
use rag_core::indexer::{Embedder, SparseVector};
use rag_core::retriever::{
    HybridSearcher, Reranker, RerankerProvider, RetrieveFilters, RetrievedChunk, Retriever,
    RetrieverConfig,
};
use tiktoken_rs::cl100k_base;
use tokio::sync::mpsc;
use uuid::Uuid;

fn chunk(idx: usize, content: &str, rerank_score: Option<f32>) -> RetrievedChunk {
    RetrievedChunk {
        chunk_id: Uuid::new_v4(),
        doc_id: Uuid::new_v4(),
        source_filename: "spec.pdf".to_string(),
        section_path: vec![format!("Section {idx}")],
        page_numbers: vec![idx as u32 + 1],
        rrf_score: 0.03,
        rerank_score,
        content: content.to_string(),
        embedding: None,
    }
}

struct StubEmbedder;
impl Embedder for StubEmbedder {
    fn embed_batch<'a>(&'a self, texts: &'a [String]) -> BoxFuture<'a, Result<Vec<Vec<f32>>>> {
        Box::pin(async move { Ok(texts.iter().map(|_| vec![0.1; 4]).collect()) })
    }
}

struct StubSearcher {
    hits: Vec<RetrievedChunk>,
}

impl HybridSearcher for StubSearcher {
    fn hybrid_search(
        &self,
        _dense: Vec<f32>,
        _sparse: SparseVector,
        _filters: Option<RetrieveFilters>,
        _prefetch_limit: u64,
        _rrf_top_n: u64,
    ) -> BoxFuture<'_, Result<Vec<RetrievedChunk>>> {
        let out = self.hits.clone();
        Box::pin(async move { Ok(out) })
    }
}

struct PassThroughReranker;
impl Reranker for PassThroughReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        candidates: Vec<RetrievedChunk>,
    ) -> BoxFuture<'a, Result<Vec<RetrievedChunk>>> {
        Box::pin(async move { Ok(candidates) })
    }
}

struct MockLlm {
    calls: AtomicUsize,
    deltas: Vec<&'static str>,
}

impl LlmClient for MockLlm {
    fn stream_chat(
        &self,
        _system_prompt: String,
        _user_prompt: String,
    ) -> BoxFuture<'_, Result<mpsc::Receiver<Result<String>>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let deltas = self.deltas.clone();
        Box::pin(async move {
            let (tx, rx) = mpsc::channel(16);
            tokio::spawn(async move {
                for d in deltas {
                    let _ = tx.send(Ok(d.to_string())).await;
                }
            });
            Ok(rx)
        })
    }
}

#[test]
fn citation_verifier_detects_valid_and_hallucinated_indices() {
    let check = verify_citations(
        "The engine uses RRF [1] and cross-encoders [2][1]. Also see [5] and [0].",
        2,
    );
    assert_eq!(check.used_citations, vec![1, 2]);
    assert_eq!(check.hallucinated_citations, vec![0, 5]);
}

#[test]
fn context_packer_respects_max_context_tokens() {
    let bpe = cl100k_base().unwrap();
    let c1 = chunk(0, &"alpha ".repeat(30), Some(0.9));
    let c2 = chunk(1, &"beta ".repeat(30), Some(0.8));
    let c3 = chunk(2, &"gamma ".repeat(30), Some(0.7));

    // Budget allows roughly 1-2 chunks, not all 3
    let (packed, citations) = pack_context(&bpe, &[c1, c2, c3], 80);
    assert!(!citations.is_empty());
    assert!(citations.len() < 3);
    assert!(bpe.encode_ordinary(&packed).len() <= 80);
    assert_eq!(citations[0].id, 1);
}

#[tokio::test]
async fn short_circuits_without_calling_llm_when_no_evidence_found() {
    let retriever = Retriever::new(
        RetrieverConfig {
            reranker_provider: RerankerProvider::None,
            ..RetrieverConfig::default()
        },
        Arc::new(StubEmbedder),
        Arc::new(StubSearcher { hits: vec![] }),
        Arc::new(PassThroughReranker),
    );

    let llm = Arc::new(MockLlm {
        calls: AtomicUsize::new(0),
        deltas: vec!["should not run"],
    });
    let generator = Generator::new(GeneratorConfig::default(), retriever, llm.clone()).unwrap();

    let resp = generator
        .generate_sync(GenerateRequest {
            query: "Unknown topic".to_string(),
            messages: None,
            top_k: Some(5),
            filters: None,
            stream: Some(false),
        })
        .await
        .unwrap();

    assert!(resp.refused);
    assert_eq!(resp.answer, NO_EVIDENCE_REFUSAL);
    assert!(resp.citations.is_empty());
    assert_eq!(llm.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn short_circuits_when_top_rerank_score_is_below_confidence_gate() {
    let weak_chunk = chunk(0, "weakly related text", Some(0.21));
    let retriever = Retriever::new(
        RetrieverConfig {
            reranker_provider: RerankerProvider::Tei,
            reranker_min_score: 0.10,
            ..RetrieverConfig::default()
        },
        Arc::new(StubEmbedder),
        Arc::new(StubSearcher {
            hits: vec![weak_chunk],
        }),
        Arc::new(PassThroughReranker),
    );

    let llm = Arc::new(MockLlm {
        calls: AtomicUsize::new(0),
        deltas: vec!["should not run"],
    });
    let generator = Generator::new(
        GeneratorConfig {
            min_rerank_score: 0.30,
            ..GeneratorConfig::default()
        },
        retriever,
        llm.clone(),
    )
    .unwrap();

    let resp = generator
        .generate_sync(GenerateRequest {
            query: "Specific detail".to_string(),
            messages: None,
            top_k: Some(5),
            filters: None,
            stream: Some(false),
        })
        .await
        .unwrap();

    assert!(resp.refused);
    assert_eq!(resp.answer, LOW_CONFIDENCE_REFUSAL);
    assert_eq!(llm.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn generates_grounded_answer_and_verifies_citations() {
    let strong_chunk = chunk(0, "Axum handles multipart streaming.", Some(0.88));
    let retriever = Retriever::new(
        RetrieverConfig {
            reranker_provider: RerankerProvider::Tei,
            reranker_min_score: 0.20,
            ..RetrieverConfig::default()
        },
        Arc::new(StubEmbedder),
        Arc::new(StubSearcher {
            hits: vec![strong_chunk],
        }),
        Arc::new(PassThroughReranker),
    );

    let llm = Arc::new(MockLlm {
        calls: AtomicUsize::new(0),
        deltas: vec!["Axum streams ", "multipart uploads [1]."],
    });
    let generator = Generator::new(GeneratorConfig::default(), retriever, llm.clone()).unwrap();

    let resp = generator
        .generate_sync(GenerateRequest {
            query: "How are uploads handled?".to_string(),
            messages: Some(vec![ChatHistoryMessage {
                role: "user".to_string(),
                content: "Explain Block 1".to_string(),
            }]),
            top_k: Some(5),
            filters: None,
            stream: Some(false),
        })
        .await
        .unwrap();

    assert!(!resp.refused);
    assert_eq!(resp.answer, "Axum streams multipart uploads [1].");
    assert_eq!(resp.citations.len(), 1);
    assert_eq!(resp.used_citations, vec![1]);
    assert!(resp.hallucinated_citations.is_empty());
    assert_eq!(llm.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn contextualizes_multi_turn_follow_up_query() {
    let history = vec![
        ChatHistoryMessage {
            role: "user".to_string(),
            content: "Explain Block 1 of the RAG ingestion pipeline.".to_string(),
        },
        ChatHistoryMessage {
            role: "assistant".to_string(),
            content: "Block 1 streams uploads in Rust.".to_string(),
        },
    ];
    let q = build_contextual_query("How does that handle backpressure?", Some(&history));
    assert!(q.contains("Explain Block 1"));
    assert!(q.contains("How does that handle backpressure?"));
}

#[test]
fn renumbers_and_sorts_adjacent_citations_and_reassigns_weak_ones() {
    use rag_core::generator::citations::verify_and_renumber_citations;
    use rag_core::generator::prompt::SourceCitation;

    let sources = vec![
        SourceCitation {
            id: 1,
            chunk_id: uuid::Uuid::new_v4(),
            doc_id: uuid::Uuid::new_v4(),
            source_filename: "paper.pdf".into(),
            section_path: vec!["II. Related Work".into()],
            page_numbers: vec![2],
            rerank_score: Some(0.9),
            content: "Recurrent and convolutional neural networks have been explored for sequence modeling.".into(),
        },
        SourceCitation {
            id: 2,
            chunk_id: uuid::Uuid::new_v4(),
            doc_id: uuid::Uuid::new_v4(),
            source_filename: "paper.pdf".into(),
            section_path: vec!["Abstract".into()],
            page_numbers: vec![1],
            rerank_score: Some(0.8),
            content: "We propose Average Is All You Need using exponential moving average decay.".into(),
        },
        SourceCitation {
            id: 3,
            chunk_id: uuid::Uuid::new_v4(),
            doc_id: uuid::Uuid::new_v4(),
            source_filename: "paper.pdf".into(),
            section_path: vec!["III. Method".into()],
            page_numbers: vec![3],
            rerank_score: Some(0.85),
            content: "Attention cost drops from quadratic O(n^2) to linear O(n) via EMA.".into(),
        },
        SourceCitation {
            id: 4,
            chunk_id: uuid::Uuid::new_v4(),
            doc_id: uuid::Uuid::new_v4(),
            source_filename: "paper.pdf".into(),
            section_path: vec!["IV. Experiments".into()],
            page_numbers: vec![4],
            rerank_score: Some(0.75),
            content: "Experiments confirm constant O(1) memory per decoding step.".into(),
        },
    ];

    // Sentence 1 wrongly cites [1] (Related Work) despite talking about exponential moving average decay ([2]).
    // Sentence 2 cites [4][3] out of order.
    let answer = "The paper introduces exponential moving average decay [1]. It achieves linear complexity and constant memory per decoding step [4][3].";
    let res = verify_and_renumber_citations(answer, &sources);

    // [1] should be reassigned to source 2 ("Abstract"), then renumbered to [1];
    // [4] and [3] appear next, so 4 -> [2] and 3 -> [3], sorted as [2][3] after renumbering.
    assert_eq!(res.used_citations, vec![1, 2, 3]);
    assert_eq!(res.sources.len(), 3);
    assert_eq!(res.sources[0].section_path, vec!["Abstract"]);
    assert!(res.answer.contains("[1]."));
    assert!(res.answer.contains("[2][3]."));
    assert!(!res.answer.contains("[4]"));
}
