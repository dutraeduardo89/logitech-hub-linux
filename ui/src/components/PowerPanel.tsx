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
    : isCharging && bat.percentage !== null
      ? "Charging via USB-C"
      : isCharging
        ? "USB-C Plugged (Powered Off)"
        : !g733.connected
          ? "Headset Offline"
          : "On Battery";

  const barColor = isCharging
    ? "bg-[#00E676]"
    : pct <= 20
      ? "bg-[#FF4D6D]"
      : "bg-[#00B8FC]";

  return (
    <div className="space-y-7">
      <div>
        <h2 className="text-xl font-bold text-white tracking-tight uppercase">
          Power &amp; Battery
        </h2>
        <p className="text-[13px] text-[#8E96A4] mt-1">
          Live charge level, runtime estimate, and inactivity timer.
        </p>
      </div>

      <div className="space-y-4 py-5 border-y border-[#22262E]">
        <div className="flex items-end justify-between gap-4">
          <div>
            <div className="text-4xl font-bold text-white tabular-nums leading-none">
              {(g733.connected || isCharging) && bat.percentage !== null
                ? `${pct}%`
                : "--"}
            </div>
            <div className="text-[13px] text-[#D5DAE2] mt-2.5 flex items-center gap-2 font-medium">
              <BatteryCharging className="w-4 h-4 text-[var(--ghub-accent)]" />
              <span>{stateLabel}</span>
            </div>
          </div>
          <div className="text-right space-y-1.5">
            <div className="text-[13px] font-semibold text-white flex items-center justify-end gap-1.5">
              <Clock className="w-4 h-4 text-[var(--ghub-accent)]" />
              <span>
                {!g733.connected && !isCharging
                  ? "Offline"
                  : formatBatteryStatus(bat)}
              </span>
            </div>
            {bat.voltage_mv && (
              <div className="text-xs font-mono text-[#7F8794] flex items-center justify-end gap-1">
                <Zap className="w-3.5 h-3.5 text-[#FFAA00]" />
                <span>{bat.voltage_mv} mV</span>
              </div>
            )}
          </div>
        </div>

        <div className="w-full h-2 bg-[#242933] overflow-hidden">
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
          <div className="pt-1 flex items-start gap-2.5 text-xs text-[#8E96A4] leading-relaxed">
            <Info className="w-4 h-4 text-[var(--ghub-accent)] shrink-0 mt-0.5" />
            <span>
              {g733.usb_charging_connected ||
              bat.charging === "charging" ||
              bat.charging === "full"
                ? "The G733 USB-C port does not transmit battery percentage while switched off. Power on the headset to view live % and time to full."
                : "Headset is powered off. Turn on your G733 to view live battery status."}
            </span>
          </div>
        )}
      </div>

      <div className="space-y-3">
        <label className="text-xs font-bold uppercase tracking-[0.1em] text-[#9AA2AF] block">
          Inactivity Auto-Off Timer
        </label>
        <div className="grid grid-cols-3 gap-2.5">
          {TIMEOUTS.map((mins) => {
            const active = g733.inactive_timeout_min === mins;
            return (
              <button
                key={mins}
                type="button"
                onClick={() => onSetTimeout(mins)}
                className={`h-11 rounded-sm text-[13px] font-bold border transition-colors cursor-pointer whitespace-nowrap ${
                  active
                    ? "bg-[#00B8FC] border-[#00B8FC] text-[#0B0C0E]"
                    : "bg-[#1A1E26] border-[#282D37] text-[#D5DAE2] hover:border-[#3E4554] hover:text-white"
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
