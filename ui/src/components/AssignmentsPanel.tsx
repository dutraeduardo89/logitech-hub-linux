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

/**
 * Interactive G403 HERO onboard button remapping panel.
 *
 * Syncs live with `status.g403.buttons` pushed over daemon IPC and writes changes
 * through the hybrid HID++ 2.0 (`0x8100`) / `ratbagd` backend.
 */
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
    <div className="space-y-4">
      <div>
        <h2 className="text-lg font-semibold text-white tracking-tight">
          Assignments
        </h2>
        <p className="text-xs text-[#9A9AA6] mt-0.5">
          Remap onboard buttons via HID++ 2.0 / ratbagd.
        </p>
      </div>

      {/* Target G-Key Selector Pills */}
      <div className="grid grid-cols-6 gap-1.5">
        {[0, 1, 2, 3, 4, 5].map((idx) => {
          const active = selectedButton === idx;
          return (
            <button
              key={idx}
              type="button"
              onClick={() => onSelectButton(idx)}
              className={`h-8 rounded-md text-xs font-bold border transition-colors cursor-pointer whitespace-nowrap ${
                active
                  ? "bg-[#00B8FC] border-[#00B8FC] text-[#08080A]"
                  : "bg-[#18181F] border-[#26262E] text-[#C4C4CE] hover:text-white hover:border-[#3A3A48]"
              }`}
            >
              G{idx + 1}
            </button>
          );
        })}
      </div>

      {/* Selected Target Summary */}
      <div className="px-3 py-2 rounded-md bg-[#18181F] border border-[#26262E] flex items-center justify-between text-xs">
        <span className="text-[#9A9AA6]">
          Target:{" "}
          <strong className="text-[#00B8FC]">G{selectedButton + 1}</strong>
        </span>
        <span className="text-white font-medium">
          {formatActionLabel(currentAction)}
        </span>
      </div>

      {/* Category Tabs (matching G HUB underline tabs) */}
      <div className="flex items-center gap-4 border-b border-[#26262E] text-[11px] font-semibold tracking-wider">
        {(["ALL", "MOUSE", "DPI", "SYSTEM"] as CategoryTab[]).map((t) => (
          <button
            key={t}
            type="button"
            onClick={() => setTab(t)}
            className={`pb-2 border-b-2 transition-colors cursor-pointer whitespace-nowrap ${
              tab === t
                ? "border-white text-white"
                : "border-transparent text-[#7E7E8A] hover:text-[#C4C4CE]"
            }`}
          >
            {t}
          </button>
        ))}
      </div>

      {/* Search Bar */}
      <div className="relative">
        <Search className="w-3.5 h-3.5 text-[#7E7E8A] absolute left-3 top-1/2 -translate-y-1/2" />
        <input
          type="text"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search for a command"
          className="w-full h-9 pl-8 pr-3 rounded-md bg-[#18181F] border border-[#26262E] text-xs text-white placeholder-[#6E6E7A] outline-none focus:border-[#00B8FC]"
        />
      </div>

      {/* Command List */}
      <div className="divide-y divide-[#1E1E26] border border-[#22222B] rounded-md overflow-hidden bg-[#15151B]">
        {filtered.map((cmd) => {
          const isCurrent = cmd.action === currentAction;
          return (
            <button
              key={cmd.action}
              type="button"
              onClick={() => onAssignButton(selectedButton, cmd.action)}
              className={`w-full px-3 py-2.5 text-left flex items-center justify-between text-xs transition-colors cursor-pointer ${
                isCurrent
                  ? "bg-[#00B8FC]/15 text-white font-semibold"
                  : "text-[#C4C4CE] hover:bg-[#1E1E26] hover:text-white"
              }`}
            >
              <span>{cmd.label}</span>
              {isCurrent ? (
                <span className="text-[10px] font-bold text-[#00B8FC] uppercase">
                  G{selectedButton + 1}
                </span>
              ) : (
                <span className="text-[10px] text-[#6E6E7A] uppercase">
                  {cmd.category}
                </span>
              )}
            </button>
          );
        })}
        {filtered.length === 0 && (
          <div className="px-3 py-4 text-center text-xs text-[#6E6E7A]">
            No matching commands
          </div>
        )}
      </div>
    </div>
  );
}
