import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from "react";
import { WifiOff } from "lucide-react";
import { HomeGrid } from "./components/HomeGrid";
import { SplashScreen } from "./components/SplashScreen";
import { TopBar } from "./components/TopBar";

const DeviceDetail = lazy(() =>
  import("./components/DeviceDetail").then((m) => ({ default: m.DeviceDetail }))
);
const SettingsPanel = lazy(() =>
  import("./components/SettingsPanel").then((m) => ({ default: m.SettingsPanel }))
);

function PanelLoadingFallback() {
  return (
    <div className="flex-1 flex items-center justify-center bg-[#0B0C0E] text-xs text-[#949BA6]">
      Loading…
    </div>
  );
}
import {
  dispatchIpc,
  exportConfigToml,
  exportProfileToFile,
  getAppInfo,
  getSnapshot,
  importConfigFromFile,
  importConfigToml,
  importProfileFromFile,
  setSyncLightsyncDevices,
  subscribePushEvents,
  updateAutoProfileSettings,
} from "./ipc";
import {
  DEFAULT_DEVICE_STATUS,
  DEFAULT_UI_PREFERENCES,
  type AppInfoDto,
  type AutoProfileSettings,
  type DetectedDevice,
  type DeviceStatus,
  type IpcCommand,
  type NotificationSettings,
  type RgbConfig,
  type UiPreferences,
} from "./types";

const UI_PREFS_STORAGE_KEY = "logihub.uiPrefs.v1";

function loadUiPrefs(): UiPreferences {
  try {
    const raw = window.localStorage.getItem(UI_PREFS_STORAGE_KEY);
    if (!raw) return DEFAULT_UI_PREFERENCES;
    const parsed = JSON.parse(raw) as Partial<UiPreferences>;
    return {
      accent:
        typeof parsed.accent === "string" && /^#[0-9A-Fa-f]{6}$/.test(parsed.accent)
          ? parsed.accent
          : DEFAULT_UI_PREFERENCES.accent,
      density: parsed.density === "compact" ? "compact" : "comfortable",
    };
  } catch {
    return DEFAULT_UI_PREFERENCES;
  }
}

