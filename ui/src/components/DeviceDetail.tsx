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

const G403_CALLOUTS: {
  index: number;
  code: string;
  anchorX: number;
  anchorY: number;
  labelX: number;
  labelY: number;
  side: "left" | "right";
}[] = [
  { index: 0, code: "G1", anchorX: 43, anchorY: 32, labelX: 8, labelY: 22, side: "left" },
  { index: 4, code: "G5", anchorX: 37.5, anchorY: 46, labelX: 8, labelY: 46, side: "left" },
  { index: 3, code: "G4", anchorX: 38.5, anchorY: 60, labelX: 8, labelY: 66, side: "left" },
  { index: 2, code: "G3", anchorX: 50.5, anchorY: 34, labelX: 92, labelY: 16, side: "right" },
  { index: 1, code: "G2", anchorX: 57, anchorY: 32, labelX: 92, labelY: 34, side: "right" },
  { index: 5, code: "G6", anchorX: 50.5, anchorY: 47, labelX: 92, labelY: 54, side: "right" },
];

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
      if (!event.currentTarget.matches(":focus-visible")) {
        event.currentTarget.blur();
      }
    },
    [hide]
  );

  useEffect(() => clearTimer, [clearTimer]);

  return { visibleId, show, hide, handleFocus, handleClick };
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
            { id: "lighting", label: "LIGHTSYNC", icon: <Sun className="w-5 h-5" /> },
            { id: "assignments", label: "Assignments", icon: <PlusSquare className="w-5 h-5" /> },
            { id: "sensitivity", label: "Sensitivity (DPI)", icon: <Crosshair className="w-5 h-5" /> },
          ]
        : [
            { id: "lighting", label: "LIGHTSYNC", icon: <Sun className="w-5 h-5" /> },
            { id: "audio", label: "Acoustics & Mic", icon: <Volume2 className="w-5 h-5" /> },
            { id: "power", label: "Power & Battery", icon: <BatteryCharging className="w-5 h-5" /> },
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
    <div className="flex-1 flex min-h-0 overflow-hidden bg-[#0E0F12] animate-ghub-view">
      <aside className="w-[68px] shrink-0 bg-[#101216] border-r border-[#22262E] flex flex-col items-center py-5 gap-3 z-30">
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
                className={`w-12 h-12 rounded-sm flex items-center justify-center transition-colors duration-150 cursor-pointer ${
                  active
                    ? "text-[#0B0C0E]"
                    : "text-[#8E96A4] hover:text-white hover:bg-[#191D25]"
                }`}
              >
                {item.icon}
              </button>
              {showTooltip && (
                <span
                  role="tooltip"
                  className="pointer-events-none select-none absolute left-14 top-1/2 -translate-y-1/2 px-3 py-1.5 rounded-sm bg-[#1A1E26] border border-[#2C323E] text-xs font-semibold text-white whitespace-nowrap z-50 shadow-lg"
                >
                  {item.label}
                </span>
              )}
            </div>
          );
        })}
      </aside>

      <section
        key={tab}
        className="w-[440px] xl:w-[464px] shrink-0 bg-[#14161B] border-r border-[#22262E] overflow-y-auto p-7 animate-ghub-view"
      >
        <Suspense
          fallback={
            <div className="py-10 text-center text-xs text-[#8E96A4]">
              Loading…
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

      <main
        className="flex-1 bg-[#0E0F12] relative flex flex-col items-center justify-center p-10 overflow-hidden"
        style={{
          backgroundImage: `radial-gradient(circle at center, ${glowColor}14 0%, transparent 56%)`,
        }}
      >
        {isMouse && tab === "assignments" ? (
          <div className="relative w-full max-w-[660px] h-[500px] flex items-center justify-center">
            <img
              src={deviceImageUrl(device.image_key)}
              alt={device.name}
              loading="lazy"
              decoding="async"
              draggable={false}
              className="h-[430px] w-auto object-contain select-none"
            />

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
                      stroke={isSelected ? "#00B8FC" : "#4A5160"}
                      strokeWidth={isSelected ? "0.45" : "0.28"}
                    />
                  </g>
                );
              })}
            </svg>

            {G403_CALLOUTS.map((c) => {
              const isSelected = selectedButton === c.index;
              const mapped =
                g403ButtonMap.get(c.index) ??
                (c.index === 5 ? "dpi_cycle_up" : `button ${c.index + 1}`);
              return (
                <div key={c.code}>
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
                  <button
                    type="button"
                    onClick={() => setSelectedButton(c.index)}
                    style={{
                      left: c.side === "left" ? "2%" : undefined,
                      right: c.side === "right" ? "2%" : undefined,
                      top: `${c.labelY}%`,
                    }}
                    className={`absolute -translate-y-1/2 px-3.5 py-2 rounded-sm border text-xs transition-colors cursor-pointer whitespace-nowrap flex items-center gap-2 ${
                      isSelected
                        ? "bg-[#00B8FC]/15 border-[#00B8FC] text-white"
                        : "bg-[#14161B]/95 border-[#282D37] text-[#D5DAE2] hover:border-[#3E4554] hover:text-white"
                    }`}
                  >
                    <span className="text-[11px] font-bold text-[#00B8FC]">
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
          <div className="flex flex-col items-center gap-8 z-10">
            <img
              src={deviceImageUrl(device.image_key)}
              alt={device.name}
              loading="lazy"
              decoding="async"
              draggable={false}
              className="w-[410px] h-[410px] object-contain select-none"
            />
            <div className="flex items-center gap-6 text-[13px] text-[#B8C0CC] border-t border-[#22262E] pt-4 px-4">
              {isMouse ? (
                <>
                  <span className="font-semibold text-white tabular-nums">
                    {status.g403.active_dpi ?? "--"} DPI
                  </span>
                  <span className="w-px h-4 bg-[#282D37]" />
                  <span className="font-medium tabular-nums">
                    {status.g403.polling_rate_hz ?? "--"} Hz
                  </span>
                  <span className="w-px h-4 bg-[#282D37]" />
                  <span className="text-[#8E96A4] capitalize">
                    {status.g403.rgb.effect === "cycle"
                      ? "Color Cycle"
                      : status.g403.rgb.effect.replace("_", " ")}
                  </span>
                </>
              ) : (
                <>
                  <span className="font-semibold text-white tabular-nums">
                    {status.g733.battery.percentage !== null &&
                    (status.g733.connected ||
                      status.g733.usb_charging_connected ||
                      status.g733.battery.charging === "charging" ||
                      status.g733.battery.charging === "full")
                      ? `${status.g733.battery.percentage}%`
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
                    <>
                      <span className="w-px h-4 bg-[#282D37]" />
                      <span className="text-[#8E96A4]">
                        {formatBatteryStatus(status.g733.battery)}
                      </span>
                    </>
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
