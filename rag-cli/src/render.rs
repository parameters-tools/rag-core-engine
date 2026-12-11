use std::io::{Write, stdout};

use crossterm::terminal;

use crate::client::{DoneEvent, SourceCitation};

// Yellow accent (#E2D16B) + crisp monochrome palette
pub const YELLOW: &str = "\x1b[38;2;226;209;107m";
pub const YELLOW_BG: &str = "\x1b[48;2;226;209;107m\x1b[38;2;20;20;19m";
pub const WHITE: &str = "\x1b[97m";
pub const MUTED: &str = "\x1b[38;2;154;152;144m";
pub const GREEN: &str = "\x1b[38;2;74;222;128m";
pub const RED: &str = "\x1b[38;2;248;113;113m";
pub const BOLD: &str = "\x1b[1m";
pub const DIM: &str = "\x1b[2m";
pub const ITALIC: &str = "\x1b[3m";
pub const RESET: &str = "\x1b[0m";

pub fn term_width() -> usize {
    terminal::size()
        .map(|(w, _)| (w as usize).saturating_sub(1).max(20))
        .unwrap_or(79)
}

pub fn print_banner(api_url: &str, collection: &str, online: bool) {
    let inner_w = term_width().saturating_sub(2).max(40);
    let top_rule = "─".repeat(inner_w);

    let status_plain = if online { "● ONLINE" } else { "● OFFLINE" };
    let status_colored = if online {
        format!("{GREEN}{BOLD}● ONLINE{RESET}")
    } else {
        format!("{RED}{BOLD}● OFFLINE{RESET}")
    };

    let left_1 = "  BOX";
    let right_1_plain = format!("collection: {collection}  {status_plain}  ");
    let pad_1 = inner_w.saturating_sub(left_1.chars().count() + right_1_plain.chars().count());
    let line_1 = format!(
        "{YELLOW}{BOLD}{left_1}{RESET}{}{MUTED}collection: {RESET}{WHITE}{collection}{RESET}  {status_colored}  ",
        " ".repeat(pad_1)
    );

    let line_2_plain = format!("  api: {api_url}");
    let pad_2 = inner_w.saturating_sub(line_2_plain.chars().count());
    let line_2 = format!(
        "  {MUTED}api: {RESET}{WHITE}{api_url}{RESET}{}",
        " ".repeat(pad_2)
    );

    let cmds = "  /ingest <file> · /docs · /collection <name> · /sources · /clear · /exit";
    let cmds_truncated: String = cmds.chars().take(inner_w).collect();
    let pad_3 = inner_w.saturating_sub(cmds_truncated.chars().count());
    let line_3 = format!("{MUTED}{cmds_truncated}{RESET}{}", " ".repeat(pad_3));

    println!("\n{YELLOW}┌{top_rule}┐{RESET}");
    println!("{YELLOW}│{RESET}{line_1}{YELLOW}│{RESET}");
    println!("{YELLOW}│{RESET}{line_2}{YELLOW}│{RESET}");
    println!("{YELLOW}│{RESET}{line_3}{YELLOW}│{RESET}");
    println!("{YELLOW}└{top_rule}┘{RESET}\n");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanStyle {
    Normal,
    Bold,
    Italic,
    Code,
    CiteValid,
    CiteInvalid,
}

#[derive(Debug, Clone)]
struct StyledSpan {
    text: String,
    style: SpanStyle,
}

pub struct StreamRenderer {
    line_buf: String,
    in_code_block: bool,
    max_cite: usize,
    has_printed: bool,
}

impl StreamRenderer {
    pub fn new(max_cite: usize) -> Self {
        Self {
            line_buf: String::new(),
            in_code_block: false,
            max_cite,
            has_printed: false,
        }
    }

    #[allow(dead_code)]
    pub fn set_max_cite(&mut self, max_cite: usize) {
        self.max_cite = max_cite;
    }

    #[allow(dead_code)]
    pub fn has_printed(&self) -> bool {
        self.has_printed
    }

    /// Buffers incoming SSE token deltas and renders each complete line immediately.
    /// Returns rendered ANSI string lines ready to print (empty if still buffering first line).
    pub fn push_delta(&mut self, delta: &str) -> Vec<String> {
        self.line_buf.push_str(delta);
        let mut rendered = Vec::new();
        while let Some(nl_pos) = self.line_buf.find('\n') {
            let raw_line = self.line_buf[..nl_pos].trim_end_matches('\r').to_string();
            self.line_buf.drain(..=nl_pos);
            rendered.extend(self.render_line(&raw_line, term_width()));
            self.has_printed = true;
        }
        rendered
    }

    /// Flushes any trailing buffered line without a newline and closes open code fences.
    pub fn finish(&mut self) -> Vec<String> {
        let mut rendered = Vec::new();
        if !self.line_buf.is_empty() {
            let tail = std::mem::take(&mut self.line_buf);
            let clean = tail.trim_end_matches('\r');
            rendered.extend(self.render_line(clean, term_width()));
            self.has_printed = true;
        }
        if self.in_code_block {
            self.in_code_block = false;
            let rule = "─".repeat(term_width().min(72));
            rendered.push(format!("{MUTED}└{rule}{RESET}"));
        }
        rendered
    }

    pub fn render_line(&mut self, raw_line: &str, width: usize) -> Vec<String> {
        let trimmed = raw_line.trim_start();

        if trimmed.starts_with("```") {
            self.in_code_block = !self.in_code_block;
            let rule = "─".repeat(width.min(72));
            return if self.in_code_block {
                let lang = trimmed.trim_start_matches('`').trim();
                let header = if lang.is_empty() {
                    format!("{MUTED}┌{rule}{RESET}")
                } else {
                    format!("{MUTED}┌─ {YELLOW}{lang}{MUTED} {rule}{RESET}")
                };
                vec![header]
            } else {
                vec![format!("{MUTED}└{rule}{RESET}")]
            };
        }

        if self.in_code_block {
            return vec![format!("{MUTED}│{RESET} {YELLOW}{raw_line}{RESET}")];
        }

        if trimmed.is_empty() {
            return vec![String::new()];
        }

        let cleaned = clean_latex(raw_line);
        let trimmed = cleaned.trim_start();

        if is_horizontal_rule(trimmed) {
            return vec![format!("{MUTED}{}{RESET}", "─".repeat(width.min(60)))];
        }

        if let Some(h) = trimmed
            .strip_prefix("#### ")
            .or_else(|| trimmed.strip_prefix("### "))
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            let spans = parse_inline_spans(h.trim(), self.max_cite);
            let wrapped = wrap_spans(&spans, width);
            return wrapped
                .into_iter()
                .map(|line_spans| {
                    let body = format_spans_forced(&line_spans, YELLOW, BOLD);
                    format!("{YELLOW}{BOLD}{body}{RESET}")
                })
                .collect();
        }

        if let Some(quote) = trimmed.strip_prefix("> ") {
            let prefix = format!("{YELLOW}│{RESET} ");
            let spans = parse_inline_spans(quote, self.max_cite);
            let wrapped = wrap_spans(&spans, width.saturating_sub(2).max(10));
            return wrapped
                .into_iter()
                .map(|line_spans| {
                    let body = format_spans(&line_spans);
                    format!("{prefix}{MUTED}{ITALIC}{body}{RESET}")
                })
                .collect();
        }

        if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let first_prefix = format!("  {YELLOW}•{RESET} ");
            let cont_prefix = "    ".to_string();
            return render_prefixed_wrapped(rest, &first_prefix, &cont_prefix, 4, width, self.max_cite);
        }

        if let Some((num_prefix, rest)) = split_numbered_list(trimmed) {
            let first_prefix = format!("  {YELLOW}{num_prefix}{RESET} ");
            let indent_len = 2 + num_prefix.chars().count() + 1;
            let cont_prefix = " ".repeat(indent_len);
            return render_prefixed_wrapped(
                rest,
                &first_prefix,
                &cont_prefix,
                indent_len,
                width,
                self.max_cite,
            );
        }

        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            let styled = trimmed.replace('|', &format!("{MUTED}│{RESET}{WHITE}"));
            return vec![format!("{WHITE}{styled}{RESET}")];
        }

        let spans = parse_inline_spans(raw_line, self.max_cite);
        wrap_spans(&spans, width)
            .into_iter()
            .map(|line_spans| format_spans(&line_spans))
            .collect()
    }
}

