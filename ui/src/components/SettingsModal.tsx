import { useEffect, useState } from "react";
import { Download, RotateCcw, Upload, X } from "lucide-react";
import { getStartupStatus, setStartupEnabled } from "../ipc";
import type { NotificationSettings, UiDensity, UiPreferences } from "../types";

interface SettingsModalProps {
  open: boolean;
  activeProfile: string;
  notifications: NotificationSettings;
  uiPrefs: UiPreferences;
  onClose: () => void;
  onChangeUiPrefs: (next: UiPreferences) => void;
  onSaveNotifications: (settings: NotificationSettings) => void;
  onExportProfile: () => void;
  onImportProfile: (path: string) => void;
  onResetDefaults: () => void;
  onNotifyToast: (msg: string) => void;
}

const MILESTONES = [75, 50, 25, 10, 5];

const ACCENTS = [
  { name: "G HUB Cyan", hex: "#00B8FC" },
  { name: "Lightspeed Violet", hex: "#A855F7" },
  { name: "Emerald", hex: "#00E676" },
  { name: "Crimson", hex: "#FF2A54" },
];

export function SettingsModal({
  open,
  activeProfile,
  notifications,
  uiPrefs,
  onClose,
  onChangeUiPrefs,
  onSaveNotifications,
  onExportProfile,
  onImportProfile,
  onResetDefaults,
  onNotifyToast,
}: SettingsModalProps) {
  const [draft, setDraft] = useState<NotificationSettings>(notifications);
  const [importPath, setImportPath] = useState("");
  const [confirmReset, setConfirmReset] = useState(false);
  const [startupOn, setStartupOn] = useState(false);
  const [startupBusy, setStartupBusy] = useState(false);

  useEffect(() => {
    setDraft(notifications);
    setConfirmReset(false);
    if (open) {
      void getStartupStatus().then(setStartupOn);
    }
  }, [notifications, open]);

  if (!open) return null;

  const toggleMilestone = (m: number) => {
    const exists = draft.thresholds.includes(m);
    const next = exists
      ? draft.thresholds.filter((x) => x !== m)
      : [...draft.thresholds, m].sort((a, b) => b - a);
    setDraft({ ...draft, thresholds: next });
  };

  const handleToggleStartup = async () => {
    setStartupBusy(true);
    try {
      const next = await setStartupEnabled(!startupOn);
      setStartupOn(next);
      onNotifyToast(
        next ? "Enabled login startup service" : "Disabled login startup service"
      );
    } catch (err) {
      onNotifyToast(`Startup error: ${String(err)}`);
    } finally {
      setStartupBusy(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/80 flex items-center justify-center p-6"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Settings & Profiles"
        className="w-full max-w-lg rounded-xl bg-[#141418] border border-[#26262E] shadow-2xl overflow-hidden"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-5 py-4 border-b border-[#22222B] flex items-center justify-between">
          <h2 className="text-base font-semibold text-white">
            Settings & Profiles
          </h2>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close Settings"
            className="w-8 h-8 rounded-md hover:bg-[#1E1E26] flex items-center justify-center text-[#9A9AA6] hover:text-white cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-5 space-y-6 max-h-[76vh] overflow-y-auto">
          {/* Startup Behavior */}
          <div className="space-y-3">
            <div className="text-xs font-semibold uppercase tracking-wider text-[#9A9AA6]">
              Startup Behavior
            </div>
            <div className="flex items-center justify-between gap-4">
              <div>
                <div className="text-xs font-semibold text-white">
                  Start Background Service & Tray at Login
                </div>
                <div className="text-[11px] text-[#8A8A96]">
                  Enables systemd user daemon (`logitech-hub-linux.service`) and
                  system tray autostart.
                </div>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={startupOn}
                aria-label="Start Background Service & Tray at Login"
                disabled={startupBusy}
                onClick={() => void handleToggleStartup()}
                style={
                  startupOn
                    ? { backgroundColor: "var(--ghub-accent)" }
                    : undefined
                }
                className={`w-11 h-6 rounded-full transition-colors p-0.5 cursor-pointer shrink-0 ${
                  startupOn ? "" : "bg-[#2A2A34]"
                }`}
              >
                <span
                  className={`block w-5 h-5 rounded-full bg-white transition-transform ${
                    startupOn ? "translate-x-5" : "translate-x-0"
                  }`}
                />
              </button>
            </div>
          </div>

          {/* Interface Accent & Density */}
          <div className="pt-4 border-t border-[#22222B] space-y-3.5">
            <div className="text-xs font-semibold uppercase tracking-wider text-[#9A9AA6]">
              Appearance & Accessibility
            </div>
            <div className="flex items-center justify-between gap-4">
              <div>
                <div className="text-xs font-semibold text-white">
                  Accent Color
                </div>
                <div className="text-[11px] text-[#8A8A96]">
                  Highlight color for active tabs, sliders, and keyboard focus.
                </div>
              </div>
              <div className="flex items-center gap-2">
                {ACCENTS.map((a) => {
                  const active =
                    uiPrefs.accent.toUpperCase() === a.hex.toUpperCase();
                  return (
                    <button
                      key={a.hex}
                      type="button"
                      title={a.name}
                      aria-label={`Accent ${a.name}`}
                      onClick={() =>
                        onChangeUiPrefs({ ...uiPrefs, accent: a.hex })
                      }
                      className={`w-6 h-6 rounded-full border cursor-pointer transition-transform hover:scale-110 ${
                        active
                          ? "border-white ring-2 ring-white/40"
                          : "border-white/20"
                      }`}
                      style={{ backgroundColor: a.hex }}
                    />
                  );
                })}
              </div>
            </div>

            <div className="flex items-center justify-between gap-4">
              <div>
                <div className="text-xs font-semibold text-white">
                  Home Grid Density
                </div>
                <div className="text-[11px] text-[#8A8A96]">
                  Choose card sizing for smaller or larger screens.
                </div>
              </div>
              <div className="flex items-center gap-1.5">
                {(["comfortable", "compact"] as UiDensity[]).map((mode) => {
                  const active = uiPrefs.density === mode;
                  return (
                    <button
                      key={mode}
                      type="button"
                      onClick={() =>
                        onChangeUiPrefs({ ...uiPrefs, density: mode })
                      }
                      style={
                        active
                          ? {
                              backgroundColor: "var(--ghub-accent)",
                              borderColor: "var(--ghub-accent)",
                            }
                          : undefined
                      }
                      className={`h-7 px-3 rounded-md text-[11px] font-semibold capitalize border transition-colors cursor-pointer ${
                        active
                          ? "text-[#08080A]"
                          : "bg-[#1A1A21] border-[#26262E] text-[#9A9AA6] hover:text-white"
                      }`}
                    >
                      {mode}
                    </button>
                  );
                })}
              </div>
            </div>
          </div>

          {/* Desktop Battery Notifications */}
          <div className="pt-4 border-t border-[#22222B] space-y-3">
            <div className="text-xs font-semibold uppercase tracking-wider text-[#9A9AA6]">
              Desktop Battery Notifications
            </div>

            <label className="flex items-center gap-2.5 text-xs text-[#D1D1DA] cursor-pointer">
              <input
                type="checkbox"
                checked={draft.enabled}
                onChange={(e) =>
                  setDraft({ ...draft, enabled: e.target.checked })
                }
                className="accent-[#00B8FC] w-4 h-4"
              />
              <span>Enable Desktop Battery Notifications</span>
            </label>

            <label className="flex items-center gap-2.5 text-xs text-[#D1D1DA] cursor-pointer">
              <input
                type="checkbox"
                checked={draft.notify_full}
                onChange={(e) =>
                  setDraft({ ...draft, notify_full: e.target.checked })
                }
                className="accent-[#00B8FC] w-4 h-4"
              />
              <span>Notify when Battery Reaches 100%</span>
            </label>

            <label className="flex items-center gap-2.5 text-xs text-[#D1D1DA] cursor-pointer">
              <input
                type="checkbox"
                checked={draft.notify_power_events}
                onChange={(e) =>
                  setDraft({ ...draft, notify_power_events: e.target.checked })
                }
                className="accent-[#00B8FC] w-4 h-4"
              />
              <span>Notify on Charger Plug / Unplug</span>
            </label>

            <div className="space-y-1.5 pt-1">
              <div className="text-[11px] text-[#8A8A96]">
                Discharge Alert Milestones (fires once per downward crossing)
              </div>
              <div className="flex items-center gap-1.5">
                {MILESTONES.map((m) => {
                  const active = draft.thresholds.includes(m);
                  return (
                    <button
                      key={m}
                      type="button"
                      onClick={() => toggleMilestone(m)}
                      className={`px-3 py-1.5 rounded-md text-xs font-semibold border transition-colors cursor-pointer ${
                        active
                          ? "bg-[#00B8FC]/15 border-[#00B8FC] text-[#00B8FC]"
                          : "bg-[#1A1A21] border-[#26262E] text-[#8A8A96] hover:text-white"
                      }`}
                    >
                      {m}%
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="pt-2 flex justify-end">
              <button
                type="button"
                onClick={() => onSaveNotifications(draft)}
                style={{ backgroundColor: "var(--ghub-accent)" }}
                className="h-9 px-4 rounded-md text-[#08080A] text-xs font-bold uppercase tracking-wide cursor-pointer hover:opacity-90"
              >
                Save Notification Settings
              </button>
            </div>
          </div>

          {/* Profile Export / Import */}
          <div className="pt-4 border-t border-[#22222B] space-y-3">
            <div className="flex items-center justify-between">
              <div className="text-xs font-semibold uppercase tracking-wider text-[#9A9AA6]">
                Profile Portability ({activeProfile})
              </div>
              <button
                type="button"
                onClick={onExportProfile}
                style={{ backgroundColor: "var(--ghub-accent)" }}
                className="h-8 px-3 rounded-md text-[#08080A] text-xs font-bold flex items-center gap-1.5 cursor-pointer whitespace-nowrap hover:opacity-90"
              >
                <Download className="w-3.5 h-3.5" />
                <span>Export TOML</span>
              </button>
            </div>
            <div className="flex items-center gap-2">
              <input
                type="text"
                value={importPath}
                onChange={(e) => setImportPath(e.target.value)}
                placeholder="/path/to/profile.toml"
                className="flex-1 h-8 px-2.5 rounded-md bg-[#1A1A21] border border-[#2C2C36] text-xs text-white placeholder-[#6E6E7A] outline-none focus:border-[#00B8FC]"
              />
              <button
                type="button"
                onClick={() => {
                  if (importPath.trim()) {
                    onImportProfile(importPath.trim());
                    setImportPath("");
                  }
                }}
                className="h-8 px-3 rounded-md bg-[#1C1C24] hover:bg-[#262630] border border-[#2E2E3A] text-xs font-medium text-white flex items-center gap-1.5 cursor-pointer whitespace-nowrap"
              >
                <Upload className="w-3.5 h-3.5 text-[#00B8FC]" />
                <span>Import</span>
              </button>
            </div>
          </div>

          {/* Factory Reset Safety Net */}
          <div className="pt-4 border-t border-[#22222B] space-y-3">
            <div className="text-xs font-semibold uppercase tracking-wider text-[#FF4D6D]">
              Factory Reset
            </div>
            {!confirmReset ? (
              <div className="flex items-center justify-between gap-4">
                <div className="text-[11px] text-[#8A8A96]">
                  Restore default profiles, DPI stages, RGB lighting, sidetone,
                  auto-off, button mappings, appearance, and notifications.
                </div>
                <button
                  type="button"
                  onClick={() => setConfirmReset(true)}
                  className="h-9 px-3.5 rounded-md bg-[#FF4D6D]/15 hover:bg-[#FF4D6D]/25 border border-[#FF4D6D]/40 text-[#FF4D6D] text-xs font-semibold flex items-center gap-1.5 cursor-pointer whitespace-nowrap shrink-0"
                >
                  <RotateCcw className="w-3.5 h-3.5" />
                  <span>Reset to Defaults</span>
                </button>
              </div>
            ) : (
              <div className="p-3 rounded-lg bg-[#FF4D6D]/10 border border-[#FF4D6D]/40 space-y-2.5">
                <div className="text-xs text-white font-medium">
                  Reset all settings and connected devices to factory defaults?
                </div>
                <div className="flex items-center justify-end gap-2">
                  <button
                    type="button"
                    onClick={() => setConfirmReset(false)}
                    className="h-8 px-3 rounded-md bg-[#1C1C24] hover:bg-[#262630] border border-[#2E2E3A] text-xs text-[#D1D1DA] cursor-pointer"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setConfirmReset(false);
                      onResetDefaults();
                    }}
                    className="h-8 px-3.5 rounded-md bg-[#FF4D6D] hover:bg-[#FF637F] text-white text-xs font-bold cursor-pointer"
                  >
                    Confirm Reset
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
