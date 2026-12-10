import { BatteryCharging, Clock, Info, Zap } from "lucide-react";
import { formatBatteryStatus, type G733State } from "../types";

interface PowerPanelProps {
  g733: G733State;
  onSetTimeout: (minutes: number) => void;
}

const TIMEOUTS = [0, 5, 10, 15, 30, 60];

export function PowerPanel({ g733, onSetTimeout }: PowerPanelProps) {
  const bat = g733.battery;
  const pct = Math.max(0, Math.min(100, bat.percentage ?? 0));
  const isCharging =
    bat.charging === "charging" ||
    bat.charging === "full" ||
    Boolean(g733.usb_charging_connected);
  const isFull = bat.charging === "full";

  const stateLabel = isFull
    ? "Fully Charged"
    : isCharging
      ? "Charging via USB-C"
      : !g733.connected
        ? "Headset Offline"
        : "On Battery";

  const barColor = isCharging
    ? "bg-[#00E676]"
    : pct <= 20
      ? "bg-[#FF4D6D]"
      : "bg-[#00B8FC]";

  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-lg font-semibold text-white tracking-tight">
          Power &amp; Battery
        </h2>
        <p className="text-xs text-[#949BA6] mt-1">
          Live battery level, charging estimates, and auto-sleep timer.
        </p>
      </div>

      {/* Prominent Battery Gauge Card */}
      <div className="p-5 rounded-md bg-[#181B20] border border-[#262A32] space-y-4">
        <div className="flex items-end justify-between gap-4">
          <div>
            <div className="text-3xl font-bold text-white tabular-nums leading-none">
              {(g733.connected || isCharging) && bat.percentage !== null
                ? `${pct}%`
                : "--"}
            </div>
            <div className="text-xs text-[#D5DAE2] mt-2 flex items-center gap-1.5 font-medium">
              <BatteryCharging className="w-4 h-4 text-[#00B8FC]" />
              <span>{stateLabel}</span>
            </div>
          </div>
          <div className="text-right space-y-1">
            <div className="text-xs font-semibold text-[#E6E9EF] flex items-center justify-end gap-1.5">
              <Clock className="w-3.5 h-3.5 text-[#00B8FC]" />
              <span>
                {!g733.connected && !isCharging
                  ? "Offline"
                  : formatBatteryStatus(bat)}
              </span>
            </div>
            {bat.voltage_mv && (
              <div className="text-[11px] font-mono text-[#7A828E] flex items-center justify-end gap-1">
                <Zap className="w-3 h-3 text-[#FFAA00]" />
                <span>{bat.voltage_mv} mV</span>
              </div>
            )}
          </div>
        </div>

        {/* Battery Bar (animated shimmer while charging) */}
        <div className="w-full h-2 rounded-full bg-[#262A32] overflow-hidden">
          <div
            className={`h-full transition-all duration-300 ${
              isCharging && !isFull ? "ghub-charging-bar" : barColor
            }`}
            style={{
              width: `${
                isFull
                  ? 100
                  : bat.percentage !== null && (g733.connected || isCharging)
                    ? pct
                    : isCharging
                      ? 100
                      : 0
              }%`,
            }}
          />
        </div>

        {!g733.connected && (
          <div className="pt-1 flex items-start gap-2.5 text-xs text-[#949BA6] leading-relaxed">
            <Info className="w-4 h-4 text-[#00B8FC] shrink-0 mt-0.5" />
            <span>
              {g733.usb_charging_connected ||
              bat.charging === "charging" ||
              bat.charging === "full"
                ? "Charging over USB-C while powered off. Power on the headset to adjust audio, lighting, or sleep settings."
                : "Headset is powered off. Turn on your G733 or connect USB-C to view live battery status."}
            </span>
          </div>
        )}
      </div>

      {/* Inactivity Auto-Off Timeout */}
      <div className="space-y-2.5 pt-2 border-t border-[#262A32]">
        <label className="text-xs font-semibold uppercase tracking-wider text-[#949BA6] block">
          Inactivity Auto-Off Timer
        </label>
        <div className="grid grid-cols-3 gap-2">
          {TIMEOUTS.map((mins) => {
            const active = g733.inactive_timeout_min === mins;
            return (
              <button
                key={mins}
                type="button"
                onClick={() => onSetTimeout(mins)}
                className={`h-10 rounded-md text-xs font-semibold border transition-colors cursor-pointer whitespace-nowrap ${
                  active
                    ? "bg-[#00B8FC] border-[#00B8FC] text-[#0B0C0E]"
                    : "bg-[#181B20] border-[#262A32] text-[#D5DAE2] hover:border-[#3A404D] hover:text-white"
                }`}
              >
                {mins === 0 ? "Never" : `${mins} min`}
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}
