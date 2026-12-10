import { useEffect, useState } from "react";
import { Plus, Trash2 } from "lucide-react";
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

function dpiToPercent(dpi: number): number {
  const clamped = Math.max(100, Math.min(MAX_TRACK_DPI, dpi));
  // Mild non-linear curve so 400-3200 DPI stages are nicely spaced like G HUB
  return Math.pow((clamped - 100) / (MAX_TRACK_DPI - 100), 0.55) * 100;
}

export function SensitivityPanel({
  g403,
  onSelectDpi,
  onApplyStages,
  onSetPollingRate,
  onSetOnboardProfile,
}: SensitivityPanelProps) {
  const [stages, setStages] = useState<number[]>(
    g403.dpi_stages.length > 0 ? g403.dpi_stages : [400, 800, 1600, 3200]
  );
  const [newDpi, setNewDpi] = useState("2400");

  useEffect(() => {
    if (g403.dpi_stages.length > 0) {
      setStages(g403.dpi_stages);
    }
  }, [g403.dpi_stages]);

  const activeDpi = g403.active_dpi ?? stages[0] ?? 800;

  const updateStage = (idx: number, val: number) => {
    const clamped = Math.max(100, Math.min(25600, Math.round(val / 50) * 50));
    const next = stages.map((s, i) => (i === idx ? clamped : s));
    setStages(next);
  };

  const addStage = () => {
    if (stages.length >= 5) return;
    const parsed = Number(newDpi);
    if (!Number.isFinite(parsed) || parsed < 100 || parsed > 25600) return;
    const next = [...stages, Math.round(parsed / 50) * 50].sort(
      (a, b) => a - b
    );
    setStages(next);
    onApplyStages(next);
  };

  const removeStage = (idx: number) => {
    if (stages.length <= 1) return;
    const next = stages.filter((_, i) => i !== idx);
    setStages(next);
    onApplyStages(next);
  };

  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-lg font-semibold text-white tracking-tight">
          Sensitivity (DPI)
        </h2>
        <div className="flex items-baseline gap-2 mt-1">
          <span className="text-2xl font-bold text-[#00B8FC] tabular-nums">
            {activeDpi}
          </span>
          <span className="text-xs font-semibold text-[#9A9AA6] uppercase tracking-wider">
            Active DPI
          </span>
        </div>
      </div>

      {/* Visual Horizontal DPI Track */}
      <div className="space-y-3.5">
        <div className="flex items-center justify-between text-xs font-semibold uppercase tracking-wider text-[#949BA6]">
          <span>DPI Speeds</span>
          <span>{stages.length} / 5 Stages</span>
        </div>

        <div className="relative pt-5 pb-3.5 px-3 rounded-md bg-[#181B20] border border-[#262A32]">
          {/* Track line */}
          <div className="relative h-1.5 rounded-full bg-[#262A32]">
            <div
              className="absolute left-0 top-0 bottom-0 rounded-full bg-[#00B8FC]/40"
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
                      ? "w-3.5 h-3.5 bg-[#00B8FC] ring-2 ring-white z-20"
                      : "w-2.5 h-2.5 bg-[#7E7E8A] hover:bg-white z-10"
                  }`}
                />
              );
            })}
          </div>
          <div className="flex justify-between text-[10px] text-[#6E6E7A] mt-3 font-mono">
            <span>100</span>
            <span>800</span>
            <span>3200</span>
            <span>16000</span>
          </div>
        </div>

        {/* Editable DPI Stage Chips */}
        <div className="space-y-2">
          {stages.map((dpi, idx) => {
            const isActive = dpi === activeDpi;
            return (
              <div
                key={idx}
                className={`flex items-center gap-2.5 px-3 h-10 rounded-md border transition-colors ${
                  isActive
                    ? "bg-[#00B8FC]/12 border-[#00B8FC]/60"
                    : "bg-[#181B20] border-[#262A32]"
                }`}
              >
                <button
                  type="button"
                  onClick={() => onSelectDpi(dpi)}
                  className={`w-2.5 h-2.5 rotate-45 shrink-0 cursor-pointer ${
                    isActive ? "bg-[#00B8FC]" : "bg-[#6E6E7A] hover:bg-white"
                  }`}
                  title="Activate this DPI stage"
                />
                <input
                  type="number"
                  min={100}
                  max={25600}
                  step={50}
                  value={dpi}
                  onChange={(e) => updateStage(idx, Number(e.target.value))}
                  onBlur={() => onApplyStages(stages)}
                  className="w-20 bg-transparent text-xs font-mono font-semibold text-white outline-none"
                />
                <span className="text-[11px] text-[#7E7E8A] mr-auto">DPI</span>
                {stages.length > 1 && (
                  <button
                    type="button"
                    onClick={() => removeStage(idx)}
                    title="Remove stage"
                    className="p-1 text-[#6E6E7A] hover:text-[#FF4D6D] transition-colors cursor-pointer"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                )}
              </div>
            );
          })}
        </div>

        {stages.length < 5 && (
          <div className="flex items-center gap-2">
            <input
              type="number"
              min={100}
              max={25600}
              step={50}
              value={newDpi}
              onChange={(e) => setNewDpi(e.target.value)}
              placeholder="Add DPI"
              className="flex-1 h-10 px-3 rounded-md bg-[#181B20] border border-[#262A32] text-xs font-mono text-white outline-none focus:border-[#00B8FC]"
            />
            <button
              type="button"
              onClick={addStage}
              className="h-10 px-4 rounded-md bg-[#181B20] hover:bg-[#20242C] border border-[#262A32] text-xs font-semibold text-white flex items-center gap-1.5 cursor-pointer whitespace-nowrap"
            >
              <Plus className="w-3.5 h-3.5 text-[#00B8FC]" />
              <span>Add</span>
            </button>
          </div>
        )}
      </div>

      {/* Report Rate */}
      <div className="space-y-2.5 pt-2 border-t border-[#262A32]">
        <label className="text-xs font-semibold uppercase tracking-wider text-[#949BA6] block">
          Report Rate (Per Second)
        </label>
        <div className="grid grid-cols-4 gap-2">
          {POLLING_RATES.map((hz) => {
            const active = g403.polling_rate_hz === hz;
            return (
              <button
                key={hz}
                type="button"
                onClick={() => onSetPollingRate(hz)}
                className={`h-10 rounded-md text-xs font-semibold border transition-colors cursor-pointer whitespace-nowrap ${
                  active
                    ? "bg-[#00B8FC] border-[#00B8FC] text-[#0B0C0E]"
                    : "bg-[#181B20] border-[#262A32] text-[#D5DAE2] hover:border-[#3A404D] hover:text-white"
                }`}
              >
                {hz}
              </button>
            );
          })}
        </div>
      </div>

      {/* Onboard Memory Slot */}
      <div className="space-y-2.5 pt-2 border-t border-[#262A32]">
        <label className="text-xs font-semibold uppercase tracking-wider text-[#949BA6] block">
          Onboard Memory Profile
        </label>
        {(() => {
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
            <>
              <div className={`grid ${colsClass} gap-2`}>
                {slots.map((slot) => {
                  const active = g403.active_profile === slot;
                  return (
                    <button
                      key={slot}
                      type="button"
                      disabled={active}
                      onClick={() => onSetOnboardProfile(slot)}
                      className={`h-10 rounded-md text-xs font-semibold border transition-colors whitespace-nowrap ${
                        active
                          ? "bg-[#00B8FC] border-[#00B8FC] text-[#0B0C0E] cursor-default"
                          : "bg-[#181B20] border-[#262A32] text-[#D5DAE2] hover:border-[#3A404D] hover:text-white cursor-pointer"
                      }`}
                    >
                      Slot {slot + 1}
                    </button>
                  );
                })}
              </div>
              {slots.length === 1 && (
                <p className="text-xs text-[#7A828E]">
                  1 onboard profile slot active on this mouse
                </p>
              )}
            </>
          );
        })()}
      </div>
    </div>
  );
}
