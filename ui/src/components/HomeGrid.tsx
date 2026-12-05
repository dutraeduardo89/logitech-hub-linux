import {
  Battery,
  BatteryCharging,
  BatteryFull,
  BatteryLow,
  Info,
  SlidersHorizontal,
  Sun,
  SunDim,
  Usb,
  Wifi,
} from "lucide-react";
import {
  deviceImageUrl,
  formatBatteryStatus,
  type DetectedDevice,
  type DeviceStatus,
} from "../types";

interface HomeGridProps {
  status: DeviceStatus;
  showOffline: boolean;
  onSelectDevice: (dev: DetectedDevice) => void;
  onQuickToggleLed: (dev: DetectedDevice) => void;
  onToggleShowOffline: () => void;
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

export function HomeGrid({
  status,
  showOffline,
  onSelectDevice,
  onQuickToggleLed,
  onToggleShowOffline,
}: HomeGridProps) {
  const allDevices =
    status.devices.length > 0 ? status.devices : getFallbackDevices(status);

  const visible = allDevices.filter((d) => showOffline || d.online);

  if (visible.length === 0) {
    return (
      <main className="flex-1 flex flex-col items-center justify-center px-8 text-center">
        <div className="max-w-md space-y-3">
          <h2 className="text-xl font-semibold text-white">
            No Active Logitech Devices
          </h2>
          <p className="text-sm text-[#9A9AA6]">
            Connect your Logitech peripheral or power on your wireless headset.
          </p>
          <button
            type="button"
            onClick={onToggleShowOffline}
            className="mt-2 px-4 py-2 rounded-md bg-[#141418] hover:bg-[#1C1C22] border border-[#26262E] text-xs font-medium text-[#00B8FC] transition-colors cursor-pointer"
          >
            Show Offline Devices ({allDevices.length})
          </button>
        </div>
      </main>
    );
  }

  return (
    <main className="flex-1 overflow-y-auto flex items-center justify-center p-8 animate-ghub-view">
      <div className="flex flex-wrap items-center justify-center gap-6 max-w-6xl w-full">
        {visible.map((dev) => {
          const isG733 = dev.id === "g733";
          const isG403 = dev.id === "g403";
          const rgb = isG733
            ? status.g733.rgb
            : isG403
              ? status.g403.rgb
              : null;
          const ledOn = rgb ? rgb.enabled && rgb.effect !== "off" : false;
          const glowColor =
            dev.online && ledOn && rgb ? rgb.color_hex : "#00B8FC";

          const g733Bat = status.g733.battery;
          const pct = g733Bat.percentage;

          return (
            <div
              key={dev.id}
              role="button"
              tabIndex={0}
              onClick={() => onSelectDevice(dev)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onSelectDevice(dev);
                }
              }}
              className={`group relative w-[310px] h-[400px] rounded-xl bg-[#141418] hover:bg-[#1A1A20] border transition-all duration-200 flex flex-col justify-between p-5 cursor-pointer outline-none focus-visible:ring-2 focus-visible:ring-[#00B8FC] hover:-translate-y-1 active:scale-[0.99] ${
                dev.online
                  ? "border-[#26262E] hover:border-[#00B8FC]/45"
                  : "border-[#1D1D24] opacity-75 hover:opacity-95 hover:border-[#343440]"
              }`}
            >
              {/* Top Meta: Name + Telemetry Icons */}
              <div className="space-y-2 z-10">
                <div className="flex items-center justify-between gap-2">
                  <h3 className="text-[15px] font-bold tracking-wide text-white uppercase truncate">
                    {dev.name.replace(/^Logitech\s+/i, "")}
                  </h3>
                  <span
                    className={`w-2 h-2 rounded-full shrink-0 ${
                      dev.online ? "bg-[#00E676]" : "bg-[#4A4A56]"
                    }`}
                    title={dev.online ? "Connected" : "Offline"}
                  />
                </div>

                {/* Telemetry Strip (matching official G HUB top-left icon row) */}
                <div className="flex items-center gap-2.5 text-xs text-[#9A9AA6]">
                  {isG733 && dev.online && pct !== null && (
                    <span className="flex items-center gap-1 text-white font-medium">
                      {g733Bat.charging === "charging" ? (
                        <BatteryCharging className="w-4 h-4 text-[#00E676]" />
                      ) : g733Bat.charging === "full" ? (
                        <BatteryFull className="w-4 h-4 text-[#00E676]" />
                      ) : pct <= 20 ? (
                        <BatteryLow className="w-4 h-4 text-[#FF4D6D]" />
                      ) : (
                        <Battery className="w-4 h-4 text-[#D1D1DA]" />
                      )}
                      <span>{pct}%</span>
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
                      <Wifi className="w-3.5 h-3.5 text-[#00B8FC]" />
                    ) : (
                      <Usb className="w-3.5 h-3.5 text-[#9A9AA6]" />
                    )}
                    <span className="text-[11px] uppercase tracking-wider">
                      {dev.connection === "lightspeed" ? "LIGHTSPEED" : "USB"}
                    </span>
                  </span>

                  {!dev.online && (
                    <span className="text-[11px] uppercase tracking-wider text-[#6E6E7A]">
                      Inactive
                    </span>
                  )}
                </div>
              </div>

              {/* Center Real Product Photo */}
              <div
                className="relative flex-1 flex items-center justify-center my-2 overflow-hidden rounded-lg"
                style={
                  dev.online
                    ? {
                        background: `radial-gradient(circle at center, ${glowColor}1A 0%, transparent 65%)`,
                      }
                    : undefined
                }
              >
                <img
                  src={deviceImageUrl(dev.image_key)}
                  alt={dev.name}
                  draggable={false}
                  className={`max-h-[245px] max-w-[235px] object-contain transition-transform duration-200 group-hover:scale-[1.04] ${
                    dev.online ? "" : "grayscale opacity-65"
                  }`}
                />
              </div>

              {/* Bottom Bar: Runtime hint on left + G HUB quick action icons on right */}
              <div className="flex items-center justify-between pt-1 z-10">
                <span className="text-[11px] text-[#7E7E8A] truncate pr-2 flex items-center gap-1.5">
                  {isG733 ? (
                    dev.online ? (
                      formatBatteryStatus(g733Bat)
                    ) : (
                      <span
                        className="inline-flex items-center gap-1"
                        title="G733 USB-C is charge-only (no USB data). Keep the headset powered on while charging to monitor live % and time-to-full."
                      >
                        <span>Powered off</span>
                        <Info className="w-3 h-3 text-[#00B8FC]/80 shrink-0" />
                      </span>
                    )
                  ) : isG403 ? (
                    dev.online && status.g403.polling_rate_hz ? (
                      `${status.g403.polling_rate_hz} Hz • Slot ${(status.g403.active_profile ?? 0) + 1}`
                    ) : (
                      "Disconnected"
                    )
                  ) : (
                    `${dev.vid}:${dev.pid}`
                  )}
                </span>

                <div className="flex items-center gap-1.5">
                  {rgb && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        onQuickToggleLed(dev);
                      }}
                      title={ledOn ? "Turn LEDs Off" : "Turn LEDs On"}
                      className={`w-8 h-8 rounded-md border flex items-center justify-center transition-colors cursor-pointer ${
                        ledOn
                          ? "bg-[#00B8FC]/15 border-[#00B8FC]/40 text-[#00B8FC] hover:bg-[#00B8FC]/25"
                          : "bg-[#1C1C22] border-[#2C2C36] text-[#8A8A96] hover:text-white"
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
                    className="w-8 h-8 rounded-md bg-[#1C1C22] hover:bg-[#262630] border border-[#2C2C36] text-[#C4C4CE] hover:text-white flex items-center justify-center transition-colors cursor-pointer"
                  >
                    <SlidersHorizontal className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </main>
  );
}
