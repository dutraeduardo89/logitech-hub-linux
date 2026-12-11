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
    audio.warning ?? "Audio mixer controls are currently unavailable.";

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
    <div className="space-y-7">
      <div>
        <h2 className="text-xl font-bold text-white tracking-tight uppercase">
          Acoustics
        </h2>
        <p className="text-[13px] text-[#8E96A4] mt-1">
          Output volume, microphone gain, sidetone, and equalizer.
        </p>
      </div>

      {showWarning && (
        <div className="flex items-start gap-2.5 px-3.5 py-3 rounded-sm bg-[#1B1814] border border-[#3A3020] text-[#E0B561]">
          <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
          <span className="text-xs leading-relaxed">{warningMessage}</span>
        </div>
      )}

      <div className="space-y-3">
        <div className="flex items-center justify-between">
          <span className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]">
            Output Volume
          </span>
          <div className="flex items-center gap-2.5">
            <span className="text-[13px] font-mono text-[var(--ghub-accent)] font-semibold tabular-nums">
              {outVol}%
            </span>
            <button
              type="button"
              disabled={!pipewireAvailable}
              onClick={() => onToggleOutputMute(!audio.output_muted)}
              title={audio.output_muted ? "Unmute Output" : "Mute Output"}
              className={`w-8 h-8 rounded-sm border flex items-center justify-center transition-colors ${
                !pipewireAvailable
                  ? "opacity-45 cursor-not-allowed bg-[#1A1E26] border-[#282D37] text-[#6E7684]"
                  : audio.output_muted
                    ? "cursor-pointer bg-[#FF4D6D]/15 border-[#FF4D6D]/45 text-[#FF4D6D]"
                    : "cursor-pointer bg-[#1A1E26] border-[#282D37] text-[#D5DAE2] hover:text-white"
              }`}
            >
              {audio.output_muted ? (
                <VolumeX className="w-4 h-4" />
              ) : (
                <Volume2 className="w-4 h-4" />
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
            className="w-full h-11 px-3.5 rounded-sm bg-[#1A1E26] border border-[#282D37] text-[13px] text-white outline-none focus:border-[var(--ghub-accent)] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
          >
            {audio.outputs.map((node) => (
              <option key={node.id} value={node.id} className="bg-[#14161B]">
                {node.name}
              </option>
            ))}
          </select>
        )}
      </div>

      <div className="space-y-3 pt-5 border-t border-[#22262E]">
        <div className="flex items-center justify-between">
          <span className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]">
            Microphone
          </span>
          <div className="flex items-center gap-2.5">
            <span className="text-[13px] font-mono text-[var(--ghub-accent)] font-semibold tabular-nums">
              {inVol}%
            </span>
            <button
              type="button"
              disabled={!pipewireAvailable}
              onClick={() => onToggleInputMute(!audio.input_muted)}
              title={audio.input_muted ? "Unmute Mic" : "Mute Mic"}
              className={`w-8 h-8 rounded-sm border flex items-center justify-center transition-colors ${
                !pipewireAvailable
                  ? "opacity-45 cursor-not-allowed bg-[#1A1E26] border-[#282D37] text-[#6E7684]"
                  : audio.input_muted
                    ? "cursor-pointer bg-[#FF4D6D]/15 border-[#FF4D6D]/45 text-[#FF4D6D]"
                    : "cursor-pointer bg-[#1A1E26] border-[#282D37] text-[#D5DAE2] hover:text-white"
              }`}
            >
              {audio.input_muted ? (
                <MicOff className="w-4 h-4" />
              ) : (
                <Mic className="w-4 h-4" />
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
            className="w-full h-11 px-3.5 rounded-sm bg-[#1A1E26] border border-[#282D37] text-[13px] text-white outline-none focus:border-[var(--ghub-accent)] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
          >
            {audio.inputs.map((node) => (
              <option key={node.id} value={node.id} className="bg-[#14161B]">
                {node.name}
              </option>
            ))}
          </select>
        )}
      </div>

      <div className="space-y-3 pt-5 border-t border-[#22262E]">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <span className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]">
              Sidetone
            </span>
            {!g733.connected && (
              <span className="text-[11px] text-[#7A828F]">Offline</span>
            )}
          </div>
          <span className="text-[13px] font-mono text-[var(--ghub-accent)] font-semibold tabular-nums">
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

      <div className="space-y-3 pt-5 border-t border-[#22262E]">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Sliders className="w-4 h-4 text-[#9AA2AF]" />
            <span className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF]">
              Equalizer
            </span>
          </div>
          {!easyeffectsAvailable && (
            <span className="text-[11px] text-[#7A828F]">Not installed</span>
          )}
        </div>

        <select
          value={audio.active_eq_preset ?? ""}
          onChange={(e) => onSetEqPreset(e.target.value || null)}
          className="w-full h-11 px-3.5 rounded-sm bg-[#1A1E26] border border-[#282D37] text-[13px] text-white outline-none focus:border-[var(--ghub-accent)] cursor-pointer"
        >
          <option value="" className="bg-[#14161B]">
            Flat / Bypass
          </option>
          {eqOptions.map((preset) => (
            <option key={preset} value={preset} className="bg-[#14161B]">
              {preset}
            </option>
          ))}
        </select>

        <div className="flex items-center gap-2.5">
          <input
            type="text"
            value={customPreset}
            maxLength={64}
            placeholder="Custom preset name"
            onChange={(e) => setCustomPreset(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") handleApplyCustomPreset();
            }}
            className="flex-1 h-11 px-3.5 rounded-sm bg-[#1A1E26] border border-[#282D37] text-[13px] text-white placeholder:text-[#6E7684] outline-none focus:border-[var(--ghub-accent)]"
          />
          <button
            type="button"
            onClick={handleApplyCustomPreset}
            className="h-11 px-4 rounded-sm bg-[#1A1E26] border border-[#282D37] text-xs font-bold uppercase tracking-wider text-[#D5DAE2] hover:text-white hover:border-[var(--ghub-accent)] transition-colors cursor-pointer"
          >
            Apply
          </button>
        </div>
      </div>
    </div>
  );
}
