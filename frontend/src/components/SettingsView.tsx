interface SettingsViewProps {
  apiUrl: string;
  onApiUrlChange: (url: string) => void;
  topK: number;
  onTopKChange: (k: number) => void;
  rerankEnabled: boolean;
  onRerankToggle: (val: boolean) => void;
  theme: "dark" | "light";
  onToggleTheme: () => void;
}

export function SettingsView({
  apiUrl,
  onApiUrlChange,
  topK,
  onTopKChange,
  rerankEnabled,
  onRerankToggle,
  theme,
  onToggleTheme,
}: SettingsViewProps) {
  return (
    <div className="mx-auto max-w-2xl px-6 py-8">
      <div className="border-b border-[var(--border)] pb-4">
        <h1 className="text-xl font-semibold text-[var(--text)]">Settings</h1>
      </div>

      <div className="mt-6 space-y-5 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-5">
        <div>
          <label className="block font-mono text-xs font-medium text-[var(--muted)]">
            API BASE URL
          </label>
          <input
            type="url"
            value={apiUrl}
            onChange={(e) => onApiUrlChange(e.target.value)}
            className="mt-1.5 w-full rounded-lg border border-[var(--border)] bg-[var(--bg)] px-3 py-2 font-mono text-xs text-[var(--text)] outline-none focus:border-[var(--accent)]"
          />
        </div>

        <div>
          <label className="block font-mono text-xs font-medium text-[var(--muted)]">
            RETRIEVAL TOP_K
          </label>
          <select
            value={topK}
            onChange={(e) => onTopKChange(Number(e.target.value))}
            className="mt-1.5 w-full rounded-lg border border-[var(--border)] bg-[var(--bg)] px-3 py-2 font-mono text-xs text-[var(--text)] outline-none focus:border-[var(--accent)]"
          >
            <option value={3}>3 chunks</option>
            <option value={5}>5 chunks</option>
            <option value={8}>8 chunks</option>
            <option value={12}>12 chunks</option>
          </select>
        </div>

        <div className="flex items-center justify-between border-t border-[var(--border)] pt-4">
          <div className="text-sm font-medium text-[var(--text)]">Cross-Encoder Reranker</div>
          <button
            type="button"
            onClick={() => onRerankToggle(!rerankEnabled)}
            className={`rounded-full border px-3 py-1 font-mono text-xs font-semibold ${
              rerankEnabled
                ? "border-[var(--ok)]/40 bg-[var(--ok)]/15 text-[var(--ok)]"
                : "border-[var(--border)] bg-[var(--bg)] text-[var(--muted)]"
            }`}
          >
            {rerankEnabled ? "ON" : "OFF"}
          </button>
        </div>

        <div className="flex items-center justify-between border-t border-[var(--border)] pt-4">
          <div className="text-sm font-medium text-[var(--text)]">Appearance</div>
          <button
            type="button"
            onClick={onToggleTheme}
            className="rounded-full border border-[var(--border)] bg-[var(--bg)] px-3 py-1 font-mono text-xs font-semibold text-[var(--text)] hover:border-[var(--accent)]"
          >
            {theme === "dark" ? "DARK" : "LIGHT"}
          </button>
        </div>
      </div>
    </div>
  );
}
