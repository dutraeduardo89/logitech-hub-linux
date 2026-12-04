import { useEffect, useState } from "react";
import { Mic, MicOff, Volume2, VolumeX } from "lucide-react";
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
}: AudioPanelProps) {
  const [outVol, setOutVol] = useState(audio.output_volume ?? 50);
  const [inVol, setInVol] = useState(audio.input_volume ?? 100);
  const [sidetone, setSidetone] = useState(g733.sidetone ?? 20);

  useEffect(() => {
    if (audio.output_volume !== null) setOutVol(audio.output_volume);
  }, [audio.output_volume]);

  useEffect(() => {
    if (audio.input_volume !== null) setInVol(audio.input_volume);
  }, [audio.input_volume]);

  useEffect(() => {
    if (g733.sidetone !== null) setSidetone(g733.sidetone);
  }, [g733.sidetone]);

  const defaultOutId =
    audio.outputs.find((n) => n.is_default)?.id ?? audio.outputs[0]?.id ?? "";
  const defaultInId =
    audio.inputs.find((n) => n.is_default)?.id ?? audio.inputs[0]?.id ?? "";

  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-lg font-semibold text-white tracking-tight">
          Acoustics
        </h2>
        <p className="text-xs text-[#9A9AA6] mt-0.5">
          PipeWire output/input levels and G733 hardware sidetone.
        </p>
      </div>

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
              onClick={() => onToggleOutputMute(!audio.output_muted)}
              title={audio.output_muted ? "Unmute Output" : "Mute Output"}
              className={`p-1.5 rounded border transition-colors cursor-pointer ${
                audio.output_muted
                  ? "bg-[#FF4D6D]/15 border-[#FF4D6D]/40 text-[#FF4D6D]"
                  : "bg-[#18181F] border-[#26262E] text-[#D1D1DA] hover:text-white"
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
          value={outVol}
          onChange={(e) => setOutVol(Number(e.target.value))}
          onMouseUp={() => onSetOutputVolume(outVol)}
          onTouchEnd={() => onSetOutputVolume(outVol)}
          className="w-full ghub-range"
        />
        {audio.outputs.length > 0 && (
          <select
            value={defaultOutId}
            onChange={(e) => onSetDefaultOutput(Number(e.target.value))}
            className="w-full h-9 px-2.5 rounded-md bg-[#18181F] border border-[#26262E] text-xs text-white outline-none focus:border-[#00B8FC] cursor-pointer"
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
              onClick={() => onToggleInputMute(!audio.input_muted)}
              title={audio.input_muted ? "Unmute Mic" : "Mute Mic"}
              className={`p-1.5 rounded border transition-colors cursor-pointer ${
                audio.input_muted
                  ? "bg-[#FF4D6D]/15 border-[#FF4D6D]/40 text-[#FF4D6D]"
                  : "bg-[#18181F] border-[#26262E] text-[#D1D1DA] hover:text-white"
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
          value={inVol}
          onChange={(e) => setInVol(Number(e.target.value))}
          onMouseUp={() => onSetInputVolume(inVol)}
          onTouchEnd={() => onSetInputVolume(inVol)}
          className="w-full ghub-range"
        />
        {audio.inputs.length > 0 && (
          <select
            value={defaultInId}
            onChange={(e) => onSetDefaultInput(Number(e.target.value))}
            className="w-full h-9 px-2.5 rounded-md bg-[#18181F] border border-[#26262E] text-xs text-white outline-none focus:border-[#00B8FC] cursor-pointer"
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
          <span className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
            Hardware Sidetone
          </span>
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
    </div>
  );
}