fn render_prefixed_wrapped(
    text: &str,
    first_prefix: &str,
    cont_prefix: &str,
    indent_cols: usize,
    width: usize,
    max_cite: usize,
) -> Vec<String> {
    let spans = parse_inline_spans(text, max_cite);
    let wrapped = wrap_spans(&spans, width.saturating_sub(indent_cols).max(16));
    wrapped
        .into_iter()
        .enumerate()
        .map(|(idx, line_spans)| {
            let prefix = if idx == 0 { first_prefix } else { cont_prefix };
            format!("{prefix}{}", format_spans(&line_spans))
        })
        .collect()
}

fn is_horizontal_rule(s: &str) -> bool {
    s.len() >= 3 && (s.chars().all(|c| c == '-') || s.chars().all(|c| c == '*'))
}

fn split_numbered_list(s: &str) -> Option<(&str, &str)> {
    let dot_pos = s.find(". ")?;
    if dot_pos == 0 || dot_pos > 4 {
        return None;
    }
    if s[..dot_pos].chars().all(|c| c.is_ascii_digit()) {
        Some((&s[..=dot_pos], s[dot_pos + 2..].trim_start()))
    } else {
        None
    }
}

fn parse_inline_spans(input: &str, max_cite: usize) -> Vec<StyledSpan> {
    let mut spans = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut plain = String::new();

    let flush_plain = |plain: &mut String, spans: &mut Vec<StyledSpan>| {
        if !plain.is_empty() {
            spans.push(StyledSpan {
                text: std::mem::take(plain),
                style: SpanStyle::Normal,
            });
        }
    };

    while i < chars.len() {
        // Inline citation [n]
        if chars[i] == '[' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < chars.len() && chars[j] == ']' {
                let num_str: String = chars[i + 1..j].iter().collect();
                if let Ok(n) = num_str.parse::<usize>() {
                    flush_plain(&mut plain, &mut spans);
                    spans.push(StyledSpan {
                        text: format!("[{n}]"),
                        style: if n >= 1 && n <= max_cite {
                            SpanStyle::CiteValid
                        } else {
                            SpanStyle::CiteInvalid
                        },
                    });
                    i = j + 1;
                    continue;
                }
            }
        }

        // Bold **text**
        if i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            let start_b = char_byte_idx(&chars, i + 2);
            if let Some(end_rel) = input[start_b..].find("**") {
                let inner = &input[start_b..start_b + end_rel];
                if !inner.is_empty() {
                    flush_plain(&mut plain, &mut spans);
                    spans.push(StyledSpan {
                        text: inner.to_string(),
                        style: SpanStyle::Bold,
                    });
                    i += inner.chars().count() + 4;
                    continue;
                }
            }
        }

        // Italic *text* (single asterisk)
        if chars[i] == '*' && (i + 1 >= chars.len() || chars[i + 1] != '*') {
            let start_b = char_byte_idx(&chars, i + 1);
            if let Some(end_rel) = input[start_b..].find('*') {
                let inner = &input[start_b..start_b + end_rel];
                if !inner.is_empty() && !inner.starts_with(' ') {
                    flush_plain(&mut plain, &mut spans);
                    spans.push(StyledSpan {
                        text: inner.to_string(),
                        style: SpanStyle::Italic,
                    });
                    i += inner.chars().count() + 2;
                    continue;
                }
            }
        }

        // Inline code `code`
        if chars[i] == '`' {
            let start_b = char_byte_idx(&chars, i + 1);
            if let Some(end_rel) = input[start_b..].find('`') {
                let inner = &input[start_b..start_b + end_rel];
                flush_plain(&mut plain, &mut spans);
                spans.push(StyledSpan {
                    text: inner.to_string(),
                    style: SpanStyle::Code,
                });
                i += inner.chars().count() + 2;
                continue;
            }
        }

        plain.push(chars[i]);
        i += 1;
    }

    flush_plain(&mut plain, &mut spans);
    spans
}

