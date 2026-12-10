import { useState } from "react";
import { ChevronDown, Plus, Search, Check, Sun, Moon } from "lucide-react";
import type { CollectionSummary, DocumentsSummary } from "../lib/api";

interface TopBarProps {
  collections: CollectionSummary[];
  activeCollection: string;
  onSelectCollection: (id: string) => void;
  summary: DocumentsSummary;
  apiOnline: boolean;
  theme: "dark" | "light";
  onToggleTheme: () => void;
  onOpenCommandPalette: () => void;
}

export function TopBar({
  collections,
  activeCollection,
  onSelectCollection,
  summary,
  apiOnline,
  theme,
  onToggleTheme,
  onOpenCommandPalette,
}: TopBarProps) {
  const [dropdownOpen, setDropdownOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [newCollectionName, setNewCollectionName] = useState("");

  const allNames = Array.from(
    new Set(["default", activeCollection, ...collections.map((c) => c.collection_id)])
  );

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = newCollectionName
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9_-]/g, "-");
    if (!cleaned) return;
    onSelectCollection(cleaned);
    setNewCollectionName("");
    setCreating(false);
    setDropdownOpen(false);
  };

  return (
    <header className="sticky top-0 z-20 flex h-12 items-center justify-between border-b border-[var(--border)] bg-[var(--bg)]/90 px-4 backdrop-blur-md">
      {/* Collection Switcher */}
      <div className="relative">
        <button
          type="button"
          onClick={() => setDropdownOpen((o) => !o)}
          className="flex items-center gap-2 rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2.5 py-1 text-xs font-medium text-[var(--text)] transition-colors hover:bg-[var(--surface-hover)]"
        >
          <span className="h-1.5 w-1.5 rounded-full bg-[var(--accent)]" />
          <span className="font-mono">{activeCollection}</span>
          <ChevronDown className="h-3.5 w-3.5 text-[var(--muted)]" strokeWidth={1.5} />
        </button>

        {dropdownOpen && (
          <div className="absolute left-0 mt-1.5 w-56 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-1.5 shadow-xl">
            <div className="max-h-48 overflow-y-auto">
              {allNames.map((name) => {
                const stats = collections.find((c) => c.collection_id === name);
                const selected = name === activeCollection;
                return (
                  <button
                    key={name}
                    type="button"
                    onClick={() => {
                      onSelectCollection(name);
                      setDropdownOpen(false);
                    }}
                    className={`flex w-full items-center justify-between rounded-lg px-2 py-1.5 text-xs transition-colors ${
                      selected
                        ? "bg-[var(--surface-hover)] text-[var(--text)]"
                        : "text-[var(--muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
                    }`}
                  >
                    <span className="flex items-center gap-2 font-mono">
                      {selected ? (
                        <Check className="h-3 w-3 text-[var(--accent)]" />
                      ) : (
                        <span className="w-3" />
                      )}
                      {name}
                    </span>
                    <span className="font-mono text-[10px] text-[var(--muted)]">
                      {stats ? stats.indexed_docs : 0}
                    </span>
                  </button>
                );
              })}
            </div>

            <div className="mt-1 border-t border-[var(--border)] pt-1.5">
              {!creating ? (
                <button
                  type="button"
                  onClick={() => setCreating(true)}
                  className="flex w-full items-center gap-1.5 rounded-lg px-2 py-1.5 text-xs text-[var(--text)] hover:bg-[var(--surface-hover)]"
                >
                  <Plus className="h-3.5 w-3.5" />
                  New collection
                </button>
              ) : (
                <form onSubmit={handleCreate} className="flex items-center gap-1 px-1">
                  <input
                    type="text"
                    value={newCollectionName}
                    onChange={(e) => setNewCollectionName(e.target.value)}
                    placeholder="name"
                    autoFocus
                    className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2 py-1 font-mono text-xs text-[var(--text)] outline-none focus:border-[var(--accent)]"
                  />
                  <button
                    type="submit"
                    className="rounded-md bg-[var(--accent)] px-2 py-1 text-[11px] font-semibold text-[var(--accent-ink)]"
                  >
                    Add
                  </button>
                </form>
              )}
            </div>
          </div>
        )}
      </div>

      {/* Command Palette Trigger */}
      <button
        type="button"
        onClick={onOpenCommandPalette}
        className="hidden sm:flex items-center gap-2.5 rounded-full border border-[var(--border)] bg-[var(--surface)] px-3 py-1 text-xs text-[var(--muted)] transition-colors hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
      >
        <Search className="h-3.5 w-3.5" strokeWidth={1.5} />
        <span>Search...</span>
        <kbd className="rounded border border-[var(--border)] bg-[var(--bg)] px-1.5 py-0.5 font-mono text-[10px]">
          ⌘K
        </kbd>
      </button>

      {/* Right: Status + Theme Toggle */}
      <div className="flex items-center gap-2">
        {summary.processing > 0 && (
          <div className="flex items-center gap-1.5 rounded-full border border-[var(--warn)]/30 bg-[var(--warn)]/10 px-2.5 py-1 font-mono text-[11px] text-[var(--warn)]">
            <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-[var(--warn)]" />
            <span>{summary.processing}</span>
          </div>
        )}

        <div
          className={`flex items-center gap-1.5 rounded-full border px-2.5 py-1 font-mono text-[11px] ${
            apiOnline
              ? "border-[var(--border)] bg-[var(--surface)] text-[var(--text)]"
              : "border-[var(--err)]/40 bg-[var(--err)]/10 text-[var(--err)]"
          }`}
        >
          <span
            className={`h-1.5 w-1.5 rounded-full ${
              apiOnline ? "bg-[var(--ok)]" : "bg-[var(--err)]"
            }`}
          />
          <span>{apiOnline ? `${summary.indexed} Indexed` : "Offline"}</span>
        </div>

        <button
          type="button"
          onClick={onToggleTheme}
          title={theme === "dark" ? "Switch to light mode" : "Switch to dark mode"}
          aria-label="Toggle theme"
          className="flex h-7 w-7 items-center justify-center rounded-lg border border-[var(--border)] bg-[var(--surface)] text-[var(--muted)] transition-colors hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
        >
          {theme === "dark" ? (
            <Sun className="h-3.5 w-3.5" strokeWidth={1.5} />
          ) : (
            <Moon className="h-3.5 w-3.5" strokeWidth={1.5} />
          )}
        </button>
      </div>
    </header>
  );
}
