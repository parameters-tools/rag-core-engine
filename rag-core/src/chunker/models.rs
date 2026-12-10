use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElementType {
    Heading,
    Paragraph,
    Table,
    List,
    Code,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ParsedElement {
    pub element_id: String,
    #[serde(rename = "type")]
    pub element_type: ElementType,
    pub content: String,
    pub page_number: u32,
    pub section_path: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ParsedDocument {
    pub doc_id: Uuid,
    pub source_filename: String,
    pub sha256: String,
    pub elements: Vec<ParsedElement>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkRecord {
    pub chunk_id: Uuid,
    pub doc_id: Uuid,
    pub chunk_index: usize,
    pub content: String,
    pub token_count: usize,
    pub page_numbers: Vec<u32>,
    pub section_path: Vec<String>,
    pub element_types: Vec<ElementType>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkedDocument {
    pub doc_id: Uuid,
    pub source_filename: String,
    pub chunk_count: usize,
    pub chunks: Vec<ChunkRecord>,
}
