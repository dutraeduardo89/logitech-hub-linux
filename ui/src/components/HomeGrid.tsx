import { memo, useMemo } from "react";
import {
  Battery,
  BatteryCharging,
  BatteryFull,
  BatteryLow,
  SlidersHorizontal,
  Sun,
  SunDim,
  Usb,
  Wifi,
} from "lucide-react";
import {
  deviceImageUrl,
  formatBatteryStatus,
  formatTimeToFull,
  type DetectedDevice,
  type DeviceStatus,
  type UiDensity,
} from "../types";

interface HomeGridProps {
  status: DeviceStatus;
  density: UiDensity;
  onSelectDevice: (dev: DetectedDevice) => void;
  onBlockedInactiveClick: (dev: DetectedDevice) => void;
  onQuickToggleLed: (dev: DetectedDevice) => void;
}

function getFallbackDevices(status: DeviceStatus): DetectedDevice[] {
  return [
    {
      id: "g403",
      name: "G403 HERO",
      vid: "046d",
      pid: "c08f",
      category: "mouse",
      connection: "usb",
      image_key: "g403",
      online: status.g403.connected,
      capabilities: ["dpi", "rgb", "buttons"],
    },
    {
      id: "g733",
      name: "G733 LIGHTSPEED",
      vid: "046d",
      pid: "0ab5",
      category: "headset",
      connection: "lightspeed",
      image_key: "g733",
      online: status.g733.connected,
      capabilities: ["battery", "rgb", "sidetone", "audio"],
    },
  ];
}

