from typing import Literal
from pydantic import BaseModel, Field

ElementType = Literal["heading", "paragraph", "table", "list", "code"]


class ParsedElement(BaseModel):
    element_id: str
    type: ElementType
    content: str
    page_number: int = Field(ge=1)
    section_path: list[str] = Field(default_factory=list)


class ParsedDocument(BaseModel):
    doc_id: str
    source_filename: str
    sha256: str
    elements: list[ParsedElement] = Field(default_factory=list)
