# ---- Stage 1: Build Rust Workspace (rag-core + rag-api) ----
FROM rust:1-bookworm AS builder
WORKDIR /app

COPY Cargo.toml ./
COPY migrations ./migrations
COPY rag-core ./rag-core
COPY rag-api ./rag-api
COPY rag-cli ./rag-cli

RUN cargo build --release --bin rag-core-engine

# ---- Stage 2: Runtime (Rust Binary + uv Python Docling Worker) ----
FROM python:3.12-slim-bookworm

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    libgl1 \
    libglib2.0-0 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=ghcr.io/astral-sh/uv:latest /uv /usr/local/bin/uv

WORKDIR /app

COPY parser ./parser
RUN cd /app/parser && uv sync --no-dev

COPY --from=builder /app/target/release/rag-core-engine /usr/local/bin/rag-core-engine
COPY migrations ./migrations

RUN mkdir -p /app/storage/raw /app/storage/parsed /app/storage/chunks

ENV BIND_ADDR=0.0.0.0:8080 \
    STORAGE_DIR=/app/storage \
    MAX_WORKERS=2 \
    QUEUE_CAPACITY=64 \
    WORKER_TIMEOUT_SECS=300 \
    MAX_CHUNK_TOKENS=512 \
    CHUNK_OVERLAP_TOKENS=50 \
    MIN_CHUNK_TOKENS=64 \
    PYTHON_BIN=/app/parser/.venv/bin/python \
    WORKER_SCRIPT=/app/parser/worker.py \
    PARSER_PROJECT_DIR=/app/parser

EXPOSE 8080

CMD ["rag-core-engine"]
