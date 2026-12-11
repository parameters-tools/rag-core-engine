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
pub const RESET: &str = "\x1b[0m";

pub fn term_width() -> usize {
    terminal::size()
        .map(|(w, _)| (w as usize).saturating_sub(1).max(20))
        .unwrap_or(79)
}

pub fn print_banner(api_url: &str, collection: &str, online: bool) {
    let status = if online {
        format!("{GREEN}● ONLINE{RESET}")
    } else {
        format!("{RED}● OFFLINE{RESET}")
    };
    println!(
        "\n{YELLOW}{BOLD}RAG CORE CLI{RESET}  {MUTED}collection:{RESET} {WHITE}{collection}{RESET}  {MUTED}api:{RESET} {api_url}  {status}"
    );
    println!(
        "{MUTED}Commands: /ingest <file> · /docs · /collection <name> · /sources · /clear · /exit{RESET}\n"
    );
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
            let _ = writeln!(out, "\n{YELLOW}{BOLD}Sources{RESET}");
            for src in sources {
                let cited_mark = if d.used_citations.contains(&src.id) {
                    format!("{YELLOW_BG}{BOLD} [{}] {RESET}", src.id)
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

                let _ = writeln!(
                    out,
                    "  {cited_mark} {WHITE}{}{RESET} {MUTED}· {section} · p.{pages}{RESET}{score_str}",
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

#[allow(dead_code)]
/// Renders Markdown + `[n]` citation badges cleanly to ANSI terminal output.
pub fn render_markdown_response(
    answer: &str,
    sources: &[SourceCitation],
    done: Option<&DoneEvent>,
) {
    let mut out = stdout().lock();
    let mut in_code_block = false;
    let width = term_width();
    let rule = "─".repeat(width.min(72));

    let _ = writeln!(out);
    for raw_line in answer.lines() {
        let trimmed = raw_line.trim_start();

        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            if in_code_block {
                let lang = trimmed.trim_start_matches('`').trim();
                let _ = writeln!(out, "{MUTED}┌─ {lang} {rule}{RESET}");
            } else {
                let _ = writeln!(out, "{MUTED}└{rule}{RESET}");
            }
            continue;
        }

        if in_code_block {
            let _ = writeln!(out, "{MUTED}│{RESET} {YELLOW}{raw_line}{RESET}");
            continue;
        }

        if let Some(h) = trimmed.strip_prefix("### ") {
            let _ = writeln!(out, "{YELLOW}{BOLD}{h}{RESET}");
        } else if let Some(h) = trimmed.strip_prefix("## ") {
            let _ = writeln!(out, "{YELLOW}{BOLD}{h}{RESET}");
        } else if let Some(h) = trimmed.strip_prefix("# ") {
            let _ = writeln!(out, "{YELLOW}{BOLD}{h}{RESET}");
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let styled = style_inline(rest, sources.len());
            let _ = writeln!(out, "  {YELLOW}•{RESET} {styled}");
        } else if trimmed.starts_with('|') && trimmed.ends_with('|') {
            let _ = writeln!(out, "{WHITE}{trimmed}{RESET}");
        } else {
            let styled = style_inline(raw_line, sources.len());
            let _ = writeln!(out, "{styled}");
        }
    }

    if let Some(d) = done {
        if d.refused {
            let _ = writeln!(out, "\n{YELLOW}[GUARDRAIL]{RESET} {MUTED}Refused due to insufficient evidence.{RESET}");
        }

        if !sources.is_empty() {
            let _ = writeln!(out, "\n{YELLOW}{BOLD}Sources{RESET}");
            for src in sources {
                let cited_mark = if d.used_citations.contains(&src.id) {
                    format!("{YELLOW_BG}{BOLD} [{}] {RESET}", src.id)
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

                let _ = writeln!(
                    out,
                    "  {cited_mark} {WHITE}{}{RESET} {MUTED}· {section} · p.{pages}{RESET}{score_str}",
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

fn style_inline(line: &str, max_cite: usize) -> String {
    let mut out = String::with_capacity(line.len() + 16);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        // Inline citation badge [1]
        if chars[i] == '[' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < chars.len() && chars[j] == ']' {
                let num_str: String = chars[i + 1..j].iter().collect();
                if let Ok(n) = num_str.parse::<usize>() {
                    if n >= 1 && n <= max_cite {
                        out.push_str(&format!("{YELLOW_BG}{BOLD}[{n}]{RESET}"));
                    } else {
                        out.push_str(&format!("{RED}[{n}]{RESET}"));
                    }
                    i = j + 1;
                    continue;
                }
            }
        }

        // Bold **text**
        if i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            if let Some(end_rel) = line[char_byte_idx(&chars, i + 2)..].find("**") {
                let start_b = char_byte_idx(&chars, i + 2);
                let inner = &line[start_b..start_b + end_rel];
                out.push_str(&format!("{BOLD}{WHITE}{inner}{RESET}"));
                let advance = inner.chars().count() + 4;
                i += advance;
                continue;
            }
        }

        // Inline code `code`
        if chars[i] == '`' {
            if let Some(end_rel) = line[char_byte_idx(&chars, i + 1)..].find('`') {
                let start_b = char_byte_idx(&chars, i + 1);
                let inner = &line[start_b..start_b + end_rel];
                out.push_str(&format!("{YELLOW}{inner}{RESET}"));
                let advance = inner.chars().count() + 2;
                i += advance;
                continue;
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn char_byte_idx(chars: &[char], char_idx: usize) -> usize {
    chars[..char_idx].iter().map(|c| c.len_utf8()).sum()
}
