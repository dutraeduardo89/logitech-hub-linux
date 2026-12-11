import { useEffect, useRef, useState } from "react";
import { Layers, Link2, Unlink2 } from "lucide-react";
import type { RgbConfig, RgbEffect } from "../types";

interface LightsyncPanelProps {
  deviceId: "g733" | "g403";
  config: RgbConfig;
  syncDevices: boolean;
  bothRgbConnected: boolean;
  onToggleSyncDevices: (enabled: boolean, sourceDevice: "g733" | "g403") => void;
  onApply: (next: RgbConfig) => void;
}

const EFFECTS: { value: RgbEffect; label: string }[] = [
  { value: "fixed", label: "Fixed" },
  { value: "breathing", label: "Breathing" },
  { value: "cycle", label: "Color Cycle" },
  { value: "battery_reactive", label: "Battery Reactive" },
  { value: "off", label: "Off" },
];

const PRESETS = [
  { name: "G HUB Cyan", hex: "#00B8FC" },
  { name: "Crimson", hex: "#FF2A54" },
  { name: "Emerald", hex: "#00E676" },
  { name: "Amber", hex: "#FFAA00" },
  { name: "Violet", hex: "#A855F7" },
  { name: "Pure White", hex: "#FFFFFF" },
];

function speedToRateMs(speed: number): number {
  const clamped = Math.max(1, Math.min(10, Math.round(speed)));
  return 11000 - clamped * 1000;
}

function normalizeDraft(cfg: RgbConfig): RgbConfig {
  return {
    ...cfg,
    brightness: cfg.brightness ?? 100,
    sync_zones: cfg.sync_zones ?? true,
    secondary_color_hex: cfg.secondary_color_hex ?? null,
  };
}

function hexToHsv(hex: string): { h: number; s: number; v: number } {
  const clean = hex.replace("#", "").padEnd(6, "0");
  const r = parseInt(clean.slice(0, 2), 16) / 255 || 0;
  const g = parseInt(clean.slice(2, 4), 16) / 255 || 0;
  const b = parseInt(clean.slice(4, 6), 16) / 255 || 0;
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const d = max - min;
  let h = 0;
  if (d !== 0) {
    if (max === r) h = ((g - b) / d + (g < b ? 6 : 0)) * 60;
    else if (max === g) h = ((b - r) / d + 2) * 60;
    else h = ((r - g) / d + 4) * 60;
  }
  const s = max === 0 ? 0 : d / max;
  return { h: Math.round(h), s, v: max };
}

