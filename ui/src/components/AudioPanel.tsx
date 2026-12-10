import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Mic,
  MicOff,
  Sliders,
  Volume2,
  VolumeX,
} from "lucide-react";
import type { AudioState, G733State } from "../types";

interface AudioPanelProps {
  audio: AudioState;
  g733: G733State;
  onSetOutputVolume: (vol: number) => void;
  onToggleOutputMute: (muted: boolean) => void;
  onSetInputVolume: (vol: number) => void;
  onToggleInputMute: (muted: boolean) => void;
  onSetDefaultOutput: (id: number) => void;
  onSetDefaultInput: (id: number) => void;
  onSetSidetone: (level: number) => void;
  onSetEqPreset: (preset: string | null) => void;
}

export function AudioPanel({
  audio,
  g733,
  onSetOutputVolume,
  onToggleOutputMute,
  onSetInputVolume,
  onToggleInputMute,
  onSetDefaultOutput,
  onSetDefaultInput,
  onSetSidetone,
  onSetEqPreset,
}: AudioPanelProps) {
  const [outVol, setOutVol] = useState(audio.output_volume ?? 50);
  const [inVol, setInVol] = useState(audio.input_volume ?? 100);
  const [sidetone, setSidetone] = useState(g733.sidetone ?? 20);
  const [customPreset, setCustomPreset] = useState("");

  useEffect(() => {
    if (audio.output_volume !== null) setOutVol(audio.output_volume);
  }, [audio.output_volume]);

  useEffect(() => {
    if (audio.input_volume !== null) setInVol(audio.input_volume);
  }, [audio.input_volume]);

  useEffect(() => {
    if (g733.sidetone !== null) setSidetone(g733.sidetone);
  }, [g733.sidetone]);

  const pipewireAvailable = audio.pipewire_available ?? true;
  const easyeffectsAvailable = audio.easyeffects_available ?? true;
  const showWarning = !pipewireAvailable || Boolean(audio.warning);
  const warningMessage =
    audio.warning ?? "PipeWire tools (wpctl/pactl) unavailable";

  const eqOptions = useMemo(() => {
    const set = new Set(audio.eq_presets ?? []);
    if (audio.active_eq_preset) set.add(audio.active_eq_preset);
    return Array.from(set).sort();
  }, [audio.eq_presets, audio.active_eq_preset]);

  const defaultOutId =
    audio.outputs.find((n) => n.is_default)?.id ?? audio.outputs[0]?.id ?? "";
  const defaultInId =
    audio.inputs.find((n) => n.is_default)?.id ?? audio.inputs[0]?.id ?? "";

  const handleApplyCustomPreset = () => {
    const trimmed = customPreset.trim();
    onSetEqPreset(trimmed.length > 0 ? trimmed : null);
    setCustomPreset("");
  };

  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-lg font-semibold text-white tracking-tight">
          Acoustics
        </h2>
        <p className="text-xs text-[#9A9AA6] mt-0.5">
          PipeWire levels, EasyEffects EQ, and G733 hardware sidetone.
        </p>
      </div>

      {showWarning && (
        <div className="flex items-start gap-2 px-3 py-2 rounded-md bg-[#1B1814] border border-[#3A3020] text-[#E0B561]">
          <AlertTriangle className="w-3.5 h-3.5 shrink-0 mt-0.5" />
          <span className="text-[11px] leading-snug">{warningMessage}</span>
        </div>
      )}

      {/* Output Volume */}
      <div className="space-y-2.5">
        <div className="flex items-center justify-between">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
            Output Volume
          </span>
          <div className="flex items-center gap-2">
            <span className="text-xs font-mono text-[#00B8FC] font-semibold">
              {outVol}%
            </span>
            <button
              type="button"
              disabled={!pipewireAvailable}
              onClick={() => onToggleOutputMute(!audio.output_muted)}
              title={audio.output_muted ? "Unmute Output" : "Mute Output"}
              className={`p-1.5 rounded border transition-colors ${
                !pipewireAvailable
                  ? "opacity-45 cursor-not-allowed bg-[#18181F] border-[#26262E] text-[#6B6B76]"
                  : audio.output_muted
                    ? "cursor-pointer bg-[#FF4D6D]/15 border-[#FF4D6D]/40 text-[#FF4D6D]"
                    : "cursor-pointer bg-[#18181F] border-[#26262E] text-[#D1D1DA] hover:text-white"
              }`}
            >
              {audio.output_muted ? (
                <VolumeX className="w-3.5 h-3.5" />
              ) : (
                <Volume2 className="w-3.5 h-3.5" />
              )}
            </button>
          </div>
        </div>
        <input
          type="range"
          min={0}
          max={100}
          disabled={!pipewireAvailable}
          value={outVol}
          onChange={(e) => setOutVol(Number(e.target.value))}
          onMouseUp={() => onSetOutputVolume(outVol)}
          onTouchEnd={() => onSetOutputVolume(outVol)}
          className="w-full ghub-range disabled:opacity-45"
        />
        {audio.outputs.length > 0 && (
          <select
            value={defaultOutId}
            disabled={!pipewireAvailable}
            onChange={(e) => onSetDefaultOutput(Number(e.target.value))}
            className="w-full h-9 px-2.5 rounded-md bg-[#18181F] border border-[#26262E] text-xs text-white outline-none focus:border-[#00B8FC] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
          >
            {audio.outputs.map((node) => (
              <option key={node.id} value={node.id} className="bg-[#141418]">
                {node.name}
              </option>
            ))}
          </select>
        )}
      </div>

      {/* Microphone Gain */}
      <div className="space-y-2.5">
        <div className="flex items-center justify-between">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
            Microphone Gain
          </span>
          <div className="flex items-center gap-2">
            <span className="text-xs font-mono text-[#00B8FC] font-semibold">
              {inVol}%
            </span>
            <button
              type="button"
              disabled={!pipewireAvailable}
              onClick={() => onToggleInputMute(!audio.input_muted)}
              title={audio.input_muted ? "Unmute Mic" : "Mute Mic"}
              className={`p-1.5 rounded border transition-colors ${
                !pipewireAvailable
                  ? "opacity-45 cursor-not-allowed bg-[#18181F] border-[#26262E] text-[#6B6B76]"
                  : audio.input_muted
                    ? "cursor-pointer bg-[#FF4D6D]/15 border-[#FF4D6D]/40 text-[#FF4D6D]"
                    : "cursor-pointer bg-[#18181F] border-[#26262E] text-[#D1D1DA] hover:text-white"
              }`}
            >
              {audio.input_muted ? (
                <MicOff className="w-3.5 h-3.5" />
              ) : (
                <Mic className="w-3.5 h-3.5" />
              )}
            </button>
          </div>
        </div>
        <input
          type="range"
          min={0}
          max={100}
          disabled={!pipewireAvailable}
          value={inVol}
          onChange={(e) => setInVol(Number(e.target.value))}
          onMouseUp={() => onSetInputVolume(inVol)}
          onTouchEnd={() => onSetInputVolume(inVol)}
          className="w-full ghub-range disabled:opacity-45"
        />
        {audio.inputs.length > 0 && (
          <select
            value={defaultInId}
            disabled={!pipewireAvailable}
            onChange={(e) => onSetDefaultInput(Number(e.target.value))}
            className="w-full h-9 px-2.5 rounded-md bg-[#18181F] border border-[#26262E] text-xs text-white outline-none focus:border-[#00B8FC] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
          >
            {audio.inputs.map((node) => (
              <option key={node.id} value={node.id} className="bg-[#141418]">
                {node.name}
              </option>
            ))}
          </select>
        )}
      </div>

      {/* Hardware Sidetone */}
      <div className="space-y-2.5 pt-2 border-t border-[#22222B]">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
              Hardware Sidetone
            </span>
            {!g733.connected && (
              <span className="text-[10px] px-1.5 py-0.5 rounded bg-[#18181F] border border-[#26262E] text-[#9A9AA6]">
                Headset offline
              </span>
            )}
          </div>
          <span className="text-xs font-mono text-[#00B8FC] font-semibold">
            {sidetone}%
          </span>
        </div>
        <input
          type="range"
          min={0}
          max={100}
          value={sidetone}
          onChange={(e) => setSidetone(Number(e.target.value))}
          onMouseUp={() => onSetSidetone(sidetone)}
          onTouchEnd={() => onSetSidetone(sidetone)}
          className="w-full ghub-range"
        />
      </div>

      {/* Equalizer (EasyEffects) */}
      <div className="space-y-2.5 pt-2 border-t border-[#22222B]">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-1.5">
            <Sliders className="w-3.5 h-3.5 text-[#9A9AA6]" />
            <span className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
              Equalizer (EasyEffects)
            </span>
          </div>
          {!easyeffectsAvailable && (
            <span className="text-[10px] px-1.5 py-0.5 rounded bg-[#18181F] border border-[#26262E] text-[#9A9AA6]">
              Unavailable
            </span>
          )}
        </div>

        <select
          value={audio.active_eq_preset ?? ""}
          onChange={(e) => onSetEqPreset(e.target.value || null)}
          className="w-full h-9 px-2.5 rounded-md bg-[#18181F] border border-[#26262E] text-xs text-white outline-none focus:border-[#00B8FC] cursor-pointer"
        >
          <option value="" className="bg-[#141418]">
            Bypass / None
          </option>
          {eqOptions.map((preset) => (
            <option key={preset} value={preset} className="bg-[#141418]">
              {preset}
            </option>
          ))}
        </select>

        <div className="flex items-center gap-2">
          <input
            type="text"
            value={customPreset}
            maxLength={64}
            placeholder="Custom EasyEffects preset..."
            onChange={(e) => setCustomPreset(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") handleApplyCustomPreset();
            }}
            className="flex-1 h-8 px-2.5 rounded-md bg-[#18181F] border border-[#26262E] text-xs text-white placeholder:text-[#6B6B76] outline-none focus:border-[#00B8FC]"
          />
          <button
            type="button"
            onClick={handleApplyCustomPreset}
            className="h-8 px-3 rounded-md bg-[#18181F] border border-[#26262E] text-xs font-medium text-[#D1D1DA] hover:text-white hover:border-[#00B8FC] transition-colors cursor-pointer"
          >
            Apply
          </button>
        </div>

        {!easyeffectsAvailable && (
          <p className="text-[11px] text-[#9A9AA6]">
            EasyEffects not detected — selected preset is saved to active
            profile.
          </p>
        )}
      </div>
    </div>
  );
}
