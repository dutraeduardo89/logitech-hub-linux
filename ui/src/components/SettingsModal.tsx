import { useEffect, useState } from "react";
import { Download, RotateCcw, Upload, X } from "lucide-react";
import type { NotificationSettings } from "../types";

interface SettingsModalProps {
  open: boolean;
  activeProfile: string;
  notifications: NotificationSettings;
  showOffline: boolean;
  onClose: () => void;
  onToggleShowOffline: () => void;
  onSaveNotifications: (settings: NotificationSettings) => void;
  onExportProfile: () => void;
  onImportProfile: (path: string) => void;
  onResetDefaults: () => void;
}

const MILESTONES = [75, 50, 25, 10, 5];

export function SettingsModal({
  open,
  activeProfile,
  notifications,
  showOffline,
  onClose,
  onToggleShowOffline,
  onSaveNotifications,
  onExportProfile,
  onImportProfile,
  onResetDefaults,
}: SettingsModalProps) {
  const [draft, setDraft] = useState<NotificationSettings>(notifications);
  const [importPath, setImportPath] = useState("");
  const [confirmReset, setConfirmReset] = useState(false);

  useEffect(() => {
    setDraft(notifications);
    setConfirmReset(false);
  }, [notifications, open]);

  if (!open) return null;

  const toggleMilestone = (m: number) => {
    const exists = draft.thresholds.includes(m);
    const next = exists
      ? draft.thresholds.filter((x) => x !== m)
      : [...draft.thresholds, m].sort((a, b) => b - a);
    setDraft({ ...draft, thresholds: next });
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/80 flex items-center justify-center p-6"
      onClick={onClose}
    >
      <div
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
            className="w-8 h-8 rounded-md hover:bg-[#1E1E26] flex items-center justify-center text-[#9A9AA6] hover:text-white cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-5 space-y-6 max-h-[75vh] overflow-y-auto">
          {/* Display Preference */}
          <div className="flex items-center justify-between">
            <div>
              <div className="text-xs font-semibold text-white">
                Show Offline Devices on Home
              </div>
              <div className="text-[11px] text-[#8A8A96]">
                Display powered-off or unplugged Logitech devices in the grid.
              </div>
            </div>
            <button
              type="button"
              onClick={onToggleShowOffline}
              className={`w-11 h-6 rounded-full transition-colors p-0.5 cursor-pointer ${
                showOffline ? "bg-[#00B8FC]" : "bg-[#2A2A34]"
              }`}
            >
              <span
                className={`block w-5 h-5 rounded-full bg-white transition-transform ${
                  showOffline ? "translate-x-5" : "translate-x-0"
                }`}
              />
            </button>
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
                className="h-8 px-3 rounded-md bg-[#00B8FC] hover:bg-[#1AC4FF] text-[#08080A] text-xs font-bold flex items-center gap-1.5 cursor-pointer whitespace-nowrap"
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

          {/* Battery Notifications */}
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
                Discharge Alert Milestones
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
                className="h-9 px-4 rounded-md bg-[#00B8FC] hover:bg-[#1AC4FF] text-[#08080A] text-xs font-bold uppercase tracking-wide cursor-pointer"
              >
                Save Notification Settings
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
                  auto-off, button mappings, and notifications.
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