function hsvToHex(h: number, s: number, v: number): string {
  const c = v * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = v - c;
  let r = 0,
    g = 0,
    b = 0;
  if (h < 60) [r, g, b] = [c, x, 0];
  else if (h < 120) [r, g, b] = [x, c, 0];
  else if (h < 180) [r, g, b] = [0, c, x];
  else if (h < 240) [r, g, b] = [0, x, c];
  else if (h < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  const toHex = (n: number) =>
    Math.round((n + m) * 255)
      .toString(16)
      .padStart(2, "0")
      .toUpperCase();
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

export function LightsyncPanel({
  deviceId,
  config,
  syncDevices,
  bothRgbConnected,
  onToggleSyncDevices,
  onApply,
}: LightsyncPanelProps) {
  const [draft, setDraft] = useState<RgbConfig>(() => normalizeDraft(config));
  const [activeZone, setActiveZone] = useState<0 | 1>(0);
  const [hsv, setHsv] = useState(() => hexToHsv(config.color_hex));
  const svBoxRef = useRef<HTMLDivElement>(null);
  const draggingRef = useRef(false);

  const zoneLabels: [string, string] =
    deviceId === "g403" ? ["SCROLL WHEEL", "LOGO"] : ["FRONT", "UPPER"];

  const syncZones = draft.sync_zones ?? true;
  const brightness = draft.brightness ?? 100;
  const primaryHex = draft.color_hex;
  const secondaryHex = draft.secondary_color_hex || draft.color_hex;
  const editingHex = !syncZones && activeZone === 1 ? secondaryHex : primaryHex;

  useEffect(() => {
    const next = normalizeDraft(config);
    setDraft(next);
    const hex =
      !(next.sync_zones ?? true) && activeZone === 1
        ? next.secondary_color_hex || next.color_hex
        : next.color_hex;
    setHsv(hexToHsv(hex));
  }, [config, activeZone]);

  const emit = (next: RgbConfig) => {
    const bright = Math.max(0, Math.min(100, next.brightness ?? 100));
    const normalized: RgbConfig = {
      ...next,
      brightness: bright,
      sync_zones: next.sync_zones ?? true,
      secondary_color_hex:
        next.sync_zones ?? true
          ? null
          : next.secondary_color_hex || next.color_hex,
      enabled: next.effect !== "off" && bright > 0,
      battery_reactive: next.effect === "battery_reactive",
    };
    setDraft(normalized);
    onApply(normalized);
  };

  const withZoneColor = (base: RgbConfig, hex: string): RgbConfig => {
    if (!(base.sync_zones ?? true) && activeZone === 1) {
      return { ...base, secondary_color_hex: hex };
    }
    return { ...base, color_hex: hex };
  };

  const updateSvFromPointer = (clientX: number, clientY: number) => {
    const box = svBoxRef.current;
    if (!box) return;
    const rect = box.getBoundingClientRect();
    const s = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    const v = Math.max(0, Math.min(1, 1 - (clientY - rect.top) / rect.height));
    const nextHsv = { h: hsv.h, s, v };
    setHsv(nextHsv);
    const hex = hsvToHex(nextHsv.h, nextHsv.s, nextHsv.v);
    setDraft((prev) => withZoneColor(prev, hex));
  };

  const handleHexInput = (val: string) => {
    const formatted = (val.startsWith("#") ? val : `#${val}`).toUpperCase();
    setDraft((prev) => withZoneColor(prev, formatted));
    if (/^#[0-9A-Fa-f]{6}$/.test(formatted)) {
      setHsv(hexToHsv(formatted));
    }
  };

  const toggleSyncZones = () => {
    const nextSync = !syncZones;
    if (nextSync) {
      setActiveZone(0);
    }
    emit({
      ...draft,
      sync_zones: nextSync,
      secondary_color_hex: nextSync ? null : secondaryHex,
    });
  };

  const showColorPicker =
    draft.effect === "fixed" || draft.effect === "breathing";
  const showRate = draft.effect === "breathing" || draft.effect === "cycle";
  const showBrightness = draft.effect !== "off";

  return (
    <div className="space-y-7">
      <div>
        <h2 className="text-xl font-bold text-white tracking-tight uppercase">
          LIGHTSYNC
        </h2>
        <p className="text-[13px] text-[#8E96A4] mt-1">
          {deviceId === "g403"
            ? "Wheel and logo lighting effects."
            : "Dual-zone headset illumination."}
        </p>
      </div>

      <div className="space-y-2.5">
        <label
          htmlFor="lightsync-effect"
          className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF] block"
        >
          Effect
        </label>
        <select
          id="lightsync-effect"
          value={draft.effect}
          onChange={(e) => {
            const effect = e.target.value as RgbEffect;
            emit({ ...draft, effect });
          }}
          className="w-full h-11 px-3.5 rounded-sm bg-[#1B1F27] border border-[#2A303C] text-[13px] font-medium text-white outline-none focus:border-[var(--ghub-accent)] cursor-pointer"
        >
          {EFFECTS.map((ef) => {
            const disabled = syncDevices && ef.value === "battery_reactive";
            return (
              <option
                key={ef.value}
                value={ef.value}
                disabled={disabled}
                className="bg-[#14161B]"
              >
                {disabled ? `${ef.label} (disable Sync All)` : ef.label}
              </option>
            );
          })}
        </select>
      </div>

      {showColorPicker && (
        <div className="space-y-4 pt-5 border-t border-[#22262E]">
          <div className="flex items-center justify-between">
            <label
              htmlFor="lightsync-hex"
              className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]"
            >
              Color {!syncZones ? `· ${zoneLabels[activeZone]}` : ""}
            </label>
            <div className="flex items-center gap-2.5">
              <span
                className="w-5 h-5 rounded-sm border border-white/25"
                style={{ backgroundColor: editingHex }}
              />
              <input
                id="lightsync-hex"
                type="text"
                value={editingHex}
                maxLength={7}
                onChange={(e) => handleHexInput(e.target.value)}
                onBlur={() => {
                  if (/^#[0-9A-Fa-f]{6}$/.test(editingHex)) {
                    emit(draft);
                  }
                }}
                onKeyDown={(e) => {
                  if (
                    e.key === "Enter" &&
                    /^#[0-9A-Fa-f]{6}$/.test(editingHex)
                  ) {
                    emit(draft);
                  }
                }}
                className="w-24 h-8 px-2.5 rounded-sm bg-[#1B1F27] border border-[#2A303C] text-[13px] font-mono text-white text-center outline-none focus:border-[var(--ghub-accent)]"
              />
            </div>
          </div>

          <div
            ref={svBoxRef}
            onPointerDown={(e) => {
              draggingRef.current = true;
              (e.target as HTMLElement).setPointerCapture(e.pointerId);
              updateSvFromPointer(e.clientX, e.clientY);
            }}
            onPointerMove={(e) => {
              if (draggingRef.current) {
                updateSvFromPointer(e.clientX, e.clientY);
              }
            }}
            onPointerUp={(e) => {
              if (draggingRef.current) {
                draggingRef.current = false;
                (e.target as HTMLElement).releasePointerCapture(e.pointerId);
                const box = svBoxRef.current;
                if (box) {
                  const rect = box.getBoundingClientRect();
                  const s = Math.max(
                    0,
                    Math.min(1, (e.clientX - rect.left) / rect.width)
                  );
                  const v = Math.max(
                    0,
                    Math.min(1, 1 - (e.clientY - rect.top) / rect.height)
                  );
                  const hex = hsvToHex(hsv.h, s, v);
                  emit(withZoneColor(draft, hex));
                }
              }
            }}
            className="relative w-full h-40 rounded-sm overflow-hidden cursor-crosshair border border-[#2A303C]"
            style={{ backgroundColor: `hsl(${hsv.h}, 100%, 50%)` }}
          >
            <div className="absolute inset-0 bg-gradient-to-r from-white to-transparent" />
            <div className="absolute inset-0 bg-gradient-to-t from-black to-transparent" />
            <div
              className="pointer-events-none absolute w-4 h-4 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow"
              style={{
                left: `${hsv.s * 100}%`,
                top: `${(1 - hsv.v) * 100}%`,
                backgroundColor: editingHex,
              }}
            />
          </div>

          <input
            type="range"
            aria-label="Hue"
            min={0}
            max={359}
            value={hsv.h}
            onChange={(e) => {
              const h = Number(e.target.value);
              const nextHsv = { ...hsv, h };
              setHsv(nextHsv);
              const hex = hsvToHex(h, nextHsv.s, nextHsv.v);
              setDraft((prev) => withZoneColor(prev, hex));
            }}
            onMouseUp={() => emit(draft)}
            onTouchEnd={() => emit(draft)}
            className="w-full h-3.5 rounded-sm appearance-none cursor-pointer"
            style={{
              background:
                "linear-gradient(to right, #FF0000 0%, #FFFF00 17%, #00FF00 33%, #00FFFF 50%, #0000FF 67%, #FF00FF 83%, #FF0000 100%)",
            }}
          />

          <div className="flex items-center justify-between pt-1">
            {PRESETS.map((p) => {
              const selected = editingHex.toUpperCase() === p.hex.toUpperCase();
              return (
                <button
                  key={p.hex}
                  type="button"
                  title={p.name}
                  aria-label={`Color preset ${p.name}`}
                  onClick={() => {
                    setHsv(hexToHsv(p.hex));
                    emit(withZoneColor(draft, p.hex));
                  }}
                  className={`w-8 h-8 rounded-sm border transition-transform hover:scale-105 cursor-pointer ${
                    selected
                      ? "border-white ring-2 ring-[#00B8FC]/70"
                      : "border-white/20"
                  }`}
                  style={{ backgroundColor: p.hex }}
                />
              );
            })}
          </div>
        </div>
      )}

      {showRate && (
        <div className="space-y-3 pt-5 border-t border-[#22262E]">
          <div className="flex items-center justify-between">
            <label
              htmlFor="lightsync-speed"
              className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]"
            >
              Rate
            </label>
            <span className="text-[13px] font-mono text-[var(--ghub-accent)] font-semibold tabular-nums">
              {speedToRateMs(draft.speed)} ms
            </span>
          </div>
          <input
            id="lightsync-speed"
            type="range"
            min={1}
            max={10}
            step={1}
            value={draft.speed}
            onChange={(e) =>
              setDraft((prev) => ({ ...prev, speed: Number(e.target.value) }))
            }
            onMouseUp={() => emit(draft)}
            onTouchEnd={() => emit(draft)}
            onKeyUp={() => emit(draft)}
            className="w-full ghub-range"
          />
          <div className="flex justify-between text-[11px] text-[#7A828F]">
            <span>Slow</span>
            <span>Fast</span>
          </div>
        </div>
      )}

      {showBrightness && (
        <div className="space-y-3 pt-5 border-t border-[#22262E]">
          <div className="flex items-center justify-between">
            <label
              htmlFor="lightsync-brightness"
              className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]"
            >
              Brightness
            </label>
            <span className="text-[13px] font-mono text-[var(--ghub-accent)] font-semibold tabular-nums">
              {brightness}%
            </span>
          </div>
          <input
            id="lightsync-brightness"
            type="range"
            min={0}
            max={100}
            value={brightness}
            onChange={(e) =>
              setDraft((prev) => ({
                ...prev,
                brightness: Number(e.target.value),
              }))
            }
            onMouseUp={() => emit(draft)}
            onTouchEnd={() => emit(draft)}
            className="w-full ghub-range"
          />
        </div>
      )}

      <div className="space-y-3.5 pt-5 border-t border-[#22262E]">
        <div className="flex items-center justify-between">
          <span className="text-xs font-bold uppercase tracking-[0.1em] text-[#D5DAE2] flex items-center gap-2">
            {syncZones ? (
              <Link2 className="w-4 h-4 text-[var(--ghub-accent)]" />
            ) : (
              <Unlink2 className="w-4 h-4 text-[#8E96A4]" />
            )}
            <span>Sync Lighting Zones</span>
          </span>
          <button
            type="button"
            role="switch"
            aria-checked={syncZones}
            aria-label="Sync Lighting Zones"
            onClick={toggleSyncZones}
            style={
              syncZones ? { backgroundColor: "var(--ghub-accent)" } : undefined
            }
            className={`w-11 h-6 rounded-full transition-colors p-0.5 cursor-pointer ${
              syncZones ? "" : "bg-[#2A303C]"
            }`}
          >
            <span
              className={`block w-5 h-5 rounded-full bg-white transition-transform ${
                syncZones ? "translate-x-5" : "translate-x-0"
              }`}
            />
          </button>
        </div>

        <div className="grid grid-cols-2 gap-2.5">
          {([0, 1] as const).map((zoneIdx) => {
            const selected = syncZones || activeZone === zoneIdx;
            const zoneColor = zoneIdx === 0 ? primaryHex : secondaryHex;
            return (
              <button
                key={zoneLabels[zoneIdx]}
                type="button"
                disabled={syncZones}
                onClick={() => {
                  setActiveZone(zoneIdx);
                  setHsv(hexToHsv(zoneColor));
                }}
                className={`h-11 px-3.5 rounded-sm border text-xs font-bold tracking-wider uppercase flex items-center justify-between transition-colors ${
                  syncZones
                    ? "bg-[#181B21] border-[#242933] text-[#7F8794] cursor-default"
                    : selected
                      ? "bg-[#00B8FC]/14 border-[#00B8FC] text-white cursor-pointer"
                      : "bg-[#181B21] border-[#282D37] text-[#9AA2AF] hover:text-white cursor-pointer"
                }`}
              >
                <span>{zoneLabels[zoneIdx]}</span>
                <span
                  className="w-3.5 h-3.5 rounded-full border border-white/25 shrink-0"
                  style={{
                    backgroundColor:
                      draft.effect === "off" ? "#2A2F3A" : zoneColor,
                  }}
                />
              </button>
            );
          })}
        </div>
      </div>

      <div className="space-y-2.5 pt-5 border-t border-[#22262E]">
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-xs font-bold uppercase tracking-[0.1em] text-white flex items-center gap-2">
              <Layers
                className={`w-4 h-4 ${
                  syncDevices ? "text-[var(--ghub-accent)]" : "text-[#8E96A4]"
                }`}
              />
              <span>Sync All Devices</span>
            </div>
            <p className="text-xs text-[#8E96A4] mt-1">
              {syncDevices && bothRgbConnected
                ? "Mouse and headset lighting synchronized."
                : "Mirror effect, color, rate, and brightness across gear."}
            </p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={syncDevices}
            aria-label="Sync All Devices"
            onClick={() => onToggleSyncDevices(!syncDevices, deviceId)}
            style={
              syncDevices ? { backgroundColor: "var(--ghub-accent)" } : undefined
            }
            className={`w-11 h-6 shrink-0 rounded-full transition-colors p-0.5 cursor-pointer ${
              syncDevices ? "" : "bg-[#2A303C]"
            }`}
          >
            <span
              className={`block w-5 h-5 rounded-full bg-white transition-transform ${
                syncDevices ? "translate-x-5" : "translate-x-0"
              }`}
            />
          </button>
        </div>
      </div>

      <button
        type="button"
        onClick={() => emit(draft)}
        style={{ backgroundColor: "var(--ghub-accent)" }}
        className="w-full h-11 rounded-sm text-[#0B0C0E] text-[13px] font-bold tracking-[0.08em] uppercase transition-opacity hover:opacity-90 cursor-pointer"
      >
        {syncDevices ? "Apply to All Devices" : "Apply Lighting"}
      </button>
    </div>
  );
}
