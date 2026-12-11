import json
from pathlib import Path
from types import SimpleNamespace

from docling_core.types.doc import DocItemLabel

from schemas import ParsedDocument, ParsedElement
from worker import (
    _is_digital_text_only_pdf,
    _map_item,
    _parse_digital_pdf_fast,
    write_json_atomic,
)


def _minimal_text_pdf_bytes(text: str) -> bytes:
    stream = f"BT /F1 12 Tf 72 720 Td ({text}) Tj ET".encode("latin-1")
    objs = [
        b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n",
        b"2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n",
        b"3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n",
        f"4 0 obj << /Length {len(stream)} >> stream\n".encode("latin-1") + stream + b"\nendstream endobj\n",
        b"5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n",
    ]
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for obj in objs:
        offsets.append(len(out))
        out.extend(obj)
    xref_pos = len(out)
    out.extend(f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode("latin-1"))
    for off in offsets:
        out.extend(f"{off:010d} 00000 n \n".encode("latin-1"))
    out.extend(
        f"trailer << /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode(
            "latin-1"
        )
    )
    return bytes(out)


def test_section_path_and_element_mapping():
    stack: list[tuple[int, str]] = []
    h1 = SimpleNamespace(label=DocItemLabel.SECTION_HEADER, level=1, text="Chapter 1")
    h2 = SimpleNamespace(label=DocItemLabel.SECTION_HEADER, level=2, text="Section 1.2")
    p1 = SimpleNamespace(label=DocItemLabel.TEXT, text="Hello world.")
    l1 = SimpleNamespace(label=DocItemLabel.LIST_ITEM, marker="-", text="First item")
    c1 = SimpleNamespace(label=DocItemLabel.CODE, text="print('ok')")

    assert _map_item(h1, None, stack) == ("heading", "# Chapter 1", ["Chapter 1"])
    assert _map_item(h2, None, stack) == (
        "heading",
        "## Section 1.2",
        ["Chapter 1", "Section 1.2"],
    )
    assert _map_item(p1, None, stack) == (
        "paragraph",
        "Hello world.",
        ["Chapter 1", "Section 1.2"],
    )
    assert _map_item(l1, None, stack) == (
        "list",
        "- First item",
        ["Chapter 1", "Section 1.2"],
    )
    assert _map_item(c1, None, stack) == (
        "code",
        "```\nprint('ok')\n```",
        ["Chapter 1", "Section 1.2"],
    )


def test_atomic_json_contract(tmp_path: Path):
    doc = ParsedDocument(
        doc_id="11111111-1111-1111-1111-111111111111",
        source_filename="sample.pdf",
        sha256="abc123",
        elements=[
            ParsedElement(
                element_id="11111111-1111-1111-1111-111111111111:0",
                type="heading",
                content="# Intro",
                page_number=1,
                section_path=["Intro"],
            )
        ],
    )
    out = tmp_path / "parsed" / f"{doc.doc_id}.json"
    write_json_atomic(out, doc)
    payload = json.loads(out.read_text(encoding="utf-8"))
    assert payload["doc_id"] == doc.doc_id
    assert payload["elements"][0]["type"] == "heading"
    assert payload["elements"][0]["section_path"] == ["Intro"]


def test_fast_digital_pdf_path_detects_and_extracts_text(tmp_path: Path):
    pdf_path = tmp_path / "digital.pdf"
    pdf_path.write_bytes(_minimal_text_pdf_bytes("1. Introduction to Fast Parsing"))

    assert _is_digital_text_only_pdf(pdf_path) is True
    doc = _parse_digital_pdf_fast(
        pdf_path,
        doc_id="22222222-2222-2222-2222-222222222222",
        source_filename="digital.pdf",
        sha256="deadbeef",
    )
    assert len(doc.elements) == 1
    assert doc.elements[0].type == "heading"
    assert doc.elements[0].page_number == 1
    assert "Introduction to Fast Parsing" in doc.elements[0].content


def test_detect_heading_ieee_patterns():
    from worker import detect_heading

    assert detect_heading("Abstract") == (1, "Abstract")
    assert detect_heading("I. INTRODUCTION") == (1, "I. INTRODUCTION")
    assert detect_heading("II. Related Work") == (1, "II. Related Work")
    assert detect_heading("A. Recurrent and Convolutional Models") == (
        2,
        "A. Recurrent and Convolutional Models",
    )
    assert detect_heading("3.1 Attention Cost") == (2, "3.1 Attention Cost")
    assert detect_heading("This is a normal body sentence.") is None
