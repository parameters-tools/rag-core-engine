import { useRef, useState } from "react";
import { Upload, Trash2, Eye, X, FileText, RefreshCw } from "lucide-react";
import {
  formatBytes,
  getDocumentChunks,
  type ChunkedDocument,
  type DocumentListItem,
} from "../lib/api";

interface DocumentsViewProps {
  apiUrl: string;
  activeCollection: string;
  documents: DocumentListItem[];
  onUploadFiles: (files: FileList) => void;
  onDeleteDocument: (docId: string) => Promise<void>;
  onRefresh: () => void;
}

export function DocumentsView({
  apiUrl,
  activeCollection,
  documents,
  onUploadFiles,
  onDeleteDocument,
  onRefresh,
}: DocumentsViewProps) {
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [inspectedDoc, setInspectedDoc] = useState<ChunkedDocument | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const handleInspect = async (docId: string) => {
    setError(null);
    try {
      const data = await getDocumentChunks(apiUrl, docId);
      setInspectedDoc(data);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load chunks");
    }
  };

  const handleDelete = async (docId: string) => {
    setError(null);
    setDeletingId(docId);
    try {
      await onDeleteDocument(docId);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to delete document");
    } finally {
      setDeletingId(null);
    }
  };

  const renderStatusPill = (doc: DocumentListItem) => {
    if (doc.status === "INDEXED") {
      return (
        <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--ok)]/30 bg-[var(--ok)]/10 px-2.5 py-0.5 font-mono text-[11px] text-[var(--ok)]">
          <span className="h-1.5 w-1.5 rounded-full bg-[var(--ok)]" />
          INDEXED
        </span>
      );
    }
    if (doc.status === "FAILED") {
      return (
        <span
          title={doc.error_message ?? "Failed"}
          className="inline-flex items-center gap-1.5 rounded-full border border-[var(--err)]/30 bg-[var(--err)]/10 px-2.5 py-0.5 font-mono text-[11px] text-[var(--err)]"
        >
          <span className="h-1.5 w-1.5 rounded-full bg-[var(--err)]" />
          FAILED
        </span>
      );
    }
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--warn)]/30 bg-[var(--warn)]/10 px-2.5 py-0.5 font-mono text-[11px] text-[var(--warn)]">
        <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-[var(--warn)]" />
        {doc.status}
      </span>
    );
  };

  return (
    <div className="mx-auto max-w-5xl px-6 py-8">
      <div className="flex flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] pb-5">
        <div>
          <h1 className="text-xl font-semibold text-[var(--text)]">Documents</h1>
          <p className="mt-1 font-mono text-xs text-[var(--muted)]">
            {activeCollection} · {documents.length} files
          </p>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={onRefresh}
            className="flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--surface)] px-3 py-2 text-xs text-[var(--muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
          >
            <RefreshCw className="h-3.5 w-3.5" />
            Refresh
          </button>

          <input
            ref={fileInputRef}
            type="file"
            accept=".pdf,.txt,.md,.csv"
            multiple
            hidden
            onChange={(e) => {
              if (e.target.files && e.target.files.length > 0) {
                onUploadFiles(e.target.files);
                e.target.value = "";
              }
            }}
          />
          <button
            type="button"
            onClick={() => fileInputRef.current?.click()}
            className="flex items-center gap-1.5 rounded-lg bg-[var(--accent)] px-3.5 py-2 text-xs font-semibold text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
          >
            <Upload className="h-3.5 w-3.5" />
            Upload
          </button>
        </div>
      </div>

      {error && (
        <div className="mt-4 rounded-xl border border-[var(--err)]/40 bg-[var(--err)]/10 px-4 py-2.5 text-xs text-[var(--err)]">
          {error}
        </div>
      )}

      <div className="mt-6 overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
        <table className="w-full text-left text-xs">
          <thead className="border-b border-[var(--border)] bg-[var(--bg)]/60 font-mono text-[11px] text-[var(--muted)]">
            <tr>
              <th className="px-4 py-3 font-medium">FILENAME</th>
              <th className="px-4 py-3 font-medium">STATUS</th>
              <th className="px-4 py-3 font-medium">CHUNKS</th>
              <th className="px-4 py-3 font-medium">SIZE</th>
              <th className="px-4 py-3 text-right font-medium">ACTIONS</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-[var(--border)]">
            {documents.length === 0 ? (
              <tr>
                <td colSpan={5} className="px-4 py-10 text-center text-[var(--muted)]">
                  No documents in <span className="font-mono">{activeCollection}</span>.
                </td>
              </tr>
            ) : (
              documents.map((doc) => (
                <tr key={doc.doc_id} className="transition-colors hover:bg-[var(--surface-hover)]">
                  <td className="px-4 py-3">
                    <div className="flex items-center gap-2">
                      <FileText className="h-4 w-4 shrink-0 text-[var(--muted)]" strokeWidth={1.5} />
                      <span className="font-medium text-[var(--text)]">{doc.source_filename}</span>
                    </div>
                  </td>
                  <td className="px-4 py-3">{renderStatusPill(doc)}</td>
                  <td className="px-4 py-3 font-mono text-[var(--muted)]">
                    {doc.chunk_count ?? "—"}
                  </td>
                  <td className="px-4 py-3 font-mono text-[var(--muted)]">
                    {formatBytes(doc.file_size_bytes)}
                  </td>
                  <td className="px-4 py-3 text-right">
                    <div className="inline-flex items-center gap-1.5">
                      {(doc.status === "INDEXED" || doc.status === "CHUNKED") && (
                        <button
                          type="button"
                          onClick={() => handleInspect(doc.doc_id)}
                          className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1 font-mono text-[11px] text-[var(--text)] hover:border-[var(--accent)]"
                        >
                          <Eye className="h-3 w-3" />
                          Chunks
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={deletingId === doc.doc_id}
                        onClick={() => handleDelete(doc.doc_id)}
                        className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1 font-mono text-[11px] text-[var(--muted)] hover:border-[var(--err)] hover:text-[var(--err)] disabled:opacity-50"
                      >
                        <Trash2 className="h-3 w-3" />
                        {deletingId === doc.doc_id ? "..." : "Delete"}
                      </button>
                    </div>
                  </td>
                </tr>
              ))
            )}
          </tbody>
        </table>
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
