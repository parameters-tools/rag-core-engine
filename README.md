# Strata

A production-grade, high-concurrency **Retrieval-Augmented Generation (RAG)** engine built with **Rust** (`axum`, `tokio`, `sqlx`, `qdrant-client`, `tiktoken-rs`), **Python** (`docling`, `pypdfium2`, `pydantic`), **PostgreSQL**, **Qdrant**, a **BOX** terminal UI client (`rag-cli`), and a **React + TypeScript + Tailwind CSS** research notebook UI.

## Architecture

```mermaid
flowchart LR
    CLI["BOX Terminal UI (rag-cli)"] -->|"HTTP / SSE"| API["rag-api (Axum)"]
    UI["Research Notebook UI (React + Vite)"] -->|"HTTP / SSE"| API
    API -->|"Stream + SHA-256"| Raw["./storage/raw"]
    API -->|"Idempotency + Jobs"| PG[("PostgreSQL")]
    API -->|"Bounded mpsc + Semaphore"| Core["rag-core Orchestrator"]

    Core -->|"PDF / DOCX / HTML"| Docling["Python Worker (Docling + pypdfium2)"]
    Core -->|"CSV / TXT (Native Rust)"| Chunker["Block 2: Structure-Aware Chunker"]
    Docling --> Chunker
    Chunker -->|"512t Breadcrumb Chunks"| Indexer["Block 3: Hybrid Indexer"]
    Indexer -->|"Dense (Ollama) + Sparse BM25"| Qdrant[("Qdrant Hybrid Index")]

    API -->|"POST /v1/retrieve"| Retriever["Block 4: Hybrid RRF + Reranker"]
    Retriever --> Qdrant
    API -->|"POST /v1/generate (SSE)"| Generator["Block 5: Guardrails + Citations + LLM"]
    Generator --> Retriever
```

### Pipeline Blocks
1. **Block 1 — Document Ingestion & Layout-Aware Parsing:**
   - Zero-copy multipart streaming to disk with incremental SHA-256 deduplication scoped by `(sha256, collection_id)`.
   - Bounded concurrency (`tokio::sync::mpsc` + `Semaphore`) with automatic startup recovery.
   - Native Rust parsers for `.csv` (Markdown table batches with repeated headers) and `.txt`; Python `pypdfium2` fast path with academic/IEEE heading detection for image-free digital PDFs and `Docling` for complex/scanned PDFs, DOCX, and HTML.
2. **Block 2 — Structure-Aware Semantic Chunking (`rag-core`):**
   - Shared `cl100k_base` BPE tokenizer (`tiktoken-rs`), `section_path` boundary flushing, atomic table/code protection (repeating Markdown table headers and code fences when split), sentence-boundary splitting with configurable ~15% overlap (`CHUNK_OVERLAP_RATIO`), and contextual breadcrumb injection.
3. **Block 3 — Embedding Generation & Hybrid Vector Indexing (`rag-core`):**
   - Deterministic `UUIDv5` point IDs, pluggable `Embedder` (`OllamaEmbedder` / `OpenAICompatibleEmbedder`) with exponential backoff retries, native Rust 65,536-bucket sparse BM25 vectorizer, and delete-before-reindex Qdrant upserts.
4. **Block 4 — Hybrid Retrieval, RRF Fusion, Diversity & Reranking (`rag-core`):**
   - Dual dense + sparse Qdrant `Prefetch` with `Fusion::Rrf` and stored dense vectors (`with_vectors(true)`), payload filtering (`collection_id`, `doc_ids`, `source_filenames`), pluggable `TeiReranker` / `CohereCompatibleReranker` with graceful RRF fallback, front-matter penalty on method/how queries, cosine near-duplicate filtering, and **MMR** selection.
5. **Block 5 — Grounded LLM Generation & Strict Citations (`rag-core`):**
   - Pre-generation confidence gates, optional same-section neighbor chunk expansion (`GENERATION_EXPAND_NEIGHBORS`), token-budgeted context packing (`MAX_CONTEXT_TOKENS`), SSE streaming (`sources`, `token`, `done`), and post-generation citation verification with sentence-level reassignment and contiguous `[1]..[N]` renumbering.

---

## Project Structure

