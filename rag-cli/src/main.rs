mod client;
mod prompt;
mod render;

use std::io::{Write, stdout};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};
use crossterm::cursor::MoveTo;
use crossterm::execute;
use crossterm::terminal::{Clear, ClearType};

use crate::client::{ChatMessage, DoneEvent, RagClient, SourceCitation, SseEvent};
use crate::prompt::{PromptAction, Spinner, read_prompt_line};
use crate::render::{
    BOLD, DIM, GREEN, MUTED, RED, RESET, WHITE, YELLOW, YELLOW_BG, print_banner,
    render_sources_and_meta,
};

#[derive(Parser)]
#[command(name = "box", version, about = "BOX — RAG Core Engine interactive CLI")]
struct Cli {
    /// Base URL of rag-api
    #[arg(long, env = "RAG_API_URL", default_value = "http://localhost:8080")]
    api_url: String,

    /// Active collection namespace
    #[arg(short, long, default_value = "default")]
    collection: String,

    /// Number of top chunks to retrieve
    #[arg(short = 'k', long, default_value_t = 5)]
    top_k: usize,

    /// Optional one-shot prompt (skips interactive REPL)
    prompt: Option<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Ingest a file (.pdf, .md, .txt, .csv, .docx)
    Ingest {
        path: PathBuf,
        /// Force re-ingestion even if SHA-256 already exists
        #[arg(long)]
        force: bool,
    },
    /// List documents in the active collection
    Docs,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let client = RagClient::new(&cli.api_url)?;
    let mut collection = cli.collection;

    if let Some(cmd) = cli.command {
        match cmd {
            Commands::Ingest { path, force } => {
                run_ingest(&client, &path, &collection, force).await?
            }
            Commands::Docs => run_docs(&client, &collection).await?,
        }
        return Ok(());
    }

    if let Some(one_shot) = cli.prompt {
        let mut history = Vec::new();
        let _ = run_query(&client, &one_shot, &mut history, &collection, cli.top_k).await?;
        return Ok(());
    }

    let online = client.health().await;
    print_banner(&cli.api_url, &collection, online);

    let mut history: Vec<ChatMessage> = Vec::new();
    let mut cmd_history: Vec<String> = Vec::new();
    let mut last_sources: Vec<SourceCitation> = Vec::new();

    loop {
        match read_prompt_line(&cmd_history)? {
            PromptAction::Exit => break,
            PromptAction::Submit(raw) => {
                let input = raw.trim();
                if input.is_empty() {
                    continue;
                }
                cmd_history.push(input.to_string());

                if input == "/ingest" || input == "/add" {
                    println!("{YELLOW}Usage:{RESET} /ingest [--force] <path-to-file>\n");
                    continue;
                }

                if let Some(arg) = input.strip_prefix("/ingest ").or_else(|| input.strip_prefix("/add ")) {
                    let (path, force) = parse_ingest_args(arg);
                    if path.as_os_str().is_empty() {
                        println!("{YELLOW}Usage:{RESET} /ingest [--force] <path-to-file>\n");
                        continue;
                    }
                    if let Err(err) = run_ingest(&client, &path, &collection, force).await {
                        println!("{RED}✗ Ingest error:{RESET} {err}\n");
                    }
                    continue;
                }

                if input == "/docs" {
                    if let Err(err) = run_docs(&client, &collection).await {
                        println!("{RED}✗ Error:{RESET} {err}\n");
                    }
                    continue;
                }

                if let Some(col) = input.strip_prefix("/collection ") {
                    let next = col.trim();
                    if !next.is_empty() {
                        collection = next.to_string();
                        history.clear();
                        println!("{YELLOW}●{RESET} Switched to collection {WHITE}{collection}{RESET}\n");
                    }
                    continue;
                }

                if input == "/sources" {
                    if last_sources.is_empty() {
                        println!("{MUTED}No sources from previous turn.{RESET}\n");
                    } else {
                        for s in &last_sources {
                            println!("{YELLOW_BG}{BOLD} [{}] {RESET} {WHITE}{}{RESET}", s.id, s.source_filename);
                            println!("{MUTED}{}{RESET}\n", s.content.trim());
                        }
                    }
                    continue;
                }

                if input == "/clear" {
                    history.clear();
                    last_sources.clear();
                    let _ = execute!(stdout(), Clear(ClearType::All), MoveTo(0, 0));
                    let online = client.health().await;
                    print_banner(&cli.api_url, &collection, online);
                    continue;
                }

                if input == "/help" {
                    println!(
                        "{YELLOW}Commands:{RESET}\n  \
                         /ingest <path>       Upload & index a document\n  \
                         /docs                List documents in collection\n  \
                         /collection <name>   Switch active collection\n  \
                         /sources             Print full cited passages\n  \
                         /clear               Reset chat history\n  \
                         /exit                Quit\n"
                    );
                    continue;
                }

                if input == "/exit" || input == "/quit" {
                    break;
                }

                match run_query(&client, input, &mut history, &collection, cli.top_k).await {
                    Ok(sources) => {
                        if !sources.is_empty() {
                            last_sources = sources;
                        }
                    }
                    Err(err) => {
                        println!("{RED}✗ Error:{RESET} {err}\n");
                    }
                }
            }
        }
    }

