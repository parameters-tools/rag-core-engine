use tiktoken_rs::CoreBPE;

pub fn count_tokens(bpe: &CoreBPE, text: &str) -> usize {
    bpe.encode_ordinary(text).len()
}

pub fn format_breadcrumb(source_filename: &str, section_path: &[String]) -> String {
    if section_path.is_empty() {
        format!("Document: {source_filename}\n\n")
    } else {
        format!(
            "Document: {source_filename} | Section: {}\n\n",
            section_path.join(" > ")
        )
    }
}

/// Splits an oversized Markdown table into row-aligned sub-chunks, prepending
/// the table header (header row + separator row) to every sub-chunk.
pub fn split_markdown_table(bpe: &CoreBPE, table_md: &str, max_body_tokens: usize) -> Vec<String> {
    let lines: Vec<&str> = table_md
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();

    if lines.len() <= 2 {
        return vec![table_md.to_string()];
    }

    let has_separator = is_markdown_separator(lines[1]);
    let header_end = if has_separator { 2 } else { 1 };
    let header = lines[..header_end].join("\n");
    let data_rows = &lines[header_end..];

    if data_rows.is_empty() {
        return vec![header];
    }

    let mut chunks = Vec::new();
    let mut current_rows: Vec<&str> = Vec::new();

    for &row in data_rows {
        let mut candidate = header.clone();
        for existing in &current_rows {
            candidate.push('\n');
            candidate.push_str(existing);
        }
        candidate.push('\n');
        candidate.push_str(row);

        if count_tokens(bpe, &candidate) <= max_body_tokens {
            current_rows.push(row);
        } else if !current_rows.is_empty() {
            let mut flushed = header.clone();
            for existing in &current_rows {
                flushed.push('\n');
                flushed.push_str(existing);
            }
            chunks.push(flushed);
            current_rows.clear();
            current_rows.push(row);
        } else {
            // Single row + header already exceeds budget; emit it alone to preserve row alignment.
            chunks.push(candidate);
        }
    }

    if !current_rows.is_empty() {
        let mut flushed = header;
        for existing in &current_rows {
            flushed.push('\n');
            flushed.push_str(existing);
        }
        chunks.push(flushed);
    }

    chunks
}

fn is_markdown_separator(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.contains('|')
        && trimmed.contains('-')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// Splits an oversized fenced code block on newline boundaries while
/// preserving opening and closing ``` fences on every sub-chunk.
pub fn split_code_block(bpe: &CoreBPE, code_md: &str, max_body_tokens: usize) -> Vec<String> {
    let lines: Vec<&str> = code_md.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }

    let (open_fence, close_fence, body_lines) = if lines.first().is_some_and(|l| l.trim_start().starts_with("```")) {
        let open = lines[0].trim_end();
        let has_close = lines.len() > 1 && lines.last().is_some_and(|l| l.trim() == "```");
        let end = if has_close { lines.len() - 1 } else { lines.len() };
        (open, "```", &lines[1..end])
    } else {
        ("```", "```", &lines[..])
    };

    if body_lines.is_empty() {
        return vec![code_md.to_string()];
    }

    let mut chunks = Vec::new();
    let mut current: Vec<&str> = Vec::new();

    for &line in body_lines {
        let candidate = wrap_code(open_fence, close_fence, &current, Some(line));
        if count_tokens(bpe, &candidate) <= max_body_tokens {
            current.push(line);
        } else if !current.is_empty() {
            chunks.push(wrap_code(open_fence, close_fence, &current, None));
            current.clear();
            current.push(line);
        } else {
            // Single line exceeds budget: split by token chunks inside fences.
            let fence_overhead = count_tokens(bpe, &format!("{open_fence}\n\n{close_fence}"));
            let line_budget = max_body_tokens.saturating_sub(fence_overhead).max(1);
            for piece in split_by_tokens(bpe, line, line_budget, 0) {
                chunks.push(format!("{open_fence}\n{piece}\n{close_fence}"));
            }
        }
    }

    if !current.is_empty() {
        chunks.push(wrap_code(open_fence, close_fence, &current, None));
    }

    chunks
}

