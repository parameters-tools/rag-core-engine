pub mod models;
pub mod splitter;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use tiktoken_rs::{CoreBPE, cl100k_base};
use tokio::fs;
use uuid::Uuid;

pub use models::{ChunkRecord, ChunkedDocument, ElementType, ParsedDocument, ParsedElement};
use splitter::{
    count_tokens, format_breadcrumb, split_code_block, split_markdown_table,
    split_paragraph_with_overlap, split_sentences, tail_overlap_sentences,
};

#[derive(Debug, Clone)]
pub struct ChunkConfig {
    pub max_chunk_tokens: usize,
    pub chunk_overlap_tokens: usize,
    pub min_chunk_tokens: usize,
    pub overlap_ratio: f32,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self {
            max_chunk_tokens: 512,
            chunk_overlap_tokens: 50,
            min_chunk_tokens: 64,
            overlap_ratio: 0.15,
        }
    }
}

#[derive(Clone)]
pub struct Chunker {
    config: ChunkConfig,
    bpe: Arc<CoreBPE>,
}

impl Chunker {
    pub fn new(config: ChunkConfig) -> Result<Self> {
        let bpe = cl100k_base().context("failed to initialize cl100k_base BPE tokenizer")?;
        Ok(Self {
            config,
            bpe: Arc::new(bpe),
        })
    }

    pub fn config(&self) -> &ChunkConfig {
        &self.config
    }

    pub fn count_tokens(&self, text: &str) -> usize {
        count_tokens(&self.bpe, text)
    }

    /// Reads a Block 1 parsed JSON file, chunks it, and writes the Block 2
    /// output atomically to `chunks_path`.
    pub async fn chunk_file(&self, parsed_path: &Path, chunks_path: &Path) -> Result<ChunkedDocument> {
        let raw_json = fs::read_to_string(parsed_path)
            .await
            .with_context(|| format!("failed to read parsed artifact {}", parsed_path.display()))?;
        let parsed: ParsedDocument = serde_json::from_str(&raw_json)
            .with_context(|| format!("failed to deserialize parsed artifact {}", parsed_path.display()))?;

        // Offload CPU-bound BPE tokenization/splitting from the async executor.
        let chunker = self.clone();
        let chunked = tokio::task::spawn_blocking(move || chunker.chunk_document(&parsed))
            .await
            .context("chunker blocking task panicked")?;

        write_json_atomic(chunks_path, &chunked).await?;
        Ok(chunked)
    }

    pub fn chunk_document(&self, doc: &ParsedDocument) -> ChunkedDocument {
        let mut chunks: Vec<ChunkRecord> = Vec::new();
        let mut active_section: Option<Vec<String>> = None;
        let mut buf = ChunkBuffer::default();

        for element in &doc.elements {
            let trimmed = element.content.trim();
            if trimmed.is_empty() {
                continue;
            }

            // Flush immediately whenever section_path changes so we never merge across sections.
            if active_section.as_ref() != Some(&element.section_path) {
                self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                active_section = Some(element.section_path.clone());
            }

            let section = active_section.as_deref().unwrap_or(&[]);
            let breadcrumb = format_breadcrumb(&doc.source_filename, section);
            let breadcrumb_tokens = count_tokens(&self.bpe, &breadcrumb);
            let body_budget = self
                .config
                .max_chunk_tokens
                .saturating_sub(breadcrumb_tokens)
                .max(1);

            match element.element_type {
                ElementType::Table => {
                    let elem_tokens = count_tokens(&self.bpe, trimmed);
                    if elem_tokens <= body_budget {
                        if !buf.is_empty() && !self.fits_with(&buf, trimmed, body_budget) {
                            self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                        }
                        buf.push(trimmed, element.page_number, ElementType::Table);
                    } else {
                        self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                        for piece in split_markdown_table(&self.bpe, trimmed, body_budget) {
                            self.emit_single(
                                doc,
                                section,
                                &piece,
                                &[element.page_number],
                                &[ElementType::Table],
                                &mut chunks,
                            );
                        }
                    }
                }
                ElementType::Code => {
                    let elem_tokens = count_tokens(&self.bpe, trimmed);
                    if elem_tokens <= body_budget {
                        if !buf.is_empty() && !self.fits_with(&buf, trimmed, body_budget) {
                            self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                        }
                        buf.push(trimmed, element.page_number, ElementType::Code);
                    } else {
                        self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                        for piece in split_code_block(&self.bpe, trimmed, body_budget) {
                            self.emit_single(
                                doc,
                                section,
                                &piece,
                                &[element.page_number],
                                &[ElementType::Code],
                                &mut chunks,
                            );
                        }
                    }
                }
                ElementType::Heading | ElementType::Paragraph | ElementType::List => {
                    let effective_overlap = self
                        .config
                        .chunk_overlap_tokens
                        .max(((body_budget as f32) * self.config.overlap_ratio).round() as usize)
                        .min(body_budget / 2);

                    let elem_tokens = count_tokens(&self.bpe, trimmed);
                    let ends_mid_sentence = !buf.is_empty() && !buf.ends_with_sentence();

                    if ends_mid_sentence && element.element_type == ElementType::Paragraph {
                        // Previous block in this section ended mid-sentence; merge with a space
                        // and split on sentence boundaries if the combined text exceeds budget.
                        let mut merged_pages = buf.pages.clone();
                        merged_pages.insert(element.page_number);
                        let mut merged_types = buf.element_types.clone();
                        if !merged_types.contains(&ElementType::Paragraph) {
                            merged_types.push(ElementType::Paragraph);
                        }
                        let combined = format!("{} {}", buf.joined_body(), trimmed);
                        buf.clear();

                        if count_tokens(&self.bpe, &combined) <= body_budget {
                            buf.parts.push(combined);
                            buf.pages = merged_pages;
                            buf.element_types = merged_types;
                        } else {
                            let pieces = split_paragraph_with_overlap(
                                &self.bpe,
                                &combined,
                                body_budget,
                                effective_overlap,
                            );
                            let page_vec: Vec<u32> = merged_pages.into_iter().collect();
                            for (idx, piece) in pieces.iter().enumerate() {
                                if idx + 1 < pieces.len() {
                                    self.emit_single(
                                        doc,
                                        section,
                                        piece,
                                        &page_vec,
                                        &merged_types,
                                        &mut chunks,
                                    );
                                } else {
                                    // Keep the last sentence-aligned piece in buf so following
                                    // paragraphs in the same section can pack with it.
                                    buf.parts.push(piece.clone());
                                    for &p in &page_vec {
                                        buf.pages.insert(p);
                                    }
                                    buf.element_types = merged_types.clone();
                                }
                            }
                        }
                    } else if elem_tokens <= body_budget {
                        if !buf.is_empty() && !self.fits_with(&buf, trimmed, body_budget) {
                            let prev_body = buf.joined_body();
                            let prev_page = *buf.pages.iter().next_back().unwrap_or(&element.page_number);
                            self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);

                            // Carry ~15% sentence overlap into the next chunk in the same section.
                            let sents = split_sentences(&prev_body);
                            let overlap = tail_overlap_sentences(&self.bpe, &sents, effective_overlap);
                            if !overlap.is_empty() {
                                let overlap_text = overlap.join(" ");
                                if count_tokens(&self.bpe, &format!("{overlap_text}\n\n{trimmed}")) <= body_budget {
                                    buf.push(&overlap_text, prev_page, ElementType::Paragraph);
                                }
                            }
                        }
                        buf.push(trimmed, element.page_number, element.element_type.clone());
                    } else {
                        self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                        for piece in split_paragraph_with_overlap(
                            &self.bpe,
                            trimmed,
                            body_budget,
                            effective_overlap,
                        ) {
                            self.emit_single(
                                doc,
                                section,
                                &piece,
                                &[element.page_number],
                                std::slice::from_ref(&element.element_type),
                                &mut chunks,
                            );
                        }
                    }
                }
            }
        }