    Ok(())
}

async fn run_ingest(client: &RagClient, path: &Path, collection: &str, force: bool) -> Result<()> {
    if !path.exists() {
        anyhow::bail!("file not found: {}", path.display());
    }

    let spinner = Spinner::start(format!("Uploading {}...", path.display()));
    let (status, resp) = match client.ingest_file(path, collection, force).await {
        Ok(r) => r,
        Err(err) => {
            spinner.stop_and_clear().await;
            return Err(err);
        }
    };

    if status == 200 && resp.status == "INDEXED" {
        spinner.stop_and_clear().await;
        let pages_str = resp
            .page_count
            .map(|p| format!("{p} pages · "))
            .unwrap_or_default();
        let chunks_str = resp
            .chunk_count
            .map(|c| format!("{c} chunks · "))
            .unwrap_or_default();
        println!(
            "{GREEN}✓{RESET} Cached (SHA-256) · {pages_str}{chunks_str}doc_id {MUTED}{}{RESET}\n",
            resp.doc_id
        );
        return Ok(());
    }

    let Some(job_id) = resp.job_id else {
        spinner.stop_and_clear().await;
        println!("{GREEN}✓{RESET} Status: {}\n", resp.status);
        return Ok(());
    };

    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let job = match client.get_job(&job_id).await {
            Ok(j) => j,
            Err(err) => {
                spinner.stop_and_clear().await;
                return Err(err);
            }
        };

        match job.status.as_str() {
            "PENDING" => spinner.set_label("Queued for processing..."),
            "PROCESSING" => spinner.set_label("Parsing layout & text..."),
            "PARSED" => spinner.set_label("Chunking semantics..."),
            "CHUNKED" => spinner.set_label("Embedding & hybrid indexing..."),
            "INDEXED" => {
                spinner.stop_and_clear().await;
                let pages_str = job
                    .page_count
                    .map(|p| format!("{p} pages · "))
                    .unwrap_or_default();
                let chunks = job.chunk_count.unwrap_or(0);
                println!(
                    "{GREEN}✓{RESET} Ingested · {pages_str}{chunks} chunks · doc_id {MUTED}{}{RESET}\n",
                    resp.doc_id
                );
                return Ok(());
            }
            "FAILED" => {
                spinner.stop_and_clear().await;
                anyhow::bail!(
                    "{}",
                    job.error_reason.unwrap_or_else(|| "pipeline failed".into())
                );
            }
            other => spinner.set_label(format!("Status: {other}...")),
        }
    }
}

