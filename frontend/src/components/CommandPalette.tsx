import { useEffect, useState } from "react";
import { Search, Plus, Database, Upload, FileText, Sparkles } from "lucide-react";
import {
  retrieveChunks,
  type DocumentListItem,
  type RetrievedChunk,
} from "../lib/api";

interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  apiUrl: string;
  activeCollection: string;
  documents: DocumentListItem[];
  onNewChat: () => void;
  onGoToDocuments: () => void;
  onTriggerUpload: () => void;
  onAskAboutSnippet: (prompt: string) => void;
}

export function CommandPalette({
  open,
  onClose,
  apiUrl,
  activeCollection,
  documents,
  onNewChat,
  onGoToDocuments,
  onTriggerUpload,
  onAskAboutSnippet,
}: CommandPaletteProps) {
  const [query, setQuery] = useState("");
  const [snippets, setSnippets] = useState<RetrievedChunk[]>([]);
  const [searching, setSearching] = useState(false);

  useEffect(() => {
    if (!open) {
      setQuery("");
      setSnippets([]);
      return;
    }
    const handleEsc = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", handleEsc);
    return () => window.removeEventListener("keydown", handleEsc);
  }, [open, onClose]);

  useEffect(() => {
    if (!open) return;
    const trimmed = query.trim();
    if (trimmed.length < 3) {
      setSnippets([]);
      return;
    }

    const timer = setTimeout(async () => {
      setSearching(true);
      try {
        const res = await retrieveChunks(apiUrl, trimmed, {
          topK: 4,
          collectionId: activeCollection,
          rerank: false,
        });
        setSnippets(res.results);
      } catch {
        setSnippets([]);
      } finally {
        setSearching(false);
      }
    }, 220);

    return () => clearTimeout(timer);
  }, [query, open, apiUrl, activeCollection]);

  if (!open) return null;

  const qLower = query.trim().toLowerCase();
  const actions = [
    { label: "New Chat", icon: Plus, run: () => { onNewChat(); onClose(); } },
    { label: "Upload Document", icon: Upload, run: () => { onTriggerUpload(); onClose(); } },
    { label: "Documents", icon: Database, run: () => { onGoToDocuments(); onClose(); } },
  ].filter((a) => !qLower || a.label.toLowerCase().includes(qLower));

  const matchingDocs = documents
    .filter((d) => !qLower || d.source_filename.toLowerCase().includes(qLower))
    .slice(0, 5);

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/55 px-4 pt-[12vh] backdrop-blur-md"
      onClick={onClose}
    >
      <div
        className="w-full max-w-xl overflow-hidden rounded-2xl border border-[var(--border)] bg-[var(--surface)] shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-3 border-b border-[var(--border)] px-4 py-3">
          <Search className="h-4 w-4 text-[var(--muted)]" strokeWidth={1.5} />
          <input
            type="text"
            autoFocus
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search documents, snippets, or actions..."
            className="w-full bg-transparent text-sm text-[var(--text)] placeholder-[var(--muted)] outline-none"
          />
          <kbd className="rounded border border-[var(--border)] bg-[var(--bg)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--muted)]">
            ESC
          </kbd>
        </div>

        <div className="max-h-[60vh] overflow-y-auto p-2">
          {actions.length > 0 && (
            <div className="mb-2">
              {actions.map((act) => {
                const Icon = act.icon;
                return (
                  <button
                    key={act.label}
                    type="button"
                    onClick={act.run}
                    className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-xs text-[var(--text)] hover:bg-[var(--surface-hover)]"
                  >
                    <Icon className="h-3.5 w-3.5 text-[var(--accent)]" strokeWidth={1.5} />
                    <span>{act.label}</span>
                  </button>
                );
              })}
            </div>
          )}

          {matchingDocs.length > 0 && (
            <div className="mb-2 border-t border-[var(--border)] pt-2">
              {matchingDocs.map((doc) => (
                <button
                  key={doc.doc_id}
                  type="button"
                  onClick={() => {
                    onGoToDocuments();
                    onClose();
                  }}
                  className="flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-xs text-[var(--text)] hover:bg-[var(--surface-hover)]"
                >
                  <span className="flex items-center gap-2 truncate">
                    <FileText className="h-3.5 w-3.5 text-[var(--muted)]" strokeWidth={1.5} />
                    <span className="truncate">{doc.source_filename}</span>
                  </span>
                  <span className="font-mono text-[10px] text-[var(--ok)]">{doc.status}</span>
                </button>
              ))}
            </div>
          )}

          {(searching || snippets.length > 0) && (
            <div className="border-t border-[var(--border)] pt-2">
              {searching && (
                <div className="px-2.5 py-1.5 font-mono text-[11px] text-[var(--muted)]">
                  Searching...
                </div>
              )}
              {snippets.map((snip) => (
                <button
                  key={snip.chunk_id}
                  type="button"
                  onClick={() => {
                    onAskAboutSnippet(query.trim());
                    onClose();
                  }}
                  className="mb-1 flex w-full flex-col gap-1 rounded-lg border border-[var(--border)] bg-[var(--bg)]/60 px-3 py-2 text-left hover:border-[var(--accent)]"
                >
                  <div className="flex items-center justify-between font-mono text-[10px] text-[var(--muted)]">
                    <span className="flex items-center gap-1.5 text-[var(--text)]">
                      <Sparkles className="h-3 w-3 text-[var(--accent)]" />
                      {snip.source_filename}
                    </span>
                    <span>p.{snip.page_numbers.join(",")}</span>
                  </div>
                  <p className="line-clamp-2 text-xs text-[var(--muted)]">{snip.content}</p>
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
