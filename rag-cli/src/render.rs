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

    let left_1 = "  RAG CORE CLI";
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

    pub fn set_max_cite(&mut self, max_cite: usize) {
        self.max_cite = max_cite;
    }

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
                let cited_mark = if d.used_citations.contains(&src.id) {
                    format!("{YELLOW_BG}{BOLD}[{}]{RESET}", src.id)
                } else {
                    format!("{MUTED}[{}]{RESET}", src.id)
                };
                let section = if src.section_path.is_empty() {
                    "Root".to_string()
                } else {
                    src.section_path.join(" > ")
                };
                let pages = src
                    .page_numbers
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let score_str = src
                    .rerank_score
                    .map(|s| format!(" {MUTED}(score {s:.3}){RESET}"))
                    .unwrap_or_default();
                let snippet = source_snippet(&src.content, 48);

                let _ = writeln!(
                    out,
                    "  {cited_mark} {WHITE}{}{RESET} {MUTED}· {section} · p.{pages}{RESET}{score_str} {DIM}\"{snippet}\"{RESET}",
                    src.source_filename
                );
            }
        }

        let mut meta = format!(
            "\n{MUTED}ret {}ms · gen {}ms · {} cited",
            d.retrieval_ms,
            d.generation_ms,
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

fn source_snippet(content: &str, max_chars: usize) -> String {
    let body = content
        .split_once("\n\n")
        .map(|(_, rest)| rest)
        .unwrap_or(content);
    let collapsed: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let head: String = collapsed.chars().take(max_chars).collect();
        format!("{head}…")
    }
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
}