fn wrap_code(open: &str, close: &str, lines: &[&str], extra: Option<&str>) -> String {
    let mut out = String::from(open);
    for l in lines {
        out.push('\n');
        out.push_str(l);
    }
    if let Some(e) = extra {
        out.push('\n');
        out.push_str(e);
    }
    out.push('\n');
    out.push_str(close);
    out
}

/// Splits an oversized paragraph on sentence boundaries (`. `, `? `, `! `)
/// with a sliding overlap of `overlap_tokens`. Falls back to token-level
/// splitting if a single sentence exceeds `max_body_tokens`.
pub fn split_paragraph_with_overlap(
    bpe: &CoreBPE,
    text: &str,
    max_body_tokens: usize,
    overlap_tokens: usize,
) -> Vec<String> {
    let sentences = split_sentences(text);
    if sentences.is_empty() {
        return Vec::new();
    }

    let mut chunks = Vec::new();
    let mut current: Vec<String> = Vec::new();

    for sentence in sentences {
        if count_tokens(bpe, &sentence) > max_body_tokens {
            if !current.is_empty() {
                chunks.push(current.join(" "));
                current.clear();
            }
            chunks.extend(split_by_tokens(bpe, &sentence, max_body_tokens, overlap_tokens));
            continue;
        }

        let candidate = if current.is_empty() {
            sentence.clone()
        } else {
            format!("{} {}", current.join(" "), sentence)
        };

        if count_tokens(bpe, &candidate) <= max_body_tokens {
            current.push(sentence);
        } else {
            if !current.is_empty() {
                chunks.push(current.join(" "));
            }
            let mut overlapped = tail_overlap_sentences(bpe, &current, overlap_tokens);
            while !overlapped.is_empty() {
                let with_next = format!("{} {}", overlapped.join(" "), sentence);
                if count_tokens(bpe, &with_next) <= max_body_tokens {
                    break;
                }
                overlapped.remove(0);
            }
            overlapped.push(sentence);
            current = overlapped;
        }
    }

    if !current.is_empty() {
        chunks.push(current.join(" "));
    }

    chunks
}

pub fn tail_overlap_sentences(
    bpe: &CoreBPE,
    sentences: &[String],
    overlap_tokens: usize,
) -> Vec<String> {
    if overlap_tokens == 0 || sentences.is_empty() {
        return Vec::new();
    }
    let mut kept = Vec::new();
    let mut tokens = 0usize;
    for s in sentences.iter().rev() {
        let t = count_tokens(bpe, s);
        if !kept.is_empty() && tokens + t > overlap_tokens {
            break;
        }
        if kept.is_empty() && t > overlap_tokens {
            // Even one sentence is larger than overlap budget; keep it only if it fits cleanly.
            break;
        }
        tokens += t;
        kept.push(s.clone());
    }
    kept.reverse();
    kept
}

pub fn split_sentences(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut result = Vec::new();
    let mut start = 0usize;
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;

    while i + 1 < bytes.len() {
        let is_end = matches!(bytes[i], b'.' | b'?' | b'!')
            && (bytes[i + 1] == b' ' || bytes[i + 1] == b'\n');
        if is_end {
            let slice = trimmed[start..=i].trim();
            if !slice.is_empty() {
                result.push(slice.to_string());
            }
            start = i + 2;
            i = start;
            continue;
        }
        i += 1;
    }

    if start < trimmed.len() {
        let tail = trimmed[start..].trim();
        if !tail.is_empty() {
            result.push(tail.to_string());
        }
    }

    result
}

fn split_by_tokens(
    bpe: &CoreBPE,
    text: &str,
    max_tokens: usize,
    overlap_tokens: usize,
) -> Vec<String> {
    let tokens = bpe.encode_ordinary(text);
    if tokens.is_empty() {
        return Vec::new();
    }
    if tokens.len() <= max_tokens {
        return vec![text.to_string()];
    }

    let step = max_tokens.saturating_sub(overlap_tokens).max(1);
    let mut out = Vec::new();
    let mut idx = 0usize;

    while idx < tokens.len() {
        let end = (idx + max_tokens).min(tokens.len());
        if let Ok(decoded) = bpe.decode(tokens[idx..end].to_vec()) {
            let trimmed = decoded.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
        if end == tokens.len() {
            break;
        }
        idx += step;
    }

    out
}
