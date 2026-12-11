import { useState } from "react";
import { Search } from "lucide-react";
import { formatActionLabel, type G403State } from "../types";

interface AssignmentsPanelProps {
  g403: G403State;
  selectedButton: number;
  onSelectButton: (index: number) => void;
  onAssignButton: (index: number, action: string) => void;
}

type CategoryTab = "ALL" | "MOUSE" | "DPI" | "SYSTEM";

const COMMANDS: { action: string; label: string; category: CategoryTab }[] = [
  { action: "button 1", label: "Primary Click", category: "MOUSE" },
  { action: "button 2", label: "Secondary Click", category: "MOUSE" },
  { action: "button 3", label: "Middle Click", category: "MOUSE" },
  { action: "button 4", label: "Back", category: "MOUSE" },
  { action: "button 5", label: "Forward", category: "MOUSE" },
  { action: "dpi_cycle_up", label: "DPI Cycle Up", category: "DPI" },
  { action: "dpi_cycle_down", label: "DPI Cycle Down", category: "DPI" },
  { action: "disabled", label: "Disabled", category: "SYSTEM" },
];

export function AssignmentsPanel({
  g403,
  selectedButton,
  onSelectButton,
  onAssignButton,
}: AssignmentsPanelProps) {
  const [tab, setTab] = useState<CategoryTab>("ALL");
  const [query, setQuery] = useState("");

  const currentAction =
    g403.buttons.find((b) => b.index === selectedButton)?.action ??
    (selectedButton === 5 ? "dpi_cycle_up" : `button ${selectedButton + 1}`);

  const filtered = COMMANDS.filter((c) => {
    if (tab !== "ALL" && c.category !== tab) return false;
    if (query.trim()) {
      const q = query.toLowerCase();
      return (
        c.label.toLowerCase().includes(q) || c.action.toLowerCase().includes(q)
      );
    }
    return true;
  });

  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-xl font-bold text-white tracking-tight uppercase">
          Assignments
        </h2>
        <p className="text-[13px] text-[#8E96A4] mt-1">
          Select a mouse button and bind a command.
        </p>
      </div>

      <div className="grid grid-cols-6 gap-2">
        {[0, 1, 2, 3, 4, 5].map((idx) => {
          const active = selectedButton === idx;
          return (
            <button
              key={idx}
              type="button"
              onClick={() => onSelectButton(idx)}
              className={`h-11 rounded-sm text-xs font-bold border transition-colors cursor-pointer whitespace-nowrap ${
                active
                  ? "bg-[#00B8FC] border-[#00B8FC] text-[#0B0C0E]"
                  : "bg-[#1A1E26] border-[#282D37] text-[#D5DAE2] hover:text-white hover:border-[#3E4554]"
              }`}
            >
              G{idx + 1}
            </button>
          );
        })}
      </div>

      <div className="py-3 border-y border-[#22262E] flex items-center justify-between text-[13px]">
        <span className="text-[#8E96A4]">
          Selected{" "}
          <strong className="text-[var(--ghub-accent)]">
            G{selectedButton + 1}
          </strong>
        </span>
        <span className="text-white font-semibold">
          {formatActionLabel(currentAction)}
        </span>
      </div>

      <div className="flex items-center gap-6 border-b border-[#22262E] text-xs font-bold tracking-[0.1em]">
        {(["ALL", "MOUSE", "DPI", "SYSTEM"] as CategoryTab[]).map((t) => (
          <button
            key={t}
            type="button"
            onClick={() => setTab(t)}
            className={`pb-3 border-b-2 transition-colors cursor-pointer whitespace-nowrap ${
              tab === t
                ? "border-[#00B8FC] text-white"
                : "border-transparent text-[#7A828F] hover:text-[#D5DAE2]"
            }`}
          >
            {t}
          </button>
        ))}
      </div>

      <div className="relative">
        <Search className="w-4 h-4 text-[#7A828F] absolute left-3.5 top-1/2 -translate-y-1/2" />
        <input
          type="text"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search commands"
          className="w-full h-11 pl-10 pr-3.5 rounded-sm bg-[#1A1E26] border border-[#282D37] text-[13px] text-white placeholder-[#6E7684] outline-none focus:border-[var(--ghub-accent)]"
        />
      </div>

      <div className="divide-y divide-[#22262E] border-y border-[#22262E]">
        {filtered.map((cmd) => {
          const isCurrent = cmd.action === currentAction;
          return (
            <button
              key={cmd.action}
              type="button"
              onClick={() => onAssignButton(selectedButton, cmd.action)}
              className={`w-full px-3.5 py-3.5 text-left flex items-center justify-between text-[13px] transition-colors cursor-pointer ${
                isCurrent
                  ? "bg-[#00B8FC]/12 text-white font-semibold"
                  : "text-[#D5DAE2] hover:bg-[#1B1F27] hover:text-white"
              }`}
            >
              <span>{cmd.label}</span>
              {isCurrent ? (
                <span className="text-[11px] font-bold text-[#00B8FC] uppercase">
                  G{selectedButton + 1}
                </span>
              ) : (
                <span className="text-[11px] text-[#7A828F] uppercase">
                  {cmd.category}
                </span>
              )}
            </button>
          );
        })}
        {filtered.length === 0 && (
          <div className="px-3 py-5 text-center text-xs text-[#7A828F]">
            No matching commands
          </div>
        )}
      </div>
    </div>
  );
}
