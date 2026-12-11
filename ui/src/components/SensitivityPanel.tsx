import { useEffect, useState } from "react";
import { Check, Plus, Trash2 } from "lucide-react";
import type { G403State } from "../types";

interface SensitivityPanelProps {
  g403: G403State;
  onSelectDpi: (dpi: number) => void;
  onApplyStages: (stages: number[]) => void;
  onSetPollingRate: (hz: number) => void;
  onSetOnboardProfile: (index: number) => void;
}

const POLLING_RATES = [125, 250, 500, 1000];
const MAX_TRACK_DPI = 16000;
const SCALE_MARKS = [100, 800, 3200, 16000];

function dpiToPercent(dpi: number): number {
  const clamped = Math.max(100, Math.min(MAX_TRACK_DPI, dpi));
  return Math.pow((clamped - 100) / (MAX_TRACK_DPI - 100), 0.55) * 100;
}

function clampDpi(val: number): number {
  return Math.max(100, Math.min(25600, Math.round(val / 50) * 50));
}

export function SensitivityPanel({
  g403,
  onSelectDpi,
  onApplyStages,
  onSetPollingRate,
  onSetOnboardProfile,
}: SensitivityPanelProps) {
  const initialStages =
    g403.dpi_stages.length > 0 ? g403.dpi_stages : [400, 800, 1600, 3200];

  const [stages, setStages] = useState<number[]>(initialStages);
  const [draftInputs, setDraftInputs] = useState<string[]>(() =>
    initialStages.map(String)
  );
  const [newDpi, setNewDpi] = useState("2400");

  useEffect(() => {
    if (g403.dpi_stages.length > 0) {
      setStages(g403.dpi_stages);
      setDraftInputs(g403.dpi_stages.map(String));
    }
  }, [g403.dpi_stages]);

  const activeDpi = g403.active_dpi ?? stages[0] ?? 800;

  const commitStage = (idx: number) => {
    const raw = Number(draftInputs[idx]);
    if (!Number.isFinite(raw) || raw < 100) {
      setDraftInputs(stages.map(String));
      return;
    }
    const clamped = clampDpi(raw);
    if (clamped === stages[idx]) {
      setDraftInputs((prev) =>
        prev.map((v, i) => (i === idx ? String(clamped) : v))
      );
      return;
    }
    const wasActive = stages[idx] === activeDpi;
    const next = stages.map((s, i) => (i === idx ? clamped : s));
    setStages(next);
    setDraftInputs(next.map(String));
    onApplyStages(next);
    if (wasActive) {
      onSelectDpi(clamped);
    }
  };

  const addStage = () => {
    if (stages.length >= 5) return;
    const parsed = Number(newDpi);
    if (!Number.isFinite(parsed) || parsed < 100 || parsed > 25600) return;
    const next = [...stages, clampDpi(parsed)].sort((a, b) => a - b);
    setStages(next);
    setDraftInputs(next.map(String));
    onApplyStages(next);
  };

  const removeStage = (idx: number) => {
    if (stages.length <= 1) return;
    const next = stages.filter((_, i) => i !== idx);
    setStages(next);
    setDraftInputs(next.map(String));
    onApplyStages(next);
  };

  const slots =
    g403.available_profiles && g403.available_profiles.length > 0
      ? g403.available_profiles
      : [g403.active_profile ?? 0];

  const colsClass =
    slots.length === 1
      ? "grid-cols-1"
      : slots.length === 2
        ? "grid-cols-2"
        : "grid-cols-3";

  return (
    <div className="space-y-7">
      <div>
        <h2 className="text-xl font-bold text-white tracking-tight uppercase">
          Sensitivity (DPI)
        </h2>
        <div className="flex items-baseline gap-2.5 mt-2">
          <span className="text-3xl font-bold text-[var(--ghub-accent)] tabular-nums leading-none">
            {activeDpi}
          </span>
          <span className="text-xs font-bold text-[#8E96A4] uppercase tracking-[0.12em]">
            Active DPI
          </span>
        </div>
      </div>

      <div className="space-y-4">
        <div className="flex items-center justify-between text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]">
          <span>DPI Speeds (100–25600)</span>
          <span>{stages.length} / 5</span>
        </div>

        <div className="relative pt-6 pb-8 px-4 rounded-sm bg-[#1A1E26] border border-[#282D37]">
          <div className="relative h-1.5 bg-[#2C323E]">
            <div
              className="absolute left-0 top-0 bottom-0 bg-[#00B8FC]/45 transition-all duration-150"
              style={{ width: `${dpiToPercent(activeDpi)}%` }}
            />
            {stages.map((dpi, i) => {
              const isActive = dpi === activeDpi;
              const leftPct = dpiToPercent(dpi);
              return (
                <button
                  key={`${dpi}-${i}`}
                  type="button"
                  onClick={() => onSelectDpi(dpi)}
                  title={`Switch to ${dpi} DPI`}
                  style={{ left: `${leftPct}%` }}
                  className={`absolute top-1/2 -translate-x-1/2 -translate-y-1/2 rotate-45 transition-all cursor-pointer ${
                    isActive
                      ? "w-4 h-4 bg-[#00B8FC] ring-2 ring-white z-20"
                      : "w-3 h-3 bg-[#8E96A4] hover:bg-white z-10"
                  }`}
                />
              );
            })}
          </div>
          <div className="relative h-4 mt-3.5 text-[11px] text-[#7A828F] font-mono">
            {SCALE_MARKS.map((mark, idx) => {
              const align =
                idx === 0
                  ? "translate-x-0"
                  : idx === SCALE_MARKS.length - 1
                    ? "-translate-x-full"
                    : "-translate-x-1/2";
              return (
                <span
                  key={mark}
                  style={{ left: `${dpiToPercent(mark)}%` }}
                  className={`absolute top-0 ${align} tabular-nums`}
                >
                  {mark}
                </span>
              );
            })}
          </div>
        </div>

        <div className="space-y-2">
          {stages.map((dpi, idx) => {
            const isActive = dpi === activeDpi;
            const draft = draftInputs[idx] ?? String(dpi);
            const dirty = draft !== String(dpi);
            return (
              <div
                key={idx}
                onClick={() => {
                  if (!isActive) onSelectDpi(dpi);
                }}
                className={`flex items-center gap-2.5 px-3.5 h-11 rounded-sm border transition-colors cursor-pointer ${
                  isActive
                    ? "bg-[#00B8FC]/12 border-[#00B8FC]"
                    : "bg-[#1A1E26] border-[#282D37] hover:border-[#3A4150]"
                }`}
              >
                <span
                  className={`w-3 h-3 rotate-45 shrink-0 ${
                    isActive ? "bg-[#00B8FC]" : "bg-[#6E7684]"
                  }`}
                />
                <input
                  type="text"
                  inputMode="numeric"
                  aria-label={`DPI stage ${idx + 1}`}
                  value={draft}
                  onClick={(e) => e.stopPropagation()}
                  onChange={(e) => {
                    const digits = e.target.value.replace(/[^0-9]/g, "").slice(0, 5);
                    setDraftInputs((prev) =>
                      prev.map((v, i) => (i === idx ? digits : v))
                    );
                  }}
                  onBlur={() => commitStage(idx)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      (e.target as HTMLInputElement).blur();
                    } else if (e.key === "Escape") {
                      setDraftInputs(stages.map(String));
                      (e.target as HTMLInputElement).blur();
                    }
                  }}
                  className="w-24 h-7 px-2 rounded-sm bg-[#11141A] border border-[#2C323E] focus:border-[var(--ghub-accent)] text-sm font-mono font-semibold text-white outline-none tabular-nums"
                />
                <span className="text-xs font-medium text-[#8E96A4] mr-auto">
                  DPI
                </span>
                {dirty && (
                  <button
                    type="button"
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={(e) => {
                      e.stopPropagation();
                      commitStage(idx);
                    }}
                    title="Apply DPI"
                    className="p-1.5 text-[#00E676] hover:text-white transition-colors cursor-pointer"
                  >
                    <Check className="w-4 h-4" />
                  </button>
                )}
                {!dirty && isActive && (
                  <span className="text-[10px] font-bold uppercase tracking-wider text-[var(--ghub-accent)]">
                    Active
                  </span>
                )}
                {stages.length > 1 && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      removeStage(idx);
                    }}
                    title="Remove stage"
                    className="p-1.5 text-[#7A828F] hover:text-[#FF4D6D] transition-colors cursor-pointer"
                  >
                    <Trash2 className="w-4 h-4" />
                  </button>
                )}
              </div>
            );
          })}
        </div>

        {stages.length < 5 && (
          <div className="flex items-center gap-2.5 pt-1">
            <input
              type="text"
              inputMode="numeric"
              value={newDpi}
              onChange={(e) =>
                setNewDpi(e.target.value.replace(/[^0-9]/g, "").slice(0, 5))
              }
              placeholder="Custom DPI (100–25600)"
              className="flex-1 h-11 px-3.5 rounded-sm bg-[#1A1E26] border border-[#282D37] text-[13px] font-mono text-white outline-none focus:border-[var(--ghub-accent)]"
            />
            <button
              type="button"
              onClick={addStage}
              className="h-11 px-4 rounded-sm bg-[#1A1E26] hover:bg-[#232833] border border-[#282D37] text-xs font-bold uppercase tracking-wider text-white flex items-center gap-2 cursor-pointer whitespace-nowrap"
            >
              <Plus className="w-4 h-4 text-[var(--ghub-accent)]" />
              <span>Add</span>
            </button>
          </div>
        )}
      </div>

      <div className="space-y-3 pt-5 border-t border-[#22262E]">
        <label className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF] block">
          Report Rate (Per Second)
        </label>
        <div className="grid grid-cols-4 gap-2.5">
          {POLLING_RATES.map((hz) => {
            const active = g403.polling_rate_hz === hz;
            return (
              <button
                key={hz}
                type="button"
                onClick={() => onSetPollingRate(hz)}
                className={`h-11 rounded-sm text-[13px] font-bold border transition-colors cursor-pointer whitespace-nowrap ${
                  active
                    ? "bg-[#00B8FC] border-[#00B8FC] text-[#0B0C0E]"
                    : "bg-[#1A1E26] border-[#282D37] text-[#D5DAE2] hover:border-[#3E4554] hover:text-white"
                }`}
              >
                {hz}
              </button>
            );
          })}
        </div>
      </div>

      <div className="space-y-3 pt-5 border-t border-[#22262E]">
        <label className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF] block">
          Onboard Memory Profile
        </label>
        <div className={`grid ${colsClass} gap-2.5`}>
          {slots.map((slot) => {
            const active = g403.active_profile === slot;
            return (
              <button
                key={slot}
                type="button"
                disabled={active}
                onClick={() => onSetOnboardProfile(slot)}
                className={`h-11 rounded-sm text-[13px] font-bold border transition-colors whitespace-nowrap ${
                  active
                    ? "bg-[#00B8FC] border-[#00B8FC] text-[#0B0C0E] cursor-default"
                    : "bg-[#1A1E26] border-[#282D37] text-[#D5DAE2] hover:border-[#3E4554] hover:text-white cursor-pointer"
                }`}
              >
                Slot {slot + 1}
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}
