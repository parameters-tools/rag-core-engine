pub mod csv;

use std::path::Path;

use anyhow::{Context, Result, bail};
use tokio::fs;
use uuid::Uuid;

use crate::chunker::{ElementType, ParsedDocument, ParsedElement};

pub use self::csv::{parse_csv_bytes, parse_csv_to_file};

pub async fn parse_txt_to_file(
    raw_path: &Path,
    parsed_path: &Path,
    doc_id: Uuid,
    source_filename: &str,
    sha256: &str,
) -> Result<()> {
    let text = fs::read_to_string(raw_path)
        .await
        .with_context(|| format!("failed to read text file {}", raw_path.display()))?;

    let mut elements = Vec::new();
    for (idx, para) in text.split("\n\n").enumerate() {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        elements.push(ParsedElement {
            element_id: format!("{doc_id}:{idx}"),
            element_type: ElementType::Paragraph,
            content: trimmed.to_string(),
            page_number: 1,
            section_path: vec!["Document".to_string()],
        });
    }

    if elements.is_empty() {
        bail!("text file contains no non-empty content");
    }

    let doc = ParsedDocument {
        doc_id,
        source_filename: source_filename.to_string(),
        sha256: sha256.to_string(),
        elements,
    };

    write_parsed_atomic(parsed_path, &doc).await
}

pub(crate) async fn write_parsed_atomic(output_path: &Path, doc: &ParsedDocument) -> Result<()> {
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent).await?;
    }
    let tmp_path = output_path.with_extension("json.tmp");
    let serialized = serde_json::to_string_pretty(doc)?;
    fs::write(&tmp_path, serialized).await?;
    fs::rename(&tmp_path, output_path).await?;
    Ok(())
}