/// Word-wraps styled spans by visible character count without ever splitting ANSI codes.
fn wrap_spans(spans: &[StyledSpan], max_width: usize) -> Vec<Vec<StyledSpan>> {
    let max_width = max_width.max(10);
    let mut lines: Vec<Vec<StyledSpan>> = vec![Vec::new()];
    let mut col = 0usize;

    // Group spans into atomic wrap units so `[1][2].` never strands `.` on a new line.
    let mut idx = 0usize;
    while idx < spans.len() {
        let span = &spans[idx];
        if matches!(span.style, SpanStyle::CiteValid | SpanStyle::CiteInvalid) {
            let mut cluster: Vec<(String, SpanStyle)> = vec![(span.text.clone(), span.style)];
            let mut cluster_w = span.text.chars().count();
            idx += 1;

            // Absorb consecutive citations and immediate trailing punctuation (e.g. `.`, `,`, `;`, `:`)
            while idx < spans.len() {
                let next = &spans[idx];
                if matches!(next.style, SpanStyle::CiteValid | SpanStyle::CiteInvalid) {
                    cluster_w += next.text.chars().count();
                    cluster.push((next.text.clone(), next.style));
                    idx += 1;
                } else if next.style == SpanStyle::Normal {
                    let punct_len: usize = next
                        .text
                        .chars()
                        .take_while(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')'))
                        .map(|c| c.len_utf8())
                        .sum();
                    if punct_len > 0 {
                        let punct = &next.text[..punct_len];
                        cluster_w += punct.chars().count();
                        cluster.push((punct.to_string(), SpanStyle::Normal));
                    }
                    break;
                } else {
                    break;
                }
            }

            if col > 0 && col + cluster_w > max_width {
                lines.push(Vec::new());
                col = 0;
            }
            for (txt, st) in cluster {
                push_span(lines.last_mut().unwrap(), &txt, st);
            }
            col += cluster_w;

            // If we absorbed leading punctuation from a Normal span, process the remainder of that span
            if idx < spans.len() && spans[idx].style == SpanStyle::Normal {
                let next = &spans[idx];
                let punct_len: usize = next
                    .text
                    .chars()
                    .take_while(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')'))
                    .map(|c| c.len_utf8())
                    .sum();
                if punct_len > 0 {
                    let rem = &next.text[punct_len..];
                    idx += 1;
                    if !rem.is_empty() {
                        wrap_text_into_lines(rem, SpanStyle::Normal, max_width, &mut lines, &mut col);
                    }
                }
            }
            continue;
        }

        wrap_text_into_lines(&span.text, span.style, max_width, &mut lines, &mut col);
        idx += 1;
    }

    lines
}

fn wrap_text_into_lines(
    text: &str,
    style: SpanStyle,
    max_width: usize,
    lines: &mut Vec<Vec<StyledSpan>>,
    col: &mut usize,
) {
    for word in split_preserving_spaces(text) {
        let w = word.chars().count();
        if word.chars().all(char::is_whitespace) {
            if *col > 0 && *col + w <= max_width {
                push_span(lines.last_mut().unwrap(), word, style);
                *col += w;
            }
            continue;
        }

        if *col > 0 && *col + w > max_width {
            lines.push(Vec::new());
            *col = 0;
        }

        if w <= max_width {
            push_span(lines.last_mut().unwrap(), word, style);
            *col += w;
        } else {
            let mut rest = word;
            while !rest.is_empty() {
                let avail = (max_width - *col).max(1);
                let split_at = rest
                    .char_indices()
                    .nth(avail)
                    .map(|(idx, _)| idx)
                    .unwrap_or(rest.len());
                let (head, tail) = rest.split_at(split_at);
                push_span(lines.last_mut().unwrap(), head, style);
                *col += head.chars().count();
                rest = tail;
                if !rest.is_empty() {
                    lines.push(Vec::new());
                    *col = 0;
                }
            }
        }
    }
}

