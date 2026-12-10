import { memo, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ChevronDown,
  Monitor,
  Settings,
  Sparkles,
} from "lucide-react";
import logoHeaderUrl from "../assets/logo-header.webp";

interface TopBarProps {
  selectedDeviceName: string | null;
  settingsOpen: boolean;
  activeProfile: string;
  activeAutoApp: string | null;
  profiles: string[];
  onBack: () => void;
  onLoadProfile: (name: string) => void;
  onToggleSettings: () => void;
}

/**
 * Top application bar with back navigation, active Auto-Profile indicator, profile switcher, and settings toggle.
 */
export const TopBar = memo(function TopBar({
  selectedDeviceName,
  settingsOpen,
  activeProfile,
  activeAutoApp,
  profiles,
  onBack,
  onLoadProfile,
  onToggleSettings,
}: TopBarProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    function handleOutside(e: MouseEvent) {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    }
    document.addEventListener("mousedown", handleOutside);
    return () => document.removeEventListener("mousedown", handleOutside);
  }, []);

  const displayProfile =
    activeProfile.charAt(0).toUpperCase() + activeProfile.slice(1);

  const headerTitle = settingsOpen ? "App Settings" : selectedDeviceName;

  return (
    <header className="h-14 shrink-0 px-5 flex items-center justify-between bg-[#08080A] border-b border-[#1C1C22]">
      {/* Left: Brand or Back */}
      <div className="flex items-center gap-3 min-w-0">
        {headerTitle ? (
          <button
            type="button"
            onClick={onBack}
            className="flex items-center gap-2.5 text-[#D1D1DA] hover:text-white transition-colors cursor-pointer group"
            title={settingsOpen ? "Back" : "Back to Devices"}
          >
            <span className="w-8 h-8 rounded-lg bg-[#141418] border border-[#26262E] group-hover:border-[#00B8FC]/60 flex items-center justify-center transition-colors">
              <ArrowLeft className="w-4 h-4" />
            </span>
            <span className="text-sm font-semibold tracking-wide uppercase truncate">
              {headerTitle}
            </span>
          </button>
        ) : (
          <div className="flex items-center gap-2.5">
            <img
              src={logoHeaderUrl}
              alt="Logitech Hub Linux"
              decoding="async"
              draggable={false}
              className="h-8 w-auto object-contain select-none"
            />
            <span className="text-[11px] font-semibold tracking-[0.16em] text-[#7E7E8A] uppercase whitespace-nowrap">
              HUB
            </span>
          </div>
        )}
      </div>

      {/* Right: Auto-app badge, Profile dropdown, Show Offline, Settings */}
      <div className="flex items-center gap-2.5">
        {activeAutoApp && (
          <div
            title={`Auto-Profile active for '${activeAutoApp}' (${displayProfile})`}
            style={{ borderColor: "var(--ghub-accent)", color: "var(--ghub-accent)" }}
            className="flex items-center gap-1.5 px-2.5 py-1.5 rounded-md bg-[#141418] border text-xs font-medium whitespace-nowrap"
          >
            <Sparkles className="w-3.5 h-3.5 shrink-0" />
            <span>Auto: {activeAutoApp}</span>
          </div>
        )}

        {/* Profile Selector Dropdown */}
        <div className="relative" ref={menuRef}>
          <button
            type="button"
            onClick={() => setMenuOpen((o) => !o)}
            className="h-9 px-3.5 rounded-md bg-[#141418] hover:bg-[#1C1C22] border border-[#26262E] flex items-center gap-2.5 text-xs font-medium text-white transition-colors cursor-pointer whitespace-nowrap"
          >
            <Monitor className="w-3.5 h-3.5 text-[#00B8FC]" />
            <span className="text-[#9A9AA6]">Desktop:</span>
            <span className="font-semibold text-white">{displayProfile}</span>
            <ChevronDown
              className={`w-3.5 h-3.5 text-[#9A9AA6] transition-transform ${
                menuOpen ? "rotate-180" : ""
              }`}
            />
          </button>

          {menuOpen && (
            <div className="absolute right-0 mt-1.5 w-48 py-1 rounded-lg bg-[#141418] border border-[#26262E] shadow-2xl shadow-black/70 z-50">
              <div className="px-3 py-1.5 text-[10px] font-semibold uppercase tracking-wider text-[#6E6E7A]">
                Switch Profile
              </div>
              {profiles.map((p) => {
                const active = p === activeProfile;
                return (
                  <button
                    key={p}
                    type="button"
                    onClick={() => {
                      setMenuOpen(false);
                      onLoadProfile(p);
                    }}
                    className={`w-full px-3 py-2 text-left text-xs flex items-center justify-between transition-colors cursor-pointer ${
                      active
                        ? "bg-[#00B8FC]/15 text-[#00B8FC] font-semibold"
                        : "text-[#D1D1DA] hover:bg-[#1C1C22] hover:text-white"
                    }`}
                  >
                    <span className="capitalize">{p}</span>
                    {active && (
                      <span className="w-1.5 h-1.5 rounded-full bg-[#00B8FC]" />
                    )}
                  </button>
                );
              })}
            </div>
          )}
        </div>

        {/* Settings gear */}
        <button
          type="button"
          onClick={onToggleSettings}
          title="App Settings & Backup"
          aria-label="App Settings & Backup"
          aria-pressed={settingsOpen}
          style={
            settingsOpen
              ? {
                  borderColor: "var(--ghub-accent)",
                  color: "var(--ghub-accent)",
                }
              : undefined
          }
          className={`w-9 h-9 rounded-md border flex items-center justify-center transition-colors cursor-pointer ${
            settingsOpen
              ? "bg-[#1A1A22]"
              : "bg-[#141418] hover:bg-[#1C1C22] border-[#26262E] text-[#9A9AA6] hover:text-white"
          }`}
        >
          <Settings className="w-4 h-4" />
        </button>
      </div>
    </header>
  );
});
