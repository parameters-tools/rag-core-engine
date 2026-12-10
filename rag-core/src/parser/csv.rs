use std::path::Path;

use anyhow::{Context, Result, bail};
use tokio::fs;
use uuid::Uuid;

use crate::chunker::{ElementType, ParsedDocument, ParsedElement};

const ROWS_PER_TABLE_ELEMENT: usize = 25;

pub fn parse_csv_bytes(
    bytes: &[u8],
    doc_id: Uuid,
    source_filename: &str,
    sha256: &str,
) -> Result<ParsedDocument> {
    let mut reader = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(bytes);

    let mut all_rows: Vec<Vec<String>> = Vec::new();
    for rec in reader.records() {
        let record = rec.context("failed to parse CSV record")?;
        let row: Vec<String> = record.iter().map(sanitize_cell).collect();
        if row.iter().any(|c| !c.is_empty()) {
            all_rows.push(row);
        }
    }

    if all_rows.is_empty() {
        bail!("CSV file contains no non-empty rows");
    }

    let headers = &all_rows[0];
    let col_count = headers.len().max(1);
    let header_line = format_md_row(headers, col_count);
    let sep_line = format!("|{}|", vec!["---"; col_count].join("|"));

    let data_rows = &all_rows[1..];
    let mut elements = Vec::new();

    if data_rows.is_empty() {
        elements.push(ParsedElement {
            element_id: format!("{doc_id}:0"),
            element_type: ElementType::Table,
            content: format!("{header_line}\n{sep_line}"),
            page_number: 1,
            section_path: vec!["CSV Data".to_string()],
        });
    } else {
        for (chunk_idx, group) in data_rows.chunks(ROWS_PER_TABLE_ELEMENT).enumerate() {
            let mut lines = Vec::with_capacity(group.len() + 2);
            lines.push(header_line.clone());
            lines.push(sep_line.clone());
            for row in group {
                lines.push(format_md_row(row, col_count));
            }
            elements.push(ParsedElement {
                element_id: format!("{doc_id}:{chunk_idx}"),
                element_type: ElementType::Table,
                content: lines.join("\n"),
                page_number: 1,
                section_path: vec!["CSV Data".to_string()],
            });
        }
    }

    Ok(ParsedDocument {
        doc_id,
        source_filename: source_filename.to_string(),
        sha256: sha256.to_string(),
        elements,
    })
}

pub async fn parse_csv_to_file(
    raw_path: &Path,
    parsed_path: &Path,
    doc_id: Uuid,
    source_filename: &str,
    sha256: &str,
) -> Result<()> {
    let bytes = fs::read(raw_path)
        .await
        .with_context(|| format!("failed to read CSV file {}", raw_path.display()))?;
    let source_filename = source_filename.to_string();
    let sha256 = sha256.to_string();

    let doc = tokio::task::spawn_blocking(move || {
        parse_csv_bytes(&bytes, doc_id, &source_filename, &sha256)
    })
    .await
    .context("CSV parser task panicked")??;

    super::write_parsed_atomic(parsed_path, &doc).await
}

fn sanitize_cell(cell: &str) -> String {
    cell.trim()
        .replace('\r', " ")
        .replace('\n', " ")
        .replace('|', "\\|")
}

fn format_md_row(cells: &[String], col_count: usize) -> String {
    let mut padded = Vec::with_capacity(col_count);
    for i in 0..col_count {
        padded.push(cells.get(i).map(String::as_str).unwrap_or(""));
    }
    format!("| {} |", padded.join(" | "))
}
