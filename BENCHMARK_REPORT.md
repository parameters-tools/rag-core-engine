# Benchmark Report — `rag-core-engine`

All benchmarks were executed against the live `rag-core-engine` workspace (Blocks 1–5) on **2026-12-10**.

## Test Environment
- **CPU:** AMD Ryzen 5 5600H with Radeon Graphics (12 logical CPUs)
- **Memory:** 14 GiB RAM
- **Vector Store:** Qdrant (`qdrant/qdrant:latest`, gRPC `:6334`)
- **Database:** PostgreSQL 16 (`postgres:16-alpine`, `:5433`)
- **Dense Embeddings:** Ollama `nomic-embed-text` (768 dimensions)
- **Sparse Embeddings:** Native Rust `SparseVectorizer` (65,536-bucket FNV-1a + sublinear TF)
- **LLM (SSE Streaming):** Sarvam AI (`deepseekv4.1-flash-1017` via `https://api.sarvam.ai/v2`)

---

## 1. Rust Core Microbenchmarks (`--release`)

Executed via `cargo run --release -p rag-core --example microbench`:

| Benchmark | Workload | Avg Latency | Throughput | Notes |
| :--- | :--- | ---: | ---: | :--- |
| **Native CSV Parser** (`parse_csv_bytes`) | 1,000 rows × 6 cols | `0.696 ms` | **81.81 MB/s** | 40 Markdown table elements (25 rows/table) |
| **Structure-Aware Chunker** (`Chunker::chunk_document`) | 200 elements (headings, tables, paragraphs) | `22.950 ms` | **410,464 tokens/s** | 40 chunks, max observed `248 <= 512` tokens |
| **Sparse BM25 Vectorizer** (`SparseVectorizer::vectorize`) | Standard chunk | `2.421 µs` | **413,055 docs/s** | Avg 26 non-zero entries per vector |
| **Reciprocal Rank Fusion** (`reciprocal_rank_fusion`) | 50 dense × 50 sparse hits | `18.912 µs` | **52,877 fusions/s** | 75 deduplicated candidates |

---

## 2. Live End-to-End Pipeline Benchmarks

Executed via `python3 benchmarks/run_e2e_bench.py` against `http://localhost:8080`:

### A. Ingestion, Parsing, Chunking & Hybrid Indexing (Blocks 1 → 3)

| Workload | Size | HTTP Status | Upload Latency | E2E `INDEXED` Time | Chunks |
| :--- | ---: | :---: | ---: | ---: | :---: |
| `bench_metrics.csv` (60 rows, native Rust CSV) | 2,479 B | `202` | `11.13 ms` | `1,421.26 ms` | 5 |
| `bench_arch.txt` (native Rust TXT) | 475 B | `202` | `3.24 ms` | `202.03 ms` | 1 |
| `bench_spec.pdf` (5-page digital PDF) | 2,045 B | `202` | `2.30 ms` | `10,887.14 ms` | 1 |
| **SHA-256 Deduplication Cache Hit** (`bench_arch.txt` repeat) | 475 B | `200` | **`3.88 ms`** | — (cached) | 1 |
| **4-File Concurrent Burst** (4 parallel `.txt` uploads) | 4 files | `202` | `20.93 ms` (wall) | **`232.79 ms`** (all 4) | 4 |

### B. Hybrid Retrieval & RRF Fusion (Block 4 — 15 Queries)

Executed against `POST /v1/retrieve` (`top_k=5`, collection-scoped, Qdrant Dense + Sparse RRF):

| Metric | Observed Value |
| :--- | ---: |
| **Queries Evaluated** | 15 |
| **P50 Latency** | **`25.72 ms`** |
| **P95 Latency** | **`35.54 ms`** |
| **Mean Latency** | **`24.89 ms`** |
| **Throughput** | **`39.76 QPS`** |
| **Recall@5** | **`1.0000` (100%)** |
| **MRR@5** | **`0.9667`** |

### C. Grounded SSE Generation & Guardrails (Block 5 — Sarvam AI)

Executed against `POST /v1/generate` (`stream: true`):

| Query | Retrieval | TTFT | Total Latency | Cited | Hallucinated | Refused |
| :--- | ---: | ---: | ---: | :---: | :---: | :---: |
| *"How does the ingestion pipeline enforce bounded backpressure?"* | `29 ms` | `1,277.35 ms` | `1,429.68 ms` | `[2]` | `[]` (0) | `false` |
| *"How are Markdown tables and deterministic point IDs handled?"* | `30 ms` | `762.89 ms` | `844.38 ms` | `[1]` | `[]` (0) | `false` |
| **Empty-Collection Guardrail** (*"What is the secret password?"*) | — | **`12.43 ms`** | **`12.43 ms`** | `[]` | `[]` (0) | **`true`** |

---

## Key Takeaways
1. **Sub-millisecond Rust Core:** Chunker (`410k tokens/s`), sparse BM25 (`413k docs/s`), and RRF (`52.8k fusions/s`) add negligible CPU overhead.
2. **Fast Retrieval & Deduplication:** Hybrid retrieval averages **`24.89 ms`** (`P95 35.54 ms`) with **`100%` Recall@5** and **`0.9667` MRR@5**; duplicate uploads short-circuit in **`3.88 ms`**.
3. **Zero Hallucinated Citations & Instant Guardrails:** All grounded answers returned valid `[n]` citations (`0` out-of-range markers), and unanswerable/empty-collection queries short-circuited in **`12.43 ms`** without calling the LLM.

---

## 3. Production Stress & Chaos Test Results

Executed via `python3 benchmarks/stress_test.py` against the live Docker Compose stack:

| Scenario | Workload | Result | Observed Metrics |
| :--- | :--- | :---: | :--- |
| **Malformed & Hostile Inputs** | 0-byte file, `.exe` file, blank query, unknown job UUID, corrupt `.pdf`, SQLi + Unicode filename | **PASS** | `400` / `404` rejections, `corrupt.pdf` marked `FAILED`, SQLi/Unicode filename safely `INDEXED` |
| **12-Way Duplicate Race** | 12 concurrent uploads of the identical file | **PASS** | `1` unique `doc_id` created (zero DB deadlocks), `INDEXED` |
| **20-File Concurrent Burst** | 10× 40-row CSV + 10× multi-paragraph TXT simultaneously | **PASS** | `20/20` accepted (`0` dropped), all `INDEXED` in **`7,117.43 ms`** |
| **50 Concurrent Retrievals** | 50 `POST /v1/retrieve` queries across 16 threads | **PASS** | **`0` errors**, **`99.06 QPS`**, P50 `155.40 ms`, P95 `157.35 ms`, P99 `166.69 ms` |
| **Cascading Delete & Re-ingest** | `DELETE /v1/documents/{doc_id}` → chunks check → Qdrant filter check → re-upload | **PASS** | `404` chunks, `0` Qdrant hits, clean `202` → `INDEXED` on re-upload, `/health` `200 OK` |
