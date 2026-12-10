import { useRef } from "react";
import { Plus, ArrowUp, Square, FileText, X, Loader2, Check } from "lucide-react";
import { formatBytes, type AttachedFileChip } from "../lib/api";

interface ComposerProps {
  query: string;
  onQueryChange: (val: string) => void;
  onSubmit: () => void;
  isStreaming: boolean;
  onStopStream: () => void;
  attachedFiles: AttachedFileChip[];
  onFilesSelected: (files: FileList) => void;
  onRemoveChip: (chip: AttachedFileChip) => void;
}

export function Composer({
  query,
  onQueryChange,
  onSubmit,
  isStreaming,
  onStopStream,
  attachedFiles,
  onFilesSelected,
  onRemoveChip,
}: ComposerProps) {
  const fileInputRef = useRef<HTMLInputElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      if (!isStreaming && query.trim()) {
        onSubmit();
      }
    }
  };

  const handleInput = (e: React.ChangeEvent<HTMLTextAreaElement>) => {
    onQueryChange(e.target.value);
    const el = textareaRef.current;
    if (el) {
      el.style.height = "auto";
      el.style.height = `${Math.min(el.scrollHeight, 160)}px`;
    }
  };

  return (
    <div className="mx-auto w-full max-w-[740px]">
        {attachedFiles.length > 0 && (
          <div className="mb-2 flex flex-wrap gap-1.5 px-1">
            {attachedFiles.map((chip) => {
              const isDone = chip.status === "INDEXED";
              const isFailed = chip.status === "FAILED";
              return (
                <div
                  key={chip.localId}
                  className="flex items-center gap-2 rounded-full border border-[var(--border)] bg-[var(--surface)]/95 px-2.5 py-1 text-xs text-[var(--text)] backdrop-blur-md"
                >
                  <FileText className="h-3.5 w-3.5 text-[var(--muted)]" strokeWidth={1.5} />
                  <span className="max-w-[160px] truncate font-medium">{chip.filename}</span>
                  <span className="font-mono text-[10px] text-[var(--muted)]">
                    {formatBytes(chip.sizeBytes)}
                  </span>

                  {isDone ? (
                    <Check className="h-3.5 w-3.5 text-[var(--ok)]" strokeWidth={2} />
                  ) : isFailed ? (
                    <span className="font-mono text-[10px] text-[var(--err)]">FAILED</span>
                  ) : (
                    <Loader2 className="h-3.5 w-3.5 animate-spin text-[var(--warn)]" />
                  )}

                  <button
                    type="button"
                    onClick={() => onRemoveChip(chip)}
                    title="Remove file"
                    className="rounded-full p-0.5 text-[var(--muted)] transition-colors hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
                  >
                    <X className="h-3 w-3" />
                  </button>
                </div>
              );
            })}
          </div>
        )}

        <div className="flex items-end gap-2 rounded-2xl border border-[var(--border)] bg-[var(--surface)] p-2 shadow-sm transition-colors focus-within:border-[var(--accent)]">
          <input
            ref={fileInputRef}
            type="file"
            accept=".pdf,.txt,.md,.csv"
            multiple
            hidden
            onChange={(e) => {
              if (e.target.files && e.target.files.length > 0) {
                onFilesSelected(e.target.files);
                e.target.value = "";
              }
            }}
          />

          <button
            type="button"
            onClick={() => fileInputRef.current?.click()}
            title="Upload files (.pdf, .txt, .md, .csv)"
            aria-label="Upload files"
            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-[var(--border)] bg-[var(--bg)] text-[var(--muted)] transition-colors hover:text-[var(--text)]"
          >
            <Plus className="h-4 w-4" strokeWidth={1.75} />
          </button>

          <textarea
            ref={textareaRef}
            rows={1}
            value={query}
            onChange={handleInput}
            onKeyDown={handleKeyDown}
            placeholder="Ask a question..."
            className="max-h-40 min-h-[32px] flex-1 resize-none bg-transparent py-1.5 text-sm text-[var(--text)] placeholder-[var(--muted)] outline-none"
          />

          {isStreaming ? (
            <button
              type="button"
              onClick={onStopStream}
              title="Stop generating"
              aria-label="Stop generating"
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-[var(--accent)] text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
            >
              <Square className="h-3.5 w-3.5 fill-current" />
            </button>
          ) : (
            <button
              type="button"
              onClick={onSubmit}
              disabled={!query.trim()}
              title="Send"
              aria-label="Send"
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-[var(--accent)] text-[var(--accent-ink)] transition-colors hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:bg-[var(--border)] disabled:text-[var(--muted)]"
            >
              <ArrowUp className="h-4 w-4" strokeWidth={2} />
            </button>
          )}
        </div>
    </div>
  );
}
