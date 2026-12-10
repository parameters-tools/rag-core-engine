import { useState, useEffect, useRef } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import {
  FileText,
  AlertTriangle,
  X,
  Upload,
  PanelRightOpen,
} from "lucide-react";
import type { GenerateDoneEvent, SourceCitation } from "../lib/api";

export interface ChatTurn {
  id: string;
  role: "user" | "assistant";
  content: string;
  scopedFiles?: string[];
  sources?: SourceCitation[];
  done?: GenerateDoneEvent;
  error?: string;
  isStreaming?: boolean;
}

interface ChatViewProps {
  turns: ChatTurn[];
  indexedCount: number;
  onRequestUpload: () => void;
  composer: React.ReactNode;
}

function linkifyCitations(markdown: string): string {
  return markdown.replace(/\[(\d+)\](?!\()/g, "[$1](#cite-$1)");
}

export function ChatView({
  turns,
  indexedCount,
  onRequestUpload,
  composer,
}: ChatViewProps) {
  const bottomRef = useRef<HTMLDivElement>(null);
  const [paneSources, setPaneSources] = useState<SourceCitation[] | null>(null);
  const [activeSourceId, setActiveSourceId] = useState<number>(1);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [turns]);

  // Close split pane if conversation is cleared
  useEffect(() => {
    if (turns.length === 0) {
      setPaneSources(null);
    }
  }, [turns.length]);

  const openCitation = (sources: SourceCitation[], id: number) => {
    setPaneSources(sources);
    setActiveSourceId(id);
  };

  const activeSource =
    paneSources?.find((s) => s.id === activeSourceId) ?? paneSources?.[0] ?? null;

  return (
    <div className="flex h-[calc(100vh-48px)] overflow-hidden">
      {/* Main Chat Column */}
      <div className="relative flex flex-1 flex-col overflow-hidden">
        <div className="flex-1 overflow-y-auto px-4 pt-6 pb-8">
          {turns.length === 0 ? (
            <div className="mx-auto flex h-full max-w-[720px] flex-col items-center justify-center text-center">
              <h1 className="font-serif text-3xl font-medium tracking-tight text-[var(--text)] sm:text-4xl">
                Ask your documents.
              </h1>

              {indexedCount === 0 ? (
                <button
                  type="button"
                  onClick={onRequestUpload}
                  className="mt-5 flex items-center gap-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] px-4 py-2 text-xs font-medium text-[var(--text)] transition-colors hover:border-[var(--accent)] hover:bg-[var(--surface-hover)]"
                >
                  <Upload className="h-3.5 w-3.5 text-[var(--accent)]" strokeWidth={1.75} />
                  Upload PDF, Markdown, TXT, or CSV
                </button>
              ) : (
                <p className="mt-2 font-mono text-xs text-[var(--muted)]">
                  {indexedCount} indexed · Press ⌘K to search
                </p>
              )}
            </div>
          ) : (
            <div className="mx-auto flex max-w-[740px] flex-col gap-7">
              {turns.map((turn) => {
                if (turn.role === "user") {
                  return (
                    <div key={turn.id} className="flex justify-end">
                      <div className="max-w-[85%] rounded-2xl border border-[var(--border)] bg-[var(--surface)] px-4 py-3 text-[14px] text-[var(--text)] shadow-xs">
                        {turn.scopedFiles && turn.scopedFiles.length > 0 && (
                          <div className="mb-2 flex flex-wrap gap-1.5">
                            {turn.scopedFiles.map((fname) => (
                              <span
                                key={fname}
                                className="inline-flex items-center gap-1 rounded-full border border-[var(--border)] bg-[var(--bg)] px-2 py-0.5 font-mono text-[10px] text-[var(--muted)]"
                              >
                                <FileText className="h-3 w-3" />
                                {fname}
                              </span>
                            ))}
                          </div>
                        )}
                        <p className="whitespace-pre-wrap leading-relaxed">{turn.content}</p>
                      </div>
                    </div>
                  );
                }

                const sources = turn.sources ?? [];
                const isRefused = turn.done?.refused === true;
                const isPaneForThisTurn =
                  paneSources !== null &&
                  sources.length > 0 &&
                  paneSources[0]?.chunk_id === sources[0]?.chunk_id;

                return (
                  <div key={turn.id} className="flex flex-col gap-3">
                    {turn.error ? (
                      <div className="flex items-start gap-2.5 rounded-xl border border-[var(--err)]/40 bg-[var(--err)]/10 px-4 py-3 text-xs text-[var(--err)]">
                        <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                        <span>{turn.error}</span>
                      </div>
                    ) : isRefused ? (
                      <div className="rounded-xl border border-[var(--warn)]/40 bg-[var(--warn)]/10 px-4 py-3 text-sm text-[var(--text)]">
                        <p>{turn.content}</p>
                      </div>
                    ) : turn.isStreaming && !turn.content ? (
                      <div className="inline-flex items-center gap-2.5 py-2 text-xs text-[var(--muted)]">
                        <span className="rag-bobber inline-flex items-center gap-1" aria-hidden="true">
                          <span />
                          <span />
                          <span />
                        </span>
                        <span className="font-mono text-[11px]">Searching evidence &amp; drafting...</span>
                      </div>
                    ) : (
                      <div className="rag-prose">
                        <ReactMarkdown
                          remarkPlugins={[remarkGfm]}
                          components={{
                            a({ href, children }) {
                              if (href && href.startsWith("#cite-")) {
                                const citeNum = Number(href.slice(6));
                                const matched = sources.find((s) => s.id === citeNum);
                                const isSelected =
                                  isPaneForThisTurn && activeSourceId === citeNum;
                                return (
                                  <button
                                    type="button"
                                    onClick={() => matched && openCitation(sources, citeNum)}
                                    className={`mx-0.5 inline-flex items-center rounded px-1.5 py-0.5 font-mono text-[11px] font-semibold transition-colors ${
                                      isSelected
                                        ? "bg-[var(--text)] text-[var(--bg)]"
                                        : matched
                                          ? "bg-[var(--accent)] text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
                                          : "bg-[var(--surface)] text-[var(--muted)]"
                                    }`}
                                  >
                                    [{children}]
                                  </button>
                                );
                              }
                              return (
                                <a href={href} target="_blank" rel="noreferrer" className="underline">
                                  {children}
                                </a>
                              );
                            },
                          }}
                        >
                          {linkifyCitations(turn.content)}
                        </ReactMarkdown>
                        {turn.isStreaming && (
                          <span className="rag-bobber mt-1 inline-flex items-center gap-1" aria-label="Generating">
                            <span />
                            <span />
                            <span />
                          </span>
                        )}
                      </div>
                    )}

                    {(sources.length > 0 || turn.done) && (
                      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border)] pt-2.5 text-xs text-[var(--muted)]">
                        {sources.length > 0 ? (
                          <button
                            type="button"
                            onClick={() =>
                              isPaneForThisTurn
                                ? setPaneSources(null)
                                : openCitation(sources, sources[0].id)
                            }
                            className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 font-mono text-[11px] transition-colors ${
                              isPaneForThisTurn
                                ? "border-[var(--accent)] bg-[var(--accent)]/15 text-[var(--text)]"
                                : "border-[var(--border)] bg-[var(--surface)] text-[var(--text)] hover:bg-[var(--surface-hover)]"
                            }`}
                          >
                            <PanelRightOpen className="h-3.5 w-3.5" />
                            <span>Evidence ({sources.length})</span>
                          </button>
                        ) : (
                          <span />
                        )}

                        {turn.done && (
                          <div className="flex items-center gap-3 font-mono text-[11px]">
                            <span>{turn.done.retrieval_ms}ms ret</span>
                            <span>{turn.done.generation_ms}ms gen</span>
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
              <div ref={bottomRef} />
            </div>
          )}
        </div>

        {/* Floating Composer Docked Inside Chat Column */}
        <div className="px-4 pb-5 pt-2">{composer}</div>
      </div>

      {/* Persistent Right-Hand Split Pane for Sources */}
      {paneSources && activeSource && (
        <aside
          className="flex w-[360px] shrink-0 flex-col border-l border-[var(--border)] bg-[var(--surface)] lg:w-[420px]"
          aria-label="Source Inspector"
        >
          <div className="flex items-center justify-between border-b border-[var(--border)] px-4 py-3">
            <span className="font-serif text-sm font-medium text-[var(--text)]">
              Evidence Margin ({paneSources.length})
            </span>
            <button
              type="button"
              onClick={() => setPaneSources(null)}
              title="Close sources"
              className="rounded-lg p-1 text-[var(--muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          {/* Citation Switcher Pills */}
          <div className="flex flex-wrap gap-1.5 border-b border-[var(--border)] px-4 py-2.5">
            {paneSources.map((src) => {
              const selected = src.id === activeSource.id;
              return (
                <button
                  key={src.chunk_id}
                  type="button"
                  onClick={() => setActiveSourceId(src.id)}
                  className={`rounded-md px-2 py-1 font-mono text-[11px] font-semibold transition-colors ${
                    selected
                      ? "bg-[var(--accent)] text-[var(--accent-ink)]"
                      : "border border-[var(--border)] bg-[var(--bg)] text-[var(--muted)] hover:text-[var(--text)]"
                  }`}
                >
                  [{src.id}]
                </button>
              );
            })}
          </div>

          {/* Active Source Passage */}
          <div className="flex-1 overflow-y-auto p-4">
            <div className="text-sm font-semibold text-[var(--text)]">
              {activeSource.source_filename}
            </div>

            <div className="mt-2 flex flex-wrap gap-1.5 font-mono text-[11px] text-[var(--muted)]">
              <span className="rounded border border-[var(--border)] bg-[var(--bg)] px-2 py-0.5">
                {activeSource.section_path.join(" > ") || "Root"}
              </span>
              <span className="rounded border border-[var(--border)] bg-[var(--bg)] px-2 py-0.5">
                p.{activeSource.page_numbers.join(", ") || "—"}
              </span>
              {activeSource.rerank_score != null && (
                <span className="rounded border border-[var(--ok)]/30 bg-[var(--ok)]/10 px-2 py-0.5 text-[var(--ok)]">
                  score {activeSource.rerank_score.toFixed(3)}
                </span>
              )}
            </div>

            <div className="mt-4 rounded-xl border border-[var(--border)] bg-[var(--bg)] p-3.5 font-mono text-xs leading-relaxed whitespace-pre-wrap text-[var(--text)]">
              {activeSource.content}
            </div>
          </div>
        </aside>
      )}
    </div>
  );
}
