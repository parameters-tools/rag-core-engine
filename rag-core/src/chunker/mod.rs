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
    split_paragraph_with_overlap,
};

#[derive(Debug, Clone)]
pub struct ChunkConfig {
    pub max_chunk_tokens: usize,
    pub chunk_overlap_tokens: usize,
    pub min_chunk_tokens: usize,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self {
            max_chunk_tokens: 512,
            chunk_overlap_tokens: 50,
            min_chunk_tokens: 64,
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
                    let elem_tokens = count_tokens(&self.bpe, trimmed);
                    if elem_tokens <= body_budget {
                        if !buf.is_empty() && !self.fits_with(&buf, trimmed, body_budget) {
                            self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                        }
                        buf.push(trimmed, element.page_number, element.element_type.clone());
                    } else {
                        self.flush_buffer(doc, &active_section, &mut buf, &mut chunks);
                        for piece in split_paragraph_with_overlap(
                            &self.bpe,
                            trimmed,
                            body_budget,
                            self.config.chunk_overlap_tokens,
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