```text
strata/
├── Cargo.toml                  # Rust workspace (rag-core + rag-api + rag-cli)
├── migrations/                 # SQLx PostgreSQL migrations (001..004)
├── rag-core/                   # Pure Rust core library (no HTTP dependency)
│   ├── src/
│   │   ├── chunker/            # Block 2: tiktoken-rs structure-aware chunker
│   │   ├── db/                 # SQLx repository & models
│   │   ├── generator/          # Block 5: confidence gates, neighbor expansion, citation verifier
│   │   ├── indexer/            # Block 3: dense embedders, sparse BM25, Qdrant upserts
│   │   ├── parser/             # Native Rust CSV & TXT parsers
│   │   ├── retriever/          # Block 4: Qdrant RRF fusion, MMR, cosine dedup & rerankers
│   │   ├── document_manager.rs # Cascading delete (Qdrant + disk + Postgres)
│   │   └── orchestrator.rs     # Bounded async pipeline (Parse -> Chunk -> Index)
│   ├── examples/microbench.rs  # Release-mode Rust core microbenchmarks
│   └── tests/                  # Unit & integration tests
├── rag-api/                    # Axum HTTP/SSE transport layer
├── rag-cli/                    # BOX terminal UI client (binary: box)
├── parser/                     # Isolated uv-managed Python Docling + pypdfium2 worker
├── frontend/                   # Editorial / Paper Notebook React + TypeScript + Tailwind UI
├── benchmarks/run_e2e_bench.py # Live E2E ingestion, retrieval & SSE generation benchmarks
├── BENCHMARK_REPORT.md         # Observed benchmark results
├── Dockerfile
└── docker-compose.yml
```

---

## Quickstart

### 1. Prerequisites
- Docker & Docker Compose
- [Ollama](https://ollama.com/) running locally with `nomic-embed-text`:
  ```bash
  ollama pull nomic-embed-text
  ```
- An OpenAI-compatible LLM API key (configured for Sarvam AI via `SARVAM_API_KEY`, or local Ollama).
- Node.js 20+ (for the frontend).

### 2. Start Backend Services
```bash
git clone https://github.com/parameters-tools/strata.git
cd strata
cp .env.example .env
docker compose up --build -d
```
*(To include the optional CPU TEI cross-encoder reranker on port `8081`, run `docker compose --profile reranker up --build -d`.)*

### 3. Use the `BOX` Terminal UI (`rag-cli`)
```bash
cargo build --release --bin box

# Interactive REPL (/ingest --force <file>, /docs, /collection <name>, /sources, /clear, /exit)
./target/release/box

# Or one-shot CLI usage
./target/release/box ingest --force path/to/paper.pdf
./target/release/box "How can we optimize the attention cost?"
```

### 4. Start the Research Notebook UI
```bash
cd frontend
npm install
npm run dev
```
Open **`http://localhost:3000`** (supports Light & Dark mode, `⌘K` Command Palette, drag-and-drop ingestion, persistent right-hand Evidence Margin, Documents manager, and live System Monitor).

---

## API Reference

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/health` | Service health check |
| `POST` | `/v1/ingest` | Multipart upload (`file`, optional `collection_id`, `force`) with SHA-256 deduplication |
| `GET` | `/v1/jobs/{job_id}` | Pipeline status (`PENDING` → `PROCESSING` → `PARSED` → `CHUNKED` → `INDEXED` / `FAILED`) |
| `GET` | `/v1/collections` | List collections with document counts |
| `GET` | `/v1/documents` | List documents (`?collection_id=...&status=...`) |
| `GET` | `/v1/documents/{doc_id}/chunks` | Inspect Block 2 semantic chunks JSON |
| `DELETE` | `/v1/documents/{doc_id}` | Cascading delete (Qdrant + storage + PostgreSQL) |
| `POST` | `/v1/retrieve` | Hybrid dense + sparse RRF retrieval & optional cross-encoder reranking |
| `POST` | `/v1/generate` | Grounded Q&A with multi-turn `messages`, confidence gates, and SSE streaming |
| `GET` | `/v1/dashboard` | Live worker/queue metrics and recent job history |

---

## Benchmarks & Tests

See **[BENCHMARK_REPORT.md](./BENCHMARK_REPORT.md)** for full results (410k tokens/s chunking, 413k docs/s sparse BM25, `24.89 ms` mean retrieval latency with `100%` Recall@5, `3.88 ms` SHA-256 deduplication, and `12.43 ms` guardrail short-circuit).

```bash
# Rust test suite (39 tests across rag-core, rag-api, and box)
cargo test --workspace

# Python parser tests (4 tests)
cd parser && env -u PYTHONPATH uv run pytest -v

# Rust core release microbenchmarks
cargo run --release -p rag-core --example microbench

# Live E2E benchmarks (with Docker Compose running)
python3 benchmarks/run_e2e_bench.py
```
