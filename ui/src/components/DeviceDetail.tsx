import {
  type FocusEvent,
  type MouseEvent,
  lazy,
  memo,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  BatteryCharging,
  Crosshair,
  PlusSquare,
  Sun,
  Volume2,
} from "lucide-react";
import {
  deviceImageUrl,
  formatActionLabel,
  formatBatteryStatus,
  type DetectedDevice,
  type DeviceStatus,
  type RgbConfig,
} from "../types";

const AssignmentsPanel = lazy(() =>
  import("./AssignmentsPanel").then((m) => ({ default: m.AssignmentsPanel }))
);
const AudioPanel = lazy(() =>
  import("./AudioPanel").then((m) => ({ default: m.AudioPanel }))
);
const LightsyncPanel = lazy(() =>
  import("./LightsyncPanel").then((m) => ({ default: m.LightsyncPanel }))
);
const PowerPanel = lazy(() =>
  import("./PowerPanel").then((m) => ({ default: m.PowerPanel }))
);
const SensitivityPanel = lazy(() =>
  import("./SensitivityPanel").then((m) => ({ default: m.SensitivityPanel }))
);

type RailTab = "lighting" | "assignments" | "sensitivity" | "audio" | "power";

interface DeviceDetailProps {
  device: DetectedDevice;
  status: DeviceStatus;
  onSetRgb: (device: "g733" | "g403", config: RgbConfig) => void;
  onToggleSyncDevices: (enabled: boolean, sourceDevice: "g733" | "g403") => void;
  onSelectDpi: (dpi: number) => void;
  onApplyDpiStages: (stages: number[]) => void;
  onSetPollingRate: (hz: number) => void;
  onSetOnboardProfile: (index: number) => void;
  onAssignButton: (index: number, action: string) => void;
  onSetOutputVolume: (vol: number) => void;
  onToggleOutputMute: (muted: boolean) => void;
  onSetInputVolume: (vol: number) => void;
  onToggleInputMute: (muted: boolean) => void;
  onSetDefaultOutput: (id: number) => void;
  onSetDefaultInput: (id: number) => void;
  onSetSidetone: (level: number) => void;
  onSetTimeout: (minutes: number) => void;
  onSetEqPreset: (preset: string | null) => void;
}

// Calibrated to the official top-down assets/devices/g403.webp (453x900)
const G403_CALLOUTS: {
  index: number;
  code: string;
  anchorX: number; // % inside 620x460 showcase SVG
  anchorY: number;
  labelX: number;
  labelY: number;
  side: "left" | "right";
}[] = [
  {
    index: 0,
    code: "G1",
    anchorX: 43,
    anchorY: 32,
    labelX: 8,
    labelY: 22,
    side: "left",
  },
  {
    index: 4,
    code: "G5",
    anchorX: 37.5,
    anchorY: 46,
    labelX: 8,
    labelY: 46,
    side: "left",
  },
  {
    index: 3,
    code: "G4",
    anchorX: 38.5,
    anchorY: 60,
    labelX: 8,
    labelY: 66,
    side: "left",
  },
  {
    index: 2,
    code: "G3",
    anchorX: 50.5,
    anchorY: 34,
    labelX: 92,
    labelY: 16,
    side: "right",
  },
  {
    index: 1,
    code: "G2",
    anchorX: 57,
    anchorY: 32,
    labelX: 92,
    labelY: 34,
    side: "right",
  },
  {
    index: 5,
    code: "G6",
    anchorX: 50.5,
    anchorY: 47,
    labelX: 92,
    labelY: 54,
    side: "right",
  },
];

/**
 * Manages transient sidebar tooltip visibility with sticky-focus prevention.
 *
 * Invariants:
 * - Tooltips appear only on pointer hover or keyboard `:focus-visible` navigation
 *   (never left stuck on `:focus` after a mouse click in WebKitGTK).
 * - Clicking, leaving, or blurring clears any pending auto-dismiss timer immediately.
 * - Unmount cleanup clears active timers so no callbacks fire on unmounted views.
 */
