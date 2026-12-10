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

  const headerTitle = settingsOpen ? "Settings" : selectedDeviceName;

  return (
    <header className="h-16 shrink-0 px-6 flex items-center justify-between bg-[#0B0C0E] border-b border-[#262A32] select-none">
      {/* Left: Brand or Back */}
      <div className="flex items-center gap-3.5 min-w-0">
        {headerTitle ? (
          <button
            type="button"
            onClick={onBack}
            className="flex items-center gap-3 text-[#D5DAE2] hover:text-white transition-colors cursor-pointer group"
            title={settingsOpen ? "Back" : "Back to Devices"}
          >
            <span className="w-10 h-10 rounded-md bg-[#131519] border border-[#262A32] group-hover:border-[#00B8FC] flex items-center justify-center transition-colors">
              <ArrowLeft className="w-4 h-4" />
            </span>
            <span className="text-sm font-semibold tracking-wide uppercase truncate">
              {headerTitle}
            </span>
          </button>
        ) : (
          <div className="flex items-center gap-3.5">
            <img
              src={logoHeaderUrl}
              alt="Logitech Hub Linux"
              decoding="async"
              draggable={false}
              className="h-9 w-auto object-contain select-none"
            />
            <span className="w-px h-5 bg-[#262A32]" aria-hidden="true" />
            <span className="text-xs font-bold tracking-[0.22em] text-[#E6E9EF] uppercase whitespace-nowrap">
              G HUB
            </span>
          </div>
        )}
      </div>

      {/* Right: Auto-Profile indicator, Profile dropdown, Settings */}
      <div className="flex items-center gap-3">
        {activeAutoApp && (
          <div
            title={`Auto-Profile active for ${activeAutoApp} (${displayProfile})`}
            style={{ borderColor: "var(--ghub-accent)", color: "var(--ghub-accent)" }}
            className="h-10 flex items-center gap-2 px-3.5 rounded-md bg-[#131519] border text-xs font-semibold whitespace-nowrap"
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
            className="h-10 px-4 rounded-md bg-[#131519] hover:bg-[#181B20] border border-[#262A32] flex items-center gap-2.5 text-xs font-medium text-white transition-colors cursor-pointer whitespace-nowrap"
          >
            <Monitor className="w-4 h-4 text-[#00B8FC]" />
            <span className="text-[#949BA6]">Profile:</span>
            <span className="font-semibold text-white">{displayProfile}</span>
            <ChevronDown
              className={`w-3.5 h-3.5 text-[#949BA6] transition-transform ${
                menuOpen ? "rotate-180" : ""
              }`}
            />
          </button>

          {menuOpen && (
            <div className="absolute right-0 mt-1.5 w-52 py-1.5 rounded-md bg-[#131519] border border-[#262A32] shadow-2xl shadow-black/75 z-50">
              <div className="px-3.5 py-1.5 text-[11px] font-semibold uppercase tracking-wider text-[#7A828E]">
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
                    className={`w-full px-3.5 py-2.5 text-left text-xs flex items-center justify-between transition-colors cursor-pointer ${
                      active
                        ? "bg-[#00B8FC]/15 text-[#00B8FC] font-semibold"
                        : "text-[#D5DAE2] hover:bg-[#181B20] hover:text-white"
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
          title="Settings"
          aria-label="Settings"
          aria-pressed={settingsOpen}
          style={
            settingsOpen
              ? {
                  borderColor: "var(--ghub-accent)",
                  color: "var(--ghub-accent)",
                }
              : undefined
          }
          className={`w-10 h-10 rounded-md border flex items-center justify-center transition-colors cursor-pointer ${
            settingsOpen
              ? "bg-[#181B20]"
              : "bg-[#131519] hover:bg-[#181B20] border-[#262A32] text-[#949BA6] hover:text-white"
          }`}
        >
          <Settings className="w-4 h-4" />
        </button>
      </div>
    </header>
  );
});
