import { MessageSquare, Database, Activity, Settings, Plus, Layers } from "lucide-react";

export type NavTab = "chat" | "documents" | "monitor" | "settings";

interface SidebarProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  onNewChat: () => void;
}

export function Sidebar({ activeTab, onSelectTab, onNewChat }: SidebarProps) {
  const navItems: { id: NavTab; label: string; icon: typeof MessageSquare }[] = [
    { id: "chat", label: "Chat", icon: MessageSquare },
    { id: "documents", label: "Documents", icon: Database },
    { id: "monitor", label: "Monitor", icon: Activity },
    { id: "settings", label: "Settings", icon: Settings },
  ];

  return (
    <aside className="fixed inset-y-0 left-0 z-30 flex w-[56px] flex-col items-center justify-between border-r border-[var(--border)] bg-[var(--bg)] py-3">
      <div className="flex flex-col items-center gap-4">
        <div
          className="flex h-9 w-9 items-center justify-center rounded-lg border border-[var(--border)] bg-[var(--surface)] text-[var(--accent)]"
          title="RAG Core"
        >
          <Layers className="h-4 w-4" strokeWidth={1.75} />
        </div>

        <nav className="flex flex-col items-center gap-1.5" aria-label="Primary">
          {navItems.map((item) => {
            const Icon = item.icon;
            const active = activeTab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => onSelectTab(item.id)}
                title={item.label}
                aria-label={item.label}
                className={`relative flex h-9 w-9 items-center justify-center rounded-lg transition-colors duration-150 ${
                  active
                    ? "border border-[var(--border)] bg-[var(--surface)] text-[var(--text)]"
                    : "text-[var(--muted)] hover:bg-[var(--surface)] hover:text-[var(--text)]"
                }`}
              >
                {active && (
                  <span className="absolute -left-[9px] h-5 w-[3px] rounded-r bg-[var(--accent)]" />
                )}
                <Icon className="h-4 w-4" strokeWidth={1.5} />
              </button>
            );
          })}
        </nav>
      </div>

      <button
        type="button"
        onClick={onNewChat}
        title="New Chat"
        aria-label="New Chat"
        className="flex h-9 w-9 items-center justify-center rounded-lg border border-[var(--border)] bg-[var(--surface)] text-[var(--muted)] transition-colors duration-150 hover:border-[var(--accent)] hover:text-[var(--text)]"
      >
        <Plus className="h-4 w-4" strokeWidth={1.75} />
      </button>
    </aside>
  );
}