        self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);

        ChunkedDocument {
            doc_id: doc.doc_id,
            source_filename: doc.source_filename.clone(),
            chunk_count: chunks.len(),
            chunks,
        }
    }

    fn fits_with(&self, buf: &ChunkBuffer, next_text: &str, body_budget: usize) -> bool {
        let candidate = if buf.parts.is_empty() {
            next_text.to_string()
        } else {
            format!("{}\n\n{}", buf.joined_body(), next_text)
        };
        count_tokens(&self.bpe, &candidate) <= body_budget
    }

    fn flush_buffer(
        &self,
        doc: &ParsedDocument,
        active_section: &Option<Vec<String>>,
        buf: &mut ChunkBuffer,
        chunks: &mut Vec<ChunkRecord>,
    ) {
        if buf.is_empty() {
            return;
        }
        let section = active_section.as_deref().unwrap_or(&[]);
        let body = buf.joined_body();
        let pages: Vec<u32> = buf.pages.iter().copied().collect();
        let types = buf.element_types.clone();
        buf.clear();

        self.emit_single(doc, section, &body, &pages, &types, chunks);
    }

    fn emit_single(
        &self,
        doc: &ParsedDocument,
        section_path: &[String],
        body: &str,
        page_numbers: &[u32],
        element_types: &[ElementType],
        chunks: &mut Vec<ChunkRecord>,
    ) {
        let breadcrumb = format_breadcrumb(&doc.source_filename, section_path);
        let content = format!("{breadcrumb}{body}");
        let token_count = count_tokens(&self.bpe, &content);
        let chunk_index = chunks.len();

        chunks.push(ChunkRecord {
            chunk_id: Uuid::new_v4(),
            doc_id: doc.doc_id,
            chunk_index,
            content,
            token_count,
            page_numbers: page_numbers.to_vec(),
            section_path: section_path.to_vec(),
            element_types: element_types.to_vec(),
        });
    }
}

#[derive(Default)]
struct ChunkBuffer {
    parts: Vec<String>,
    pages: BTreeSet<u32>,
    element_types: Vec<ElementType>,
}

impl ChunkBuffer {
    fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    fn push(&mut self, text: &str, page: u32, elem_type: ElementType) {
        self.parts.push(text.to_string());
        self.pages.insert(page);
        if !self.element_types.contains(&elem_type) {
            self.element_types.push(elem_type);
        }
    }

    fn joined_body(&self) -> String {
        self.parts.join("\n\n")
    }

    fn ends_with_sentence(&self) -> bool {
        let Some(last) = self.parts.last() else {
            return true;
        };
        let t = last.trim_end();
        t.ends_with('.') || t.ends_with('?') || t.ends_with('!') || t.ends_with(':') || t.ends_with(';')
    }

    fn clear(&mut self) {
        self.parts.clear();
        self.pages.clear();
        self.element_types.clear();
    }
}

async fn write_json_atomic(output_path: &Path, doc: &ChunkedDocument) -> Result<()> {
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent).await?;
    }
    let tmp_path = output_path.with_extension("json.tmp");
    let serialized = serde_json::to_string_pretty(doc)?;
    fs::write(&tmp_path, serialized).await?;
    fs::rename(&tmp_path, output_path).await?;
    Ok(())
}
