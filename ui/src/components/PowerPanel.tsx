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
          Power & Battery
        </h2>
        <p className="text-xs text-[#9A9AA6] mt-0.5">
          Real-time HID++ voltage telemetry & auto-sleep control.
        </p>
      </div>

      {/* Prominent Battery Gauge Card */}
      <div className="p-4 rounded-lg bg-[#18181F] border border-[#26262E] space-y-3">
        <div className="flex items-end justify-between">
          <div>
            <div className="text-3xl font-bold text-white tabular-nums leading-none">
              {(g733.connected || isCharging) && bat.percentage !== null
                ? `${pct}%`
                : "--"}
            </div>
            <div className="text-xs text-[#9A9AA6] mt-1.5 flex items-center gap-1.5">
              <BatteryCharging className="w-3.5 h-3.5 text-[#00B8FC]" />
              <span>{stateLabel}</span>
            </div>
          </div>
          <div className="text-right space-y-0.5">
            <div className="text-xs font-mono text-[#D1D1DA] flex items-center justify-end gap-1">
              <Zap className="w-3 h-3 text-[#FFAA00]" />
              <span>{bat.voltage_mv ? `${bat.voltage_mv} mV` : "-- mV"}</span>
            </div>
            <div className="text-[11px] text-[#8A8A96] flex items-center justify-end gap-1">
              <Clock className="w-3 h-3" />
              <span>
                {!g733.connected && !isCharging
                  ? "Offline"
                  : formatBatteryStatus(bat)}
              </span>
            </div>
          </div>
        </div>

        {/* Battery Bar (animated shimmer while charging) */}
        <div className="w-full h-2 rounded-full bg-[#26262E] overflow-hidden">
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
          <div className="pt-1 flex items-start gap-2 text-[11px] text-[#8A8A96]">
            <Info className="w-3.5 h-3.5 text-[#00B8FC] shrink-0 mt-0.5" />
            <span>
              {g733.usb_charging_connected ||
              bat.charging === "charging" ||
              bat.charging === "full"
                ? "Charging over USB-C (046d:0ab6) while powered off. Turn on the headset to adjust audio, lighting, or auto-off settings."
                : "Headset is powered off. Power on the G733 or plug in USB-C to view live battery telemetry."}
            </span>
          </div>
        )}
      </div>

      {/* Inactivity Auto-Off Timeout */}
      <div className="space-y-2">
        <label className="text-[11px] font-semibold uppercase tracking-wider text-[#9A9AA6]">
          Inactivity Auto-Off Timer
        </label>
        <div className="grid grid-cols-3 gap-1.5">
          {TIMEOUTS.map((mins) => {
            const active = g733.inactive_timeout_min === mins;
            return (
              <button
                key={mins}
                type="button"
                onClick={() => onSetTimeout(mins)}
                className={`h-8 rounded-md text-xs font-semibold border transition-colors cursor-pointer whitespace-nowrap ${
                  active
                    ? "bg-[#00B8FC] border-[#00B8FC] text-[#08080A]"
                    : "bg-[#18181F] border-[#26262E] text-[#C4C4CE] hover:border-[#3A3A48] hover:text-white"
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