function useSidebarTooltip<T extends string>(autoDismissMs = 1200) {
  const [visibleId, setVisibleId] = useState<T | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const hide = useCallback(() => {
    clearTimer();
    setVisibleId(null);
  }, [clearTimer]);

  const show = useCallback(
    (id: T) => {
      clearTimer();
      setVisibleId(id);
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        setVisibleId(null);
      }, autoDismissMs);
    },
    [autoDismissMs, clearTimer]
  );

  const handleFocus = useCallback(
    (id: T, event: FocusEvent<HTMLButtonElement>) => {
      if (event.currentTarget.matches(":focus-visible")) {
        show(id);
      }
    },
    [show]
  );

  const handleClick = useCallback(
    (event: MouseEvent<HTMLButtonElement>) => {
      hide();
      // Drop mouse-induced focus ring/state so WebKitGTK never keeps a sticky tooltip active.
      if (!event.currentTarget.matches(":focus-visible")) {
        event.currentTarget.blur();
      }
    },
    [hide]
  );

  useEffect(() => clearTimer, [clearTimer]);

  return {
    visibleId,
    show,
    hide,
    handleFocus,
    handleClick,
  };
}

export const DeviceDetail = memo(function DeviceDetail(props: DeviceDetailProps) {
  const { device, status, onSetRgb } = props;
  const isMouse = device.id === "g403" || device.category === "mouse";

  const [tab, setTab] = useState<RailTab>(isMouse ? "sensitivity" : "lighting");
  const [selectedButton, setSelectedButton] = useState<number>(0);
  const tooltip = useSidebarTooltip<RailTab>(1200);

  const railItems = useMemo<{ id: RailTab; label: string; icon: JSX.Element }[]>(
    () =>
      isMouse
        ? [
            {
              id: "lighting",
              label: "LIGHTSYNC",
              icon: <Sun className="w-5 h-5" />,
            },
            {
              id: "assignments",
              label: "Assignments",
              icon: <PlusSquare className="w-5 h-5" />,
            },
            {
              id: "sensitivity",
              label: "Sensitivity (DPI)",
              icon: <Crosshair className="w-5 h-5" />,
            },
          ]
        : [
            {
              id: "lighting",
              label: "LIGHTSYNC",
              icon: <Sun className="w-5 h-5" />,
            },
            {
              id: "audio",
              label: "Acoustics & Mic",
              icon: <Volume2 className="w-5 h-5" />,
            },
            {
              id: "power",
              label: "Power & Battery",
              icon: <BatteryCharging className="w-5 h-5" />,
            },
          ],
    [isMouse]
  );

  const g403ButtonMap = useMemo(() => {
    const map = new Map<number, string>();
    for (const btn of status.g403.buttons) {
      map.set(btn.index, btn.action);
    }
    return map;
  }, [status.g403.buttons]);

  const handleApplyG403Rgb = useCallback(
    (cfg: RgbConfig) => onSetRgb("g403", cfg),
    [onSetRgb]
  );

  const handleApplyG733Rgb = useCallback(
    (cfg: RgbConfig) => onSetRgb("g733", cfg),
    [onSetRgb]
  );

  const activeRgb = isMouse ? status.g403.rgb : status.g733.rgb;
  const glowColor =
    activeRgb.enabled && activeRgb.effect !== "off"
      ? activeRgb.color_hex
      : "#00B8FC";

  return (
    <div className="flex-1 flex min-h-0 overflow-hidden animate-ghub-view">
      {/* Left 64px Vertical Icon Rail (hover / focus-visible tooltips with auto-dismiss) */}
      <aside className="w-16 shrink-0 bg-[#0E1014] border-r border-[#262A32] flex flex-col items-center py-4 gap-2.5 z-30">
        {railItems.map((item) => {
          const active = tab === item.id;
          const showTooltip = tooltip.visibleId === item.id;
          return (
            <div key={item.id} className="relative">
              <button
                type="button"
                onClick={(event) => {
                  tooltip.handleClick(event);
                  setTab(item.id);
                }}
                onMouseEnter={() => tooltip.show(item.id)}
                onMouseLeave={tooltip.hide}
                onFocus={(event) => tooltip.handleFocus(item.id, event)}
                onBlur={tooltip.hide}
                aria-label={item.label}
                aria-current={active ? "page" : undefined}
                style={
                  active ? { backgroundColor: "var(--ghub-accent)" } : undefined
                }
                className={`w-11 h-11 rounded-md flex items-center justify-center transition-colors duration-150 cursor-pointer active:scale-[0.96] ${
                  active
                    ? "text-[#0B0C0E]"
                    : "text-[#949BA6] hover:text-white hover:bg-[#181B20]"
                }`}
              >
                {item.icon}
              </button>
              {showTooltip && (
                <span
                  role="tooltip"
                  className="pointer-events-none select-none absolute left-14 top-1/2 -translate-y-1/2 px-3 py-1.5 rounded-md bg-[#181B20] border border-[#262A32] text-xs font-semibold text-white whitespace-nowrap z-50 shadow-lg"
                >
                  {item.label}
                </span>
              )}
            </div>
          );
        })}
      </aside>

      {/* Middle Configuration Panel (400px-420px responsive matte G HUB panel) */}
      <section
        key={tab}
        className="w-[400px] xl:w-[420px] shrink-0 bg-[#131519] border-r border-[#262A32] overflow-y-auto p-6 animate-ghub-view"
      >
        <Suspense
          fallback={
            <div className="py-8 text-center text-xs text-[#8A8A96]">
              Loading panel…
            </div>
          }
        >
          {isMouse && tab === "sensitivity" && (
            <SensitivityPanel
              g403={status.g403}
              onSelectDpi={props.onSelectDpi}
              onApplyStages={props.onApplyDpiStages}
              onSetPollingRate={props.onSetPollingRate}
              onSetOnboardProfile={props.onSetOnboardProfile}
            />
          )}
          {isMouse && tab === "assignments" && (
            <AssignmentsPanel
              g403={status.g403}
              selectedButton={selectedButton}
              onSelectButton={setSelectedButton}
              onAssignButton={props.onAssignButton}
            />
          )}
          {isMouse && tab === "lighting" && (
            <LightsyncPanel
              deviceId="g403"
              config={status.g403.rgb}
              syncDevices={Boolean(status.sync_lightsync_devices)}
              bothRgbConnected={status.g733.connected && status.g403.connected}
              onToggleSyncDevices={props.onToggleSyncDevices}
              onApply={handleApplyG403Rgb}
            />
          )}
          {!isMouse && tab === "lighting" && (
            <LightsyncPanel
              deviceId="g733"
              config={status.g733.rgb}
              syncDevices={Boolean(status.sync_lightsync_devices)}
              bothRgbConnected={status.g733.connected && status.g403.connected}
              onToggleSyncDevices={props.onToggleSyncDevices}
              onApply={handleApplyG733Rgb}
            />
          )}
          {!isMouse && tab === "audio" && (
            <AudioPanel
              audio={status.audio}
              g733={status.g733}
              onSetOutputVolume={props.onSetOutputVolume}
              onToggleOutputMute={props.onToggleOutputMute}
              onSetInputVolume={props.onSetInputVolume}
              onToggleInputMute={props.onToggleInputMute}
              onSetDefaultOutput={props.onSetDefaultOutput}
              onSetDefaultInput={props.onSetDefaultInput}
              onSetSidetone={props.onSetSidetone}
              onSetEqPreset={props.onSetEqPreset}
            />
          )}
          {!isMouse && tab === "power" && (
            <PowerPanel g733={status.g733} onSetTimeout={props.onSetTimeout} />
          )}
        </Suspense>
      </section>

      {/* Right Device Showcase */}
      <main
        className="flex-1 bg-[#0B0C0E] relative flex flex-col items-center justify-center p-8 overflow-hidden"
        style={{
          backgroundImage: `radial-gradient(circle at center, ${glowColor}1A 0%, transparent 56%)`,
        }}
      >
        {isMouse && tab === "assignments" ? (
          /* G403 HERO Interactive Callout Showcase */
          <div className="relative w-full max-w-[640px] h-[460px] flex items-center justify-center">
            <img
              src={deviceImageUrl(device.image_key)}
              alt={device.name}
              loading="lazy"
              decoding="async"
              draggable={false}
              className="h-[400px] w-auto object-contain select-none"
            />

            {/* Crisp Leader Lines SVG */}
            <svg
              viewBox="0 0 100 100"
              preserveAspectRatio="none"
              className="pointer-events-none absolute inset-0 w-full h-full"
            >
              {G403_CALLOUTS.map((c) => {
                const isSelected = selectedButton === c.index;
                const kneeX =
                  c.side === "left"
                    ? Math.max(c.labelX + 16, c.anchorX - 8)
                    : Math.min(c.labelX - 16, c.anchorX + 8);
                return (
                  <g key={c.code}>
                    <polyline
                      points={`${c.anchorX},${c.anchorY} ${kneeX},${c.labelY} ${c.labelX},${c.labelY}`}
                      fill="none"
                      stroke={isSelected ? "#00B8FC" : "#4A4A58"}
                      strokeWidth={isSelected ? "0.45" : "0.28"}
                    />
                  </g>
                );
              })}
            </svg>

            {/* Interactive Anchor Dots & Labels */}
            {G403_CALLOUTS.map((c) => {
              const isSelected = selectedButton === c.index;
              const mapped =
                g403ButtonMap.get(c.index) ??
                (c.index === 5 ? "dpi_cycle_up" : `button ${c.index + 1}`);
              return (
                <div key={c.code}>
                  {/* Dot on mouse button */}
                  <button
                    type="button"
                    onClick={() => setSelectedButton(c.index)}
                    style={{ left: `${c.anchorX}%`, top: `${c.anchorY}%` }}
                    title={`${c.code}: ${formatActionLabel(mapped)}`}
                    className={`absolute -translate-x-1/2 -translate-y-1/2 rounded-full transition-all cursor-pointer ${
                      isSelected
                        ? "w-3.5 h-3.5 bg-[#00B8FC] ring-4 ring-[#00B8FC]/30 z-20"
                        : "w-2.5 h-2.5 bg-white/90 hover:bg-[#00B8FC] z-10"
                    }`}
                  />
                  {/* Callout label */}
                  <button
                    type="button"
                    onClick={() => setSelectedButton(c.index)}
                    style={{
                      left: c.side === "left" ? "2%" : undefined,
                      right: c.side === "right" ? "2%" : undefined,
                      top: `${c.labelY}%`,
                    }}
                    className={`absolute -translate-y-1/2 px-3 py-1.5 rounded-md border text-xs transition-colors cursor-pointer whitespace-nowrap flex items-center gap-2 ${
                      isSelected
                        ? "bg-[#00B8FC]/15 border-[#00B8FC] text-white"
                        : "bg-[#131519]/95 border-[#262A32] text-[#D5DAE2] hover:border-[#3A404D] hover:text-white"
                    }`}
                  >
                    <span className="text-[10px] font-bold text-[#00B8FC]">
                      {c.code}
                    </span>
                    <span className="font-medium">
                      {formatActionLabel(mapped)}
                    </span>
                  </button>
                </div>
              );
            })}
          </div>
        ) : (
          /* Clean Studio Product Showcase */
          <div className="flex flex-col items-center gap-6 z-10">
            <img
              src={deviceImageUrl(device.image_key)}
              alt={device.name}
              loading="lazy"
              decoding="async"
              draggable={false}
              className="w-[380px] h-[380px] object-contain select-none"
            />
            <div className="flex items-center gap-3 text-xs">
              {isMouse ? (
                <>
                  <span className="px-3.5 py-2 rounded-md bg-[#131519] border border-[#262A32] text-[#D5DAE2] font-medium tabular-nums">
                    {status.g403.active_dpi ?? "--"} DPI
                  </span>
                  <span className="px-3.5 py-2 rounded-md bg-[#131519] border border-[#262A32] text-[#D5DAE2] font-medium tabular-nums">
                    {status.g403.polling_rate_hz ?? "--"} Hz
                  </span>
                </>
              ) : (
                <>
                  <span className="px-3.5 py-2 rounded-md bg-[#131519] border border-[#262A32] text-[#D5DAE2] font-medium">
                    {status.g733.battery.percentage !== null &&
                    (status.g733.connected ||
                      status.g733.usb_charging_connected ||
                      status.g733.battery.charging === "charging" ||
                      status.g733.battery.charging === "full")
                      ? `Battery ${status.g733.battery.percentage}%`
                      : status.g733.battery.charging === "full"
                        ? "Fully Charged"
                        : status.g733.usb_charging_connected ||
                            status.g733.battery.charging === "charging"
                          ? "Charging via USB-C"
                          : "Headset Offline"}
                  </span>
                  {(status.g733.connected ||
                    status.g733.usb_charging_connected ||
                    status.g733.battery.charging === "charging" ||
                    status.g733.battery.charging === "full") && (
                    <span className="px-3.5 py-2 rounded-md bg-[#131519] border border-[#262A32] text-[#949BA6]">
                      {formatBatteryStatus(status.g733.battery)}
                    </span>
                  )}
                </>
              )}
            </div>
          </div>
        )}
      </main>
    </div>
  );
});
