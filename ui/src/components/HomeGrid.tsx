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
      <main className="flex-1 flex flex-col items-center justify-center px-8 text-center">
        <div className="max-w-md space-y-3">
          <h2 className="text-xl font-semibold text-white">
            Connect Your Logitech G Gear
          </h2>
          <p className="text-sm text-[#9A9AA6]">
            Plug in a Logitech USB device or LIGHTSPEED receiver to manage it
            here automatically.
          </p>
        </div>
      </main>
    );
  }

  const compact = density === "compact";

  return (
    <main className="flex-1 overflow-y-auto flex items-center justify-center p-6 sm:p-8 animate-ghub-view">
      <div className="flex flex-wrap items-center justify-center gap-5 sm:gap-6 max-w-6xl w-full">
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

          const inactiveChargingSummary = isG733Full
            ? pct !== null
              ? `Fully Charged • ${pct}%`
              : "Fully Charged"
            : pct !== null
              ? `Charging • ${pct}% • ${formatTimeToFull(
                  g733Bat.estimated_charge_minutes ?? g733Bat.estimated_minutes
                )}`
              : "Charging via USB-C";

          return (
            <div
              key={dev.id}
              role="button"
              tabIndex={0}
              aria-disabled={!canConfigure}
              title={
                canConfigure
                  ? `Configure ${dev.name}`
                  : "Turn on device to configure"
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
              className={`group relative rounded-md border transition-colors duration-150 flex flex-col justify-between ${
                compact
                  ? "w-[280px] h-[356px] p-5"
                  : "w-[324px] h-[412px] p-6"
              } ${
                canConfigure
                  ? "bg-[#131519] hover:bg-[#181B20] border-[#262A32] hover:border-[#00B8FC]/60 cursor-pointer"
                  : "bg-[#101216] border-[#1F232B] cursor-not-allowed"
              }`}
            >
              {/* Top Meta: Name + Telemetry Icons */}
              <div className="space-y-2 z-10">
                <div className="flex items-center justify-between gap-2">
                  <h3
                    className={`text-[15px] font-bold tracking-wide uppercase truncate ${
                      canConfigure ? "text-white" : "text-[#9A9AA6]"
                    }`}
                  >
                    {dev.name.replace(/^Logitech\s+/i, "")}
                  </h3>
                  {isG733Full ? (
                    <span className="px-2 py-0.5 rounded-sm bg-[#00E676]/15 border border-[#00E676]/40 text-[10px] font-bold tracking-wider uppercase text-[#00E676] shrink-0">
                      Fully Charged
                    </span>
                  ) : isG733Charging ? (
                    <span className="px-2 py-0.5 rounded-sm bg-[#00E676]/15 border border-[#00E676]/40 text-[10px] font-bold tracking-wider uppercase text-[#00E676] shrink-0">
                      Charging
                    </span>
                  ) : canConfigure ? (
                    <span
                      className="w-2 h-2 rounded-full shrink-0 bg-[#00E676]"
                      title="Connected"
                    />
                  ) : (
                    <span className="px-2 py-0.5 rounded-sm bg-[#181B20] border border-[#262A32] text-[10px] font-bold tracking-wider uppercase text-[#949BA6] shrink-0">
                      Inactive
                    </span>
                  )}
                </div>

                {/* Telemetry Strip (matching official G HUB top-left icon row) */}
                <div className="flex items-center gap-2.5 text-xs text-[#9A9AA6] min-h-[18px]">
                  {isG733 && (dev.online || isG733Charging) && (
                    <span className="flex items-center gap-1 text-white font-medium">
                      {isG733Full ? (
                        <BatteryFull className="w-4 h-4 text-[#00E676]" />
                      ) : isG733Charging ? (
                        <BatteryCharging className="w-4 h-4 text-[#00E676]" />
                      ) : pct !== null && pct <= 20 ? (
                        <BatteryLow className="w-4 h-4 text-[#FF4D6D]" />
                      ) : (
                        <Battery className="w-4 h-4 text-[#D1D1DA]" />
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
                    <span className="text-[#D1D1DA] font-medium">
                      {status.g403.active_dpi} DPI
                    </span>
                  )}

                  <span
                    className="flex items-center gap-1 text-[#9A9AA6]"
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
                          color: canConfigure ? "var(--ghub-accent)" : "#5C5C69",
                        }}
                      />
                    ) : (
                      <Usb className="w-3.5 h-3.5 text-[#9A9AA6]" />
                    )}
                    <span className="text-[11px] uppercase tracking-wider">
                      {dev.connection === "lightspeed" ? "LIGHTSPEED" : "USB"}
                    </span>
                  </span>
                </div>
              </div>

              {/* Center Real Product Photo (zero CSS filter: for WebKitGTK safety) */}
              <div
                className="relative flex-1 flex items-center justify-center my-2 overflow-hidden rounded-lg"
                style={
                  canConfigure
                    ? {
                        background: `radial-gradient(circle at center, ${glowColor}1F 0%, transparent 66%)`,
                      }
                    : isG733Charging
                      ? {
                          background:
                            "radial-gradient(circle at center, #00E67614 0%, transparent 64%)",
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
                    compact ? "w-[185px] h-[200px]" : "w-[220px] h-[240px]"
                  } object-contain select-none transition-transform duration-200 ${
                    canConfigure
                      ? "opacity-100 group-hover:scale-[1.04]"
                      : isG733Charging
                        ? "opacity-60"
                        : "opacity-40"
                  }`}
                />
              </div>

              {/* Subtle animated charging progress bar when G733 is charging */}
              {isG733Charging && (
                <div className="w-full h-1 rounded-full bg-[#1F1F28] overflow-hidden mb-2">
                  <div
                    className={`h-full ${
                      isG733Full ? "bg-[#00E676]" : "ghub-charging-bar"
                    } ${pct === null && !isG733Full ? "opacity-65" : ""}`}
                    style={{ width: `${isG733Full ? 100 : (pct ?? 100)}%` }}
                  />
                </div>
              )}

              {/* Bottom Bar: Status hint on left + G HUB quick action icons on right */}
              <div className="flex items-center justify-between pt-1 z-10 min-h-[32px]">
                <span
                  className={`text-[11px] truncate pr-2 ${
                    isG733Charging && !canConfigure
                      ? "text-[#00E676] font-medium"
                      : "text-[#7E7E8A]"
                  }`}
                >
                  {isG733 ? (
                    canConfigure ? (
                      formatBatteryStatus(g733Bat)
                    ) : isG733Charging ? (
                      inactiveChargingSummary
                    ) : (
                      "Turn on device to configure"
                    )
                  ) : isG403 ? (
                    canConfigure && status.g403.polling_rate_hz ? (
                      `${status.g403.polling_rate_hz} Hz • Slot ${(status.g403.active_profile ?? 0) + 1}`
                    ) : (
                      "Turn on device to configure"
                    )
                  ) : canConfigure ? (
                    `${dev.vid}:${dev.pid}`
                  ) : (
                    "Turn on device to configure"
                  )}
                </span>

                {canConfigure && (
                  <div className="flex items-center gap-1.5 shrink-0">
                    {rgb && (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          onQuickToggleLed(dev);
                        }}
                        title={ledOn ? "Turn LEDs Off" : "Turn LEDs On"}
                        aria-label={ledOn ? "Turn LEDs Off" : "Turn LEDs On"}
                        className={`w-9 h-9 rounded-md border flex items-center justify-center transition-colors cursor-pointer ${
                          ledOn
                            ? "bg-[#00B8FC]/15 border-[#00B8FC]/45 text-[#00B8FC] hover:bg-[#00B8FC]/25"
                            : "bg-[#181B20] border-[#262A32] text-[#949BA6] hover:text-white"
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
                      className="w-9 h-9 rounded-md bg-[#181B20] hover:bg-[#20242C] border border-[#262A32] text-[#D5DAE2] hover:text-white flex items-center justify-center transition-colors cursor-pointer"
                    >
                      <SlidersHorizontal className="w-3.5 h-3.5" />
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
