from __future__ import annotations

import argparse
import os
import re
import sys
from pathlib import Path
from typing import Any

import pypdfium2 as pdfium
from docling.document_converter import DocumentConverter
from docling_core.types.doc import DocItemLabel, SectionHeaderItem, TableItem

from schemas import ElementType, ParsedDocument, ParsedElement

_HEADING_L1_RE = re.compile(
    r"^(?:"
    r"Abstract|ABSTRACT|"
    r"Chapter\s+\d+[:.\s].*|"
    r"[IVXLCDM]+\.\s+[A-Za-z].{1,80}|"
    r"\d+\.?\s+[A-Z].{2,80}"
    r")$"
)
_HEADING_L2_RE = re.compile(
    r"^(?:"
    r"[A-Z]\.\s+[A-Za-z].{1,80}|"
    r"\d+\.\d+(?:\.\d+)*\.?\s+[A-Za-z].{1,80}"
    r")$"
)


def detect_heading(line: str) -> tuple[int, str] | None:
    """Detects IEEE/academic/technical headings and returns (level, cleaned_title)."""
    cleaned = " ".join(line.strip().split())
    if not cleaned or len(cleaned) > 95:
        return None
    if cleaned.lower() == "abstract":
        return 1, "Abstract"
    if _HEADING_L1_RE.match(cleaned):
        return 1, cleaned
    if _HEADING_L2_RE.match(cleaned):
        return 2, cleaned
    return None


def _extract_page_number(item: Any) -> int:
    prov = getattr(item, "prov", None)
    if prov and len(prov) > 0:
        page_no = getattr(prov[0], "page_no", None)
        if isinstance(page_no, int) and page_no >= 1:
            return page_no
    return 1


def _update_section_stack(
    stack: list[tuple[int, str]], level: int, title: str
) -> list[str]:
    while stack and stack[-1][0] >= level:
        stack.pop()
    stack.append((level, title))
    return [entry[1] for entry in stack]


def _is_digital_text_only_pdf(input_path: Path) -> bool:
    """Returns True when a PDF has extractable text and zero embedded images."""
    if input_path.suffix.lower() != ".pdf":
        return False

    doc = pdfium.PdfDocument(str(input_path))
    try:
        if len(doc) == 0:
            return False

        has_text = False
        image_type = pdfium.raw.FPDF_PAGEOBJ_IMAGE

        for page in doc:
            # Any embedded image -> fall back to full Docling layout/OCR pipeline.
            if next(page.get_objects(filter=[image_type]), None) is not None:
                return False

            if not has_text:
                textpage = page.get_textpage()
                if textpage.get_text_range().strip():
                    has_text = True

        return has_text
    finally:
        doc.close()


def _parse_digital_pdf_fast(
    input_path: Path,
    doc_id: str,
    source_filename: str,
    sha256: str,
) -> ParsedDocument:
    """Fast-path parser for digital PDFs without embedded images."""
    pdf = pdfium.PdfDocument(str(input_path))
    elements: list[ParsedElement] = []
    heading_stack: list[tuple[int, str]] = []
    idx = 0

    try:
        for page_idx, page in enumerate(pdf, start=1):
            raw_text = page.get_textpage().get_text_range()
            if not raw_text or not raw_text.strip():
                continue

            # Normalize Windows line endings and split into logical blocks,
            # also breaking whenever a single line is itself a heading.
            normalized = raw_text.replace("\r\n", "\n").replace("\r", "\n")
            blocks: list[str] = []
            cur_lines: list[str] = []
            for raw_line in normalized.splitlines():
                stripped = raw_line.strip()
                if not stripped:
                    if cur_lines:
                        blocks.append(" ".join(cur_lines))
                        cur_lines.clear()
                    continue
                if detect_heading(stripped) is not None:
                    if cur_lines:
                        blocks.append(" ".join(cur_lines))
                        cur_lines.clear()
                    blocks.append(stripped)
                else:
                    cur_lines.append(stripped)
            if cur_lines:
                blocks.append(" ".join(cur_lines))

            for cleaned in blocks:
                if not cleaned:
                    continue

                heading = detect_heading(cleaned)
                if heading is not None:
                    level, title = heading
                    section_path = _update_section_stack(heading_stack, level, title)
                    hashes = "#" * level
                    elements.append(
                        ParsedElement(
                            element_id=f"{doc_id}:{idx}",
                            type="heading",
                            content=f"{hashes} {title}",
                            page_number=page_idx,
                            section_path=section_path,
                        )
                    )
                else:
                    current_section = (
                        [entry[1] for entry in heading_stack]
                        if heading_stack
                        else ["Title / Abstract"]
                    )
                    elements.append(
                        ParsedElement(
                            element_id=f"{doc_id}:{idx}",
                            type="paragraph",
                            content=cleaned,
                            page_number=page_idx,
                            section_path=current_section,
                        )
                    )
                idx += 1
    finally:
        pdf.close()

    return ParsedDocument(
        doc_id=doc_id,
        source_filename=source_filename,
        sha256=sha256,
        elements=elements,
    )


