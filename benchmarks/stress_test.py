#!/usr/bin/env python3
"""Production stress & chaos test suite for rag-core-engine."""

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
COLLECTION = f"stress-{uuid.uuid4().hex[:8]}"


def request_raw(
    method: str,
    path: str,
    body: bytes | None = None,
    headers: dict[str, str] | None = None,
    timeout: float = 30.0,
) -> tuple[int, dict | str]:
    req = urllib.request.Request(
        f"{API_BASE}{path}",
        data=body,
        method=method,
        headers=headers or {},
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            try:
                return resp.status, json.loads(raw)
            except json.JSONDecodeError:
                return resp.status, raw
    except urllib.error.HTTPError as err:
        raw = err.read().decode("utf-8", errors="replace")
        try:
            return err.code, json.loads(raw)
        except json.JSONDecodeError:
            return err.code, raw


def upload_file(filename: str, content: bytes, collection_id: str) -> tuple[int, dict]:
    boundary = f"----StressBoundary{uuid.uuid4().hex}"
    body = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="collection_id"\r\n\r\n'
        f"{collection_id}\r\n"
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="file"; filename="{filename}"\r\n'
        f"Content-Type: application/octet-stream\r\n\r\n"
    ).encode("utf-8") + content + f"\r\n--{boundary}--\r\n".encode("utf-8")
    status, data = request_raw(
        "POST",
        "/v1/ingest",
        body=body,
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        timeout=60.0,
    )
    assert isinstance(data, dict), f"Expected JSON dict, got {data}"
    return status, data


def wait_job(job_id: str, timeout_s: float = 120.0) -> dict:
    t0 = time.perf_counter()
    while time.perf_counter() - t0 < timeout_s:
        status, job = request_raw("GET", f"/v1/jobs/{job_id}")
        if status == 200 and isinstance(job, dict) and job["status"] in ("INDEXED", "FAILED"):
            return job
        time.sleep(0.25)
    raise TimeoutError(f"Job {job_id} timed out")


def percentile(values: list[float], pct: float) -> float:
    s = sorted(values)
    idx = min(len(s) - 1, max(0, math.ceil((pct / 100.0) * len(s)) - 1))
    return s[idx]