fn push_span(line: &mut Vec<StyledSpan>, text: &str, style: SpanStyle) {
    if let Some(last) = line.last_mut()
        && last.style == style
    {
        last.text.push_str(text);
        return;
    }
    line.push(StyledSpan {
        text: text.to_string(),
        style,
    });
}

fn split_preserving_spaces(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_space = s.chars().next().is_some_and(char::is_whitespace);

    for (idx, ch) in s.char_indices() {
        let is_sp = ch.is_whitespace();
        if is_sp != in_space {
            if idx > start {
                parts.push(&s[start..idx]);
            }
            start = idx;
            in_space = is_sp;
        }
    }
    if start < s.len() {
        parts.push(&s[start..]);
    }
    parts
}

fn format_spans(spans: &[StyledSpan]) -> String {
    let mut out = String::new();
    for s in spans {
        match s.style {
            SpanStyle::Normal => out.push_str(&format!("{WHITE}{}{RESET}", s.text)),
            SpanStyle::Bold => out.push_str(&format!("{BOLD}{WHITE}{}{RESET}", s.text)),
            SpanStyle::Italic => out.push_str(&format!("{ITALIC}{WHITE}{}{RESET}", s.text)),
            SpanStyle::Code => out.push_str(&format!("{YELLOW}{}{RESET}", s.text)),
            SpanStyle::CiteValid => out.push_str(&format!("{YELLOW_BG}{BOLD}{}{RESET}", s.text)),
            SpanStyle::CiteInvalid => out.push_str(&format!("{RED}{}{RESET}", s.text)),
        }
    }
    out
}

fn format_spans_forced(spans: &[StyledSpan], color: &str, weight: &str) -> String {
    let mut out = String::new();
    for s in spans {
        match s.style {
            SpanStyle::CiteValid => out.push_str(&format!("{YELLOW_BG}{BOLD}{}{RESET}{color}{weight}", s.text)),
            SpanStyle::CiteInvalid => out.push_str(&format!("{RED}{}{RESET}{color}{weight}", s.text)),
            _ => out.push_str(&s.text),
        }
    }
    out
}

fn char_byte_idx(chars: &[char], char_idx: usize) -> usize {
    chars[..char_idx].iter().map(|c| c.len_utf8()).sum()
}

pub fn render_sources_and_meta(sources: &[SourceCitation], done: Option<&DoneEvent>) {
    let mut out = stdout().lock();
    if let Some(d) = done {
        if d.refused {
            let _ = writeln!(
                out,
                "\n{YELLOW}[GUARDRAIL]{RESET} {MUTED}Refused due to insufficient evidence.{RESET}"
            );
        }

        if !sources.is_empty() {
            let visible_sources: Vec<&SourceCitation> = if d.used_citations.is_empty() {
                sources.iter().collect()
            } else {
                sources
                    .iter()
                    .filter(|s| d.used_citations.contains(&s.id))
                    .collect()
            };

            let _ = writeln!(out, "\n{YELLOW}{BOLD}Sources{RESET}");
            for src in visible_sources {
                let cited_mark = format!("{YELLOW_BG}{BOLD}[{}]{RESET}", src.id);
                let section_raw = src.section_path.join(" > ");
                let pages = src
                    .page_numbers
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let page_part = if pages.is_empty() {
                    String::new()
                } else {
                    format!(" · p.{pages}")
                };
                let score_plain = src
                    .rerank_score
                    .map(|s| format!(" (score {s:.3})"))
                    .unwrap_or_default();
                let score_str = src
                    .rerank_score
                    .map(|s| format!(" {MUTED}(score {s:.3}){RESET}"))
                    .unwrap_or_default();

                let max_w = term_width();
                let line = format_source_line(
                    src,
                    &cited_mark,
                    &section_raw,
                    &page_part,
                    &score_plain,
                    &score_str,
                    max_w,
                );
                let _ = writeln!(out, "{line}");
            }
        }

        let mut meta = format!(
            "\n{MUTED}ret {}ms · gen {}ms · verify {}ms · {} cited",
            d.retrieval_ms,
            d.generation_ms,
            d.verify_ms,
            d.used_citations.len()
        );
        if !d.hallucinated_citations.is_empty() {
            meta.push_str(&format!(
                " · {RED}invalid citations: {:?}{MUTED}",
                d.hallucinated_citations
            ));
        }
        let _ = writeln!(out, "{meta}{RESET}");
    }
    let _ = writeln!(out);
    let _ = out.flush();
}

pub fn prepare_verified_answer(
    streamed: &str,
    done: Option<&DoneEvent>,
    sources: &[SourceCitation],
) -> (String, Vec<SourceCitation>, usize) {
    if let Some(d) = done {
        let final_sources = d
            .final_sources
            .clone()
            .unwrap_or_else(|| sources.to_vec());
        let final_text = d
            .final_answer
            .clone()
            .unwrap_or_else(|| streamed.to_string());
        (final_text, final_sources, d.reassigned_count)
    } else {
        (streamed.to_string(), sources.to_vec(), 0)
    }
}

