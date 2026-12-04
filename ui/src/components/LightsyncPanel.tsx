import { useEffect, useRef, useState } from "react";
import type { RgbConfig, RgbEffect } from "../types";

interface LightsyncPanelProps {
  deviceId: "g733" | "g403";
  config: RgbConfig;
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
  onApply,
}: LightsyncPanelProps) {
  const [draft, setDraft] = useState<RgbConfig>(config);
  const [hsv, setHsv] = useState(() => hexToHsv(config.color_hex));
  const svBoxRef = useRef<HTMLDivElement>(null);
  const draggingRef = useRef(false);

  useEffect(() => {
    setDraft(config);
    setHsv(hexToHsv(config.color_hex));
  }, [config]);

  const emit = (next: RgbConfig) => {
    const normalized: RgbConfig = {
      ...next,
      enabled: next.effect !== "off",
      battery_reactive: next.effect === "battery_reactive",
    };
    setDraft(normalized);
    onApply(normalized);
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
    setDraft((prev) => ({ ...prev, color_hex: hex }));
  };

  const handleHexInput = (val: string) => {
    const formatted = val.startsWith("#") ? val : `#${val}`;
    setDraft((prev) => ({ ...prev, color_hex: formatted.toUpperCase() }));
    if (/^#[0-9A-Fa-f]{6}$/.test(formatted)) {
      setHsv(hexToHsv(formatted));
    }
  };

  const showColorPicker =
    draft.effect === "fixed" || draft.effect === "breathing";
  const showSpeed = draft.effect === "breathing" || draft.effect === "cycle";

  return (
    <div className="space-y-5">
      <div>
        <h2 className="text-lg font-semibold text-white tracking-tight">
          LIGHTSYNC
        </h2>
        <p className="text-xs text-[#9A9AA6] mt-0.5">
          {deviceId === "g403"
            ? "Logo & scroll wheel lighting via ratbagd"
            : "Dual-zone front light bars via HID++ 2.0"}
        </p>
      </div>

      {/* Effect Dropdown */}
      <div className="space-y-1.5">
        <label className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
          Effect
        </label>
        <select
          value={draft.effect}
          onChange={(e) => {
            const effect = e.target.value as RgbEffect;
            emit({ ...draft, effect });
          }}
          className="w-full h-9 px-3 rounded-md bg-[#1A1A21] border border-[#2C2C36] text-xs font-medium text-white outline-none focus:border-[#00B8FC] cursor-pointer"
        >
          {EFFECTS.map((ef) => (
            <option key={ef.value} value={ef.value} className="bg-[#141418]">
              {ef.label}
            </option>
          ))}
        </select>
      </div>

      {/* Visual Color Picker */}
      {showColorPicker && (
        <div className="space-y-3">
          <div className="flex items-center justify-between">
            <label className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
              Color
            </label>
            <div className="flex items-center gap-2">
              <span
                className="w-4 h-4 rounded-sm border border-white/20"
                style={{ backgroundColor: draft.color_hex }}
              />
              <input
                type="text"
                value={draft.color_hex}
                maxLength={7}
                onChange={(e) => handleHexInput(e.target.value)}
                onBlur={() => {
                  if (/^#[0-9A-Fa-f]{6}$/.test(draft.color_hex)) {
                    emit(draft);
                  }
                }}
                onKeyDown={(e) => {
                  if (
                    e.key === "Enter" &&
                    /^#[0-9A-Fa-f]{6}$/.test(draft.color_hex)
                  ) {
                    emit(draft);
                  }
                }}
                className="w-20 h-7 px-2 rounded bg-[#1A1A21] border border-[#2C2C36] text-xs font-mono text-white text-center outline-none focus:border-[#00B8FC]"
              />
            </div>
          </div>

          {/* 2D Saturation / Brightness Canvas */}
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
                  emit({ ...draft, color_hex: hex });
                }
              }
            }}
            className="relative w-full h-36 rounded-lg overflow-hidden cursor-crosshair border border-[#2C2C36]"
            style={{ backgroundColor: `hsl(${hsv.h}, 100%, 50%)` }}
          >
            <div className="absolute inset-0 bg-gradient-to-r from-white to-transparent" />
            <div className="absolute inset-0 bg-gradient-to-t from-black to-transparent" />
            <div
              className="pointer-events-none absolute w-3.5 h-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_4px_rgba(0,0,0,0.9)]"
              style={{
                left: `${hsv.s * 100}%`,
                top: `${(1 - hsv.v) * 100}%`,
                backgroundColor: draft.color_hex,
              }}
            />
          </div>

          {/* Hue Spectrum Bar */}
          <input
            type="range"
            min={0}
            max={359}
            value={hsv.h}
            onChange={(e) => {
              const h = Number(e.target.value);
              const nextHsv = { ...hsv, h };
              setHsv(nextHsv);
              setDraft((prev) => ({
                ...prev,
                color_hex: hsvToHex(h, nextHsv.s, nextHsv.v),
              }));
            }}
            onMouseUp={() => emit(draft)}
            onTouchEnd={() => emit(draft)}
            className="w-full h-3 rounded-full appearance-none cursor-pointer"
            style={{
              background:
                "linear-gradient(to right, #FF0000 0%, #FFFF00 17%, #00FF00 33%, #00FFFF 50%, #0000FF 67%, #FF00FF 83%, #FF0000 100%)",
            }}
          />

          {/* Quick Swatches */}
          <div className="flex items-center justify-between pt-1">
            {PRESETS.map((p) => {
              const selected =
                draft.color_hex.toUpperCase() === p.hex.toUpperCase();
              return (
                <button
                  key={p.hex}
                  type="button"
                  title={p.name}
                  onClick={() => {
                    setHsv(hexToHsv(p.hex));
                    emit({ ...draft, color_hex: p.hex });
                  }}
                  className={`w-7 h-7 rounded-md border transition-transform hover:scale-110 cursor-pointer ${
                    selected
                      ? "border-white ring-2 ring-[#00B8FC]/60"
                      : "border-white/15"
                  }`}
                  style={{ backgroundColor: p.hex }}
                />
              );
            })}
          </div>
        </div>
      )}

      {/* Effect Speed Slider */}
      {showSpeed && (
        <div className="space-y-2 pt-1">
          <div className="flex items-center justify-between text-xs">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
              Rate / Speed
            </span>
            <span className="font-mono text-[#00B8FC] font-semibold">
              {draft.speed} / 10
            </span>
          </div>
          <input
            type="range"
            min={1}
            max={10}
            value={draft.speed}
            onChange={(e) =>
              setDraft((prev) => ({ ...prev, speed: Number(e.target.value) }))
            }
            onMouseUp={() => emit(draft)}
            onTouchEnd={() => emit(draft)}
            className="w-full ghub-range"
          />
        </div>
      )}

      <button
        type="button"
        onClick={() => emit(draft)}
        className="w-full h-9 rounded-md bg-[#00B8FC] hover:bg-[#1AC4FF] text-[#08080A] text-xs font-bold tracking-wide uppercase transition-colors cursor-pointer"
      >
        Apply Lighting
      </button>
    </div>
  );
}
