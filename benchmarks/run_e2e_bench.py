#!/usr/bin/env python3
"""End-to-end benchmark suite for rag-core-engine (Blocks 1-5)."""

from __future__ import annotations

import concurrent.futures
import json
import math
import statistics
import time
import urllib.error
import urllib.request
import uuid

API_BASE = "http://localhost:8080"
COLLECTION = f"bench-{uuid.uuid4().hex[:8]}"


def make_pdf_bytes(pages: list[str]) -> bytes:
    """Builds a minimal multi-page digital PDF with zero images."""
    objs: list[bytes] = []
    # 1: Catalog, 2: Pages, 3: Font
    kids_refs = " ".join(f"{4 + i * 2} 0 R" for i in range(len(pages)))
    objs.append(b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n")
    objs.append(f"2 0 obj << /Type /Pages /Kids [{kids_refs}] /Count {len(pages)} >> endobj\n".encode("latin-1"))
    objs.append(b"3 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n")

    for i, text in enumerate(pages):
        page_num = 4 + i * 2
        content_num = page_num + 1
        escaped = text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
        stream = f"BT /F1 12 Tf 72 720 Td ({escaped}) Tj ET".encode("latin-1")
        objs.append(
            f"{page_num} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
            f"/Contents {content_num} 0 R /Resources << /Font << /F1 3 0 R >> >> >> endobj\n".encode("latin-1")
        )
        objs.append(
            f"{content_num} 0 obj << /Length {len(stream)} >> stream\n".encode("latin-1")
            + stream
            + b"\nendstream endobj\n"
        )

    out = bytearray(b"%PDF-1.4\n")
    offsets: list[int] = []
    for obj in objs:
        offsets.append(len(out))
        out.extend(obj)
    xref_pos = len(out)
    out.extend(f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode("latin-1"))
    for off in offsets:
        out.extend(f"{off:010d} 00000 n \n".encode("latin-1"))
    out.extend(
        f"trailer << /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode("latin-1")
    )
    return bytes(out)


def post_multipart(filename: str, content: bytes, collection_id: str) -> tuple[int, dict, float]:
    boundary = f"----BenchBoundary{uuid.uuid4().hex}"
    body = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="collection_id"\r\n\r\n'
        f"{collection_id}\r\n"
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="file"; filename="{filename}"\r\n'
        f"Content-Type: application/octet-stream\r\n\r\n"
    ).encode("utf-8") + content + f"\r\n--{boundary}--\r\n".encode("utf-8")

    req = urllib.request.Request(
        f"{API_BASE}/v1/ingest",
        data=body,
        method="POST",
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
    )
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=30) as resp:
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        return resp.status, json.loads(resp.read().decode("utf-8")), elapsed_ms


def get_json(path: str) -> dict:
    with urllib.request.urlopen(f"{API_BASE}{path}", timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def post_json(path: str, payload: dict) -> tuple[dict, float]:
    data = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(
        f"{API_BASE}{path}",
        data=data,
        method="POST",
        headers={"Content-Type": "application/json"},
    )
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=60) as resp:
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        return json.loads(resp.read().decode("utf-8")), elapsed_ms


def delete_doc(doc_id: str) -> None:
    req = urllib.request.Request(f"{API_BASE}/v1/documents/{doc_id}", method="DELETE")
    try:
        with urllib.request.urlopen(req, timeout=15):
            pass
    except Exception:
        pass


def wait_for_indexed(job_id: str, timeout_s: float = 120.0) -> tuple[dict, float]:
    t0 = time.perf_counter()
    while time.perf_counter() - t0 < timeout_s:
        job = get_json(f"/v1/jobs/{job_id}")
        if job["status"] in ("INDEXED", "FAILED"):
            return job, (time.perf_counter() - t0) * 1000.0
        time.sleep(0.2)
    raise TimeoutError(f"Job {job_id} did not finish within {timeout_s}s")