export default function App() {
  const [daemonOnline, setDaemonOnline] = useState(false);
  const [status, setStatus] = useState<DeviceStatus>(DEFAULT_DEVICE_STATUS);
  const [profiles, setProfiles] = useState<string[]>([
    "default",
    "gaming",
    "work",
  ]);
  const [selectedDeviceId, setSelectedDeviceId] = useState<string | null>(null);
  const [uiPrefs, setUiPrefs] = useState<UiPreferences>(loadUiPrefs);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [appInfo, setAppInfo] = useState<AppInfoDto | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [initialLoaded, setInitialLoaded] = useState(false);
  const [splashFading, setSplashFading] = useState(false);
  const [splashVisible, setSplashVisible] = useState(true);

  // Sync theme accent CSS custom property & persist UI preferences.
  useEffect(() => {
    document.documentElement.style.setProperty("--ghub-accent", uiPrefs.accent);
    try {
      window.localStorage.setItem(UI_PREFS_STORAGE_KEY, JSON.stringify(uiPrefs));
    } catch {
      // ignore storage errors
    }
  }, [uiPrefs]);

  const refreshSnapshot = useCallback(async () => {
    try {
      const snap = await getSnapshot();
      setDaemonOnline(snap.daemon_online);
      if (snap.daemon_online) {
        setStatus(snap.status);
        if (snap.profiles.length > 0) {
          setProfiles(snap.profiles);
        }
        setToast((prev) => {
          if (
            !snap.status.g733.connected &&
            prev &&
            (prev.includes("0x05") || prev.includes("G733"))
          ) {
            return null;
          }
          return prev;
        });
      }
    } catch {
      setDaemonOnline(false);
    } finally {
      setInitialLoaded(true);
    }
  }, []);

  // Snappy G HUB splash screen (~550ms min, capped at 850ms max, then smooth fade out).
  useEffect(() => {
    let fadeTimer: number | undefined;
    let hideTimer: number | undefined;
    const minDelay = window.setTimeout(() => {
      if (initialLoaded) {
        setSplashFading(true);
        hideTimer = window.setTimeout(() => setSplashVisible(false), 280);
      }
    }, 550);
    const maxCap = window.setTimeout(() => {
      setSplashFading(true);
      fadeTimer = window.setTimeout(() => setSplashVisible(false), 280);
    }, 850);
    return () => {
      window.clearTimeout(minDelay);
      window.clearTimeout(maxCap);
      if (fadeTimer) window.clearTimeout(fadeTimer);
      if (hideTimer) window.clearTimeout(hideTimer);
    };
  }, [initialLoaded]);

  // Auto-dismiss transient action feedback pills so the workspace stays clean.
  useEffect(() => {
    if (!toast) return;
    const id = window.setTimeout(() => setToast(null), 2400);
    return () => window.clearTimeout(id);
  }, [toast]);

  useEffect(() => {
    void getAppInfo().then(setAppInfo);
    void refreshSnapshot();
    let cleanup: (() => void) | undefined;
    void subscribePushEvents(
      (nextStatus) => {
        setDaemonOnline(true);
        setStatus(nextStatus);
        if (!nextStatus.g733.connected) {
          setToast((prev) =>
            prev &&
            (prev.includes("0x05") ||
              prev.includes("G733") ||
              prev.includes("device_offline"))
              ? null
              : prev
          );
        }
      },
      (online) => {
        setDaemonOnline(online);
        if (online) {
          void refreshSnapshot();
        }
      }
    ).then((unlisten) => {
      cleanup = unlisten;
    });

    return () => {
      cleanup?.();
    };
  }, [refreshSnapshot]);

  // Only poll to reconnect when daemon is offline; online updates arrive via IPC push events.
  useEffect(() => {
    if (daemonOnline) return;
    const interval = window.setInterval(() => {
      void refreshSnapshot();
    }, 5000);
    return () => window.clearInterval(interval);
  }, [daemonOnline, refreshSnapshot]);

  const send = useCallback(
    async (cmd: IpcCommand, successMsg?: string) => {
      try {
        await dispatchIpc(cmd);
        if (successMsg) setToast(successMsg);
        if (cmd.type === "reset_defaults" || !daemonOnline) {
          await refreshSnapshot();
        }
      } catch (err) {
        const msg = String(err);
        if (msg.includes("0x05") || msg.includes("device_offline")) {
          setToast("Device offline — command skipped");
        } else {
          setToast(`Error: ${msg}`);
        }
      }
    },
    [daemonOnline, refreshSnapshot]
  );

  const selectedDevice: DetectedDevice | null = useMemo(() => {
    if (!selectedDeviceId) return null;
    const found = status.devices.find((d) => d.id === selectedDeviceId);
    if (found) return found;
    if (selectedDeviceId === "g403") {
      return {
        id: "g403",
        name: "G403 HERO",
        vid: "046d",
        pid: "c08f",
        category: "mouse",
        connection: "usb",
        image_key: "g403",
        online: status.g403.connected,
        capabilities: ["dpi", "rgb", "buttons"],
      };
    }
    if (selectedDeviceId === "g733") {
      return {
        id: "g733",
        name: "G733 LIGHTSPEED",
        vid: "046d",
        pid: "0ab5",
        category: "headset",
        connection: "lightspeed",
        image_key: "g733",
        online: status.g733.connected,
        capabilities: ["battery", "rgb", "sidetone", "audio"],
      };
    }
    return null;
  }, [selectedDeviceId, status]);

  // Smoothly return to Home if the currently viewed device powers off / goes inactive.
  useEffect(() => {
    if (selectedDevice && !selectedDevice.online) {
      setSelectedDeviceId(null);
      setToast(
        `${selectedDevice.name.replace(/^Logitech\s+/i, "")} powered off — returned to Home`
      );
    }
  }, [selectedDevice]);

  const handleQuickToggleLed = useCallback(
    (dev: DetectedDevice) => {
      if (dev.id !== "g733" && dev.id !== "g403") return;
      const current = dev.id === "g733" ? status.g733.rgb : status.g403.rgb;
      const isOn =
        current.enabled &&
        current.effect !== "off" &&
        (current.brightness ?? 100) > 0;
      const next: RgbConfig = isOn
        ? { ...current, enabled: false, effect: "off", battery_reactive: false }
        : {
            ...current,
            enabled: true,
            effect: current.effect === "off" ? "fixed" : current.effect,
            brightness:
              current.brightness && current.brightness > 0
                ? current.brightness
                : 100,
            battery_reactive: false,
          };
      void send(
        { type: "set_rgb", device: dev.id, config: next },
        `${dev.name} LEDs ${isOn ? "off" : "on"}`
      );
    },
    [send, status.g403.rgb, status.g733.rgb]
  );

  const selectedDeviceName = useMemo(
    () =>
      selectedDevice
        ? selectedDevice.name.replace(/^Logitech\s+/i, "")
        : null,
    [selectedDevice]
  );

  const handleBack = useCallback(() => {
    if (settingsOpen) {
      setSettingsOpen(false);
    } else {
      setSelectedDeviceId(null);
    }
  }, [settingsOpen]);

  const handleLoadProfile = useCallback(
    (name: string) =>
      void send({ type: "load_profile", name }, `Loaded profile: ${name}`),
    [send]
  );

  const handleToggleSettings = useCallback(
    () => setSettingsOpen((open) => !open),
    []
  );

  const handleSelectDevice = useCallback(
    (dev: DetectedDevice) => setSelectedDeviceId(dev.id),
    []
  );

  const handleBlockedInactiveClick = useCallback(
    (dev: DetectedDevice) =>
      setToast(`Turn on ${dev.name.replace(/^Logitech\s+/i, "")} to configure`),
    []
  );

  const handleSaveNotifications = useCallback(
    (settings: NotificationSettings) => {
      void send(
        { type: "update_notification_settings", settings },
        "Saved notification settings"
      );
    },
    [send]
  );

  /** Persists updated Auto-Profile Switching settings and surfaces toast feedback. */
  const handleSaveAutoProfile = useCallback(
    async (settings: AutoProfileSettings) => {
      await updateAutoProfileSettings(settings);
      setToast("Saved Auto-Profile rules");
    },
    []
  );

  const handleImportConfigToml = useCallback(
    async (tomlData: string) => {
      const msg = await importConfigToml(tomlData);
      await refreshSnapshot();
      return msg;
    },
    [refreshSnapshot]
  );

  const handleImportConfigPath = useCallback(
    async (path: string) => {
      const msg = await importConfigFromFile(path);
      await refreshSnapshot();
      return msg;
    },
    [refreshSnapshot]
  );

  const handleExportProfile = useCallback(() => {
    void exportProfileToFile(status.active_profile)
      .then((msg) => setToast(msg))
      .catch((e) => setToast(`Export error: ${String(e)}`));
  }, [status.active_profile]);

  const handleImportProfile = useCallback(
    (path: string) => {
      void importProfileFromFile(path)
        .then((msg) => {
          setToast(msg);
          return refreshSnapshot();
        })
        .catch((e) => setToast(`Import error: ${String(e)}`));
    },
    [refreshSnapshot]
  );

  const handleResetDefaults = useCallback(() => {
    setUiPrefs(DEFAULT_UI_PREFERENCES);
    void send(
      { type: "reset_defaults" },
      "Reset all settings & connected hardware to factory defaults"
    );
  }, [send]);

  const handleSetRgb = useCallback(
    (device: "g733" | "g403", config: RgbConfig) => {
      const syncAll = Boolean(status.sync_lightsync_devices);
      return void send(
        { type: "set_rgb", device: syncAll ? "all" : device, config },
        syncAll
          ? "Synced lighting across all devices"
          : `Updated ${device.toUpperCase()} lighting`
      );
    },
    [send, status.sync_lightsync_devices]
  );

  const handleToggleSyncDevices = useCallback(
    async (enabled: boolean, sourceDevice: "g733" | "g403") => {
      try {
        await setSyncLightsyncDevices(enabled, sourceDevice);
        setToast(
          enabled
            ? "Cross-device LIGHTSYNC enabled"
            : "Cross-device LIGHTSYNC disabled"
        );
      } catch (err) {
        setToast(`Error: ${String(err)}`);
      }
    },
    []
  );

  const handleSelectDpi = useCallback(
    (dpi: number) =>
      void send({ type: "set_g403_dpi", dpi }, `DPI set to ${dpi}`),
    [send]
  );

  const handleApplyDpiStages = useCallback(
    (stages: number[]) =>
      void send(
        { type: "set_g403_dpi_stages", stages },
        `Updated DPI stages (${stages.join(", ")})`
      ),
    [send]
  );

  const handleSetPollingRate = useCallback(
    (rate_hz: number) =>
      void send(
        { type: "set_g403_polling_rate", rate_hz },
        `Polling rate: ${rate_hz} Hz`
      ),
    [send]
  );

  const handleSetOnboardProfile = useCallback(
    (index: number) => {
      const available = status.g403.available_profiles;
      if (available && available.length > 0 && !available.includes(index)) {
        return;
      }
      if (status.g403.active_profile === index) {
        return;
      }
      void send(
        { type: "set_g403_profile", index },
        `Onboard Slot ${index + 1} active`
      );
    },
    [send, status.g403.active_profile, status.g403.available_profiles]
  );

  const handleAssignButton = useCallback(
    (index: number, action: string) =>
      void send(
        { type: "set_g403_button", index, action },
        `Assigned G${index + 1} -> ${action}`
      ),
    [send]
  );

  const handleSetOutputVolume = useCallback(
    (volume: number) => void send({ type: "set_output_volume", volume }),
    [send]
  );

  const handleToggleOutputMute = useCallback(
    (muted: boolean) => void send({ type: "set_output_mute", muted }),
    [send]
  );

  const handleSetInputVolume = useCallback(
    (volume: number) => void send({ type: "set_input_volume", volume }),
    [send]
  );

  const handleToggleInputMute = useCallback(
    (muted: boolean) => void send({ type: "set_input_mute", muted }),
    [send]
  );

  const handleSetDefaultOutput = useCallback(
    (id: number) =>
      void send({ type: "set_default_output", id }, "Switched audio output"),
    [send]
  );

  const handleSetDefaultInput = useCallback(
    (id: number) =>
      void send({ type: "set_default_input", id }, "Switched microphone"),
    [send]
  );

  const handleSetSidetone = useCallback(
    (level: number) =>
      void send(
        { type: "set_g733_sidetone", level },
        `Sidetone set to ${level}%`
      ),
    [send]
  );

  const handleSetTimeout = useCallback(
    (minutes: number) =>
      void send(
        { type: "set_g733_inactive_timeout", minutes },
        minutes === 0 ? "Auto-off timer disabled" : `Auto-off set to ${minutes} min`
      ),
    [send]
  );

  const handleSetEqPreset = useCallback(
    (preset: string | null) =>
      void send(
        { type: "set_eq_preset", preset },
        preset ? `EQ preset set to ${preset}` : "EQ preset cleared"
      ),
    [send]
  );

  const handleRetrySnapshot = useCallback(
    () => void refreshSnapshot(),
    [refreshSnapshot]
  );

  return (
    <div className="h-screen w-screen flex flex-col bg-[#0B0C0E] text-white overflow-hidden">
      <TopBar
        selectedDeviceName={selectedDeviceName}
        settingsOpen={settingsOpen}
        activeProfile={status.active_profile}
        activeAutoApp={status.active_auto_app}
        profiles={profiles}
        onBack={handleBack}
        onLoadProfile={handleLoadProfile}
        onToggleSettings={handleToggleSettings}
      />

      {/* Only show a subtle disconnect banner when the daemon is actually offline */}
      {initialLoaded && !daemonOnline && (
        <div className="px-5 py-2 bg-[#FF4D6D]/10 border-b border-[#FF4D6D]/30 flex items-center justify-between text-xs text-[#FF8FA3] animate-ghub-view">
          <div className="flex items-center gap-2">
            <WifiOff className="w-3.5 h-3.5 shrink-0" />
            <span>
              Background service disconnected — start{" "}
              <code className="px-1.5 py-0.5 rounded bg-black/40 text-white font-mono text-[11px]">
                logihub daemon
              </code>{" "}
              or{" "}
              <code className="px-1.5 py-0.5 rounded bg-black/40 text-white font-mono text-[11px]">
                systemctl --user start logitech-hub-linux.service
              </code>
            </span>
          </div>
          <button
            type="button"
            onClick={handleRetrySnapshot}
            className="px-2.5 py-1 rounded bg-[#FF4D6D]/20 hover:bg-[#FF4D6D]/30 text-white text-[11px] font-semibold cursor-pointer active:scale-[0.97] transition-transform"
          >
            Retry
          </button>
        </div>
      )}

      {settingsOpen ? (
        <Suspense fallback={<PanelLoadingFallback />}>
          <SettingsPanel
            daemonOnline={daemonOnline}
            activeProfile={status.active_profile}
            profiles={profiles}
            profilesCount={profiles.length}
            devicesCount={status.devices.length}
            notifications={status.notifications}
            autoProfile={status.auto_profile}
            activeAutoApp={status.active_auto_app}
            uiPrefs={uiPrefs}
            appInfo={appInfo}
            onChangeUiPrefs={setUiPrefs}
            onSaveNotifications={handleSaveNotifications}
            onSaveAutoProfile={handleSaveAutoProfile}
            onExportConfig={exportConfigToml}
            onImportConfigToml={handleImportConfigToml}
            onImportConfigPath={handleImportConfigPath}
            onExportProfile={handleExportProfile}
            onImportProfile={handleImportProfile}
            onResetDefaults={handleResetDefaults}
            onNotifyToast={setToast}
          />
        </Suspense>
      ) : selectedDevice ? (
        <Suspense fallback={<PanelLoadingFallback />}>
          <DeviceDetail
            device={selectedDevice}
            status={status}
            onSetRgb={handleSetRgb}
            onToggleSyncDevices={handleToggleSyncDevices}
            onSelectDpi={handleSelectDpi}
            onApplyDpiStages={handleApplyDpiStages}
            onSetPollingRate={handleSetPollingRate}
            onSetOnboardProfile={handleSetOnboardProfile}
            onAssignButton={handleAssignButton}
            onSetOutputVolume={handleSetOutputVolume}
            onToggleOutputMute={handleToggleOutputMute}
            onSetInputVolume={handleSetInputVolume}
            onToggleInputMute={handleToggleInputMute}
            onSetDefaultOutput={handleSetDefaultOutput}
            onSetDefaultInput={handleSetDefaultInput}
            onSetSidetone={handleSetSidetone}
            onSetTimeout={handleSetTimeout}
            onSetEqPreset={handleSetEqPreset}
          />
        </Suspense>
      ) : (
        <HomeGrid
          status={status}
          density={uiPrefs.density}
          onSelectDevice={handleSelectDevice}
          onBlockedInactiveClick={handleBlockedInactiveClick}
          onQuickToggleLed={handleQuickToggleLed}
        />
      )}

      {toast && (
        <div className="fixed bottom-5 right-6 z-40 px-4 py-2.5 rounded-md bg-[#181B20] border border-[#262A32] text-xs text-[#E6E9EF] shadow-xl animate-ghub-view pointer-events-none">
          {toast}
        </div>
      )}

      {splashVisible && (
        <SplashScreen fadingOut={splashFading} ready={initialLoaded} />
      )}
    </div>
  );
}