pub fn render_verified_answer(answer: &str, max_cite: usize, width: usize) -> Vec<String> {
    let raw_lines: Vec<&str> = answer.split('\n').collect();
    let mut renderer = StreamRenderer::new(max_cite);
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < raw_lines.len() {
        if !renderer.in_code_block
            && i + 1 < raw_lines.len()
            && is_table_row(raw_lines[i])
            && is_table_separator(raw_lines[i + 1])
        {
            let start = i;
            i += 2;
            while i < raw_lines.len() && is_table_row(raw_lines[i]) {
                i += 1;
            }
            out.extend(render_markdown_table(&raw_lines[start..i], width));
            continue;
        }
        out.extend(renderer.render_line(raw_lines[i], width));
        i += 1;
    }
    out.extend(renderer.finish());
    out
}

fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.ends_with('|') && t.len() >= 2
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    t.contains('|')
        && t.contains('-')
        && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

pub fn render_markdown_table(lines: &[&str], max_width: usize) -> Vec<String> {
    if lines.is_empty() {
        return Vec::new();
    }
    let parse_cells = |line: &str| -> Vec<String> {
        let t = line.trim().trim_start_matches('|').trim_end_matches('|');
        t.split('|')
            .map(|c| clean_latex(c.trim()))
            .collect()
    };

    let header = parse_cells(lines[0]);
    let num_cols = header.len().max(1);
    let mut rows: Vec<Vec<String>> = Vec::new();
    rows.push(header);
    for &line in lines.iter().skip(2) {
        let mut cells = parse_cells(line);
        cells.resize(num_cols, String::new());
        rows.push(cells);
    }

    let mut widths = vec![3usize; num_cols];
    for row in &rows {
        for (idx, cell) in row.iter().enumerate() {
            widths[idx] = widths[idx].max(cell.chars().count());
        }
    }

    // Account for " | " separators (3 chars per boundary) + outer padding (2)
    let overhead = (num_cols.saturating_sub(1)) * 3 + 2;
    let avail = max_width.saturating_sub(overhead).max(num_cols * 3);
    let mut total: usize = widths.iter().sum();
    while total > avail {
        if let Some((max_i, _)) = widths.iter().enumerate().max_by_key(|&(_, w)| *w) {
            if widths[max_i] <= 3 {
                break;
            }
            widths[max_i] -= 1;
            total -= 1;
        } else {
            break;
        }
    }

    let format_row = |cells: &[String], is_header: bool| -> String {
        let formatted_cells: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let w = widths[i];
                let truncated = if c.chars().count() > w {
                    truncate_words(c, w)
                } else {
                    c.clone()
                };
                let len = truncated.chars().count();
                let pad = w.saturating_sub(len);
                if is_header {
                    format!("{YELLOW}{BOLD}{truncated}{RESET}{}", " ".repeat(pad))
                } else {
                    format!("{WHITE}{truncated}{RESET}{}", " ".repeat(pad))
                }
            })
            .collect();
        format!(" {} ", formatted_cells.join(&format!(" {MUTED}│{RESET} ")))
    };

    let sep_cells: Vec<String> = widths.iter().map(|&w| "─".repeat(w)).collect();
    let sep_line = format!("{MUTED}─{}─{RESET}", sep_cells.join("─┼─"));

    let mut out = Vec::with_capacity(rows.len() + 1);
    out.push(format_row(&rows[0], true));
    out.push(sep_line);
    for row in rows.iter().skip(1) {
        out.push(format_row(row, false));
    }
    out
}

pub fn shorten_middle(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let keep = max_chars - 1;
    let left_len = (keep + 1) / 2;
    let right_len = keep / 2;
    let left: String = chars[..left_len].iter().collect();
    let right: String = chars[chars.len() - right_len..].iter().collect();
    format!("{left}…{right}")
}

fn format_source_line(
    src: &SourceCitation,
    cited_mark: &str,
    section_raw: &str,
    page_part: &str,
    score_plain: &str,
    score_str: &str,
    max_width: usize,
) -> String {
    let fixed_no_section = format!(
        "  [{}] {}{}{}",
        src.id, src.source_filename, page_part, score_plain
    );
    let fixed_len = fixed_no_section.chars().count();

    let mut display_filename = src.source_filename.clone();
    if fixed_len > max_width {
        let non_file_len = format!("  [{}] {}{}", src.id, page_part, score_plain)
            .chars()
            .count();
        let avail_file = max_width.saturating_sub(non_file_len).max(6);
        display_filename = shorten_middle(&src.source_filename, avail_file);
    }

    let fixed_after_file = format!(
        "  [{}] {}{}{}",
        src.id, display_filename, page_part, score_plain
    )
    .chars()
    .count();

    let section_part = if section_raw.is_empty() {
        String::new()
    } else {
        let min_snippet_reserve = 16usize;
        let full_sec = format!(" · {section_raw}");
        if fixed_after_file + full_sec.chars().count() + min_snippet_reserve <= max_width {
            full_sec
        } else {
            let avail_sec = max_width
                .saturating_sub(fixed_after_file + min_snippet_reserve + 3);
            if avail_sec >= 6 {
                format!(" · {}", shorten_middle(section_raw, avail_sec))
            } else {
                let tight_sec = max_width.saturating_sub(fixed_after_file + 3);
                if tight_sec >= 6 {
                    format!(" · {}", shorten_middle(section_raw, tight_sec))
                } else {
                    String::new()
                }
            }
        }
    };

    let prefix_len = fixed_after_file + section_part.chars().count();
    let remaining = max_width.saturating_sub(prefix_len);
    let snippet_part = if remaining >= 8 {
        let max_snip = remaining.saturating_sub(3);
        let snip = source_snippet(&src.content, max_snip);
        if snip.is_empty() {
            String::new()
        } else {
            format!(" {DIM}\"{snip}\"{RESET}")
        }
    } else {
        String::new()
    };

    format!(
        "  {cited_mark} {WHITE}{display_filename}{RESET}{MUTED}{section_part}{page_part}{RESET}{score_str}{snippet_part}"
    )
}