def stream_generate_sse(query: str, collection_id: str) -> dict:
    data = json.dumps({
        "query": query,
        "top_k": 5,
        "filters": {"collection_id": collection_id},
        "stream": True,
    }).encode("utf-8")
    req = urllib.request.Request(
        f"{API_BASE}/v1/generate",
        data=data,
        method="POST",
        headers={"Content-Type": "application/json"},
    )
    t0 = time.perf_counter()
    ttft_ms = None
    sources = []
    tokens = []
    done_meta = {}
    current_event = "message"

    with urllib.request.urlopen(req, timeout=60) as resp:
        for raw_line in resp:
            line = raw_line.decode("utf-8").rstrip("\r\n")
            if line == "":
                current_event = "message"
            elif line.startswith("event:"):
                current_event = line[6:].strip()
            elif line.startswith("data:"):
                payload = json.loads(line[5:].strip())
                if current_event == "sources":
                    sources = payload
                elif current_event == "token":
                    if ttft_ms is None:
                        ttft_ms = (time.perf_counter() - t0) * 1000.0
                    tokens.append(payload.get("delta", ""))
                elif current_event == "done":
                    done_meta = payload
                elif current_event == "error":
                    raise RuntimeError(f"SSE error: {payload}")

    total_ms = (time.perf_counter() - t0) * 1000.0
    return {
        "answer": "".join(tokens),
        "sources_count": len(sources),
        "ttft_ms": round(ttft_ms or total_ms, 2),
        "total_ms": round(total_ms, 2),
        "done": done_meta,
    }


def percentile(values: list[float], pct: float) -> float:
    if not values:
        return 0.0
    s = sorted(values)
    idx = min(len(s) - 1, max(0, math.ceil((pct / 100.0) * len(s)) - 1))
    return s[idx]


