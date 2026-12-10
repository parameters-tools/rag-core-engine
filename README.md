# RAG Core Engine

A production-grade, high-concurrency **Retrieval-Augmented Generation (RAG)** engine built with **Rust** (`axum`, `tokio`, `sqlx`, `qdrant-client`, `tiktoken-rs`), **Python** (`docling`, `pydantic`), **PostgreSQL**, **Qdrant**, and a **React + TypeScript + Tailwind CSS** research notebook UI.

## Architecture

```mermaid
flowchart LR
    UI["Research Notebook UI (React + Vite)"] -->|"HTTP / SSE"| API["rag-api (Axum)"]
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
   - Native Rust parsers for `.csv` (Markdown table batches with repeated headers) and `.txt`; Python `pypdfium2` fast path for image-free digital PDFs and `Docling` for complex/scanned PDFs, DOCX, and HTML.
2. **Block 2 — Structure-Aware Semantic Chunking (`rag-core`):**
   - Shared `cl100k_base` BPE tokenizer (`tiktoken-rs`), `section_path` boundary flushing, atomic table/code protection (repeating Markdown table headers and code fences when split), sentence-overlap splitting, and contextual breadcrumb injection.
3. **Block 3 — Embedding Generation & Hybrid Vector Indexing (`rag-core`):**
   - Deterministic `UUIDv5` point IDs, pluggable `Embedder` (`OllamaEmbedder` / `OpenAICompatibleEmbedder`) with exponential backoff retries, native Rust 65,536-bucket sparse BM25 vectorizer, and delete-before-reindex Qdrant upserts.
4. **Block 4 — Hybrid Retrieval, RRF Fusion & Cross-Encoder Reranking (`rag-core`):**
   - Dual dense + sparse Qdrant `Prefetch` with `Fusion::Rrf`, payload filtering (`collection_id`, `doc_ids`, `source_filenames`), and pluggable `TeiReranker` / `CohereCompatibleReranker` with graceful RRF fallback.
5. **Block 5 — Grounded LLM Generation & Strict Citations (`rag-core`):**
   - Pre-generation confidence gates, token-budgeted context packing (`MAX_CONTEXT_TOKENS`), SSE streaming (`sources`, `token`, `done`), and regex citation verification (`used_citations` vs. `hallucinated_citations`).

---

## Project Structure

```text
rag-core-engine/
├── Cargo.toml                  # Rust workspace (rag-core + rag-api)
├── migrations/                 # SQLx PostgreSQL migrations (001..004)
├── rag-core/                   # Pure Rust core library (no HTTP dependency)
│   ├── src/
│   │   ├── chunker/            # Block 2: tiktoken-rs structure-aware chunker
│   │   ├── db/                 # SQLx repository & models
│   │   ├── generator/          # Block 5: confidence gates, prompt packer, SSE LLM client
│   │   ├── indexer/            # Block 3: dense embedders, sparse BM25, Qdrant upserts
│   │   ├── parser/             # Native Rust CSV & TXT parsers
│   │   ├── retriever/          # Block 4: Qdrant RRF fusion & cross-encoder rerankers
│   │   ├── document_manager.rs # Cascading delete (Qdrant + disk + Postgres)
│   │   └── orchestrator.rs     # Bounded async pipeline (Parse -> Chunk -> Index)
│   ├── examples/microbench.rs  # Release-mode Rust core microbenchmarks
│   └── tests/                  # Unit & integration tests (24 tests)
├── rag-api/                    # Axum HTTP/SSE transport layer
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
cd /home/kevin/rag-core-engine
cp .env.example .env
docker compose up --build -d
```
*(To include the optional CPU TEI cross-encoder reranker on port `8081`, run `docker compose --profile reranker up --build -d`.)*

### 3. Start the Research Notebook UI
```bash
cd /home/kevin/rag-core-engine/frontend
npm install
npm run dev
```
Open **`http://localhost:3000`** (supports Light & Dark mode, `⌘K` Command Palette, drag-and-drop ingestion, persistent right-hand Evidence Margin, Documents manager, and live System Monitor).

---

## API Reference

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/health` | Service health check |
| `POST` | `/v1/ingest` | Multipart upload (`file`, optional `collection_id`) with SHA-256 deduplication |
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
# Rust test suite (24 tests)
cargo test --workspace

# Rust core release microbenchmarks
cargo run --release -p rag-core --example microbench

# Live E2E benchmarks (with Docker Compose running)
python3 benchmarks/run_e2e_bench.py
```
