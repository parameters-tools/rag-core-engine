use rag_core::chunker::ElementType;
use rag_core::parser::parse_csv_bytes;
use uuid::Uuid;

#[test]
fn parses_csv_into_25_row_markdown_table_elements_with_repeated_headers() {
    let mut csv = String::from("id,name,notes\n");
    for i in 1..=30 {
        csv.push_str(&format!("{i},item_{i},value|{i}\n"));
    }

    let doc_id = Uuid::new_v4();
    let parsed = parse_csv_bytes(csv.as_bytes(), doc_id, "data.csv", "sha123").unwrap();

    assert_eq!(parsed.doc_id, doc_id);
    assert_eq!(parsed.source_filename, "data.csv");
    assert_eq!(parsed.elements.len(), 2);

    for elem in &parsed.elements {
        assert_eq!(elem.element_type, ElementType::Table);
        assert_eq!(elem.page_number, 1);
        assert_eq!(elem.section_path, vec!["CSV Data"]);
        assert!(elem.content.starts_with("| id | name | notes |\n|---|---|---|"));
    }

    assert!(parsed.elements[0].content.contains("item_25"));
    assert!(parsed.elements[1].content.contains("item_26"));
    assert!(parsed.elements[1].content.contains("value\\|30"));
}
