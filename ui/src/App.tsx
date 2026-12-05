import { useCallback, useEffect, useMemo, useState } from "react";
import { DeviceDetail } from "./components/DeviceDetail";
import { HomeGrid } from "./components/HomeGrid";
import { SettingsModal } from "./components/SettingsModal";
import { StatusBar } from "./components/StatusBar";
import { TopBar } from "./components/TopBar";
import {
  dispatchIpc,
  exportProfileToFile,
  getSnapshot,
  importProfileFromFile,
  subscribePushEvents,
} from "./ipc";
import {
  DEFAULT_DEVICE_STATUS,
  type DetectedDevice,
  type DeviceStatus,
  type IpcCommand,
  type NotificationSettings,
  type RgbConfig,
} from "./types";

export default function App() {
  const [daemonOnline, setDaemonOnline] = useState(false);
  const [status, setStatus] = useState<DeviceStatus>(DEFAULT_DEVICE_STATUS);
  const [profiles, setProfiles] = useState<string[]>([
    "default",
    "gaming",
    "work",
  ]);
  const [selectedDeviceId, setSelectedDeviceId] = useState<string | null>(null);
  const [showOffline, setShowOffline] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [toast, setToast] = useState<string | null>(
    "Connecting to logihub daemon..."
  );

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
          return null;
        });
      } else if (snap.error) {
        setToast(snap.error);
      }
    } catch (err) {
      setDaemonOnline(false);
      setToast(String(err));
    }
  }, []);

  useEffect(() => {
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
        await refreshSnapshot();
      } catch (err) {
        const msg = String(err);
        if (msg.includes("0x05") || msg.includes("device_offline")) {
          setToast("Device offline — command skipped");
        } else {
          setToast(`Error: ${msg}`);
        }
      }
    },
    [refreshSnapshot]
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

  const handleQuickToggleLed = (dev: DetectedDevice) => {
    if (dev.id !== "g733" && dev.id !== "g403") return;
    const current = dev.id === "g733" ? status.g733.rgb : status.g403.rgb;
    const isOn = current.enabled && current.effect !== "off";
    const next: RgbConfig = isOn
      ? { ...current, enabled: false, effect: "off", battery_reactive: false }
      : {
          ...current,
          enabled: true,
          effect: "fixed",
          battery_reactive: false,
        };
    void send(
      { type: "set_rgb", device: dev.id, config: next },
      `${dev.name} LEDs ${isOn ? "off" : "on"}`
    );
  };

  return (
    <div className="h-screen w-screen flex flex-col bg-[#08080A] text-white overflow-hidden">
      <TopBar
        selectedDeviceName={
          selectedDevice
            ? selectedDevice.name.replace(/^Logitech\s+/i, "")
            : null
        }
        activeProfile={status.active_profile}
        activeAutoApp={status.active_auto_app}
        profiles={profiles}
        showOffline={showOffline}
        onBack={() => setSelectedDeviceId(null)}
        onLoadProfile={(name) =>
          void send({ type: "load_profile", name }, `Loaded profile: ${name}`)
        }
        onToggleShowOffline={() => setShowOffline((v) => !v)}
        onOpenSettings={() => setSettingsOpen(true)}
      />

      {selectedDevice ? (
        <DeviceDetail
          device={selectedDevice}
          status={status}
          onSetRgb={(device, config) =>
            void send(
              { type: "set_rgb", device, config },
              `Updated ${device.toUpperCase()} lighting`
            )
          }
          onSelectDpi={(dpi) =>
            void send({ type: "set_g403_dpi", dpi }, `DPI set to ${dpi}`)
          }
          onApplyDpiStages={(stages) =>
            void send(
              { type: "set_g403_dpi_stages", stages },
              `Updated DPI stages (${stages.join(", ")})`
            )
          }
          onSetPollingRate={(rate_hz) =>
            void send(
              { type: "set_g403_polling_rate", rate_hz },
              `Polling rate: ${rate_hz} Hz`
            )
          }
          onSetOnboardProfile={(index) =>
            void send(
              { type: "set_g403_profile", index },
              `Onboard Slot ${index + 1} active`
            )
          }
          onAssignButton={(index, action) =>
            void send(
              { type: "set_g403_button", index, action },
              `Assigned G${index + 1} -> ${action}`
            )
          }
          onSetOutputVolume={(volume) =>
            void send({ type: "set_output_volume", volume })
          }
          onToggleOutputMute={(muted) =>
            void send({ type: "set_output_mute", muted })
          }
          onSetInputVolume={(volume) =>
            void send({ type: "set_input_volume", volume })
          }
          onToggleInputMute={(muted) =>
            void send({ type: "set_input_mute", muted })
          }
          onSetDefaultOutput={(id) =>
            void send({ type: "set_default_output", id }, "Switched audio output")
          }
          onSetDefaultInput={(id) =>
            void send({ type: "set_default_input", id }, "Switched microphone")
          }
          onSetSidetone={(level) =>
            void send(
              { type: "set_g733_sidetone", level },
              `Sidetone set to ${level}%`
            )
          }
          onSetTimeout={(minutes) =>
            void send(
              { type: "set_g733_inactive_timeout", minutes },
              minutes === 0
                ? "Auto-off timer disabled"
                : `Auto-off set to ${minutes} min`
            )
          }
        />
      ) : (
        <HomeGrid
          status={status}
          showOffline={showOffline}
          onSelectDevice={(dev) => setSelectedDeviceId(dev.id)}
          onQuickToggleLed={handleQuickToggleLed}
          onToggleShowOffline={() => setShowOffline((v) => !v)}
        />
      )}

      <StatusBar
        daemonOnline={daemonOnline}
        activeProfile={status.active_profile}
        toast={toast}
      />

      <SettingsModal
        open={settingsOpen}
        activeProfile={status.active_profile}
        notifications={status.notifications}
        showOffline={showOffline}
        onClose={() => setSettingsOpen(false)}
        onToggleShowOffline={() => setShowOffline((v) => !v)}
        onSaveNotifications={(settings: NotificationSettings) => {
          void send(
            { type: "update_notification_settings", settings },
            "Saved notification settings"
          );
          setSettingsOpen(false);
        }}
        onExportProfile={() => {
          void exportProfileToFile(status.active_profile)
            .then((msg) => setToast(msg))
            .catch((e) => setToast(`Export error: ${String(e)}`));
        }}
        onImportProfile={(path) => {
          void importProfileFromFile(path)
            .then((msg) => {
              setToast(msg);
              return refreshSnapshot();
            })
            .catch((e) => setToast(`Import error: ${String(e)}`));
        }}
        onResetDefaults={() => {
          void send(
            { type: "reset_defaults" },
            "Reset all settings & connected hardware to factory defaults"
          );
          setSettingsOpen(false);
        }}
      />
    </div>
  );
}
