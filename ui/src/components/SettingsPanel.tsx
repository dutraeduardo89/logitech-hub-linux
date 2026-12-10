import { memo, useCallback, useEffect, useRef, useState } from "react";
import {
  AlertCircle,
  AppWindow,
  ArrowDown,
  ArrowUp,
  Bell,
  Check,
  Copy,
  Database,
  Download,
  FileText,
  FolderOpen,
  RotateCcw,
  Save,
  Server,
  Sliders,
  Sparkles,
  Trash2,
  Upload,
  UserCog,
  X,
} from "lucide-react";
import { getStartupStatus, setStartupEnabled } from "../ipc";
import type {
  AppInfoDto,
  AutoProfileRule,
  AutoProfileSettings,
  ExportConfigResult,
  NotificationSettings,
  UiDensity,
  UiPreferences,
} from "../types";

export interface SettingsPanelProps {
  daemonOnline: boolean;
  activeProfile: string;
  profiles: string[];
  profilesCount: number;
  devicesCount: number;
  notifications: NotificationSettings;
  autoProfile: AutoProfileSettings;
  activeAutoApp: string | null;
  uiPrefs: UiPreferences;
  appInfo: AppInfoDto | null;
  onChangeUiPrefs: (next: UiPreferences) => void;
  onSaveNotifications: (settings: NotificationSettings) => void;
  onSaveAutoProfile: (settings: AutoProfileSettings) => Promise<void>;
  onExportConfig: () => Promise<ExportConfigResult>;
  onImportConfigToml: (tomlData: string) => Promise<string>;
  onImportConfigPath: (path: string) => Promise<string>;
  onExportProfile: () => void;
  onImportProfile: (path: string) => void;
  onResetDefaults: () => void;
  onNotifyToast: (msg: string) => void;
}

type ActiveSection =
  | "general"
  | "autoprofile"
  | "notifications"
  | "backup"
  | "profiles";

interface FeedbackState {
  type: "success" | "error";
  message: string;
}

const ACCENTS = [
  { name: "G HUB Cyan", hex: "#00B8FC" },
  { name: "Lightspeed Violet", hex: "#A855F7" },
  { name: "Emerald", hex: "#00E676" },
  { name: "Crimson", hex: "#FF2A54" },
];

const MILESTONES = [75, 50, 25, 10, 5];

const NAV_ITEMS: {
  id: ActiveSection;
  label: string;
  icon: React.ComponentType<{ className?: string }>;
}[] = [
  { id: "general", label: "General & Daemon", icon: Sliders },
  { id: "autoprofile", label: "Auto-Profile", icon: Sparkles },
  { id: "notifications", label: "Notifications", icon: Bell },
  { id: "backup", label: "Backup & Restore", icon: Database },
  { id: "profiles", label: "Profiles & Reset", icon: UserCog },
];

/**
 * Validates an application matcher before sending rules over IPC.
 * Rejects empty strings, control characters, >128 byte matchers, and case-insensitive duplicates.
 */
function validateAppMatcher(
  matcher: string,
  existingMatchers: string[]
): { valid: boolean; message?: string } {
  const trimmed = matcher.trim();
  if (!trimmed) {
    return { valid: false, message: "Application matcher cannot be empty." };
  }
  if (trimmed.length > 128) {
    return {
      valid: false,
      message: "Application matcher must be 128 characters or fewer.",
    };
  }
  if (
    [...trimmed].some((ch) => {
      const code = ch.charCodeAt(0);
      return code < 0x20 || code === 0x7f;
    })
  ) {
    return {
      valid: false,
      message: "Application matcher contains invalid control characters.",
    };
  }
  const lower = trimmed.toLowerCase();
  if (existingMatchers.some((m) => m.toLowerCase() === lower)) {
    return {
      valid: false,
      message: "A rule for this application matcher already exists.",
    };
  }
  return { valid: true };
}

/**
 * Settings section for configuring Auto-Profile Switching rules (`app_matcher -> profile_name`).
 */
