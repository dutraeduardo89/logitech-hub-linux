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
  { id: "general", label: "General", icon: Sliders },
  { id: "autoprofile", label: "App Profiles", icon: Sparkles },
  { id: "notifications", label: "Notifications", icon: Bell },
  { id: "backup", label: "Backup & Restore", icon: Database },
  { id: "profiles", label: "Portability & Reset", icon: UserCog },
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
      title="Automatic Profile Switching"
      description="Automatically activate a profile when a matching application is launched or focused."
      icon={Sparkles}
    >
      <div className="space-y-5">
        {/* Master Switch */}
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-xs font-semibold text-white">
              Enable Automatic Switching
            </div>
            <div className="text-xs text-[#949BA6] mt-0.5">
              Applies the first matching rule from top to bottom and restores your
              default profile when the app closes.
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
        <div className="flex flex-col sm:flex-row gap-2.5 p-4 rounded-md bg-[#181B20] border border-[#262A32]">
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
            placeholder="Application name or executable (e.g. cs2, firefox, code)"
            maxLength={128}
            disabled={!daemonOnline || saving}
            aria-label="Application matcher"
            className="flex-1 h-10 px-3 rounded-md bg-[#131519] border border-[#262A32] text-xs text-white placeholder-[#6E7682] outline-none focus:border-[var(--ghub-accent)] disabled:opacity-40"
          />
          <select
            value={newProfile}
            onChange={(e) => setNewProfile(e.target.value)}
            disabled={!daemonOnline || saving || profiles.length === 0}
            aria-label="Target profile"
            className="h-10 px-3 rounded-md bg-[#131519] border border-[#262A32] text-xs text-white outline-none focus:border-[var(--ghub-accent)] disabled:opacity-40 capitalize"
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
            className="h-10 px-4 rounded-md text-[#0B0C0E] text-xs font-bold whitespace-nowrap cursor-pointer hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
          >
            Add Rule
          </button>
        </div>

        {errorMsg && (
          <div
            role="alert"
            className="flex items-center gap-2 px-3.5 py-2.5 rounded-md bg-[#FF4D6D]/10 border border-[#FF4D6D]/30 text-xs text-[#FF8FA3]"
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
          <div className="p-6 rounded-md bg-[#181B20] border border-[#262A32] text-center space-y-2">
            <AppWindow className="w-8 h-8 mx-auto text-[#6E7682]" />
            <div className="text-xs font-semibold text-[#D5DAE2]">
              No Application Rules Added
            </div>
            <p className="text-xs text-[#949BA6] max-w-md mx-auto leading-relaxed">
              Add a game or desktop app above to automatically switch DPI, lighting,
              and audio settings whenever it is active.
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
                  className="flex flex-wrap sm:flex-nowrap items-center gap-3 p-3.5 rounded-md bg-[#181B20] border border-[#262A32]"
                >
                  <ToggleSwitch
                    checked={rule.enabled}
                    disabled={!daemonOnline || saving}
                    ariaLabel={`Toggle rule ${rule.app_matcher}`}
                    onToggle={() => handleToggleRule(index)}
                  />
                  <div className="flex-1 min-w-0 flex items-center gap-2">
                    <code className="px-2.5 py-1 rounded-sm bg-[#131519] border border-[#262A32] text-xs font-mono text-white truncate">
                      {rule.app_matcher}
                    </code>
                    {isMatchedNow && (
                      <span
                        style={{
                          borderColor: "var(--ghub-accent)",
                          color: "var(--ghub-accent)",
                        }}
                        className="px-2 py-0.5 rounded-sm border bg-[#131519] text-[10px] font-semibold uppercase tracking-wider shrink-0"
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
                    className="h-9 px-2.5 rounded-md bg-[#131519] border border-[#262A32] text-xs text-white outline-none focus:border-[var(--ghub-accent)] capitalize"
                  >
                    {profiles.map((p) => (
                      <option key={p} value={p} className="capitalize">
                        {p}
                      </option>
                    ))}
                  </select>
                  <div className="flex items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      onClick={() => handleMove(index, -1)}
                      disabled={!daemonOnline || saving || index === 0}
                      title="Move up"
                      aria-label={`Move ${rule.app_matcher} up`}
                      className="w-8 h-8 rounded-md bg-[#131519] hover:bg-[#20242C] border border-[#262A32] text-[#949BA6] hover:text-white flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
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
                      className="w-8 h-8 rounded-md bg-[#131519] hover:bg-[#20242C] border border-[#262A32] text-[#949BA6] hover:text-white flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
                    >
                      <ArrowDown className="w-3.5 h-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleDelete(index)}
                      disabled={!daemonOnline || saving}
                      title="Delete rule"
                      aria-label={`Delete rule ${rule.app_matcher}`}
                      className="w-8 h-8 rounded-md bg-[#FF4D6D]/10 hover:bg-[#FF4D6D]/20 border border-[#FF4D6D]/30 text-[#FF4D6D] flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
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
    <section className="rounded-md bg-[#131519] border border-[#262A32] p-6 space-y-5">
      <div className="flex items-start gap-3.5">
        {Icon && (
          <div className="w-9 h-9 rounded-md bg-[#181B20] border border-[#262A32] flex items-center justify-center shrink-0">
            <Icon className="w-4 h-4 text-[var(--ghub-accent)]" />
          </div>
        )}
        <div className="min-w-0">
          <h3 className="text-sm font-semibold text-white tracking-tight">
            {title}
          </h3>
          {description && (
            <p className="text-xs text-[#949BA6] mt-0.5 leading-relaxed">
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
    <div className="flex-1 flex min-h-0 overflow-hidden bg-[#0B0C0E] animate-ghub-view">
      {/* Left G HUB-style Settings Navigation Rail */}
      <aside className="w-60 shrink-0 bg-[#0F1115] border-r border-[#262A32] p-4 flex flex-col justify-between">
        <nav className="space-y-1.5" aria-label="Settings Sections">
          <div className="px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.14em] text-[#7A828E]">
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
                className={`w-full h-10 px-3.5 rounded-md text-xs font-medium flex items-center gap-3 transition-colors cursor-pointer border ${
                  active
                    ? "bg-[#181B20]"
                    : "bg-transparent border-transparent text-[#949BA6] hover:bg-[#131519] hover:text-white"
                }`}
              >
                <Icon
                  className={`w-4 h-4 shrink-0 ${
                    active ? "text-[var(--ghub-accent)]" : "text-[#7A828E]"
                  }`}
                />
                <span className="truncate">{item.label}</span>
              </button>
            );
          })}
        </nav>

        {/* Service Status Summary */}
        <div className="p-3.5 rounded-md bg-[#131519] border border-[#262A32] space-y-1.5">
          <div className="flex items-center justify-between">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-[#7A828E]">
              Hardware Service
            </span>
            <span
              className={`inline-flex items-center gap-1.5 text-xs font-semibold ${
                daemonOnline ? "text-[#00E676]" : "text-[#FF4D6D]"
              }`}
            >
              <span
                className={`w-1.5 h-1.5 rounded-full ${
                  daemonOnline ? "bg-[#00E676]" : "bg-[#FF4D6D]"
                }`}
              />
              {daemonOnline ? "Running" : "Offline"}
            </span>
          </div>
          <div className="text-xs text-[#949BA6] font-mono">
            v{appInfo?.version ?? "0.8.1"} • {activeProfile}
          </div>
        </div>
      </aside>

      {/* Main Content */}
      <main className="flex-1 overflow-y-auto p-7 lg:p-9">
        <div className="max-w-3xl space-y-6">
          {section === "general" && (
            <>
              <SectionCard
                title="System Overview"
                description="Application version, connected gear, and active configuration location."
                icon={Server}
              >
                <div className="grid grid-cols-2 sm:grid-cols-4 gap-3">
                  <div className="p-3.5 rounded-md bg-[#181B20] border border-[#262A32]">
                    <div className="text-[11px] uppercase tracking-wider text-[#7A828E]">
                      Service
                    </div>
                    <div
                      className={`text-xs font-semibold mt-1 ${
                        daemonOnline ? "text-[#00E676]" : "text-[#FF4D6D]"
                      }`}
                    >
                      {daemonOnline ? "Online" : "Offline"}
                    </div>
                  </div>
                  <div className="p-3.5 rounded-md bg-[#181B20] border border-[#262A32]">
                    <div className="text-[11px] uppercase tracking-wider text-[#7A828E]">
                      Version
                    </div>
                    <div className="text-xs font-semibold text-white mt-1 font-mono">
                      v{appInfo?.version ?? "0.8.1"}
                    </div>
                  </div>
                  <div className="p-3.5 rounded-md bg-[#181B20] border border-[#262A32]">
                    <div className="text-[11px] uppercase tracking-wider text-[#7A828E]">
                      Active Profile
                    </div>
                    <div className="text-xs font-semibold text-white mt-1 capitalize truncate">
                      {activeProfile} ({profilesCount})
                    </div>
                  </div>
                  <div className="p-3.5 rounded-md bg-[#181B20] border border-[#262A32]">
                    <div className="text-[11px] uppercase tracking-wider text-[#7A828E]">
                      Devices
                    </div>
                    <div className="text-xs font-semibold text-white mt-1">
                      {devicesCount} detected
                    </div>
                  </div>
                </div>

                <div className="mt-3 space-y-2 text-xs">
                  <div className="flex items-center justify-between gap-3 px-3.5 py-2.5 rounded-md bg-[#181B20] border border-[#262A32]">
                    <span className="text-[#949BA6] shrink-0">Settings Folder</span>
                    <code className="text-[#D5DAE2] font-mono truncate">
                      {appInfo?.config_path ?? "Unavailable"}
                    </code>
                  </div>
                </div>
              </SectionCard>

              <SectionCard
                title="Startup Behavior"
                description="Launch hardware management and the system tray automatically at desktop sign-in."
              >
                <div className="flex items-center justify-between gap-4">
                  <div>
                    <div className="text-xs font-semibold text-white">
                      Launch at Login
                    </div>
                    <div className="text-xs text-[#949BA6] mt-0.5">
                      Keeps device profiles, lighting, and battery alerts active in the
                      background.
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
                title="Appearance"
                description="Customize interface accent color and device card density."
              >
                <div className="space-y-5">
                  <div className="flex items-center justify-between gap-4">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Accent Color
                      </div>
                      <div className="text-xs text-[#949BA6] mt-0.5">
                        Highlighted across active controls, sliders, and selection tabs.
                      </div>
                    </div>
                    <div className="flex items-center gap-2.5">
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
                            className={`w-7 h-7 rounded-full border cursor-pointer transition-transform hover:scale-110 ${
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

                  <div className="flex items-center justify-between gap-4 pt-4 border-t border-[#262A32]">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Home Grid Density
                      </div>
                      <div className="text-xs text-[#949BA6] mt-0.5">
                        Choose comfortable or compact spacing on the Home screen.
                      </div>
                    </div>
                    <div className="flex items-center gap-2">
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
                              className={`h-9 px-3.5 rounded-md text-xs font-semibold capitalize border transition-colors cursor-pointer ${
                                active
                                  ? "text-[#0B0C0E]"
                                  : "bg-[#181B20] border-[#262A32] text-[#949BA6] hover:text-white"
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
              description="Receive desktop alerts for charging state, full charge, and low-battery milestones."
              icon={Bell}
            >
              <div className="space-y-4">
                <div className="flex items-center justify-between gap-4">
                  <span className="text-xs font-medium text-[#D5DAE2]">
                    Enable Battery Notifications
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

                <div className="flex items-center justify-between gap-4 pt-4 border-t border-[#262A32]">
                  <span className="text-xs font-medium text-[#D5DAE2]">
                    Notify When Fully Charged (100%)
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

                <div className="flex items-center justify-between gap-4 pt-4 border-t border-[#262A32]">
                  <span className="text-xs font-medium text-[#D5DAE2]">
                    Notify on Charger Connect &amp; Disconnect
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

                <div className="space-y-2.5 pt-4 border-t border-[#262A32]">
                  <div className="text-xs text-[#949BA6]">
                    Low-Battery Alert Thresholds
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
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
                          className={`h-9 px-3.5 rounded-md text-xs font-semibold border transition-colors cursor-pointer ${
                            active
                              ? "bg-[#00B8FC]/15"
                              : "bg-[#181B20] border-[#262A32] text-[#949BA6] hover:text-white"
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
                    className="h-10 px-5 rounded-md text-[#0B0C0E] text-xs font-bold uppercase tracking-wide flex items-center gap-2 cursor-pointer hover:opacity-90"
                  >
                    <Save className="w-4 h-4" />
                    <span>Save Notification Settings</span>
                  </button>
                </div>
              </div>
            </SectionCard>
          )}

          {section === "backup" && (
            <SectionCard
              title="Backup & Restore"
              description="Save a complete backup of your profiles, notifications, and application rules, or restore from a saved file."
              icon={Database}
            >
              <div className="space-y-4">
                {configFeedback && (
                  <div
                    role="alert"
                    className={`flex items-start gap-2.5 p-3.5 rounded-md border text-xs ${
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

                {/* Export Full Configuration */}
                <div className="p-4 rounded-md bg-[#181B20] border border-[#262A32] space-y-3">
                  <div className="flex items-center justify-between gap-4">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Export Full Configuration
                      </div>
                      <div className="text-xs text-[#949BA6] mt-0.5">
                        Saves all device profiles, notification preferences, and app rules.
                      </div>
                    </div>
                    <button
                      type="button"
                      disabled={configBusy || !daemonOnline}
                      onClick={() => void handleExportConfig()}
                      style={{ backgroundColor: "var(--ghub-accent)" }}
                      className="h-10 px-4 rounded-md text-[#0B0C0E] text-xs font-bold flex items-center gap-2 cursor-pointer whitespace-nowrap hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <Download className="w-4 h-4" />
                      <span>Export Backup</span>
                    </button>
                  </div>

                  {exportResult && (
                    <div className="pt-3 border-t border-[#262A32] space-y-2.5">
                      <div className="flex items-center justify-between gap-2 text-xs text-[#949BA6]">
                        <span className="font-mono truncate">
                          {exportResult.path}
                        </span>
                        <div className="flex items-center gap-2 shrink-0">
                          <button
                            type="button"
                            onClick={() => void handleCopyToml()}
                            className="h-8 px-3 rounded-md bg-[#131519] hover:bg-[#20242C] border border-[#262A32] text-white flex items-center gap-1.5 cursor-pointer"
                          >
                            <Copy className="w-3.5 h-3.5" />
                            <span>Copy</span>
                          </button>
                          <button
                            type="button"
                            onClick={handleDownloadBlob}
                            className="h-8 px-3 rounded-md bg-[#131519] hover:bg-[#20242C] border border-[#262A32] text-white flex items-center gap-1.5 cursor-pointer"
                          >
                            <FileText className="w-3.5 h-3.5" />
                            <span>Save Copy</span>
                          </button>
                        </div>
                      </div>
                      <pre className="max-h-36 overflow-auto p-3 rounded-md bg-[#0B0C0E] border border-[#262A32] text-[11px] font-mono text-[#B8C0CC] leading-relaxed">
                        {exportResult.toml}
                      </pre>
                    </div>
                  )}
                </div>

                {/* Import Configuration Backup */}
                <div className="p-4 rounded-md bg-[#181B20] border border-[#262A32] space-y-3">
                  <div className="flex items-center justify-between gap-4">
                    <div>
                      <div className="text-xs font-semibold text-white">
                        Restore Configuration Backup
                      </div>
                      <div className="text-xs text-[#949BA6] mt-0.5">
                        Validates the backup file before applying any changes.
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
                      className="h-10 px-4 rounded-md bg-[#131519] hover:bg-[#20242C] border border-[#262A32] text-xs font-semibold text-white flex items-center gap-2 cursor-pointer whitespace-nowrap disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <FolderOpen className="w-4 h-4 text-[var(--ghub-accent)]" />
                      <span>Choose File</span>
                    </button>
                  </div>

                  <div className="flex items-center gap-2">
                    <input
                      type="text"
                      value={configPathInput}
                      onChange={(e) => setConfigPathInput(e.target.value)}
                      placeholder="/path/to/config.toml"
                      className="flex-1 h-10 px-3 rounded-md bg-[#131519] border border-[#262A32] text-xs text-white placeholder-[#6E7682] outline-none focus:border-[var(--ghub-accent)]"
                    />
                    <button
                      type="button"
                      disabled={
                        configBusy || !daemonOnline || !configPathInput.trim()
                      }
                      onClick={() => void handleImportPath()}
                      className="h-10 px-4 rounded-md bg-[#131519] hover:bg-[#20242C] border border-[#262A32] text-xs font-semibold text-white flex items-center gap-2 cursor-pointer whitespace-nowrap disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <Upload className="w-4 h-4 text-[var(--ghub-accent)]" />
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
                title={`Profile Portability (${activeProfile})`}
                description="Export or import a single device profile without overwriting global preferences."
                icon={UserCog}
              >
                <div className="space-y-4">
                  <div className="flex items-center justify-between gap-4">
                    <span className="text-xs text-[#D5DAE2]">
                      Export active profile{" "}
                      <strong className="text-white capitalize">
                        {activeProfile}
                      </strong>{" "}
                      for sharing or backup
                    </span>
                    <button
                      type="button"
                      onClick={onExportProfile}
                      style={{ backgroundColor: "var(--ghub-accent)" }}
                      className="h-10 px-4 rounded-md text-[#0B0C0E] text-xs font-bold flex items-center gap-2 cursor-pointer whitespace-nowrap hover:opacity-90"
                    >
                      <Download className="w-4 h-4" />
                      <span>Export Profile</span>
                    </button>
                  </div>
                  <div className="flex items-center gap-2 pt-3 border-t border-[#262A32]">
                    <input
                      type="text"
                      value={profileImportPath}
                      onChange={(e) => setProfileImportPath(e.target.value)}
                      placeholder="/path/to/profile.toml"
                      className="flex-1 h-10 px-3 rounded-md bg-[#181B20] border border-[#262A32] text-xs text-white placeholder-[#6E7682] outline-none focus:border-[var(--ghub-accent)]"
                    />
                    <button
                      type="button"
                      onClick={() => {
                        if (profileImportPath.trim()) {
                          onImportProfile(profileImportPath.trim());
                          setProfileImportPath("");
                        }
                      }}
                      className="h-10 px-4 rounded-md bg-[#181B20] hover:bg-[#20242C] border border-[#262A32] text-xs font-semibold text-white flex items-center gap-2 cursor-pointer whitespace-nowrap"
                    >
                      <Upload className="w-4 h-4 text-[var(--ghub-accent)]" />
                      <span>Import</span>
                    </button>
                  </div>
                </div>
              </SectionCard>

              <SectionCard
                title="Factory Reset"
                description="Restore all device profiles, sensitivity stages, lighting effects, button bindings, and notification settings to factory defaults."
              >
                {!confirmReset ? (
                  <div className="flex items-center justify-end">
                    <button
                      type="button"
                      onClick={() => setConfirmReset(true)}
                      className="h-10 px-4 rounded-md bg-[#FF4D6D]/15 hover:bg-[#FF4D6D]/25 border border-[#FF4D6D]/40 text-[#FF4D6D] text-xs font-semibold flex items-center gap-2 cursor-pointer whitespace-nowrap"
                    >
                      <RotateCcw className="w-4 h-4" />
                      <span>Reset to Defaults</span>
                    </button>
                  </div>
                ) : (
                  <div className="p-4 rounded-md bg-[#FF4D6D]/10 border border-[#FF4D6D]/40 space-y-3">
                    <div className="text-xs text-white font-medium">
                      Reset all settings and connected devices to factory
                      defaults?
                    </div>
                    <div className="flex items-center justify-end gap-2">
                      <button
                        type="button"
                        onClick={() => setConfirmReset(false)}
                        className="h-9 px-3.5 rounded-md bg-[#181B20] hover:bg-[#20242C] border border-[#262A32] text-xs text-[#D5DAE2] cursor-pointer"
                      >
                        Cancel
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          setConfirmReset(false);
                          onResetDefaults();
                        }}
                        className="h-9 px-4 rounded-md bg-[#FF4D6D] hover:bg-[#FF637F] text-white text-xs font-bold cursor-pointer"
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