def main() -> None:
    created_doc_ids: list[str] = []
    results: dict = {"collection": COLLECTION}

    try:
        # 1. Prepare benchmark corpus (CSV, TXT, 5-page digital PDF)
        csv_lines = ["service,port,protocol,max_workers,note"]
        for i in range(60):
            csv_lines.append(f"worker-{i},{8000+i},grpc,2,shard-{i}-telemetry")
        csv_bytes = ("\n".join(csv_lines) + "\n").encode("utf-8")

        txt_bytes = (
            "1. Architecture Overview\n\n"
            "The RAG Core Engine uses Rust Axum for zero-copy multipart upload streaming and SHA-256 deduplication. "
            "Bounded backpressure is enforced using a Tokio mpsc channel of capacity 64 and a Semaphore with MAX_WORKERS=2.\n\n"
            "2. Hybrid Retrieval & Reranking\n\n"
            "Qdrant stores both 768-dimensional dense vectors from nomic-embed-text and 65536-bucket sparse BM25 vectors. "
            "Queries fuse dense and sparse prefetch results using Reciprocal Rank Fusion (RRF) with k=60."
        ).encode("utf-8")

        pdf_bytes = make_pdf_bytes([
            "1. Ingestion Pipeline. Axum streams files to disk while hashing SHA-256 incrementally.",
            "2. Structure-Aware Chunking. tiktoken-rs packs chunks up to 512 tokens with 50-token overlap.",
            "3. Table Preservation. Markdown tables repeat header rows whenever split across chunks.",
            "4. Hybrid Vector Indexing. Deterministic UUIDv5 IDs prevent duplicate points in Qdrant.",
            "5. Grounded Generation. Confidence gates refuse queries when no relevant evidence exists.",
        ])

        # Sequential ingestion + indexing benchmark
        ingest_metrics = []
        for fname, payload in [
            ("bench_metrics.csv", csv_bytes),
            ("bench_arch.txt", txt_bytes),
            ("bench_spec.pdf", pdf_bytes),
        ]:
            status, resp, upload_ms = post_multipart(fname, payload, COLLECTION)
            created_doc_ids.append(resp["doc_id"])
            job, e2e_ms = wait_for_indexed(resp["job_id"])
            ingest_metrics.append({
                "filename": fname,
                "size_bytes": len(payload),
                "http_status": status,
                "upload_ms": round(upload_ms, 2),
                "e2e_indexed_ms": round(e2e_ms, 2),
                "final_status": job["status"],
                "chunk_count": job.get("chunk_count"),
            })

        # Deduplication cache-hit benchmark
        dup_status, _, dup_ms = post_multipart("bench_arch.txt", txt_bytes, COLLECTION)

        # Concurrent burst (4 simultaneous uploads)
        burst_files = [
            (f"burst_{i}.txt", f"Burst document {i}: unique payload {uuid.uuid4()} for concurrency test.".encode("utf-8"))
            for i in range(4)
        ]
        t_burst = time.perf_counter()
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            futs = [pool.submit(post_multipart, fn, b, COLLECTION) for fn, b in burst_files]
            burst_resps = [f.result() for f in futs]
        burst_upload_wall_ms = (time.perf_counter() - t_burst) * 1000.0
        for _, r, _ in burst_resps:
            created_doc_ids.append(r["doc_id"])
        for _, r, _ in burst_resps:
            wait_for_indexed(r["job_id"])
        burst_total_wall_ms = (time.perf_counter() - t_burst) * 1000.0

        results["ingestion"] = {
            "files": ingest_metrics,
            "dedup_cache_hit": {"http_status": dup_status, "latency_ms": round(dup_ms, 2)},
            "concurrent_4_burst": {
                "upload_wall_ms": round(burst_upload_wall_ms, 2),
                "all_indexed_wall_ms": round(burst_total_wall_ms, 2),
            },
        }

        # 2. Hybrid Retrieval Benchmark (15 queries)
        eval_queries = [
            ("How does Axum handle multipart uploads and SHA-256?", "bench_arch.txt"),
            ("What is MAX_WORKERS and Tokio mpsc capacity?", "bench_arch.txt"),
            ("What dimensions does nomic-embed-text use in Qdrant?", "bench_arch.txt"),
            ("How does Reciprocal Rank Fusion combine dense and sparse?", "bench_arch.txt"),
            ("Which file has worker-42 grpc telemetry?", "bench_metrics.csv"),
            ("What protocol does worker-10 use on port 8010?", "bench_metrics.csv"),
            ("What is the token limit and overlap for chunking?", "bench_spec.pdf"),
            ("How are Markdown table headers preserved when split?", "bench_spec.pdf"),
            ("Why are deterministic UUIDv5 IDs used in Qdrant?", "bench_spec.pdf"),
            ("What happens when confidence gates find no evidence?", "bench_spec.pdf"),
            ("How is bounded backpressure enforced?", "bench_arch.txt"),
            ("What sparse vocabulary size is used for BM25?", "bench_arch.txt"),
            ("How does tiktoken-rs pack chunks?", "bench_spec.pdf"),
            ("Which port is used for worker-55?", "bench_metrics.csv"),
            ("How are duplicate points prevented in Qdrant?", "bench_spec.pdf"),
        ]

        ret_latencies = []
        hits_at_5 = 0
        rr_sum = 0.0
        t_ret_start = time.perf_counter()
        for q, expected_file in eval_queries:
            resp, wall_ms = post_json("/v1/retrieve", {
                "query": q,
                "top_k": 5,
                "filters": {"collection_id": COLLECTION},
                "rerank": True,
            })
            ret_latencies.append(wall_ms)
            filenames = [r["source_filename"] for r in resp["results"]]
            if expected_file in filenames:
                hits_at_5 += 1
                rank = filenames.index(expected_file) + 1
                rr_sum += 1.0 / rank
        ret_wall_s = time.perf_counter() - t_ret_start

        results["retrieval"] = {
            "num_queries": len(eval_queries),
            "p50_ms": round(percentile(ret_latencies, 50), 2),
            "p95_ms": round(percentile(ret_latencies, 95), 2),
            "mean_ms": round(statistics.mean(ret_latencies), 2),
            "qps": round(len(eval_queries) / ret_wall_s, 2),
            "recall_at_5": round(hits_at_5 / len(eval_queries), 4),
            "mrr_at_5": round(rr_sum / len(eval_queries), 4),
        }

        # 3. Grounded SSE Generation Benchmark (Sarvam AI)
        gen_queries = [
            "How does the ingestion pipeline enforce bounded backpressure?",
            "How are Markdown tables and deterministic point IDs handled?",
        ]
        gen_runs = []
        for q in gen_queries:
            try:
                g = stream_generate_sse(q, COLLECTION)
                gen_runs.append({
                    "query": q,
                    "ttft_ms": g["ttft_ms"],
                    "total_ms": g["total_ms"],
                    "retrieval_ms": g["done"].get("retrieval_ms"),
                    "generation_ms": g["done"].get("generation_ms"),
                    "sources_count": g["sources_count"],
                    "used_citations": g["done"].get("used_citations", []),
                    "hallucinated_citations": g["done"].get("hallucinated_citations", []),
                    "refused": g["done"].get("refused"),
                    "answer_preview": g["answer"][:160],
                })
            except Exception as exc:
                gen_runs.append({"query": q, "error": str(exc)})

        # Guardrail empty-collection refusal check
        empty_col = f"empty-{uuid.uuid4().hex[:6]}"
        guardrail_run = stream_generate_sse("What is the secret password?", empty_col)

        results["generation"] = {
            "runs": gen_runs,
            "guardrail_empty_collection": {
                "refused": guardrail_run["done"].get("refused"),
                "ttft_ms": guardrail_run["ttft_ms"],
                "answer": guardrail_run["answer"],
            },
        }

        print(json.dumps(results, indent=2))
    finally:
        for doc_id in created_doc_ids:
            delete_doc(doc_id)


if __name__ == "__main__":
    main()
