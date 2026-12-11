use std::time::Instant;

use rag_core::chunker::{ChunkConfig, Chunker, ElementType, ParsedDocument, ParsedElement};
use rag_core::indexer::SparseVectorizer;
use rag_core::parser::parse_csv_bytes;
use rag_core::retriever::{RetrievedChunk, reciprocal_rank_fusion};
use uuid::Uuid;

fn main() {
    println!("=== rag-core Rust Microbenchmarks (release) ===");

    // 1. Native CSV Parser (1,000 rows x 6 cols)
    let mut csv_data = String::from("id,service,region,latency_ms,status,notes\n");
    for i in 0..1_000 {
        csv_data.push_str(&format!(
            "{i},rag-api,us-east-1,{},OK,row payload benchmark entry {i}\n",
            (i % 45) + 5
        ));
    }
    let csv_bytes = csv_data.as_bytes();
    let doc_id = Uuid::new_v4();
    let iters = 100;
    let t0 = Instant::now();
    let mut total_elems = 0usize;
    for _ in 0..iters {
        let parsed = parse_csv_bytes(csv_bytes, doc_id, "bench.csv", "deadbeef").unwrap();
        total_elems += parsed.elements.len();
    }
    let csv_elapsed = t0.elapsed();
    let csv_mb_s =
        (csv_bytes.len() as f64 * iters as f64) / (1024.0 * 1024.0) / csv_elapsed.as_secs_f64();
    println!(
        "csv_parse_1000_rows: avg={:.3}ms throughput={:.2} MB/s (elements={})",
        csv_elapsed.as_secs_f64() * 1000.0 / iters as f64,
        csv_mb_s,
        total_elems / iters
    );

    // 2. Structure-Aware Chunker (200 elements, ~24k tokens)
    let chunker = Chunker::new(ChunkConfig::default()).unwrap();
    let mut elements = Vec::with_capacity(200);
    for i in 0..200 {
        let section = vec![format!("Chapter {}", (i / 20) + 1), format!("Section {}", (i / 5) + 1)];
        if i % 5 == 0 {
            elements.push(ParsedElement {
                element_id: format!("el-{i}"),
                element_type: ElementType::Heading,
                content: format!("## Section {}", (i / 5) + 1),
                page_number: (i as u32 / 10) + 1,
                section_path: section,
            });
        } else if i % 10 == 3 {
            elements.push(ParsedElement {
                element_id: format!("el-{i}"),
                element_type: ElementType::Table,
                content: "| Metric | Value | Unit |\n|---|---|---|\n| P50 | 12 | ms |\n| P95 | 38 | ms |".to_string(),
                page_number: (i as u32 / 10) + 1,
                section_path: section,
            });
        } else {
            elements.push(ParsedElement {
                element_id: format!("el-{i}"),
                element_type: ElementType::Paragraph,
                content: "The ingestion orchestrator streams multipart chunks directly to disk while computing SHA-256 incrementally. Bounded semaphore concurrency protects downstream workers from memory exhaustion.".repeat(2),
                page_number: (i as u32 / 10) + 1,
                section_path: section,
            });
        }
    }
    let parsed_doc = ParsedDocument {
        doc_id,
        source_filename: "bench.pdf".to_string(),
        sha256: "deadbeef".to_string(),
        elements,
    };

    let chunk_iters = 20;
    let t1 = Instant::now();
    let mut total_chunks = 0usize;
    let mut total_tokens = 0usize;
    let mut max_observed_tokens = 0usize;
    for _ in 0..chunk_iters {
        let out = chunker.chunk_document(&parsed_doc);
        total_chunks += out.chunk_count;
        for c in &out.chunks {
            total_tokens += c.token_count;
            max_observed_tokens = max_observed_tokens.max(c.token_count);
        }
    }
    let chunk_elapsed = t1.elapsed();
    let tokens_per_sec = total_tokens as f64 / chunk_elapsed.as_secs_f64();
    println!(
        "chunker_200_elements: avg={:.3}ms chunks={} tokens_per_sec={:.0} max_chunk_tokens={}",
        chunk_elapsed.as_secs_f64() * 1000.0 / chunk_iters as f64,
        total_chunks / chunk_iters,
        tokens_per_sec,
        max_observed_tokens
    );

    // 3. Sparse BM25 Vectorizer
    let vectorizer = SparseVectorizer::default();
    let sample_chunk = "Document: architecture.pdf | Section: Ingestion > Backpressure\n\n\
        The Rust Axum API streams multipart uploads incrementally while computing SHA-256 digests \
        and enforcing bounded concurrency via a Tokio mpsc channel and Semaphore.";
    let sv_iters = 10_000;
    let t2 = Instant::now();
    let mut nnz_sum = 0usize;
    for _ in 0..sv_iters {
        let sv = vectorizer.vectorize(sample_chunk);
        nnz_sum += sv.indices.len();
    }
    let sv_elapsed = t2.elapsed();
    println!(
        "sparse_vectorizer: avg={:.3}us throughput={:.0} docs/s avg_nnz={}",
        sv_elapsed.as_secs_f64() * 1_000_000.0 / sv_iters as f64,
        sv_iters as f64 / sv_elapsed.as_secs_f64(),
        nnz_sum / sv_iters
    );

    // 4. Reciprocal Rank Fusion (50 dense + 50 sparse)
    let make_hits = |offset: usize| -> Vec<RetrievedChunk> {
        (0..50)
            .map(|i| RetrievedChunk {
                chunk_id: Uuid::from_u128((i + offset) as u128 + 1),
                doc_id,
                source_filename: "bench.pdf".to_string(),
                section_path: vec!["Sec".to_string()],
                page_numbers: vec![1],
                rrf_score: 0.0,
                rerank_score: None,
                content: "content".to_string(),
                embedding: None,
            })
            .collect()
    };
    let dense_hits = make_hits(0);
    let sparse_hits = make_hits(25);
    let rrf_iters = 10_000;
    let t3 = Instant::now();
    let mut fused_len = 0usize;
    for _ in 0..rrf_iters {
        let fused = reciprocal_rank_fusion(&dense_hits, &sparse_hits, 60.0);
        fused_len = fused.len();
    }
    let rrf_elapsed = t3.elapsed();
    println!(
        "rrf_fusion_50x50: avg={:.3}us throughput={:.0} fusions/s fused_candidates={}",
        rrf_elapsed.as_secs_f64() * 1_000_000.0 / rrf_iters as f64,
        rrf_iters as f64 / rrf_elapsed.as_secs_f64(),
        fused_len
    );
}