def main() -> None:
    created_docs: set[str] = set()
    report: dict = {"collection": COLLECTION, "scenarios": {}}

    try:
        # 1. Hostile & Malformed Input Resilience
        print("[1/5] Testing malformed & hostile inputs...")
        s_empty, _ = upload_file("empty.txt", b"", COLLECTION)
        assert s_empty == 400, f"Expected 400 for empty file, got {s_empty}"

        s_bad_ext, _ = upload_file("malware.exe", b"MZ\x90\x00", COLLECTION)
        assert s_bad_ext == 400, f"Expected 400 for .exe, got {s_bad_ext}"

        s_bad_q, _ = request_raw(
            "POST",
            "/v1/retrieve",
            body=json.dumps({"query": "   "}).encode(),
            headers={"Content-Type": "application/json"},
        )
        assert s_bad_q == 400, f"Expected 400 for blank query, got {s_bad_q}"

        s_404, _ = request_raw("GET", f"/v1/jobs/{uuid.uuid4()}")
        assert s_404 == 404, f"Expected 404 for unknown job, got {s_404}"

        s_corrupt, corrupt_resp = upload_file(
            "corrupt.pdf", b"%PDF-1.4\nnot-actually-valid-pdf-bytes\x00\xff", COLLECTION
        )
        assert s_corrupt == 202, f"Expected 202 for corrupt.pdf, got {s_corrupt}"
        created_docs.add(corrupt_resp["doc_id"])
        corrupt_job = wait_job(corrupt_resp["job_id"])
        assert corrupt_job["status"] == "FAILED", f"Expected FAILED for corrupt.pdf, got {corrupt_job}"
        assert corrupt_job.get("error_reason"), "Expected non-empty error_reason"

        # SQL-injection-style filename + Unicode
        tricky_name = "report'; DROP TABLE documents;--_αβγ.txt"
        s_sqli, sqli_resp = upload_file(
            tricky_name, b"Safe content inside tricky filename.", COLLECTION
        )
        assert s_sqli == 202
        created_docs.add(sqli_resp["doc_id"])
        sqli_job = wait_job(sqli_resp["job_id"])
        assert sqli_job["status"] == "INDEXED", f"Expected INDEXED, got {sqli_job}"

        report["scenarios"]["malformed_and_hostile"] = {
            "empty_file_400": s_empty == 400,
            "unsupported_ext_400": s_bad_ext == 400,
            "blank_query_400": s_bad_q == 400,
            "unknown_job_404": s_404 == 404,
            "corrupt_pdf_marked_failed": corrupt_job["status"] == "FAILED",
            "sqli_unicode_filename_indexed": sqli_job["status"] == "INDEXED",
        }

        # 2. Race-Condition Test: 12 Concurrent Uploads of the EXACT Same File
        print("[2/5] Testing 12-way duplicate upload race condition...")
        shared_payload = f"Shared race-test document {uuid.uuid4()} with concurrency invariants.".encode()
        with concurrent.futures.ThreadPoolExecutor(max_workers=12) as pool:
            futs = [pool.submit(upload_file, "race.txt", shared_payload, COLLECTION) for _ in range(12)]
            race_resps = [f.result() for f in futs]

        race_doc_ids = {r["doc_id"] for _, r in race_resps}
        assert len(race_doc_ids) == 1, f"Expected 1 deduplicated doc_id, got {race_doc_ids}"
        only_doc_id = next(iter(race_doc_ids))
        created_docs.add(only_doc_id)
        race_job_ids = [r["job_id"] for _, r in race_resps if r.get("job_id")]
        assert race_job_ids, "Expected at least one job_id"
        final_race_job = wait_job(race_job_ids[0])
        assert final_race_job["status"] == "INDEXED"

        report["scenarios"]["duplicate_race_12_way"] = {
            "unique_doc_ids": len(race_doc_ids),
            "http_statuses": [s for s, _ in race_resps],
            "final_status": final_race_job["status"],
        }

        # 3. Large Multi-Section Document + 20-File Concurrent Burst
        print("[3/5] Testing 20-file concurrent burst (unique CSV + TXT)...")
        burst_jobs = []
        t_burst = time.perf_counter()
        with concurrent.futures.ThreadPoolExecutor(max_workers=10) as pool:
            futs = []
            for i in range(20):
                if i % 2 == 0:
                    rows = ["id,component,latency_ms,status"] + [
                        f"{r},worker-{i},{10 + r},OK" for r in range(40)
                    ]
                    futs.append(pool.submit(upload_file, f"burst_{i}.csv", "\n".join(rows).encode(), COLLECTION))
                else:
                    txt = f"Section {i}\n\n" + (f"Concurrency stress test paragraph {i} with unique token {uuid.uuid4()}. " * 15)
                    futs.append(pool.submit(upload_file, f"burst_{i}.txt", txt.encode(), COLLECTION))
            burst_resps = [f.result() for f in futs]

        for status, resp in burst_resps:
            assert status in (202, 503), f"Unexpected status {status}"
            if status == 202:
                created_docs.add(resp["doc_id"])
                burst_jobs.append(resp["job_id"])

        for jid in burst_jobs:
            j = wait_job(jid, timeout_s=180.0)
            assert j["status"] == "INDEXED", f"Burst job failed: {j}"
        burst_wall_ms = (time.perf_counter() - t_burst) * 1000.0

        report["scenarios"]["concurrent_burst_20"] = {
            "accepted": len(burst_jobs),
            "rejected_503": sum(1 for s, _ in burst_resps if s == 503),
            "all_indexed_wall_ms": round(burst_wall_ms, 2),
        }

        # 4. Concurrent Retrieval Load (50 parallel POST /v1/retrieve)
        print("[4/5] Running 50 concurrent hybrid retrieval requests...")
        ret_latencies: list[float] = []
        ret_errors = 0

        def do_retrieve(idx: int) -> tuple[int, float]:
            t0 = time.perf_counter()
            s, _ = request_raw(
                "POST",
                "/v1/retrieve",
                body=json.dumps({
                    "query": f"Concurrency stress test paragraph {idx % 10}",
                    "top_k": 5,
                    "filters": {"collection_id": COLLECTION},
                    "rerank": True,
                }).encode(),
                headers={"Content-Type": "application/json"},
            )
            return s, (time.perf_counter() - t0) * 1000.0

        t_ret = time.perf_counter()
        with concurrent.futures.ThreadPoolExecutor(max_workers=16) as pool:
            for s, ms in pool.map(do_retrieve, range(50)):
                ret_latencies.append(ms)
                if s != 200:
                    ret_errors += 1
        ret_wall_s = time.perf_counter() - t_ret

        assert ret_errors == 0, f"Retrieval errors under load: {ret_errors}"
        report["scenarios"]["concurrent_retrieval_50"] = {
            "errors": ret_errors,
            "p50_ms": round(percentile(ret_latencies, 50), 2),
            "p95_ms": round(percentile(ret_latencies, 95), 2),
            "p99_ms": round(percentile(ret_latencies, 99), 2),
            "qps": round(50 / ret_wall_s, 2),
        }

        # 5. Cascading Delete + Re-index Verification
        print("[5/5] Testing cascading delete and clean re-ingest...")
        s_del, del_resp = request_raw("DELETE", f"/v1/documents/{only_doc_id}")
        assert s_del == 200 and del_resp.get("deleted") is True
        created_docs.discard(only_doc_id)

        s_chunks_404, _ = request_raw("GET", f"/v1/documents/{only_doc_id}/chunks")
        assert s_chunks_404 == 404, f"Expected 404 after delete, got {s_chunks_404}"

        s_ret_after, ret_after = request_raw(
            "POST",
            "/v1/retrieve",
            body=json.dumps({
                "query": "Shared race-test document",
                "top_k": 5,
                "filters": {"collection_id": COLLECTION, "doc_ids": [only_doc_id]},
            }).encode(),
            headers={"Content-Type": "application/json"},
        )
        assert s_ret_after == 200 and len(ret_after["results"]) == 0, "Stale Qdrant points remained after delete!"

        # Re-upload same file: must NOT return stale cache, must re-index cleanly
        s_reupload, reupload_resp = upload_file("race.txt", shared_payload, COLLECTION)
        assert s_reupload == 202, f"Expected 202 on re-ingest after delete, got {s_reupload}"
        created_docs.add(reupload_resp["doc_id"])
        reupload_job = wait_job(reupload_resp["job_id"])
        assert reupload_job["status"] == "INDEXED"

        # Health check at the end to verify server is rock-solid
        s_health, health = request_raw("GET", "/health")
        assert s_health == 200 and health.get("status") == "ok"

        report["scenarios"]["cascading_delete_and_reingest"] = {
            "delete_200": s_del == 200,
            "chunks_404_after_delete": s_chunks_404 == 404,
            "qdrant_0_hits_after_delete": len(ret_after["results"]) == 0,
            "clean_reingest_indexed": reupload_job["status"] == "INDEXED",
            "server_healthy_after_stress": True,
        }

        print(json.dumps(report, indent=2))
    finally:
        for doc_id in list(created_docs):
            request_raw("DELETE", f"/v1/documents/{doc_id}")


if __name__ == "__main__":
    main()