fn strip_markdown_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if !matches!(ch, '#' | '*' | '`') {
            out.push(ch);
        }
    }
    out
}

fn looks_like_heading_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return true;
    }
    if t.len() <= 80
        && !t.ends_with('.')
        && !t.ends_with('?')
        && !t.ends_with('!')
        && !t.ends_with(';')
        && !t.ends_with(',')
    {
        let lower = t.to_ascii_lowercase();
        if lower == "abstract"
            || t.starts_with("I.")
            || t.starts_with("II.")
            || t.starts_with("III.")
            || t.starts_with("IV.")
            || t.starts_with("V.")
            || (t.len() >= 3
                && t.as_bytes()[0].is_ascii_uppercase()
                && t.as_bytes()[1] == b'.'
                && t.as_bytes()[2] == b' ')
        {
            return true;
        }
    }
    false
}

fn source_snippet(content: &str, max_chars: usize) -> String {
    let body = if content.starts_with("Document: ") {
        content
            .split_once("\n\n")
            .map(|(_, rest)| rest)
            .unwrap_or(content)
    } else {
        content
    };

    let mut kept_lines: Vec<String> = Vec::new();
    let all_lines: Vec<&str> = body.lines().collect();
    for (idx, &raw) in all_lines.iter().enumerate() {
        let t = raw.trim().trim_start_matches('>').trim();
        if t.is_empty() {
            continue;
        }
        if kept_lines.is_empty() && idx + 1 < all_lines.len() && looks_like_heading_line(t) {
            continue;
        }
        let cleaned = strip_markdown_inline(t);
        let trimmed = cleaned.trim_start_matches(['-', ' ']).trim();
        if !trimmed.is_empty() {
            kept_lines.push(trimmed.to_string());
        }
    }

    let collapsed: String = kept_lines
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    truncate_words(&collapsed, max_chars)
}

pub fn truncate_words(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let budget = max_chars - 1;
    let mut last_space_byte = None;
    let mut end_byte = s.len();
    for (count, (byte_idx, ch)) in s.char_indices().enumerate() {
        if count >= budget {
            end_byte = byte_idx;
            break;
        }
        if ch.is_whitespace() {
            last_space_byte = Some(byte_idx);
        }
    }
    let cut = match last_space_byte {
        Some(pos) if pos > 0 => pos,
        _ => end_byte,
    };
    let head = s[..cut].trim_end();
    format!("{head}…")
}

pub fn clean_latex(input: &str) -> String {
    // 1. Strip \(, \), \[, \], and $$ delimiters
    let mut s = input
        .replace(r"\(", "")
        .replace(r"\)", "")
        .replace(r"\[", "")
        .replace(r"\]", "")
        .replace("$$", "");

    // 2. Strip inline $...$ delimiters per line when paired
    let mut no_dollar = String::with_capacity(s.len());
    for (idx, line) in s.split('\n').enumerate() {
        if idx > 0 {
            no_dollar.push('\n');
        }
        no_dollar.push_str(&strip_inline_dollars(line));
    }
    s = no_dollar;

    // 3. Replace known LaTeX commands and strip unknown command backslashes
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            if chars[i + 1].is_ascii_alphabetic() {
                let start = i + 1;
                let mut end = start;
                while end < chars.len() && chars[end].is_ascii_alphabetic() {
                    end += 1;
                }
                let cmd: String = chars[start..end].iter().collect();
                if let Some(sym) = map_latex_command(&cmd) {
                    out.push_str(sym);
                    // Swallow a single space after a command if followed by a letter/digit? No, keep spacing natural,
                    // except trim double space if needed later.
                } else {
                    // Unknown command: drop the backslash
                    out.push_str(&cmd);
                }
                i = end;
                continue;
            } else {
                // Escaped punctuation/space like \, \; \! \%: drop backslash
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
        }

        if chars[i] == '^' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                if let Some(close) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let inner: String = chars[i + 2..i + 2 + close].iter().collect();
                    if let Some(sup) = to_superscript(&inner) {
                        out.push_str(&sup);
                        i = i + 2 + close + 1;
                        continue;
                    }
                }
            } else if let Some(sup) = map_sup_char(chars[i + 1]) {
                out.push(sup);
                i += 2;
                continue;
            }
        }

        if chars[i] == '_' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                if let Some(close) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let inner: String = chars[i + 2..i + 2 + close].iter().collect();
                    if let Some(sub) = to_subscript(&inner) {
                        out.push_str(&sub);
                    } else {
                        out.push('_');
                        out.push_str(&inner);
                    }
                    i = i + 2 + close + 1;
                    continue;
                }
            } else if let Some(sub) = map_sub_char(chars[i + 1]) {
                out.push(sub);
                i += 2;
                continue;
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn strip_inline_dollars(line: &str) -> String {
    let dollar_positions: Vec<usize> = line.match_indices('$').map(|(i, _)| i).collect();
    if dollar_positions.len() < 2 {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut idx = 0;
    while idx + 1 < dollar_positions.len() {
        let open = dollar_positions[idx];
        let close = dollar_positions[idx + 1];
        let inner = &line[open + 1..close];
        // Avoid stripping currency like "$10 and $20"
        let looks_currency = !inner.is_empty()
            && inner.chars().next().is_some_and(|c| c.is_ascii_digit())
            && inner.contains(' ');
        if looks_currency {
            idx += 1;
            continue;
        }
        out.push_str(&line[last..open]);
        out.push_str(inner);
        last = close + 1;
        idx += 2;
    }
    out.push_str(&line[last..]);
    out
}

fn map_latex_command(cmd: &str) -> Option<&'static str> {
    match cmd {
        "times" => Some("×"),
        "cdot" => Some("·"),
        "leq" | "le" => Some("≤"),
        "geq" | "ge" => Some("≥"),
        "approx" => Some("≈"),
        "sum" => Some("Σ"),
        "alpha" => Some("α"),
        "beta" => Some("β"),
        "lambda" => Some("λ"),
        "tau" => Some("τ"),
        _ => None,
    }
}

fn map_sup_char(c: char) -> Option<char> {
    match c {
        '0' => Some('⁰'),
        '1' => Some('¹'),
        '2' => Some('²'),
        '3' => Some('³'),
        '4' => Some('⁴'),
        '5' => Some('⁵'),
        '6' => Some('⁶'),
        '7' => Some('⁷'),
        '8' => Some('⁸'),
        '9' => Some('⁹'),
        'n' => Some('ⁿ'),
        'i' => Some('ⁱ'),
        '+' => Some('⁺'),
        '-' => Some('⁻'),
        _ => None,
    }
}

fn to_superscript(s: &str) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    s.chars().map(map_sup_char).collect()
}

