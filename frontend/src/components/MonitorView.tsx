import { useCallback, useEffect, useState } from "react";
import { RefreshCw, Eye, X } from "lucide-react";
import {
  getDashboard,
  getDocumentChunks,
  type ChunkedDocument,
  type DashboardSnapshot,
  type DocumentStatus,
} from "../lib/api";

interface MonitorViewProps {
  apiUrl: string;
}

function formatUptime(secs: number): string {
  if (secs < 60) return `${secs}s`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m ${secs % 60}s`;
  const hrs = Math.floor(mins / 60);
  return `${hrs}h ${mins % 60}m`;
}

function statusPill(status: DocumentStatus) {
  if (status === "INDEXED") {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--ok)]/30 bg-[var(--ok)]/10 px-2 py-0.5 font-mono text-[10px] text-[var(--ok)]">
        <span className="h-1.5 w-1.5 rounded-full bg-[var(--ok)]" />
        INDEXED
      </span>
    );
  }
  if (status === "FAILED") {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--err)]/30 bg-[var(--err)]/10 px-2 py-0.5 font-mono text-[10px] text-[var(--err)]">
        <span className="h-1.5 w-1.5 rounded-full bg-[var(--err)]" />
        FAILED
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--warn)]/30 bg-[var(--warn)]/10 px-2 py-0.5 font-mono text-[10px] text-[var(--warn)]">
      <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-[var(--warn)]" />
      {status}
    </span>
  );
}

export function MonitorView({ apiUrl }: MonitorViewProps) {
  const [snapshot, setSnapshot] = useState<DashboardSnapshot | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [inspectedDoc, setInspectedDoc] = useState<ChunkedDocument | null>(null);

  const load = useCallback(async () => {
    try {
      const data = await getDashboard(apiUrl);
      setSnapshot(data);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to fetch dashboard");
    }
  }, [apiUrl]);

  useEffect(() => {
    load();
    if (!autoRefresh) return;
    const timer = setInterval(load, 2000);
    return () => clearInterval(timer);
  }, [load, autoRefresh]);

  const handleInspect = async (docId: string) => {
    try {
      const data = await getDocumentChunks(apiUrl, docId);
      setInspectedDoc(data);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load chunks");
    }
  };

  const rt = snapshot?.runtime;
  const counts = snapshot?.counts;
  const workerPct =
    rt && rt.max_workers > 0
      ? Math.min(100, Math.round((rt.active_workers / rt.max_workers) * 100))
      : 0;
  const queuePct =
    rt && rt.queue_capacity > 0
      ? Math.min(100, Math.round((rt.queued_jobs / rt.queue_capacity) * 100))
      : 0;

  return (
    <div className="mx-auto max-w-5xl px-6 py-8">
      <div className="flex flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] pb-5">
        <h1 className="text-xl font-semibold text-[var(--text)]">Monitor</h1>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setAutoRefresh((v) => !v)}
            className={`rounded-lg border px-3 py-2 font-mono text-xs transition-colors ${
              autoRefresh
                ? "border-[var(--ok)]/30 bg-[var(--ok)]/10 text-[var(--ok)]"
                : "border-[var(--border)] bg-[var(--surface)] text-[var(--muted)]"
            }`}
          >
            Auto 2s: {autoRefresh ? "ON" : "OFF"}
          </button>
          <button
            type="button"
            onClick={load}
            className="flex items-center gap-1.5 rounded-lg bg-[var(--accent)] px-3 py-2 text-xs font-semibold text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
          >
            <RefreshCw className="h-3.5 w-3.5" />
            Refresh
          </button>
        </div>
      </div>

      {error && (
        <div className="mt-4 rounded-xl border border-[var(--err)]/40 bg-[var(--err)]/10 px-4 py-2.5 text-xs text-[var(--err)]">
          {error}
        </div>
      )}

      <div className="mt-6 grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <div className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4">
          <div className="font-mono text-[11px] text-[var(--muted)]">WORKERS</div>
          <div className="mt-1.5 font-mono text-2xl font-semibold text-[var(--text)]">
            {rt ? `${rt.active_workers} / ${rt.max_workers}` : "—"}
          </div>
          <div className="mt-3 h-1.5 w-full overflow-hidden rounded-full bg-[var(--bg)]">
            <div className="h-full bg-[var(--accent)]" style={{ width: `${workerPct}%` }} />
          </div>
        </div>

        <div className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4">
          <div className="font-mono text-[11px] text-[var(--muted)]">QUEUE</div>
          <div className="mt-1.5 font-mono text-2xl font-semibold text-[var(--text)]">
            {rt ? `${rt.queued_jobs} / ${rt.queue_capacity}` : "—"}
          </div>
          <div className="mt-3 h-1.5 w-full overflow-hidden rounded-full bg-[var(--bg)]">
            <div className="h-full bg-[var(--accent)]" style={{ width: `${queuePct}%` }} />
          </div>
        </div>

        <div className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4">
          <div className="font-mono text-[11px] text-[var(--muted)]">DOCS / CHUNKS</div>
          <div className="mt-1.5 font-mono text-2xl font-semibold text-[var(--text)]">
            {counts ? `${counts.total_documents} / ${counts.total_chunks}` : "—"}
          </div>
        </div>

        <div className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4">
          <div className="font-mono text-[11px] text-[var(--muted)]">UPTIME</div>
          <div className="mt-1.5 font-mono text-2xl font-semibold text-[var(--text)]">
            {rt ? formatUptime(rt.uptime_secs) : "—"}
          </div>
        </div>
      </div>

      <div className="mt-6 overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead className="border-b border-[var(--border)] bg-[var(--bg)]/60 font-mono text-[11px] text-[var(--muted)]">
              <tr>
                <th className="px-4 py-2.5 font-medium">FILENAME</th>
                <th className="px-4 py-2.5 font-medium">STATUS</th>
                <th className="px-4 py-2.5 font-medium">CHUNKS</th>
                <th className="px-4 py-2.5 font-medium">DURATION</th>
                <th className="px-4 py-2.5 text-right font-medium">ACTION</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-[var(--border)]">
              {!snapshot || snapshot.recent_jobs.length === 0 ? (
                <tr>
                  <td colSpan={5} className="px-4 py-10 text-center text-[var(--muted)]">
                    No jobs recorded yet.
                  </td>
                </tr>
              ) : (
                snapshot.recent_jobs.map((job) => (
                  <tr key={job.job_id} className="hover:bg-[var(--surface-hover)]">
                    <td className="px-4 py-2.5 font-medium text-[var(--text)]">
                      {job.source_filename}
                    </td>
                    <td className="px-4 py-2.5">{statusPill(job.status)}</td>
                    <td className="px-4 py-2.5 font-mono text-[var(--muted)]">
                      {job.chunk_count ?? "—"}
                    </td>
                    <td className="px-4 py-2.5 font-mono text-[var(--muted)]">
                      {job.duration_ms} ms
                    </td>
                    <td className="px-4 py-2.5 text-right">
                      {job.status === "INDEXED" || job.status === "CHUNKED" ? (
                        <button
                          type="button"
                          onClick={() => handleInspect(job.doc_id)}
                          className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] bg-[var(--bg)] px-2 py-1 font-mono text-[11px] text-[var(--text)] hover:border-[var(--accent)]"
                        >
                          <Eye className="h-3 w-3" />
                          Chunks
                        </button>
                      ) : job.status === "FAILED" ? (
                        <span
                          title={job.error_reason ?? "Failed"}
                          className="cursor-help font-mono text-[11px] text-[var(--err)] underline decoration-dotted"
                        >
                          Error
                        </span>
                      ) : (
                        <span className="font-mono text-[11px] text-[var(--muted)]">In flight</span>
                      )}
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      </div>

      {inspectedDoc && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs">
          <div className="flex max-h-[85vh] w-full max-w-3xl flex-col rounded-2xl border border-[var(--border)] bg-[var(--bg)] shadow-2xl">
            <div className="flex items-center justify-between border-b border-[var(--border)] px-5 py-4">
              <div>
                <h2 className="text-sm font-semibold text-[var(--text)]">
                  {inspectedDoc.source_filename}
                </h2>
                <p className="font-mono text-[11px] text-[var(--muted)]">
                  {inspectedDoc.chunk_count} chunks
                </p>
              </div>
              <button
                type="button"
                onClick={() => setInspectedDoc(null)}
                className="rounded-lg p-1 text-[var(--muted)] hover:bg-[var(--surface)] hover:text-[var(--text)]"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="flex-1 space-y-3 overflow-y-auto p-5">
              {inspectedDoc.chunks.map((c) => (
                <div
                  key={c.chunk_id}
                  className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4"
                >
                  <div className="mb-2 flex items-center justify-between font-mono text-[11px] text-[var(--muted)]">
                    <span>
                      #{c.chunk_index} · {c.token_count} tokens · {c.section_path.join(" > ") || "Root"}
                    </span>
                    <span>p.{c.page_numbers.join(", ")}</span>
                  </div>
                  <pre className="whitespace-pre-wrap font-mono text-xs leading-relaxed text-[var(--text)]">
                    {c.content}
                  </pre>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