export const HomeGrid = memo(function HomeGrid({
  status,
  density,
  onSelectDevice,
  onBlockedInactiveClick,
  onQuickToggleLed,
}: HomeGridProps) {
  const visible = useMemo(
    () =>
      status.devices.length > 0 ? status.devices : getFallbackDevices(status),
    [status]
  );

  if (visible.length === 0) {
    return (
      <main className="flex-1 flex flex-col items-center justify-center px-8 text-center bg-[#0E0F12]">
        <div className="max-w-md space-y-3">
          <h2 className="text-2xl font-bold tracking-tight text-white">
            Connect Your Logitech G Gear
          </h2>
          <p className="text-sm text-[#8E96A4] leading-relaxed">
            Plug in a supported mouse or LIGHTSPEED receiver to configure DPI,
            lighting, button assignments, and audio.
          </p>
        </div>
      </main>
    );
  }

  const compact = density === "compact";

  return (
    <main className="flex-1 overflow-y-auto flex items-center justify-center p-8 bg-[#0E0F12] animate-ghub-view">
      <div className="flex flex-wrap items-center justify-center gap-7 max-w-6xl w-full">
        {visible.map((dev) => {
          const isG733 = dev.id === "g733";
          const isG403 = dev.id === "g403";
          const rgb = isG733
            ? status.g733.rgb
            : isG403
              ? status.g403.rgb
              : null;
          const ledOn = rgb
            ? rgb.enabled &&
              rgb.effect !== "off" &&
              (rgb.brightness ?? 100) > 0
            : false;
          const glowColor =
            dev.online && ledOn && rgb ? rgb.color_hex : "#00B8FC";

          const g733Bat = status.g733.battery;
          const pct = g733Bat.percentage;
          const isG733Charging =
            isG733 &&
            (Boolean(status.g733.usb_charging_connected) ||
              g733Bat.charging === "charging" ||
              g733Bat.charging === "full");
          const isG733Full = isG733 && g733Bat.charging === "full";
          const canConfigure = dev.online;

          const hasLiveG733Pct = pct !== null;
          const inactiveChargingSummary = isG733Full
            ? hasLiveG733Pct
              ? `Fully Charged · ${pct}%`
              : "Fully Charged"
            : hasLiveG733Pct
              ? `Charging · ${pct}% · ${formatTimeToFull(
                  g733Bat.estimated_charge_minutes ?? g733Bat.estimated_minutes
                )}`
              : "USB-C plugged · Power on for live %";

          return (
            <div
              key={dev.id}
              role="button"
              tabIndex={0}
              aria-disabled={!canConfigure}
              title={
                canConfigure
                  ? `Configure ${dev.name}`
                  : "Power on device to configure"
              }
              onClick={() => {
                if (canConfigure) {
                  onSelectDevice(dev);
                } else {
                  onBlockedInactiveClick(dev);
                }
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  if (canConfigure) {
                    onSelectDevice(dev);
                  } else {
                    onBlockedInactiveClick(dev);
                  }
                }
              }}
              className={`group relative rounded-sm border transition-colors duration-150 flex flex-col justify-between ${
                compact
                  ? "w-[330px] h-[396px] p-6"
                  : "w-[392px] h-[468px] p-7"
              } ${
                canConfigure
                  ? "bg-[#14161B] hover:bg-[#191C23] border-[#22262E] hover:border-[#00B8FC]/60 cursor-pointer"
                  : "bg-[#111318] border-[#1D2028] cursor-not-allowed"
              }`}
            >
              <div className="space-y-2.5 z-10">
                <div className="flex items-center justify-between gap-3">
                  <h3
                    className={`text-base font-bold tracking-[0.06em] uppercase truncate ${
                      canConfigure ? "text-white" : "text-[#8E96A4]"
                    }`}
                  >
                    {dev.name.replace(/^Logitech\s+/i, "")}
                  </h3>
                  <span
                    className={`text-[11px] font-semibold uppercase tracking-[0.1em] shrink-0 ${
                      isG733Full || (isG733Charging && hasLiveG733Pct)
                        ? "text-[#00E676]"
                        : isG733Charging
                          ? "text-[#9AA2AF]"
                          : canConfigure
                            ? "text-[#00B8FC]"
                            : "text-[#6E7684]"
                    }`}
                  >
                    {isG733Full
                      ? "Full"
                      : isG733Charging && hasLiveG733Pct
                        ? "Charging"
                        : isG733Charging
                          ? "USB-C Plugged"
                          : canConfigure
                            ? "Active"
                            : "Inactive"}
                  </span>
                </div>

                <div className="flex items-center gap-3.5 text-[13px] text-[#8E96A4] min-h-[20px]">
                  {isG733 && (dev.online || isG733Charging) && (
                    <span className="flex items-center gap-1.5 text-white font-semibold tabular-nums">
                      {isG733Full ? (
                        <BatteryFull className="w-4 h-4 text-[#00E676]" />
                      ) : isG733Charging ? (
                        <BatteryCharging className="w-4 h-4 text-[#00E676]" />
                      ) : pct !== null && pct <= 20 ? (
                        <BatteryLow className="w-4 h-4 text-[#FF4D6D]" />
                      ) : (
                        <Battery className="w-4 h-4 text-[#D5DAE2]" />
                      )}
                      <span>
                        {pct !== null
                          ? `${pct}%`
                          : isG733Charging
                            ? "USB-C"
                            : "--"}
                      </span>
                    </span>
                  )}

                  {isG403 && dev.online && status.g403.active_dpi && (
                    <span className="text-[#E6E9EF] font-semibold tabular-nums">
                      {status.g403.active_dpi} DPI
                    </span>
                  )}

                  <span
                    className="flex items-center gap-1.5 text-[#8E96A4]"
                    title={
                      dev.connection === "lightspeed"
                        ? "LIGHTSPEED Wireless"
                        : "Wired USB"
                    }
                  >
                    {dev.connection === "lightspeed" ? (
                      <Wifi
                        className="w-3.5 h-3.5"
                        style={{
                          color: canConfigure
                            ? "var(--ghub-accent)"
                            : "#5C6370",
                        }}
                      />
                    ) : (
                      <Usb className="w-3.5 h-3.5 text-[#8E96A4]" />
                    )}
                    <span className="text-[11px] font-semibold uppercase tracking-[0.1em]">
                      {dev.connection === "lightspeed" ? "LIGHTSPEED" : "USB"}
                    </span>
                  </span>
                </div>
              </div>

              <div
                className="relative flex-1 flex items-center justify-center my-3 overflow-hidden"
                style={
                  canConfigure
                    ? {
                        background: `radial-gradient(circle at center, ${glowColor}16 0%, transparent 64%)`,
                      }
                    : isG733Charging
                      ? {
                          background:
                            "radial-gradient(circle at center, #00E67610 0%, transparent 62%)",
                        }
                      : undefined
                }
              >
                <img
                  src={deviceImageUrl(dev.image_key)}
                  alt={dev.name}
                  decoding="async"
                  draggable={false}
                  className={`${
                    compact ? "w-[220px] h-[230px]" : "w-[264px] h-[276px]"
                  } object-contain select-none transition-transform duration-200 ${
                    canConfigure
                      ? "opacity-100 group-hover:scale-[1.03]"
                      : isG733Charging
                        ? "opacity-55"
                        : "opacity-35"
                  }`}
                />
              </div>

              {isG733Charging && (hasLiveG733Pct || isG733Full) && (
                <div className="w-full h-1 bg-[#22262E] overflow-hidden mb-3">
                  <div
                    className={`h-full ${
                      isG733Full ? "bg-[#00E676]" : "ghub-charging-bar"
                    }`}
                    style={{ width: `${isG733Full ? 100 : (pct ?? 0)}%` }}
                  />
                </div>
              )}

              <div className="flex items-center justify-between pt-3 border-t border-[#20242C] z-10 min-h-[40px]">
                <span
                  className={`text-xs truncate pr-3 ${
                    isG733Charging && hasLiveG733Pct && !canConfigure
                      ? "text-[#00E676] font-medium"
                      : "text-[#8E96A4]"
                  }`}
                >
                  {isG733 ? (
                    canConfigure ? (
                      formatBatteryStatus(g733Bat)
                    ) : isG733Charging ? (
                      inactiveChargingSummary
                    ) : (
                      "Power on device to configure"
                    )
                  ) : isG403 ? (
                    canConfigure && status.g403.polling_rate_hz ? (
                      `${status.g403.polling_rate_hz} Hz · Onboard Slot ${(status.g403.active_profile ?? 0) + 1}`
                    ) : (
                      "Connect mouse to configure"
                    )
                  ) : canConfigure ? (
                    `${dev.vid}:${dev.pid}`
                  ) : (
                    "Power on device to configure"
                  )}
                </span>

                {canConfigure && (
                  <div className="flex items-center gap-2 shrink-0">
                    {rgb && (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          onQuickToggleLed(dev);
                        }}
                        title={ledOn ? "Turn Lighting Off" : "Turn Lighting On"}
                        aria-label={
                          ledOn ? "Turn Lighting Off" : "Turn Lighting On"
                        }
                        className={`w-9 h-9 rounded-sm border flex items-center justify-center transition-colors cursor-pointer ${
                          ledOn
                            ? "bg-[#00B8FC]/15 border-[#00B8FC]/50 text-[#00B8FC] hover:bg-[#00B8FC]/25"
                            : "bg-[#1A1E26] border-[#2A2F3A] text-[#9AA2AF] hover:text-white"
                        }`}
                      >
                        {ledOn ? (
                          <Sun className="w-4 h-4" />
                        ) : (
                          <SunDim className="w-4 h-4" />
                        )}
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        onSelectDevice(dev);
                      }}
                      title={`Configure ${dev.name}`}
                      aria-label={`Configure ${dev.name}`}
                      className="w-9 h-9 rounded-sm bg-[#1A1E26] hover:bg-[#232833] border border-[#2A2F3A] text-[#D5DAE2] hover:text-white flex items-center justify-center transition-colors cursor-pointer"
                    >
                      <SlidersHorizontal className="w-4 h-4" />
                    </button>
                  </div>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </main>
  );
});