async fn run_docs(client: &RagClient, collection: &str) -> Result<()> {
    let spinner = Spinner::start("Fetching documents...");
    let docs = match client.list_documents(collection).await {
        Ok(d) => {
            spinner.stop_and_clear().await;
            d
        }
        Err(err) => {
            spinner.stop_and_clear().await;
            return Err(err);
        }
    };

    if docs.is_empty() {
        println!("{MUTED}No documents in collection '{collection}'.{RESET}\n");
        return Ok(());
    }

    println!("\n{YELLOW}{BOLD}Documents ({collection}){RESET}");
    for d in docs {
        let dot = match d.status.as_str() {
            "INDEXED" => format!("{GREEN}●{RESET}"),
            "FAILED" => format!("{RED}●{RESET}"),
            _ => format!("{YELLOW}●{RESET}"),
        };
        let chunks = d
            .chunk_count
            .map(|c| format!("{c} chunks"))
            .unwrap_or_else(|| "—".to_string());
        println!(
            "  {dot} {WHITE}{}{RESET}  {MUTED}{} · {} · {} B{RESET}",
            d.source_filename, d.status, chunks, d.file_size_bytes
        );
    }
    println!();
    Ok(())
}

async fn run_query(
    client: &RagClient,
    query: &str,
    history: &mut Vec<ChatMessage>,
    collection: &str,
    top_k: usize,
) -> Result<Vec<SourceCitation>> {
    let mut spinner = Some(Spinner::start("Retrieving & thinking..."));
    let mut rx = match client.stream_generate(query, history, collection, top_k).await {
        Ok(r) => r,
        Err(err) => {
            if let Some(s) = spinner.take() {
                s.stop_and_clear().await;
            }
            return Err(err);
        }
    };

    let mut sources: Vec<SourceCitation> = Vec::new();
    let mut full_answer = String::new();
    let mut token_count: usize = 0;
    let mut done_meta: Option<DoneEvent> = None;

    while let Some(ev) = rx.recv().await {
        match ev {
            SseEvent::Sources(s) => {
                sources = s;
                if let Some(ref sp) = spinner {
                    sp.set_label("Generating...");
                }
            }
            SseEvent::Token(delta) => {
                full_answer.push_str(&delta);
                token_count += 1;
                if let Some(ref sp) = spinner {
                    sp.set_label(format!("Generating... ({token_count} tokens)"));
                }
            }
            SseEvent::Done(done) => {
                done_meta = Some(done);
                break;
            }
            SseEvent::Error(msg) => {
                if let Some(sp) = spinner.take() {
                    sp.stop_and_clear().await;
                }
                anyhow::bail!("{msg}");
            }
        }
    }

    if let Some(sp) = spinner.take() {
        sp.stop_and_clear().await;
    }

    let (verified_text, final_sources, reassigned_count) =
        render::prepare_verified_answer(&full_answer, done_meta.as_ref(), &sources);
    sources = final_sources;

    if !verified_text.is_empty() {
        let rendered_lines =
            render::render_verified_answer(&verified_text, sources.len(), render::term_width());
        let mut out = stdout().lock();
        let _ = writeln!(out);
        for line in rendered_lines {
            let _ = writeln!(out, "{line}");
        }
        if reassigned_count > 0 {
            let noun = if reassigned_count == 1 {
                "citation"
            } else {
                "citations"
            };
            let _ = writeln!(out, "{DIM}({reassigned_count} {noun} reassigned){RESET}");
        }
        let _ = out.flush();
    }

    full_answer = render::clean_latex(&verified_text);
    render_sources_and_meta(&sources, done_meta.as_ref());

    if let Some(ref d) = done_meta
        && !d.refused
    {
        history.push(ChatMessage {
            role: "user".to_string(),
            content: query.to_string(),
        });
        history.push(ChatMessage {
            role: "assistant".to_string(),
            content: full_answer,
        });
    }

    Ok(sources)
}

fn parse_ingest_args(raw: &str) -> (PathBuf, bool) {
    let mut force = false;
    let mut path_parts = Vec::new();
    for tok in raw.split_whitespace() {
        if tok == "--force" || tok == "-f" {
            force = true;
        } else {
            path_parts.push(tok);
        }
    }
    let joined = path_parts.join(" ");
    let cleaned = joined.trim().trim_matches('"').trim_matches('\'');
    (expand_tilde(cleaned), force)
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(raw)
}
