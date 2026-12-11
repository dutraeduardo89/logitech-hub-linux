import { memo, useCallback, useEffect, useRef, useState } from "react";
import {
  AlertCircle,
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
  { id: "autoprofile", label: "Games & Apps", icon: Sparkles },
  { id: "notifications", label: "Notifications", icon: Bell },
  { id: "backup", label: "Backup & Restore", icon: Database },
  { id: "profiles", label: "Profiles & Reset", icon: UserCog },
];

function validateAppMatcher(
  matcher: string,
  existingMatchers: string[]
): { valid: boolean; message?: string } {
  const trimmed = matcher.trim();
  if (!trimmed) {
    return { valid: false, message: "Enter a game or application name." };
  }
  if (trimmed.length > 128) {
    return {
      valid: false,
      message: "Name must be 128 characters or fewer.",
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
      message: "Name contains unsupported characters.",
    };
  }
  const lower = trimmed.toLowerCase();
  if (existingMatchers.some((m) => m.toLowerCase() === lower)) {
    return {
      valid: false,
      message: "A rule for this application already exists.",
    };
  }
  return { valid: true };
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
        checked ? "" : "bg-[#2A303C]"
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

function SectionHeading({
  title,
  subtitle,
}: {
  title: string;
  subtitle: string;
}) {
  return (
    <div className="pb-5 border-b border-[#22262E]">
      <h2 className="text-xl font-bold uppercase tracking-[0.06em] text-white">
        {title}
      </h2>
      <p className="text-[13px] text-[#8E96A4] mt-1">{subtitle}</p>
    </div>
  );
}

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
      setErrorMsg(validation.message ?? "Invalid application name.");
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
    <div className="space-y-6">
      <SectionHeading
        title="Games & Apps"
        subtitle="Switch DPI, lighting, and audio automatically when a game or app takes focus."
      />

      <div className="flex items-center justify-between gap-6 py-2">
        <div>
          <div className="text-[14px] font-semibold text-white">
            Automatic Profile Switching
          </div>
          <div className="text-[13px] text-[#8E96A4] mt-0.5">
            Activates the highest-priority matching rule and returns to your default profile when closed.
          </div>
        </div>
        <ToggleSwitch
          checked={enabled}
          disabled={!daemonOnline || saving}
          ariaLabel="Automatic Profile Switching"
          onToggle={handleMasterToggle}
        />
      </div>

      <div className="flex flex-col sm:flex-row gap-2.5 pt-4 border-t border-[#22262E]">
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
          placeholder="Executable or window title (e.g. cs2, blender, code)"
          maxLength={128}
          disabled={!daemonOnline || saving}
          aria-label="Game or application name"
          className="flex-1 h-11 px-3.5 rounded-sm bg-[#181B21] border border-[#282D37] text-[13px] text-white placeholder-[#6E7684] outline-none focus:border-[var(--ghub-accent)] disabled:opacity-40"
        />
        <select
          value={newProfile}
          onChange={(e) => setNewProfile(e.target.value)}
          disabled={!daemonOnline || saving || profiles.length === 0}
          aria-label="Target profile"
          className="h-11 px-3.5 rounded-sm bg-[#181B21] border border-[#282D37] text-[13px] text-white outline-none focus:border-[var(--ghub-accent)] disabled:opacity-40 capitalize"
        >
          {profiles.map((p) => (
            <option key={p} value={p} className="capitalize bg-[#14161B]">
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
          className="h-11 px-5 rounded-sm text-[#0B0C0E] text-xs font-bold uppercase tracking-wider whitespace-nowrap cursor-pointer hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
        >
          Add Rule
        </button>
      </div>

      {errorMsg && (
        <div
          role="alert"
          className="flex items-center gap-2.5 px-4 py-3 rounded-sm bg-[#FF4D6D]/10 border border-[#FF4D6D]/35 text-xs text-[#FF8FA3]"
        >
          <AlertCircle className="w-4 h-4 shrink-0" />
          <span className="flex-1">{errorMsg}</span>
          <button
            type="button"
            onClick={() => setErrorMsg(null)}
            aria-label="Dismiss error"
            className="text-current/70 hover:text-current cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      )}

      {rules.length === 0 ? (
        <div className="py-10 border-y border-[#22262E] text-center space-y-1.5">
          <div className="text-[13px] font-semibold text-[#D5DAE2]">
            No Games or Apps Linked Yet
          </div>
          <p className="text-xs text-[#8E96A4]">
            Add a game or desktop application above to assign a dedicated profile.
          </p>
        </div>
      ) : (
        <ul
          className="divide-y divide-[#22262E] border-y border-[#22262E]"
          aria-label="Auto-Profile Rules"
        >
          {rules.map((rule, index) => {
            const isMatchedNow =
              Boolean(activeAutoApp) &&
              activeAutoApp?.toLowerCase() === rule.app_matcher.toLowerCase();
            return (
              <li
                key={`${rule.app_matcher}-${index}`}
                className="flex flex-wrap sm:flex-nowrap items-center gap-3.5 py-3.5"
              >
                <ToggleSwitch
                  checked={rule.enabled}
                  disabled={!daemonOnline || saving}
                  ariaLabel={`Toggle rule ${rule.app_matcher}`}
                  onToggle={() => handleToggleRule(index)}
                />
                <div className="flex-1 min-w-0 flex items-center gap-2.5">
                  <span className="text-[13px] font-mono font-medium text-white truncate">
                    {rule.app_matcher}
                  </span>
                  {isMatchedNow && (
                    <span className="text-[11px] font-bold uppercase tracking-wider text-[var(--ghub-accent)]">
                      Active
                    </span>
                  )}
                </div>
                <select
                  value={rule.profile_name}
                  onChange={(e) => handleChangeProfile(index, e.target.value)}
                  disabled={!daemonOnline || saving}
                  aria-label={`Profile for ${rule.app_matcher}`}
                  className="h-9 px-3 rounded-sm bg-[#181B21] border border-[#282D37] text-xs text-white outline-none focus:border-[var(--ghub-accent)] capitalize"
                >
                  {profiles.map((p) => (
                    <option key={p} value={p} className="capitalize bg-[#14161B]">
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
                    className="w-8 h-8 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-[#9AA2AF] hover:text-white flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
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
                    className="w-8 h-8 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-[#9AA2AF] hover:text-white flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
                  >
                    <ArrowDown className="w-3.5 h-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => handleDelete(index)}
                    disabled={!daemonOnline || saving}
                    title="Remove rule"
                    aria-label={`Delete rule ${rule.app_matcher}`}
                    className="w-8 h-8 rounded-sm bg-[#FF4D6D]/10 hover:bg-[#FF4D6D]/20 border border-[#FF4D6D]/30 text-[#FF4D6D] flex items-center justify-center cursor-pointer disabled:opacity-30 disabled:cursor-not-allowed"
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
  );
});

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
        next ? "Enabled launch at login" : "Disabled launch at login"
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
        message: "Backup created and ready to download.",
      });
      onNotifyToast("Settings backup created");
    } catch (err) {
      setConfigFeedback({
        type: "error",
        message: `Could not export backup: ${String(err)}`,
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
    link.download = "logitech-ghub-backup.toml";
    link.click();
    URL.revokeObjectURL(url);
    onNotifyToast("Backup downloaded");
  };

  const handleCopyToml = async () => {
    if (!exportResult) return;
    try {
      await navigator.clipboard.writeText(exportResult.toml);
      onNotifyToast("Backup copied to clipboard");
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
      const msg = await onImportConfigToml(await file.text());
      setConfigFeedback({ type: "success", message: msg });
      onNotifyToast("Settings restored");
    } catch (err) {
      setConfigFeedback({
        type: "error",
        message: `Invalid backup file: ${String(err)}`,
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
      onNotifyToast("Settings restored");
    } catch (err) {
      setConfigFeedback({
        type: "error",
        message: `Could not restore backup: ${String(err)}`,
      });
    } finally {
      setConfigBusy(false);
    }
  };

  return (
    <div className="flex-1 flex min-h-0 overflow-hidden bg-[#0E0F12] animate-ghub-view">
      <aside className="w-64 shrink-0 bg-[#121419] border-r border-[#22262E] py-6 flex flex-col justify-between">
        <nav className="space-y-1" aria-label="Settings Sections">
          <div className="px-6 pb-3 text-[11px] font-bold uppercase tracking-[0.14em] text-[#7A828F]">
            Preferences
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
                    ? { borderLeftColor: "var(--ghub-accent)" }
                    : undefined
                }
                className={`w-full h-11 px-6 text-[13px] font-medium flex items-center gap-3.5 transition-colors cursor-pointer border-l-2 ${
                  active
                    ? "bg-[#191D25] text-white font-semibold"
                    : "border-transparent text-[#8E96A4] hover:bg-[#161920] hover:text-white"
                }`}
              >
                <Icon
                  className={`w-4 h-4 shrink-0 ${
                    active ? "text-[var(--ghub-accent)]" : "text-[#7A828F]"
                  }`}
                />
                <span className="truncate">{item.label}</span>
              </button>
            );
          })}
        </nav>

        <div className="px-6 pt-5 border-t border-[#22262E] space-y-1.5 text-xs">
          <div className="flex items-center justify-between">
            <span className="font-semibold text-[#D5DAE2]">G HUB Linux</span>
            <span className="font-mono text-[#8E96A4]">
              v{appInfo?.version ?? "0.8.1"}
            </span>
          </div>
          <div className="flex items-center gap-2 text-[#7A828F]">
            <span
              className={`w-1.5 h-1.5 rounded-full ${
                daemonOnline ? "bg-[#00E676]" : "bg-[#FF4D6D]"
              }`}
            />
            <span>{daemonOnline ? "Background sync active" : "Reconnecting"}</span>
          </div>
        </div>
      </aside>

      <main className="flex-1 overflow-y-auto px-10 py-8 lg:px-14 lg:py-10">
        <div className="max-w-3xl">
          {section === "general" && (
            <div className="space-y-6">
              <SectionHeading
                title="General"
                subtitle="Startup behavior, theme accent, and Home screen layout."
              />

              <div className="divide-y divide-[#22262E]">
                <div className="py-5 flex items-center justify-between gap-6">
                  <div>
                    <div className="text-[14px] font-semibold text-white">
                      Launch at Login
                    </div>
                    <div className="text-[13px] text-[#8E96A4] mt-0.5">
                      Start G HUB automatically in the background when you sign in.
                    </div>
                  </div>
                  <ToggleSwitch
                    checked={startupOn}
                    disabled={startupBusy}
                    ariaLabel="Launch at Login"
                    onToggle={() => void handleToggleStartup()}
                  />
                </div>

                <div className="py-5 flex items-center justify-between gap-6">
                  <div>
                    <div className="text-[14px] font-semibold text-white">
                      Theme Accent
                    </div>
                    <div className="text-[13px] text-[#8E96A4] mt-0.5">
                      Highlight color used across active sliders, switches, and tabs.
                    </div>
                  </div>
                  <div className="flex items-center gap-3">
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

                <div className="py-5 flex items-center justify-between gap-6">
                  <div>
                    <div className="text-[14px] font-semibold text-white">
                      Device Tile Size
                    </div>
                    <div className="text-[13px] text-[#8E96A4] mt-0.5">
                      Choose between standard or compact gear cards on the Home screen.
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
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
                          className={`h-9 px-4 rounded-sm text-xs font-bold uppercase tracking-wider border transition-colors cursor-pointer ${
                            active
                              ? "text-[#0B0C0E]"
                              : "bg-[#181B21] border-[#282D37] text-[#9AA2AF] hover:text-white"
                          }`}
                        >
                          {mode === "comfortable" ? "Standard" : "Compact"}
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="py-5 flex flex-wrap items-center justify-between gap-4 text-xs text-[#8E96A4]">
                  <div className="flex items-center gap-4">
                    <span>
                      Profile:{" "}
                      <strong className="text-white capitalize">
                        {activeProfile}
                      </strong>{" "}
                      ({profilesCount})
                    </span>
                    <span className="w-px h-3.5 bg-[#282D37]" />
                    <span>
                      Gear:{" "}
                      <strong className="text-white">{devicesCount}</strong>{" "}
                      connected
                    </span>
                  </div>
                  <div className="font-mono text-[#7A828F]">
                    G HUB Linux {appInfo?.version ?? "0.8.1"}
                  </div>
                </div>
              </div>
            </div>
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
            <div className="space-y-6">
              <SectionHeading
                title="Notifications"
                subtitle="On-screen desktop alerts for DPI changes, charging events, and low battery."
              />

              <div className="divide-y divide-[#22262E]">
                <div className="py-5 flex items-center justify-between gap-6">
                  <div>
                    <div className="text-[14px] font-semibold text-white">
                      Desktop Alerts (Battery &amp; DPI)
                    </div>
                    <div className="text-[13px] text-[#8E96A4] mt-0.5">
                      Show system alerts when cycling mouse DPI or when headset power changes.
                    </div>
                  </div>
                  <ToggleSwitch
                    checked={draftNotif.enabled}
                    ariaLabel="Desktop Alerts"
                    onToggle={() =>
                      setDraftNotif({
                        ...draftNotif,
                        enabled: !draftNotif.enabled,
                      })
                    }
                  />
                </div>

                <div className="py-5 flex items-center justify-between gap-6">
                  <div>
                    <div className="text-[14px] font-semibold text-white">
                      Full Charge Alert (100%)
                    </div>
                    <div className="text-[13px] text-[#8E96A4] mt-0.5">
                      Notify as soon as your wireless headset reaches full charge.
                    </div>
                  </div>
                  <ToggleSwitch
                    checked={draftNotif.notify_full}
                    ariaLabel="Full Charge Alert"
                    onToggle={() =>
                      setDraftNotif({
                        ...draftNotif,
                        notify_full: !draftNotif.notify_full,
                      })
                    }
                  />
                </div>

                <div className="py-5 flex items-center justify-between gap-6">
                  <div>
                    <div className="text-[14px] font-semibold text-white">
                      Charger Plug &amp; Unplug
                    </div>
                    <div className="text-[13px] text-[#8E96A4] mt-0.5">
                      Display current percentage and estimated charge or battery time when connecting USB-C.
                    </div>
                  </div>
                  <ToggleSwitch
                    checked={draftNotif.notify_power_events}
                    ariaLabel="Charger Plug and Unplug"
                    onToggle={() =>
                      setDraftNotif({
                        ...draftNotif,
                        notify_power_events: !draftNotif.notify_power_events,
                      })
                    }
                  />
                </div>

                <div className="py-5 space-y-3">
                  <div>
                    <div className="text-[14px] font-semibold text-white">
                      Low-Battery Warnings
                    </div>
                    <div className="text-[13px] text-[#8E96A4] mt-0.5">
                      Choose which battery percentages trigger a desktop reminder.
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center gap-2.5 pt-1">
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
                          className={`h-10 px-4 rounded-sm text-xs font-bold border transition-colors cursor-pointer ${
                            active
                              ? "bg-[#00B8FC]/12"
                              : "bg-[#181B21] border-[#282D37] text-[#9AA2AF] hover:text-white"
                          }`}
                        >
                          {m}%
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>

              <div className="pt-2 flex justify-end">
                <button
                  type="button"
                  onClick={() => onSaveNotifications(draftNotif)}
                  style={{ backgroundColor: "var(--ghub-accent)" }}
                  className="h-11 px-6 rounded-sm text-[#0B0C0E] text-xs font-bold uppercase tracking-wider flex items-center gap-2 cursor-pointer hover:opacity-90"
                >
                  <Save className="w-4 h-4" />
                  <span>Save Changes</span>
                </button>
              </div>
            </div>
          )}

          {section === "backup" && (
            <div className="space-y-6">
              <SectionHeading
                title="Backup & Restore"
                subtitle="Save a portable copy of your profiles, app rules, and notification settings."
              />

              {configFeedback && (
                <div
                  role="alert"
                  className={`flex items-start gap-2.5 p-4 rounded-sm border text-xs ${
                    configFeedback.type === "success"
                      ? "bg-[#00E676]/10 border-[#00E676]/35 text-[#00E676]"
                      : "bg-[#FF4D6D]/10 border-[#FF4D6D]/35 text-[#FF8FA3]"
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
                    <X className="w-4 h-4" />
                  </button>
                </div>
              )}

              <div className="divide-y divide-[#22262E]">
                <div className="py-5 space-y-4">
                  <div className="flex items-center justify-between gap-6">
                    <div>
                      <div className="text-[14px] font-semibold text-white">
                        Export Full Backup
                      </div>
                      <div className="text-[13px] text-[#8E96A4] mt-0.5">
                        Bundle every profile, lighting preset, and preference into one file.
                      </div>
                    </div>
                    <button
                      type="button"
                      disabled={configBusy || !daemonOnline}
                      onClick={() => void handleExportConfig()}
                      style={{ backgroundColor: "var(--ghub-accent)" }}
                      className="h-11 px-5 rounded-sm text-[#0B0C0E] text-xs font-bold uppercase tracking-wider flex items-center gap-2 cursor-pointer whitespace-nowrap hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <Download className="w-4 h-4" />
                      <span>Export Backup</span>
                    </button>
                  </div>

                  {exportResult && (
                    <div className="pt-2 flex flex-wrap items-center justify-between gap-3 text-xs text-[#8E96A4]">
                      <span className="font-mono truncate">
                        Saved to {exportResult.path}
                      </span>
                      <div className="flex items-center gap-2 shrink-0">
                        <button
                          type="button"
                          onClick={() => void handleCopyToml()}
                          className="h-9 px-3.5 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-white flex items-center gap-1.5 cursor-pointer"
                        >
                          <Copy className="w-3.5 h-3.5" />
                          <span>Copy</span>
                        </button>
                        <button
                          type="button"
                          onClick={handleDownloadBlob}
                          className="h-9 px-3.5 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-white flex items-center gap-1.5 cursor-pointer"
                        >
                          <FileText className="w-3.5 h-3.5" />
                          <span>Download File</span>
                        </button>
                      </div>
                    </div>
                  )}
                </div>

                <div className="py-5 space-y-4">
                  <div className="flex items-center justify-between gap-6">
                    <div>
                      <div className="text-[14px] font-semibold text-white">
                        Restore From Backup
                      </div>
                      <div className="text-[13px] text-[#8E96A4] mt-0.5">
                        Select a previously exported backup file to restore your setup.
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
                      className="h-11 px-5 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-xs font-bold uppercase tracking-wider text-white flex items-center gap-2 cursor-pointer whitespace-nowrap disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <FolderOpen className="w-4 h-4 text-[var(--ghub-accent)]" />
                      <span>Choose File</span>
                    </button>
                  </div>

                  <div className="flex items-center gap-2.5">
                    <input
                      type="text"
                      value={configPathInput}
                      onChange={(e) => setConfigPathInput(e.target.value)}
                      placeholder="Or enter a local backup file path"
                      className="flex-1 h-11 px-3.5 rounded-sm bg-[#181B21] border border-[#282D37] text-[13px] text-white placeholder-[#6E7684] outline-none focus:border-[var(--ghub-accent)]"
                    />
                    <button
                      type="button"
                      disabled={
                        configBusy || !daemonOnline || !configPathInput.trim()
                      }
                      onClick={() => void handleImportPath()}
                      className="h-11 px-5 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-xs font-bold uppercase tracking-wider text-white flex items-center gap-2 cursor-pointer whitespace-nowrap disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      <Upload className="w-4 h-4 text-[var(--ghub-accent)]" />
                      <span>Restore</span>
                    </button>
                  </div>
                </div>
              </div>
            </div>
          )}

          {section === "profiles" && (
            <div className="space-y-6">
              <SectionHeading
                title="Profiles & Reset"
                subtitle="Share a single gear profile or return all settings to factory defaults."
              />

              <div className="divide-y divide-[#22262E]">
                <div className="py-5 space-y-4">
                  <div className="flex items-center justify-between gap-6">
                    <div>
                      <div className="text-[14px] font-semibold text-white">
                        Share Active Profile ({activeProfile})
                      </div>
                      <div className="text-[13px] text-[#8E96A4] mt-0.5">
                        Export sensitivity stages, button bindings, lighting, and audio for this profile.
                      </div>
                    </div>
                    <button
                      type="button"
                      onClick={onExportProfile}
                      style={{ backgroundColor: "var(--ghub-accent)" }}
                      className="h-11 px-5 rounded-sm text-[#0B0C0E] text-xs font-bold uppercase tracking-wider flex items-center gap-2 cursor-pointer whitespace-nowrap hover:opacity-90"
                    >
                      <Download className="w-4 h-4" />
                      <span>Export Profile</span>
                    </button>
                  </div>

                  <div className="flex items-center gap-2.5 pt-2">
                    <input
                      type="text"
                      value={profileImportPath}
                      onChange={(e) => setProfileImportPath(e.target.value)}
                      placeholder="Path to a shared profile file"
                      className="flex-1 h-11 px-3.5 rounded-sm bg-[#181B21] border border-[#282D37] text-[13px] text-white placeholder-[#6E7684] outline-none focus:border-[var(--ghub-accent)]"
                    />
                    <button
                      type="button"
                      onClick={() => {
                        if (profileImportPath.trim()) {
                          onImportProfile(profileImportPath.trim());
                          setProfileImportPath("");
                        }
                      }}
                      className="h-11 px-5 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-xs font-bold uppercase tracking-wider text-white flex items-center gap-2 cursor-pointer whitespace-nowrap"
                    >
                      <Upload className="w-4 h-4 text-[var(--ghub-accent)]" />
                      <span>Import</span>
                    </button>
                  </div>
                </div>

                <div className="py-6 space-y-4">
                  <div className="flex items-center justify-between gap-6">
                    <div>
                      <div className="text-[14px] font-semibold text-white">
                        Factory Reset
                      </div>
                      <div className="text-[13px] text-[#8E96A4] mt-0.5">
                        Reset all profiles, mouse sensitivity, lighting effects, bindings, and alerts to defaults.
                      </div>
                    </div>
                    {!confirmReset && (
                      <button
                        type="button"
                        onClick={() => setConfirmReset(true)}
                        className="h-11 px-5 rounded-sm bg-[#FF4D6D]/12 hover:bg-[#FF4D6D]/22 border border-[#FF4D6D]/45 text-[#FF4D6D] text-xs font-bold uppercase tracking-wider flex items-center gap-2 cursor-pointer whitespace-nowrap"
                      >
                        <RotateCcw className="w-4 h-4" />
                        <span>Reset All</span>
                      </button>
                    )}
                  </div>

                  {confirmReset && (
                    <div className="p-4 rounded-sm bg-[#FF4D6D]/10 border border-[#FF4D6D]/40 flex flex-wrap items-center justify-between gap-4">
                      <span className="text-[13px] text-white font-medium">
                        Restore factory defaults for all settings and connected gear?
                      </span>
                      <div className="flex items-center gap-2.5">
                        <button
                          type="button"
                          onClick={() => setConfirmReset(false)}
                          className="h-9 px-4 rounded-sm bg-[#181B21] hover:bg-[#22262F] border border-[#282D37] text-xs font-semibold text-[#D5DAE2] cursor-pointer"
                        >
                          Cancel
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            setConfirmReset(false);
                            onResetDefaults();
                          }}
                          className="h-9 px-4 rounded-sm bg-[#FF4D6D] hover:bg-[#FF637F] text-white text-xs font-bold uppercase tracking-wider cursor-pointer"
                        >
                          Confirm Reset
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              </div>
            </div>
          )}
        </div>
      </main>
    </div>
  );
});
