use rag_core::chunker::{ChunkConfig, Chunker, ChunkedDocument, ElementType, ParsedDocument, ParsedElement};
use uuid::Uuid;

fn make_doc(elements: Vec<ParsedElement>) -> ParsedDocument {
    ParsedDocument {
        doc_id: Uuid::new_v4(),
        source_filename: "spec.pdf".to_string(),
        sha256: "deadbeef".to_string(),
        elements,
    }
}

fn elem(
    idx: usize,
    element_type: ElementType,
    content: &str,
    page_number: u32,
    section_path: &[&str],
) -> ParsedElement {
    ParsedElement {
        element_id: format!("el-{idx}"),
        element_type,
        content: content.to_string(),
        page_number,
        section_path: section_path.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn flushes_on_section_boundary_and_injects_breadcrumb() {
    let chunker = Chunker::new(ChunkConfig {
        max_chunk_tokens: 512,
        chunk_overlap_tokens: 50,
        min_chunk_tokens: 64,
        ..ChunkConfig::default()
    })
    .unwrap();

    let doc = make_doc(vec![
        elem(0, ElementType::Heading, "# Architecture", 1, &["Architecture"]),
        elem(1, ElementType::Paragraph, "Overview paragraph.", 1, &["Architecture"]),
        elem(2, ElementType::Paragraph, "Continued on page 2.", 2, &["Architecture"]),
        elem(3, ElementType::Heading, "## Ingestion", 2, &["Architecture", "Ingestion"]),
        elem(4, ElementType::Paragraph, "Streaming upload details.", 2, &["Architecture", "Ingestion"]),
    ]);

    let out = chunker.chunk_document(&doc);
    assert_eq!(out.chunk_count, 2);
    assert_eq!(out.chunks.len(), 2);

    let c0 = &out.chunks[0];
    assert_eq!(c0.chunk_index, 0);
    assert!(c0.content.starts_with("Document: spec.pdf | Section: Architecture\n\n"));
    assert_eq!(c0.page_numbers, vec![1, 2]);
    assert_eq!(c0.section_path, vec!["Architecture"]);
    assert_eq!(c0.element_types, vec![ElementType::Heading, ElementType::Paragraph]);
    assert!(c0.token_count <= 512);

    let c1 = &out.chunks[1];
    assert_eq!(c1.chunk_index, 1);
    assert!(c1.content.starts_with("Document: spec.pdf | Section: Architecture > Ingestion\n\n"));
    assert_eq!(c1.page_numbers, vec![2]);
    assert_eq!(c1.section_path, vec!["Architecture", "Ingestion"]);
    assert!(!c1.content.contains("Overview paragraph"));
}

#[test]
fn keeps_tables_intact_when_within_budget() {
    let chunker = Chunker::new(ChunkConfig {
        max_chunk_tokens: 120,
        chunk_overlap_tokens: 20,
        min_chunk_tokens: 16,
        ..ChunkConfig::default()
    })
    .unwrap();

    let table = "| Col A | Col B |\n|---|---|\n| 1 | alpha |\n| 2 | beta |";
    let filler = "This is a moderately sized introductory paragraph that fills some tokens before the table appears in the document.";

    let doc = make_doc(vec![
        elem(0, ElementType::Paragraph, filler, 1, &["Data"]),
        elem(1, ElementType::Paragraph, filler, 1, &["Data"]),
        elem(2, ElementType::Paragraph, filler, 1, &["Data"]),
        elem(3, ElementType::Table, table, 1, &["Data"]),
    ]);

    let out = chunker.chunk_document(&doc);
    let table_chunks: Vec<_> = out
        .chunks
        .iter()
        .filter(|c| c.element_types.contains(&ElementType::Table))
        .collect();

    assert_eq!(table_chunks.len(), 1);
    assert!(table_chunks[0].content.contains(table));
    assert!(table_chunks[0].token_count <= 120);
}

#[test]
fn splits_oversized_table_repeating_header_rows() {
    let chunker = Chunker::new(ChunkConfig {
        max_chunk_tokens: 90,
        chunk_overlap_tokens: 10,
        min_chunk_tokens: 16,
        ..ChunkConfig::default()
    })
    .unwrap();

    let mut rows = vec![
        "| ID | Name | Description |".to_string(),
        "|---|---|---|".to_string(),
    ];
    for i in 0..18 {
        rows.push(format!("| {i} | item_{i} | detailed row payload value number {i} |"));
    }
    let big_table = rows.join("\n");

    let doc = make_doc(vec![elem(0, ElementType::Table, &big_table, 3, &["Appendix", "Metrics"])]);

    let out = chunker.chunk_document(&doc);
    assert!(out.chunk_count > 1, "oversized table should be split");

    for chunk in &out.chunks {
        assert!(chunk.token_count <= 90, "token_count {} exceeded 90", chunk.token_count);
        assert!(chunk.content.contains("| ID | Name | Description |"));
        assert!(chunk.content.contains("|---|---|---|"));
        assert_eq!(chunk.element_types, vec![ElementType::Table]);
        assert_eq!(chunk.page_numbers, vec![3]);
    }
}

#[test]
fn splits_oversized_code_block_preserving_fences() {
    let chunker = Chunker::new(ChunkConfig {
        max_chunk_tokens: 80,
        chunk_overlap_tokens: 10,
        min_chunk_tokens: 16,
        ..ChunkConfig::default()
    })
    .unwrap();

    let mut lines = vec!["```rust".to_string()];
    for i in 0..25 {
        lines.push(format!("let value_{i} = compute_something({i});"));
    }
    lines.push("```".to_string());
    let code = lines.join("\n");

    let doc = make_doc(vec![elem(0, ElementType::Code, &code, 4, &["Examples"])]);

    let out = chunker.chunk_document(&doc);
    assert!(out.chunk_count > 1);
    for chunk in &out.chunks {
        assert!(chunk.token_count <= 80, "token_count {} exceeded 80", chunk.token_count);
        assert!(chunk.content.contains("```rust"));
        assert!(chunk.content.trim_end().ends_with("```"));
    }
}

#[test]
fn splits_long_paragraph_with_sentence_overlap_within_budget() {
    let chunker = Chunker::new(ChunkConfig {
        max_chunk_tokens: 85,
        chunk_overlap_tokens: 20,
        min_chunk_tokens: 16,
        ..ChunkConfig::default()
    })
    .unwrap();

    let long_para = (0..14)
        .map(|i| format!("Sentence number {i} describes an important ingestion pipeline invariant."))
        .collect::<Vec<_>>()
        .join(" ");

    let doc = make_doc(vec![elem(0, ElementType::Paragraph, &long_para, 5, &["Pipeline"])]);
    let out = chunker.chunk_document(&doc);

    assert!(out.chunk_count >= 2);
    for chunk in &out.chunks {
        assert!(chunk.token_count <= 85, "token_count {} exceeded 85", chunk.token_count);
    }

    // Verify sliding overlap: at least one sentence from the end of chunk 0 appears in chunk 1.
    let c0 = &out.chunks[0].content;
    let c1 = &out.chunks[1].content;
    let has_overlap = (0..14).any(|i| {
        let marker = format!("Sentence number {i} describes");
        c0.contains(&marker) && c1.contains(&marker)
    });
    assert!(has_overlap, "expected sentence overlap between consecutive chunks");
}

#[test]
fn skips_empty_elements_and_sections() {
    let chunker = Chunker::new(ChunkConfig::default()).unwrap();
    let doc = make_doc(vec![
        elem(0, ElementType::Paragraph, "   \n  ", 1, &["Empty"]),
        elem(1, ElementType::Paragraph, "", 1, &["Empty"]),
        elem(2, ElementType::Paragraph, "Actual content.", 2, &["Valid"]),
    ]);

    let out = chunker.chunk_document(&doc);
    assert_eq!(out.chunk_count, 1);
    assert_eq!(out.chunks[0].section_path, vec!["Valid"]);
}

#[tokio::test]
async fn chunk_file_writes_valid_atomic_json_contract() {
    let dir = tempfile::tempdir().unwrap();
    let parsed_path = dir.path().join("parsed.json");
    let chunks_path = dir.path().join("chunks").join("out.json");

    let doc = make_doc(vec![
        elem(0, ElementType::Heading, "# Title", 1, &["Title"]),
        elem(1, ElementType::List, "- Bullet one", 1, &["Title"]),
    ]);
    tokio::fs::write(&parsed_path, serde_json::to_vec(&doc).unwrap())
        .await
        .unwrap();

    let chunker = Chunker::new(ChunkConfig::default()).unwrap();
    let result = chunker.chunk_file(&parsed_path, &chunks_path).await.unwrap();
    assert_eq!(result.chunk_count, 1);

    let disk_json = tokio::fs::read_to_string(&chunks_path).await.unwrap();
    let roundtrip: ChunkedDocument = serde_json::from_str(&disk_json).unwrap();
    assert_eq!(roundtrip.doc_id, doc.doc_id);
    assert_eq!(roundtrip.chunk_count, 1);
    assert_eq!(roundtrip.chunks[0].chunk_index, 0);
}

#[test]
fn never_ends_chunk_mid_sentence_and_carries_overlap() {
    let chunker = Chunker::new(ChunkConfig {
        max_chunk_tokens: 75,
        chunk_overlap_tokens: 10,
        min_chunk_tokens: 16,
        overlap_ratio: 0.15,
    })
    .unwrap();

    // First element ends mid-sentence; second element completes it and adds more sentences.
    let doc = make_doc(vec![
        elem(
            0,
            ElementType::Paragraph,
            "The Transformer architecture materializes a full attention matrix that scales",
            1,
            &["I. Introduction"],
        ),
        elem(
            1,
            ElementType::Paragraph,
            "quadratically with sequence length and consumes substantial GPU memory during long-context generation. Exponential moving decay avoids this quadratic matrix completely while keeping full training parallelism. Inference runs in constant memory per step across arbitrarily long sequences. Empirical benchmarks demonstrate a significant speedup over standard attention baselines across all tested lengths.",
            1,
            &["I. Introduction"],
        ),
    ]);

    let out = chunker.chunk_document(&doc);
    assert!(out.chunk_count >= 2);
    for chunk in &out.chunks {
        let trimmed = chunk.content.trim_end();
        assert!(
            trimmed.ends_with('.') || trimmed.ends_with('?') || trimmed.ends_with('!'),
            "chunk ended mid-sentence: {}",
            chunk.content
        );
    }
}