fn map_sub_char(c: char) -> Option<char> {
    match c {
        '0' => Some('₀'),
        '1' => Some('₁'),
        '2' => Some('₂'),
        '3' => Some('₃'),
        '4' => Some('₄'),
        '5' => Some('₅'),
        '6' => Some('₆'),
        '7' => Some('₇'),
        '8' => Some('₈'),
        '9' => Some('₉'),
        'a' => Some('ₐ'),
        'e' => Some('ₑ'),
        'h' => Some('ₕ'),
        'i' => Some('ᵢ'),
        'j' => Some('ⱼ'),
        'k' => Some('ₖ'),
        'l' => Some('ₗ'),
        'm' => Some('ₘ'),
        'n' => Some('ₙ'),
        'o' => Some('ₒ'),
        'p' => Some('ₚ'),
        'r' => Some('ᵣ'),
        's' => Some('ₛ'),
        't' => Some('ₜ'),
        'u' => Some('ᵤ'),
        'v' => Some('ᵥ'),
        'x' => Some('ₓ'),
        _ => None,
    }
}

fn to_subscript(s: &str) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    s.chars().map(map_sub_char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                while let Some(&n) = chars.peek() {
                    chars.next();
                    if n == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn buffers_split_tokens_until_newline_and_flushes_tail() {
        let mut r = StreamRenderer::new(2);
        assert!(r.push_delta("Axum uses **zero-co").is_empty());
        assert!(r.push_delta("py** streaming [1").is_empty());
        let lines = r.push_delta("].\nFinal line without newline");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains(YELLOW_BG));
        assert!(lines[0].contains("zero-copy"));
        assert_eq!(strip_ansi(&lines[0]), "Axum uses zero-copy streaming [1].");

        let tail = r.finish();
        assert_eq!(tail.len(), 1);
        assert_eq!(strip_ansi(&tail[0]), "Final line without newline");
    }

    #[test]
    fn wraps_long_styled_lines_cleanly_at_word_boundaries() {
        let mut r = StreamRenderer::new(1);
        let input = "This is a **bold technical sentence** that should wrap cleanly at width forty without breaking [1].";
        let lines = r.render_line(input, 40);
        assert!(lines.len() >= 2);
        for line in &lines {
            let plain = strip_ansi(line);
            assert!(
                plain.chars().count() <= 40,
                "line exceeded width 40: '{}' ({})",
                plain,
                plain.chars().count()
            );
        }
    }

    #[test]
    fn closes_unterminated_code_fence_on_finish() {
        let mut r = StreamRenderer::new(0);
        let open = r.push_delta("```rust\nlet x = 1;\n");
        assert_eq!(open.len(), 2);
        assert!(strip_ansi(&open[0]).contains("rust"));
        assert!(strip_ansi(&open[1]).contains("let x = 1;"));

        let closed = r.finish();
        assert_eq!(closed.len(), 1);
        assert!(strip_ansi(&closed[0]).starts_with('└'));
    }

    #[test]
    fn flags_out_of_range_citations_in_red() {
        let mut r = StreamRenderer::new(1);
        let lines = r.push_delta("Valid [1] and invalid [9].\n");
        assert!(lines[0].contains(YELLOW_BG));
        assert!(lines[0].contains(RED));
    }

    #[test]
    fn keeps_punctuation_attached_to_citation_at_wrap_boundary() {
        let mut r = StreamRenderer::new(3);
        // "Alpha beta gamma [3]." -> 21 chars; with width 20, "[3]." must wrap together
        let lines = r.render_line("Alpha beta gamma [3]. Next sentence.", 20);
        assert!(lines.len() >= 2);
        let second_plain = strip_ansi(&lines[1]);
        assert!(
            second_plain.starts_with("[3]."),
            "expected '[3].' together on wrapped line, got '{}'",
            second_plain
        );
    }

    #[test]
    fn clean_latex_strips_delimiters_and_maps_symbols() {
        let raw = r"Attention costs \(O(n^2)\) and \[n \times n\] vs $O(1)$ with \alpha_{t} \leq \beta^{n} + \lambda \cdot \tau and \unknowncmd.";
        let cleaned = clean_latex(raw);
        assert!(!cleaned.contains(r"\("));
        assert!(!cleaned.contains(r"\)"));
        assert!(!cleaned.contains(r"\["));
        assert!(!cleaned.contains(r"\]"));
        assert!(!cleaned.contains('$'));
        assert!(cleaned.contains("O(n²)"));
        assert!(cleaned.contains("n × n"));
        assert!(cleaned.contains("O(1)"));
        assert!(cleaned.contains("αₜ ≤ βⁿ + λ · τ"));
        assert!(cleaned.contains("unknowncmd"));
    }

    #[test]
    fn truncate_words_never_breaks_mid_word() {
        let s = "Convolutional Linear-Time Attention Mechanism";
        let t = truncate_words(s, 22);
        assert_eq!(t, "Convolutional…");
        assert!(t.chars().count() <= 22);
    }

    #[test]
    fn format_source_line_hides_empty_section_and_truncates_to_width() {
        let src = SourceCitation {
            id: 1,
            source_filename: "paper.pdf".into(),
            section_path: vec![],
            page_numbers: vec![1, 2],
            rerank_score: Some(0.912),
            content: "Document: paper.pdf\n\nConvolutional Linear-Time mechanisms reduce complexity.".into(),
        };
        let line = format_source_line(
            &src,
            "[1]",
            "",
            " · p.1,2",
            " (score 0.912)",
            " (score 0.912)",
            55,
        );
        let plain = strip_ansi(&line);
        assert!(!plain.contains("Root"));
        assert!(plain.chars().count() <= 55, "line too long: {plain}");
        assert!(plain.ends_with("…\""));
        assert!(plain.contains("p.1,2"));
    }

    #[test]
    fn format_source_line_preserves_page_number_and_shortens_section_middle() {
        let src = SourceCitation {
            id: 2,
            source_filename: "paper.pdf".into(),
            section_path: vec!["IV. Experiments".into(), "A. Experimental Setup".into()],
            page_numbers: vec![4],
            rerank_score: Some(0.88),
            content: "Document: paper.pdf\n\nLatency drops linearly with sequence length.".into(),
        };
        let line = format_source_line(
            &src,
            "[2]",
            "IV. Experiments > A. Experimental Setup",
            " · p.4",
            " (score 0.880)",
            " (score 0.880)",
            62,
        );
        let plain = strip_ansi(&line);
        assert!(plain.contains("· p.4"), "page number missing in: {plain}");
        assert!(plain.contains('…'), "expected middle ellipsis in: {plain}");
        assert!(plain.chars().count() <= 62, "exceeded 62: {plain}");
    }

    #[test]
    fn source_snippet_strips_markdown_and_skips_heading_lines() {
        let content = "Document: paper.pdf | Section: III. Method\n\n### III. Method\n> **Exponential** `moving` *decay* replaces attention.";
        let snip = source_snippet(content, 80);
        assert!(!snip.contains('#'));
        assert!(!snip.contains('*'));
        assert!(!snip.contains('`'));
        assert!(!snip.contains('>'));
        assert!(!snip.contains("III. Method"));
        assert!(snip.starts_with("Exponential moving decay replaces attention."));
    }

    #[test]
    fn prepare_verified_answer_replaces_streamed_text_and_tracks_reassigned() {
        let s1 = SourceCitation {
            id: 1,
            source_filename: "a.pdf".into(),
            section_path: vec![],
            page_numbers: vec![1],
            rerank_score: None,
            content: "body".into(),
        };
        let done = DoneEvent {
            used_citations: vec![1],
            hallucinated_citations: vec![],
            retrieval_ms: 25,
            generation_ms: 400,
            verify_ms: 3,
            reassigned_count: 2,
            refused: false,
            final_answer: Some("Verified text [1].".into()),
            final_sources: Some(vec![s1.clone()]),
        };
        let (text, srcs, reassigned) = prepare_verified_answer("Raw text [4].", Some(&done), &[]);
        assert_eq!(text, "Verified text [1].");
        assert_eq!(srcs.len(), 1);
        assert_eq!(reassigned, 2);
    }

    #[test]
    fn render_markdown_table_aligns_columns_within_terminal_width() {
        let answer = "Comparison:\n\n| Seq Len | Transformer | AIAYN |\n|---|---|---|\n| 512 | 42.1 ms | 18.9 ms |\n| 2048 | 255.16 ms | 75.43 ms |";
        let lines = render_verified_answer(answer, 2, 50);
        assert!(lines.len() >= 5);
        for line in &lines {
            let plain = strip_ansi(line);
            assert!(plain.chars().count() <= 50, "table line exceeded width 50: {plain}");
        }
        let joined = lines.iter().map(|l| strip_ansi(l)).collect::<Vec<_>>().join("\n");
        assert!(joined.contains("Seq Len"));
        assert!(joined.contains("─┼─"));
        assert!(joined.contains("75.43 ms"));
    }
}