const AutoProfileSection = memo(function AutoProfileSection({
  daemonOnline,
  autoProfile,
  activeAutoApp,
  profiles,
  onSaveAutoProfile,
}: {
  daemonOnline: boolean;
  autoProfile: AutoProfileSettings;
  activeAutoApp: string | null;
  profiles: string[];
  onSaveAutoProfile: (settings: AutoProfileSettings) => Promise<void>;
}) {
  const [rules, setRules] = useState<AutoProfileRule[]>(autoProfile.rules);
  const [enabled, setEnabled] = useState(autoProfile.enabled);
  const [newMatcher, setNewMatcher] = useState("");
  const [newProfile, setNewProfile] = useState(profiles[0] ?? "default");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setRules(autoProfile.rules);
    setEnabled(autoProfile.enabled);
    setErrorMsg(null);
  }, [autoProfile]);

  useEffect(() => {
    if (profiles.length > 0 && !profiles.includes(newProfile)) {
      setNewProfile(profiles[0]);
    }
  }, [profiles, newProfile]);

  const persist = useCallback(
    async (nextEnabled: boolean, nextRules: AutoProfileRule[]) => {
      setSaving(true);
      setErrorMsg(null);
      try {
        await onSaveAutoProfile({ enabled: nextEnabled, rules: nextRules });
        setEnabled(nextEnabled);
        setRules(nextRules);
      } catch (err) {
        setErrorMsg(err instanceof Error ? err.message : String(err));
      } finally {
        setSaving(false);
      }
    },
    [onSaveAutoProfile]
  );

  const handleMasterToggle = useCallback(() => {
    if (!daemonOnline || saving) return;
    void persist(!enabled, rules);
  }, [daemonOnline, enabled, persist, rules, saving]);

  const handleAddRule = useCallback(() => {
    if (!daemonOnline || saving) return;
    const validation = validateAppMatcher(
      newMatcher,
      rules.map((r) => r.app_matcher)
    );
    if (!validation.valid) {
      setErrorMsg(validation.message ?? "Invalid application matcher.");
      return;
    }
    const targetProfile = newProfile || profiles[0] || "default";
    const nextRules: AutoProfileRule[] = [
      ...rules,
      {
        app_matcher: newMatcher.trim(),
        profile_name: targetProfile,
        enabled: true,
      },
    ];
    setNewMatcher("");
    void persist(enabled, nextRules);
  }, [daemonOnline, enabled, newMatcher, newProfile, persist, profiles, rules, saving]);

  const handleToggleRule = useCallback(
    (index: number) => {
      if (!daemonOnline || saving) return;
      const nextRules = rules.map((r, i) =>
        i === index ? { ...r, enabled: !r.enabled } : r
      );
      void persist(enabled, nextRules);
    },
    [daemonOnline, enabled, persist, rules, saving]
  );

  const handleChangeProfile = useCallback(
    (index: number, profileName: string) => {
      if (!daemonOnline || saving) return;
      const nextRules = rules.map((r, i) =>
        i === index ? { ...r, profile_name: profileName } : r
      );
      void persist(enabled, nextRules);
    },
    [daemonOnline, enabled, persist, rules, saving]
  );

  const handleMove = useCallback(
    (index: number, delta: number) => {
      if (!daemonOnline || saving) return;
      const target = index + delta;
      if (target < 0 || target >= rules.length) return;
      const nextRules = [...rules];
      [nextRules[index], nextRules[target]] = [
        nextRules[target],
        nextRules[index],
      ];
      void persist(enabled, nextRules);
    },
    [daemonOnline, enabled, persist, rules, saving]
  );

  const handleDelete = useCallback(
    (index: number) => {
      if (!daemonOnline || saving) return;
      const nextRules = rules.filter((_, i) => i !== index);
      void persist(enabled, nextRules);
    },
    [daemonOnline, enabled, persist, rules, saving]
  );

  return (
    <SectionCard
      title="Auto-Profile Switching"
      description="Automatically switch profiles by focused Wayland/X11 window or running /proc process with anti-flicker debounce."
      icon={Sparkles}
    >
      <div className="space-y-5">
        {/* Master Switch */}
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-xs font-semibold text-white">
              Enable Auto-Profile Switching
            </div>
            <div className="text-[11px] text-[#8A8A96]">
              Applies the first matching rule top-to-bottom and restores your base
              profile when the app closes.
            </div>
          </div>
          <ToggleSwitch
            checked={enabled}
            disabled={!daemonOnline || saving}
            ariaLabel="Enable Auto-Profile Switching"
            onToggle={handleMasterToggle}
          />
        </div>

        {/* Add Rule Form */}
        <div className="flex flex-col sm:flex-row gap-2.5 p-3.5 rounded-lg bg-[#0F0F13] border border-[#1E1E26]">
          <input
            type="text"
            value={newMatcher}
            onChange={(e) => {
              setNewMatcher(e.target.value);
              setErrorMsg(null);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") handleAddRule();
            }}
            placeholder="App / process matcher (e.g. cs2, firefox, code)"
            maxLength={128}
            disabled={!daemonOnline || saving}
            aria-label="Application matcher"
            className="flex-1 h-8 px-2.5 rounded-md bg-[#141418] border border-[#2C2C36] text-xs text-white placeholder-[#6E6E7A] outline-none focus:border-[var(--ghub-accent)] disabled:opacity-40"
          />
          <select
            value={newProfile}
            onChange={(e) => setNewProfile(e.target.value)}
            disabled={!daemonOnline || saving || profiles.length === 0}
            aria-label="Target profile"
            className="h-8 px-2.5 rounded-md bg-[#141418] border border-[#2C2C36] text-xs text-white outline-none focus:border-[var(--ghub-accent)] disabled:opacity-40 capitalize"
          >
            {profiles.map((p) => (
              <option key={p} value={p} className="capitalize">
                {p}
              </option>
            ))}
          </select>
          <button
            type="button"
            onClick={handleAddRule}
            disabled={
              !daemonOnline || saving || !newMatcher.trim() || profiles.length === 0
            }
            style={{ backgroundColor: "var(--ghub-accent)" }}
            className="h-8 px-3.5 rounded-md text-[#08080A] text-xs font-bold whitespace-nowrap cursor-pointer hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
          >
            Add Rule
          </button>
        </div>

        {errorMsg && (
          <div
            role="alert"
            className="flex items-center gap-2 px-3 py-2 rounded-lg bg-[#FF4D6D]/10 border border-[#FF4D6D]/30 text-xs text-[#FF8FA3]"
          >
            <AlertCircle className="w-4 h-4 shrink-0" />
            <span className="flex-1">{errorMsg}</span>
            <button
              type="button"
              onClick={() => setErrorMsg(null)}
              aria-label="Dismiss error"
              className="text-current/70 hover:text-current cursor-pointer"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        )}

        {/* Ordered Rules List */}
        {rules.length === 0 ? (
          <div className="p-5 rounded-lg bg-[#0F0F13] border border-[#1E1E26] text-center space-y-2">
            <AppWindow className="w-8 h-8 mx-auto text-[#5A5A66]" />
            <div className="text-xs font-medium text-[#D1D1DA]">
              No application rules configured yet
            </div>
            <p className="text-[11px] text-[#8A8A96] max-w-md mx-auto leading-relaxed">
              Supports Hyprland/Sway native window focus, X11{" "}
              <code className="text-[#B6B6C4]">WM_CLASS</code>, and automatic{" "}
              <code className="text-[#B6B6C4]">/proc</code> fallback on GNOME
              Wayland.
            </p>
          </div>
        ) : (
          <ul className="space-y-2" aria-label="Auto-Profile Rules">
            {rules.map((rule, index) => {
              const isMatchedNow =
                Boolean(activeAutoApp) &&
                activeAutoApp?.toLowerCase() === rule.app_matcher.toLowerCase();
              return (
                <li
                  key={`${rule.app_matcher}-${index}`}
                  className="flex flex-wrap sm:flex-nowrap items-center gap-2.5 p-3 rounded-lg bg-[#0F0F13] border border-[#1E1E26]"
                >
                  <ToggleSwitch
                    checked={rule.enabled}
                    disabled={!daemonOnline || saving}
                    ariaLabel={`Toggle rule ${rule.app_matcher}`}
                    onToggle={() => handleToggleRule(index)}
                  />
                  <div className="flex-1 min-w-0 flex items-center gap-2">
                    <code className="px-2 py-0.5 rounded bg-[#181820] border border-[#262632] text-xs font-mono text-white truncate">
                      {rule.app_matcher}
                    </code>
                    {isMatchedNow && (
                      <span
                        style={{
                          borderColor: "var(--ghub-accent)",
                          color: "var(--ghub-accent)",
                        }}
                        className="px-2 py-0.5 rounded-full border bg-[#141418] text-[10px] font-semibold uppercase tracking-wider shrink-0"
                      >
                        Active
                      </span>
                    )}
                  </div>
                  <select
                    value={rule.profile_name}
                    onChange={(e) => handleChangeProfile(index, e.target.value)}
                    disabled={!daemonOnline || saving}
                    aria-label={`Profile for ${rule.app_matcher}`}
                    className="h-7 px-2 rounded bg-[#141418] border border-[#2C2C36] text-xs text-white outline-none focus:border-[var(--ghub-accent)] capitalize"
                  >
                    {profiles.map((p) => (
                      <option key={p} value={p} className="capitalize">
                        {p}
                      </option>
                    ))}
                  </select>
                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      type="button"
                      onClick={() => handleMove(index, -1)}
                      disabled={!daemonOnline || saving || index === 0}
                      title="Move up"
                      aria-label={`Move ${rule.app_matcher} up`}
                      className="w-7 h-7 rounded bg-[#1A1A21] hover:bg-[#24242E] border border-[#26262E] text-[#9A9AA6] hover:text-white flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
                    >
                      <ArrowUp className="w-3.5 h-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleMove(index, 1)}
                      disabled={
                        !daemonOnline || saving || index === rules.length - 1
                      }
                      title="Move down"
                      aria-label={`Move ${rule.app_matcher} down`}
                      className="w-7 h-7 rounded bg-[#1A1A21] hover:bg-[#24242E] border border-[#26262E] text-[#9A9AA6] hover:text-white flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
                    >
                      <ArrowDown className="w-3.5 h-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleDelete(index)}
                      disabled={!daemonOnline || saving}
                      title="Delete rule"
                      aria-label={`Delete rule ${rule.app_matcher}`}
                      className="w-7 h-7 rounded bg-[#FF4D6D]/10 hover:bg-[#FF4D6D]/20 border border-[#FF4D6D]/30 text-[#FF4D6D] flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </SectionCard>
  );
});

function SectionCard({
  title,
  description,
  icon: Icon,
  children,
}: {
  title: string;
  description?: string;
  icon?: React.ComponentType<{ className?: string }>;
  children: React.ReactNode;
}) {
  return (
    <section className="rounded-xl bg-[#141418] border border-[#22222B] p-5 space-y-4">
      <div className="flex items-start gap-3">
        {Icon && (
          <div className="w-8 h-8 rounded-lg bg-[#1A1A21] border border-[#26262E] flex items-center justify-center shrink-0">
            <Icon className="w-4 h-4 text-[var(--ghub-accent)]" />
          </div>
        )}
        <div className="min-w-0">
          <h3 className="text-sm font-semibold text-white tracking-tight">
            {title}
          </h3>
          {description && (
            <p className="text-xs text-[#8A8A96] mt-0.5 leading-relaxed">
              {description}
            </p>
          )}
        </div>
      </div>
      <div className="pt-1">{children}</div>
    </section>
  );
}

function ToggleSwitch({
  checked,
  disabled,
  ariaLabel,
  onToggle,
}: {
  checked: boolean;
  disabled?: boolean;
  ariaLabel: string;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      onClick={onToggle}
      style={checked ? { backgroundColor: "var(--ghub-accent)" } : undefined}
      className={`w-11 h-6 rounded-full transition-colors p-0.5 shrink-0 ${
        checked ? "" : "bg-[#2A2A34]"
      } ${disabled ? "opacity-40 cursor-not-allowed" : "cursor-pointer"}`}
    >
      <span
        className={`block w-5 h-5 rounded-full bg-white transition-transform ${
          checked ? "translate-x-5" : "translate-x-0"
        }`}
      />
    </button>
  );
}

export const SettingsPanel = memo(function SettingsPanel({
  daemonOnline,
  activeProfile,
  profiles,
  profilesCount,
  devicesCount,
  notifications,
  autoProfile,
  activeAutoApp,
  uiPrefs,
  appInfo,
  onChangeUiPrefs,
  onSaveNotifications,
  onSaveAutoProfile,
  onExportConfig,
  onImportConfigToml,
  onImportConfigPath,
  onExportProfile,
  onImportProfile,
  onResetDefaults,
  onNotifyToast,
}: SettingsPanelProps) {
  const [section, setSection] = useState<ActiveSection>("general");
  const [startupOn, setStartupOn] = useState(false);
  const [startupBusy, setStartupBusy] = useState(false);

  const [draftNotif, setDraftNotif] =
    useState<NotificationSettings>(notifications);

  const [exportResult, setExportResult] = useState<ExportConfigResult | null>(
    null
  );
  const [configBusy, setConfigBusy] = useState(false);
  const [configPathInput, setConfigPathInput] = useState("");
  const [configFeedback, setConfigFeedback] = useState<FeedbackState | null>(
    null
  );

  const [profileImportPath, setProfileImportPath] = useState("");
  const [confirmReset, setConfirmReset] = useState(false);
  const fileInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    void getStartupStatus().then(setStartupOn);
  }, []);

  useEffect(() => {
    setDraftNotif(notifications);
  }, [notifications]);

  const handleToggleStartup = useCallback(async () => {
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
  }, [startupOn, onNotifyToast]);

  const toggleMilestone = (m: number) => {
    const exists = draftNotif.thresholds.includes(m);
    const next = exists
      ? draftNotif.thresholds.filter((x) => x !== m)
      : [...draftNotif.thresholds, m].sort((a, b) => b - a);
    setDraftNotif({ ...draftNotif, thresholds: next });
  };

  const handleExportConfig = async () => {
    setConfigBusy(true);
    setConfigFeedback(null);
    try {
      const res = await onExportConfig();
      setExportResult(res);
      setConfigFeedback({
        type: "success",
        message: `Exported valid config.toml to ${res.path}`,
      });
      onNotifyToast("Exported config.toml");
    } catch (err) {
      setConfigFeedback({
        type: "error",
        message: `Export failed: ${String(err)}`,
      });
    } finally {
      setConfigBusy(false);
    }
  };

  const handleDownloadBlob = () => {
    if (!exportResult) return;
    const blob = new Blob([exportResult.toml], { type: "text/plain" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "config.toml";
    link.click();
    URL.revokeObjectURL(url);
    onNotifyToast("Downloaded config.toml");
  };

  const handleCopyToml = async () => {
    if (!exportResult) return;
    try {
      await navigator.clipboard.writeText(exportResult.toml);
      onNotifyToast("Copied config.toml to clipboard");
    } catch {
      onNotifyToast("Clipboard unavailable");
    }
  };

  const handleImportFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    setConfigBusy(true);
    setConfigFeedback(null);
    try {
      const text = await file.text();
      const msg = await onImportConfigToml(text);
      setConfigFeedback({ type: "success", message: msg });
      onNotifyToast("Imported config.toml");
    } catch (err) {
      setConfigFeedback({
        type: "error",
        message: `Import rejected: ${String(err)}`,
      });
    } finally {
      setConfigBusy(false);
    }
  };

  const handleImportPath = async () => {
    const trimmed = configPathInput.trim();
    if (!trimmed) return;
    setConfigBusy(true);
    setConfigFeedback(null);
    try {
      const msg = await onImportConfigPath(trimmed);
      setConfigFeedback({ type: "success", message: msg });
      setConfigPathInput("");
      onNotifyToast("Imported config.toml");
    } catch (err) {
      setConfigFeedback({
        type: "error",
        message: `Import rejected: ${String(err)}`,
      });
    } finally {
      setConfigBusy(false);
    }
  };

  return (
    <div className="flex-1 flex min-h-0 overflow-hidden bg-[#08080A] animate-ghub-view">
      {/* Left G HUB-style Settings Navigation Rail */}
      <aside className="w-56 shrink-0 bg-[#0F0F13] border-r border-[#1C1C22] p-3 flex flex-col justify-between">
        <nav className="space-y-1" aria-label="Settings Sections">
          <div className="px-3 py-2 text-[10px] font-semibold uppercase tracking-[0.14em] text-[#6E6E7A]">
            Settings
          </div>
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const active = section === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setSection(item.id)}
                style={
                  active
                    ? {
                        borderColor: "var(--ghub-accent)",
                        color: "#FFFFFF",
                      }
                    : undefined
                }
                className={`w-full px-3 py-2.5 rounded-lg text-xs font-medium flex items-center gap-2.5 transition-colors cursor-pointer border ${
                  active
                    ? "bg-[#1A1A22]"
                    : "bg-transparent border-transparent text-[#9A9AA6] hover:bg-[#16161D] hover:text-white"
                }`}
              >
                <Icon
                  className={`w-4 h-4 shrink-0 ${
                    active ? "text-[var(--ghub-accent)]" : "text-[#7E7E8A]"
                  }`}
                />
                <span className="truncate">{item.label}</span>
              </button>
            );
          })}
        </nav>

        {/* Daemon Runtime Summary */}
        <div className="p-3 rounded-lg bg-[#141418] border border-[#22222B] space-y-1.5">
          <div className="flex items-center justify-between">
            <span className="text-[10px] font-semibold uppercase tracking-wider text-[#7E7E8A]">
              Daemon
            </span>
            <span
              className={`inline-flex items-center gap-1.5 text-[11px] font-semibold ${
                daemonOnline ? "text-[#00E676]" : "text-[#FF4D6D]"
              }`}
            >
              <span
                className={`w-1.5 h-1.5 rounded-full ${
                  daemonOnline ? "bg-[#00E676]" : "bg-[#FF4D6D]"
                }`}
              />
              {daemonOnline ? "Connected" : "Offline"}
            </span>
          </div>
          <div className="text-[11px] text-[#9A9AA6] font-mono">
            v{appInfo?.version ?? "0.5.1"} • {activeProfile}
          </div>
        </div>
      </aside>

      {/* Main Content */}
      <main className="flex-1 overflow-y-auto p-6 lg:p-8">
        <div className="max-w-2xl space-y-5">
          {section === "general" && (
            <>
              <SectionCard
                title="Daemon & Environment"
                description="Live background service status, active profile, and local file paths."
                icon={Server}
              >
                <div className="grid grid-cols-2 sm:grid-cols-4 gap-3">
                  <div className="p-3 rounded-lg bg-[#0F0F13] border border-[#1E1E26]">
                    <div className="text-[10px] uppercase tracking-wider text-[#7E7E8A]">
                      Status
                    </div>
                    <div
                      className={`text-xs font-semibold mt-1 ${
                        daemonOnline ? "text-[#00E676]" : "text-[#FF4D6D]"
                      }`}
                    >
                      {daemonOnline ? "Online" : "Offline"}
                    </div>
                  </div>
                  <div className="p-3 rounded-lg bg-[#0F0F13] border border-[#1E1E26]">
                    <div className="text-[10px] uppercase tracking-wider text-[#7E7E8A]">
                      Version
                    </div>
                    <div className="text-xs font-semibold text-white mt-1 font-mono">
                      v{appInfo?.version ?? "0.5.1"}
                    </div>
                  </div>
                  <div className="p-3 rounded-lg bg-[#0F0F13] border border-[#1E1E26]">
                    <div className="text-[10px] uppercase tracking-wider text-[#7E7E8A]">
                      Active Profile
                    </div>
                    <div className="text-xs font-semibold text-white mt-1 capitalize truncate">
                      {activeProfile} ({profilesCount})
                    </div>
                  </div>
                  <div className="p-3 rounded-lg bg-[#0F0F13] border border-[#1E1E26]">
                    <div className="text-[10px] uppercase tracking-wider text-[#7E7E8A]">
                      Devices
                    </div>
                    <div className="text-xs font-semibold text-white mt-1">
                      {devicesCount} detected
                    </div>
                  </div>
                </div>

                <div className="mt-3 space-y-2 text-[11px]">
                  <div className="flex items-center justify-between gap-3 px-3 py-2 rounded-lg bg-[#0F0F13] border border-[#1E1E26]">
                    <span className="text-[#8A8A96] shrink-0">IPC Socket</span>
                    <code className="text-[#D1D1DA] font-mono truncate">
                      {appInfo?.socket_path ?? "N/A"}
                    </code>
                  </div>
                  <div className="flex items-center justify-between gap-3 px-3 py-2 rounded-lg bg-[#0F0F13] border border-[#1E1E26]">
                    <span className="text-[#8A8A96] shrink-0">Config File</span>
                    <code className="text-[#D1D1DA] font-mono truncate">
                      {appInfo?.config_path ?? "N/A"}
                    </code>
                  </div>
                </div>
              </SectionCard>

              <SectionCard
                title="Startup Behavior"
                description="Manage background service and system tray launch at desktop login."
              >
                <div className="flex items-center justify-between gap-4">
                  <div>
                    <div className="text-xs font-semibold text-white">
                      Start Background Service & Tray at Login
                    </div>
                    <div className="text-[11px] text-[#8A8A96]">
                      Enables systemd user daemon (logitech-hub-linux.service)
                      and tray autostart.
                    </div>
                  </div>
                  <ToggleSwitch
                    checked={startupOn}
                    disabled={startupBusy}
                    ariaLabel="Start Background Service & Tray at Login"
                    onToggle={() => void handleToggleStartup()}
                  />
                </div>
              </SectionCard>

              <SectionCard
                title="Appearance & Density"
                description="Customize highlight accent color and home card spacing."
              >
                <div className="space-y-4">
                  <div className="flex items-center justify-between gap-4">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Accent Color
                      </div>
                      <div className="text-[11px] text-[#8A8A96]">
                        Applied to active controls, tabs, and keyboard focus.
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

                  <div className="flex items-center justify-between gap-4 pt-3 border-t border-[#1E1E26]">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Home Grid Density
                      </div>
                      <div className="text-[11px] text-[#8A8A96]">
                        Adjust device card sizing on Home.
                      </div>
                    </div>
                    <div className="flex items-center gap-1.5">
                      {(["comfortable", "compact"] as UiDensity[]).map(
                        (mode) => {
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
                        }
                      )}
                    </div>
                  </div>
                </div>
              </SectionCard>
            </>
          )}

          {section === "autoprofile" && (
            <AutoProfileSection
              daemonOnline={daemonOnline}
              autoProfile={autoProfile}
              activeAutoApp={activeAutoApp}
              profiles={profiles}
              onSaveAutoProfile={onSaveAutoProfile}
            />
          )}

          {section === "notifications" && (
            <SectionCard
              title="Desktop Battery Notifications"
              description="Configure battery alerts sent by the background daemon with hysteresis."
              icon={Bell}
            >
              <div className="space-y-4">
                <div className="flex items-center justify-between gap-4">
                  <span className="text-xs font-medium text-[#D1D1DA]">
                    Enable Desktop Battery Notifications
                  </span>
                  <ToggleSwitch
                    checked={draftNotif.enabled}
                    ariaLabel="Enable Desktop Battery Notifications"
                    onToggle={() =>
                      setDraftNotif({
                        ...draftNotif,
                        enabled: !draftNotif.enabled,
                      })
                    }
                  />
                </div>

                <div className="flex items-center justify-between gap-4 pt-3 border-t border-[#1E1E26]">
                  <span className="text-xs font-medium text-[#D1D1DA]">
                    Notify when Battery Reaches 100%
                  </span>
                  <ToggleSwitch
                    checked={draftNotif.notify_full}
                    ariaLabel="Notify when Battery Reaches 100%"
                    onToggle={() =>
                      setDraftNotif({
                        ...draftNotif,
                        notify_full: !draftNotif.notify_full,
                      })
                    }
                  />
                </div>

                <div className="flex items-center justify-between gap-4 pt-3 border-t border-[#1E1E26]">
                  <span className="text-xs font-medium text-[#D1D1DA]">
                    Notify on Charger Plug / Unplug
                  </span>
                  <ToggleSwitch
                    checked={draftNotif.notify_power_events}
                    ariaLabel="Notify on Charger Plug / Unplug"
                    onToggle={() =>
                      setDraftNotif({
                        ...draftNotif,
                        notify_power_events: !draftNotif.notify_power_events,
                      })
                    }
                  />
                </div>

                <div className="space-y-2 pt-3 border-t border-[#1E1E26]">
                  <div className="text-[11px] text-[#8A8A96]">
                    Discharge Alert Milestones (fires once per downward
                    crossing)
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {MILESTONES.map((m) => {
                      const active = draftNotif.thresholds.includes(m);
                      return (
                        <button
                          key={m}
                          type="button"
                          onClick={() => toggleMilestone(m)}
                          style={
                            active
                              ? {
                                  borderColor: "var(--ghub-accent)",
                                  color: "var(--ghub-accent)",
                                }
                              : undefined
                          }
                          className={`px-3 py-1.5 rounded-md text-xs font-semibold border transition-colors cursor-pointer ${
                            active
                              ? "bg-[#00B8FC]/15"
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
                    onClick={() => onSaveNotifications(draftNotif)}
                    style={{ backgroundColor: "var(--ghub-accent)" }}
                    className="h-9 px-4 rounded-md text-[#08080A] text-xs font-bold uppercase tracking-wide flex items-center gap-1.5 cursor-pointer hover:opacity-90"
                  >
                    <Save className="w-3.5 h-3.5" />
                    <span>Save Notification Settings</span>
                  </button>
                </div>
              </div>
            </SectionCard>
          )}

          {section === "backup" && (
            <SectionCard
              title="Backup & Restore (config.toml)"
              description="Export full daemon configuration or restore a validated TOML backup atomically with 0600 permissions."
              icon={Database}
            >
              <div className="space-y-4">
                {configFeedback && (
                  <div
                    role="alert"
                    className={`flex items-start gap-2.5 p-3 rounded-lg border text-xs ${
                      configFeedback.type === "success"
                        ? "bg-[#00E676]/10 border-[#00E676]/30 text-[#00E676]"
                        : "bg-[#FF4D6D]/10 border-[#FF4D6D]/30 text-[#FF8FA3]"
                    }`}
                  >
                    {configFeedback.type === "success" ? (
                      <Check className="w-4 h-4 shrink-0 mt-0.5" />
                    ) : (
                      <AlertCircle className="w-4 h-4 shrink-0 mt-0.5" />
                    )}
                    <span className="flex-1 break-all leading-relaxed">
                      {configFeedback.message}
                    </span>
                    <button
                      type="button"
                      onClick={() => setConfigFeedback(null)}
                      className="text-current/70 hover:text-current cursor-pointer"
                      aria-label="Dismiss message"
                    >
                      <X className="w-3.5 h-3.5" />
                    </button>
                  </div>
                )}

                {/* Export Full config.toml */}
                <div className="p-3.5 rounded-lg bg-[#0F0F13] border border-[#1E1E26] space-y-3">
                  <div className="flex items-center justify-between gap-3">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Export Full Configuration
                      </div>
                      <div className="text-[11px] text-[#8A8A96]">
                        Includes all profiles, notification settings, and app
                        rules.
                      </div>
                    </div>
                    <button
                      type="button"
                      disabled={configBusy || !daemonOnline}
                      onClick={() => void handleExportConfig()}
                      style={{ backgroundColor: "var(--ghub-accent)" }}
                      className="h-8 px-3.5 rounded-md text-[#08080A] text-xs font-bold flex items-center gap-1.5 cursor-pointer whitespace-nowrap hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <Download className="w-3.5 h-3.5" />
                      <span>Export config.toml</span>
                    </button>
                  </div>

                  {exportResult && (
                    <div className="pt-2 border-t border-[#1E1E26] space-y-2">
                      <div className="flex items-center justify-between gap-2 text-[11px] text-[#9A9AA6]">
                        <span className="font-mono truncate">
                          {exportResult.path}
                        </span>
                        <div className="flex items-center gap-1.5 shrink-0">
                          <button
                            type="button"
                            onClick={() => void handleCopyToml()}
                            className="h-7 px-2.5 rounded bg-[#1A1A21] hover:bg-[#24242E] border border-[#2C2C38] text-white flex items-center gap-1 cursor-pointer"
                          >
                            <Copy className="w-3 h-3" />
                            <span>Copy</span>
                          </button>
                          <button
                            type="button"
                            onClick={handleDownloadBlob}
                            className="h-7 px-2.5 rounded bg-[#1A1A21] hover:bg-[#24242E] border border-[#2C2C38] text-white flex items-center gap-1 cursor-pointer"
                          >
                            <FileText className="w-3 h-3" />
                            <span>Save Copy</span>
                          </button>
                        </div>
                      </div>
                      <pre className="max-h-36 overflow-auto p-2.5 rounded bg-[#08080A] border border-[#1C1C22] text-[10px] font-mono text-[#B6B6C4] leading-relaxed">
                        {exportResult.toml}
                      </pre>
                    </div>
                  )}
                </div>

                {/* Import Full config.toml */}
                <div className="p-3.5 rounded-lg bg-[#0F0F13] border border-[#1E1E26] space-y-3">
                  <div className="flex items-center justify-between gap-3">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Import Configuration Backup
                      </div>
                      <div className="text-[11px] text-[#8A8A96]">
                        Strictly validated before writing; invalid TOML never
                        overwrites your active config.
                      </div>
                    </div>
                    <input
                      ref={fileInputRef}
                      type="file"
                      accept=".toml,text/plain"
                      className="hidden"
                      onChange={(e) => void handleImportFile(e)}
                    />
                    <button
                      type="button"
                      disabled={configBusy || !daemonOnline}
                      onClick={() => fileInputRef.current?.click()}
                      className="h-8 px-3 rounded-md bg-[#1C1C24] hover:bg-[#262630] border border-[#2E2E3A] text-xs font-medium text-white flex items-center gap-1.5 cursor-pointer whitespace-nowrap disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <FolderOpen className="w-3.5 h-3.5 text-[var(--ghub-accent)]" />
                      <span>Choose File</span>
                    </button>
                  </div>

                  <div className="flex items-center gap-2">
                    <input
                      type="text"
                      value={configPathInput}
                      onChange={(e) => setConfigPathInput(e.target.value)}
                      placeholder="/path/to/config.toml"
                      className="flex-1 h-8 px-2.5 rounded-md bg-[#141418] border border-[#2C2C36] text-xs text-white placeholder-[#6E6E7A] outline-none focus:border-[var(--ghub-accent)]"
                    />
                    <button
                      type="button"
                      disabled={
                        configBusy || !daemonOnline || !configPathInput.trim()
                      }
                      onClick={() => void handleImportPath()}
                      className="h-8 px-3 rounded-md bg-[#1C1C24] hover:bg-[#262630] border border-[#2E2E3A] text-xs font-medium text-white flex items-center gap-1.5 cursor-pointer whitespace-nowrap disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <Upload className="w-3.5 h-3.5 text-[var(--ghub-accent)]" />
                      <span>Import Path</span>
                    </button>
                  </div>
                </div>
              </div>
            </SectionCard>
          )}

          {section === "profiles" && (
            <>
              <SectionCard
                title={`Single Profile Portability (${activeProfile})`}
                description="Export or import an individual device profile without replacing global app settings."
                icon={UserCog}
              >
                <div className="space-y-3">
                  <div className="flex items-center justify-between gap-3">
                    <span className="text-xs text-[#D1D1DA]">
                      Export active profile{" "}
                      <strong className="text-white capitalize">
                        {activeProfile}
                      </strong>{" "}
                      to TOML
                    </span>
                    <button
                      type="button"
                      onClick={onExportProfile}
                      style={{ backgroundColor: "var(--ghub-accent)" }}
                      className="h-8 px-3 rounded-md text-[#08080A] text-xs font-bold flex items-center gap-1.5 cursor-pointer whitespace-nowrap hover:opacity-90"
                    >
                      <Download className="w-3.5 h-3.5" />
                      <span>Export Profile</span>
                    </button>
                  </div>
                  <div className="flex items-center gap-2 pt-2 border-t border-[#1E1E26]">
                    <input
                      type="text"
                      value={profileImportPath}
                      onChange={(e) => setProfileImportPath(e.target.value)}
                      placeholder="/path/to/profile.toml"
                      className="flex-1 h-8 px-2.5 rounded-md bg-[#0F0F13] border border-[#2C2C36] text-xs text-white placeholder-[#6E6E7A] outline-none focus:border-[var(--ghub-accent)]"
                    />
                    <button
                      type="button"
                      onClick={() => {
                        if (profileImportPath.trim()) {
                          onImportProfile(profileImportPath.trim());
                          setProfileImportPath("");
                        }
                      }}
                      className="h-8 px-3 rounded-md bg-[#1C1C24] hover:bg-[#262630] border border-[#2E2E3A] text-xs font-medium text-white flex items-center gap-1.5 cursor-pointer whitespace-nowrap"
                    >
                      <Upload className="w-3.5 h-3.5 text-[var(--ghub-accent)]" />
                      <span>Import</span>
                    </button>
                  </div>
                </div>
              </SectionCard>

              <SectionCard
                title="Factory Reset"
                description="Restore default profiles, DPI stages, RGB lighting, sidetone, auto-off, button mappings, appearance, and notifications."
              >
                {!confirmReset ? (
                  <div className="flex items-center justify-end">
                    <button
                      type="button"
                      onClick={() => setConfirmReset(true)}
                      className="h-9 px-3.5 rounded-md bg-[#FF4D6D]/15 hover:bg-[#FF4D6D]/25 border border-[#FF4D6D]/40 text-[#FF4D6D] text-xs font-semibold flex items-center gap-1.5 cursor-pointer whitespace-nowrap"
                    >
                      <RotateCcw className="w-3.5 h-3.5" />
                      <span>Reset to Defaults</span>
                    </button>
                  </div>
                ) : (
                  <div className="p-3 rounded-lg bg-[#FF4D6D]/10 border border-[#FF4D6D]/40 space-y-2.5">
                    <div className="text-xs text-white font-medium">
                      Reset all settings and connected devices to factory
                      defaults?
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
              </SectionCard>
            </>
          )}
        </div>
      </main>
    </div>
  );
});
