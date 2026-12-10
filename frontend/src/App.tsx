import { useCallback, useEffect, useRef, useState } from "react";
import { Upload, WifiOff } from "lucide-react";
import { Sidebar, type NavTab } from "./components/Sidebar";
import { TopBar } from "./components/TopBar";
import { ChatView, type ChatTurn } from "./components/ChatView";
import { Composer } from "./components/Composer";
import { DocumentsView } from "./components/DocumentsView";
import { MonitorView } from "./components/MonitorView";
import { SettingsView } from "./components/SettingsView";
import { CommandPalette } from "./components/CommandPalette";
import {
  checkHealth,
  deleteDocument,
  getJobStatus,
  ingestDocument,
  listCollections,
  listDocuments,
  streamGenerate,
  type AttachedFileChip,
  type ChatHistoryMessage,
  type CollectionSummary,
  type DocumentListItem,
  type DocumentsSummary,
} from "./lib/api";

export function App() {
  const [apiUrl, setApiUrl] = useState("http://localhost:8080");
  const [apiOnline, setApiOnline] = useState(true);
  const [theme, setTheme] = useState<"dark" | "light">(() => {
    const saved = localStorage.getItem("rag-theme");
    return saved === "dark" ? "dark" : "light";
  });
  const [activeTab, setActiveTab] = useState<NavTab>("chat");
  const [activeCollection, setActiveCollection] = useState("default");
  const [topK, setTopK] = useState(5);
  const [rerankEnabled, setRerankEnabled] = useState(true);

  const [collections, setCollections] = useState<CollectionSummary[]>([]);
  const [documents, setDocuments] = useState<DocumentListItem[]>([]);
  const [summary, setSummary] = useState<DocumentsSummary>({
    total: 0,
    indexed: 0,
    processing: 0,
    failed: 0,
  });

  const [turns, setTurns] = useState<ChatTurn[]>([]);
  const [query, setQuery] = useState("");
  const [isStreaming, setIsStreaming] = useState(false);
  const [attachedFiles, setAttachedFiles] = useState<AttachedFileChip[]>([]);
  const [cmdOpen, setCmdOpen] = useState(false);
  const [isDraggingOver, setIsDraggingOver] = useState(false);

  const abortRef = useRef<AbortController | null>(null);
  const hiddenUploadRef = useRef<HTMLInputElement>(null);
  const dragDepthRef = useRef(0);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem("rag-theme", theme);
  }, [theme]);

  const toggleTheme = () => setTheme((t) => (t === "dark" ? "light" : "dark"));

  const refreshWorkspace = useCallback(async () => {
    const ok = await checkHealth(apiUrl);
    setApiOnline(ok);
    if (!ok) return;

    try {
      const [cols, docsResp] = await Promise.all([
        listCollections(apiUrl),
        listDocuments(apiUrl, activeCollection),
      ]);
      setCollections(cols);
      setDocuments(docsResp.documents);
      setSummary(docsResp.summary);
    } catch {
      // Keep previous state on transient poll errors
    }
  }, [apiUrl, activeCollection]);

  useEffect(() => {
    refreshWorkspace();
    const timer = setInterval(refreshWorkspace, 3000);
    return () => clearInterval(timer);
  }, [refreshWorkspace]);

  // Global Cmd+K / Ctrl+K shortcut
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCmdOpen((prev) => !prev);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const pollChipUntilTerminal = useCallback(
    (localId: string, jobId: string) => {
      const interval = setInterval(async () => {
        try {
          const job = await getJobStatus(apiUrl, jobId);
          setAttachedFiles((prev) =>
            prev.map((c) =>
              c.localId === localId
                ? {
                    ...c,
                    status: job.status,
                    docId: job.doc_id,
                    error: job.error_reason ?? undefined,
                  }
                : c
            )
          );
          if (job.status === "INDEXED" || job.status === "FAILED") {
            clearInterval(interval);
            refreshWorkspace();
          }
        } catch {
          clearInterval(interval);
        }
      }, 1000);
    },
    [apiUrl, refreshWorkspace]
  );

  const handleFilesSelected = useCallback(
    async (files: FileList) => {
      for (const file of Array.from(files)) {
        const localId = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
        setAttachedFiles((prev) => [
          ...prev,
          {
            localId,
            filename: file.name,
            sizeBytes: file.size,
            status: "UPLOADING",
          },
        ]);

        try {
          const { status, data } = await ingestDocument(apiUrl, file, activeCollection);
          setAttachedFiles((prev) =>
            prev.map((c) =>
              c.localId === localId
                ? {
                    ...c,
                    docId: data.doc_id,
                    jobId: data.job_id,
                    status: data.status,
                  }
                : c
            )
          );

          if (status === 200 && data.status === "INDEXED") {
            refreshWorkspace();
          } else if (data.job_id) {
            pollChipUntilTerminal(localId, data.job_id);
          }
        } catch (err) {
          setAttachedFiles((prev) =>
            prev.map((c) =>
              c.localId === localId
                ? {
                    ...c,
                    status: "FAILED",
                    error: err instanceof Error ? err.message : "Upload failed",
                  }
                : c
            )
          );
        }
      }
    },
    [apiUrl, activeCollection, pollChipUntilTerminal, refreshWorkspace]
  );

  const handleRemoveChip = async (chip: AttachedFileChip) => {
    setAttachedFiles((prev) => prev.filter((c) => c.localId !== chip.localId));
    if (chip.docId) {
      try {
        await deleteDocument(apiUrl, chip.docId);
        refreshWorkspace();
      } catch {
        // Ignore if already deleted
      }
    }
  };

  const handleDeleteDocument = async (docId: string) => {
    await deleteDocument(apiUrl, docId);
    setAttachedFiles((prev) => prev.filter((c) => c.docId !== docId));
    await refreshWorkspace();
  };

  const submitQuery = async (overrideQuery?: string) => {
    const text = (overrideQuery ?? query).trim();
    if (!text || isStreaming) return;

    setActiveTab("chat");
    if (!overrideQuery) setQuery("");

    const scopedChips = attachedFiles.filter((c) => c.docId && c.status === "INDEXED");
    const scopedDocIds = scopedChips.map((c) => c.docId!);
    const scopedNames = scopedChips.map((c) => c.filename);

    const history: ChatHistoryMessage[] = turns
      .filter((t) => !t.error && !t.done?.refused)
      .map((t) => ({ role: t.role, content: t.content }));

    const userTurnId = `u-${Date.now()}`;
    const assistantTurnId = `a-${Date.now() + 1}`;

    setTurns((prev) => [
      ...prev,
      {
        id: userTurnId,
        role: "user",
        content: text,
        scopedFiles: scopedNames.length > 0 ? scopedNames : undefined,
      },
      {
        id: assistantTurnId,
        role: "assistant",
        content: "",
        isStreaming: true,
      },
    ]);

    const controller = new AbortController();
    abortRef.current = controller;
    setIsStreaming(true);

    try {
      await streamGenerate(
        apiUrl,
        {
          query: text,
          messages: history,
          topK,
          collectionId: activeCollection,
          docIds: scopedDocIds.length > 0 ? scopedDocIds : undefined,
        },
        {
          onSources: (sources) => {
            setTurns((prev) =>
              prev.map((t) => (t.id === assistantTurnId ? { ...t, sources } : t))
            );
          },
          onToken: (delta) => {
            setTurns((prev) =>
              prev.map((t) =>
                t.id === assistantTurnId ? { ...t, content: t.content + delta } : t
              )
            );
          },
          onDone: (done) => {
            setTurns((prev) =>
              prev.map((t) =>
                t.id === assistantTurnId ? { ...t, done, isStreaming: false } : t
              )
            );
          },
          onError: (message) => {
            setTurns((prev) =>
              prev.map((t) =>
                t.id === assistantTurnId
                  ? { ...t, error: message, isStreaming: false }
                  : t
              )
            );
          },
        },
        controller.signal
      );
    } catch (err) {
      if ((err as Error).name !== "AbortError") {
        setTurns((prev) =>
          prev.map((t) =>
            t.id === assistantTurnId
              ? {
                  ...t,
                  error: err instanceof Error ? err.message : "Failed to generate answer",
                  isStreaming: false,
                }
              : t
          )
        );
      }
    } finally {
      setIsStreaming(false);
      abortRef.current = null;
      setTurns((prev) =>
        prev.map((t) => (t.id === assistantTurnId ? { ...t, isStreaming: false } : t))
      );
    }
  };

  const handleStopStream = () => {
    abortRef.current?.abort();
    setIsStreaming(false);
  };

  const handleNewChat = () => {
    abortRef.current?.abort();
    setIsStreaming(false);
    setTurns([]);
    setActiveTab("chat");
  };

  // Full-window drag-and-drop handlers
  const onDragEnter = (e: React.DragEvent) => {
    e.preventDefault();
    dragDepthRef.current += 1;
    setIsDraggingOver(true);
  };

  const onDragLeave = (e: React.DragEvent) => {
    e.preventDefault();
    dragDepthRef.current -= 1;
    if (dragDepthRef.current <= 0) {
      dragDepthRef.current = 0;
      setIsDraggingOver(false);
    }
  };

  const onDrop = (e: React.DragEvent) => {
    e.preventDefault();
    dragDepthRef.current = 0;
    setIsDraggingOver(false);
    if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
      handleFilesSelected(e.dataTransfer.files);
    }
  };

  return (
    <div
      className="min-h-screen bg-[var(--bg)] pl-[56px] text-[var(--text)]"
      onDragEnter={onDragEnter}
      onDragOver={(e) => e.preventDefault()}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
    >
      <input
        ref={hiddenUploadRef}
        type="file"
        accept=".pdf,.txt,.md,.csv"
        multiple
        hidden
        onChange={(e) => {
          if (e.target.files && e.target.files.length > 0) {
            handleFilesSelected(e.target.files);
            e.target.value = "";
          }
        }}
      />

      <Sidebar
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        onNewChat={handleNewChat}
      />

      <TopBar
        collections={collections}
        activeCollection={activeCollection}
        onSelectCollection={(col) => {
          setActiveCollection(col);
          setTurns([]);
          setAttachedFiles([]);
        }}
        summary={summary}
        apiOnline={apiOnline}
        theme={theme}
        onToggleTheme={toggleTheme}
        onOpenCommandPalette={() => setCmdOpen(true)}
      />

      {!apiOnline && (
        <div className="border-b border-[var(--err)]/30 bg-[var(--err)]/10 px-4 py-2 text-center font-mono text-xs text-[var(--err)]">
          <WifiOff className="mr-1.5 inline h-3.5 w-3.5" />
          Unable to reach <span className="underline">{apiUrl}</span>
        </div>
      )}

      {activeTab === "chat" && (
        <ChatView
          turns={turns}
          indexedCount={summary.indexed}
          onRequestUpload={() => hiddenUploadRef.current?.click()}
          composer={
            <Composer
              query={query}
              onQueryChange={setQuery}
              onSubmit={() => submitQuery()}
              isStreaming={isStreaming}
              onStopStream={handleStopStream}
              attachedFiles={attachedFiles}
              onFilesSelected={handleFilesSelected}
              onRemoveChip={handleRemoveChip}
            />
          }
        />
      )}

      {activeTab === "documents" && (
        <DocumentsView
          apiUrl={apiUrl}
          activeCollection={activeCollection}
          documents={documents}
          onUploadFiles={handleFilesSelected}
          onDeleteDocument={handleDeleteDocument}
          onRefresh={refreshWorkspace}
        />
      )}

      {activeTab === "monitor" && <MonitorView apiUrl={apiUrl} />}

      {activeTab === "settings" && (
        <SettingsView
          apiUrl={apiUrl}
          onApiUrlChange={setApiUrl}
          topK={topK}
          onTopKChange={setTopK}
          rerankEnabled={rerankEnabled}
          onRerankToggle={setRerankEnabled}
          theme={theme}
          onToggleTheme={toggleTheme}
        />
      )}

      <CommandPalette
        open={cmdOpen}
        onClose={() => setCmdOpen(false)}
        apiUrl={apiUrl}
        activeCollection={activeCollection}
        documents={documents}
        onNewChat={handleNewChat}
        onGoToDocuments={() => setActiveTab("documents")}
        onTriggerUpload={() => hiddenUploadRef.current?.click()}
        onAskAboutSnippet={(prompt) => submitQuery(prompt)}
      />

      {/* Full-Window Drag-and-Drop Overlay */}
      {isDraggingOver && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-[var(--bg)]/85 p-6 backdrop-blur-md">
          <div className="flex w-full max-w-lg flex-col items-center justify-center rounded-2xl border-2 border-dashed border-[var(--accent)] bg-[var(--surface)] px-8 py-16 text-center shadow-2xl">
            <Upload className="mb-3 h-8 w-8 text-[var(--accent)]" strokeWidth={1.5} />
            <p className="text-base font-semibold text-[var(--text)]">
              Drop files to ingest into{" "}
              <span className="font-mono">{activeCollection}</span>
            </p>
            <p className="mt-1 font-mono text-xs text-[var(--muted)]">
              .pdf · .txt · .md · .csv
            </p>
          </div>
        </div>
      )}
    </div>
  );
}