def _map_item(
    item: Any,
    doc: Any,
    heading_stack: list[tuple[int, str]],
) -> tuple[ElementType, str, list[str]] | None:
    label = getattr(item, "label", None)

    if label in (DocItemLabel.TITLE, DocItemLabel.SECTION_HEADER):
        text = (getattr(item, "text", None) or "").strip()
        if not text:
            return None
        level = 1 if label == DocItemLabel.TITLE else max(1, int(getattr(item, "level", 1)))
        section_path = _update_section_stack(heading_stack, level, text)
        hashes = "#" * min(level, 6)
        return "heading", f"{hashes} {text}", section_path

    current_section = (
        [entry[1] for entry in heading_stack]
        if heading_stack
        else ["Title / Abstract"]
    )

    if label == DocItemLabel.TABLE or isinstance(item, TableItem):
        try:
            md = item.export_to_markdown(doc=doc).strip()
        except TypeError:
            md = item.export_to_markdown().strip()
        if not md:
            return None
        return "table", md, current_section

    text = (getattr(item, "text", None) or "").strip()
    if not text:
        return None

    if label == DocItemLabel.LIST_ITEM:
        marker = (getattr(item, "marker", None) or "-").strip()
        content = text if text.startswith(("-", "*", "•")) else f"{marker} {text}"
        return "list", content, current_section

    if label == DocItemLabel.CODE:
        content = text if text.startswith("```") else f"```\n{text}\n```"
        return "code", content, current_section

    return "paragraph", text, current_section


def convert_to_parsed_document(
    input_path: Path,
    doc_id: str,
    source_filename: str,
    sha256: str,
) -> ParsedDocument:
    if not input_path.exists():
        raise FileNotFoundError(f"input file does not exist: {input_path}")

    if _is_digital_text_only_pdf(input_path):
        return _parse_digital_pdf_fast(
            input_path=input_path,
            doc_id=doc_id,
            source_filename=source_filename,
            sha256=sha256,
        )

    converter = DocumentConverter()
    result = converter.convert(str(input_path))
    doc = result.document

    elements: list[ParsedElement] = []
    heading_stack: list[tuple[int, str]] = []

    for idx, (item, _level) in enumerate(doc.iterate_items()):
        mapped = _map_item(item, doc, heading_stack)
        if mapped is None:
            continue

        elem_type, content, section_path = mapped
        if isinstance(item, SectionHeaderItem) and elem_type != "heading":
            continue

        elements.append(
            ParsedElement(
                element_id=f"{doc_id}:{idx}",
                type=elem_type,
                content=content,
                page_number=_extract_page_number(item),
                section_path=section_path,
            )
        )

    return ParsedDocument(
        doc_id=doc_id,
        source_filename=source_filename,
        sha256=sha256,
        elements=elements,
    )


def write_json_atomic(output_path: Path, document: ParsedDocument) -> None:
    output_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = output_path.with_suffix(f"{output_path.suffix}.tmp")
    tmp_path.write_text(document.model_dump_json(indent=2), encoding="utf-8")
    os.replace(tmp_path, output_path)


def main() -> int:
    parser = argparse.ArgumentParser(description="Docling layout-aware parser worker")
    parser.add_argument("--input", required=True, type=Path, help="Path to raw input file")
    parser.add_argument("--output", required=True, type=Path, help="Path to output JSON")
    parser.add_argument("--doc-id", required=True, help="Document UUID")
    parser.add_argument("--filename", required=True, help="Original source filename")
    parser.add_argument("--sha256", required=True, help="SHA-256 hex digest")
    args = parser.parse_args()

    try:
        parsed = convert_to_parsed_document(
            input_path=args.input,
            doc_id=args.doc_id,
            source_filename=args.filename,
            sha256=args.sha256,
        )
        write_json_atomic(args.output, parsed)
        return 0
    except Exception as exc:
        print(f"parser error: {exc}", file=sys.stderr, flush=True)
        return 1


if __name__ == "__main__":
    sys.exit(main())
