import { useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ChevronDown,
  Eye,
  EyeOff,
  Monitor,
  Settings,
  Sparkles,
} from "lucide-react";

interface TopBarProps {
  selectedDeviceName: string | null;
  activeProfile: string;
  activeAutoApp: string | null;
  profiles: string[];
  showOffline: boolean;
  onBack: () => void;
  onLoadProfile: (name: string) => void;
  onToggleShowOffline: () => void;
  onOpenSettings: () => void;
}

export function TopBar({
  selectedDeviceName,
  activeProfile,
  activeAutoApp,
  profiles,
  showOffline,
  onBack,
  onLoadProfile,
  onToggleShowOffline,
  onOpenSettings,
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

  return (
    <header className="h-14 shrink-0 px-5 flex items-center justify-between bg-[#08080A] border-b border-[#1C1C22]">
      {/* Left: Brand or Back */}
      <div className="flex items-center gap-3 min-w-0">
        {selectedDeviceName ? (
          <button
            type="button"
            onClick={onBack}
            className="flex items-center gap-2.5 text-[#D1D1DA] hover:text-white transition-colors cursor-pointer group"
            title="Back to Devices"
          >
            <span className="w-8 h-8 rounded-lg bg-[#141418] border border-[#26262E] group-hover:border-[#00B8FC]/60 flex items-center justify-center transition-colors">
              <ArrowLeft className="w-4 h-4" />
            </span>
            <span className="text-sm font-semibold tracking-wide uppercase truncate">
              {selectedDeviceName}
            </span>
          </button>
        ) : (
          <div className="flex items-center gap-3">
            <svg
              viewBox="0 0 32 32"
              className="w-6 h-6 text-[#00B8FC] shrink-0"
              fill="none"
              aria-hidden="true"
            >
              <path
                d="M23.5 9.5A10.5 10.5 0 1 0 26.5 16H17.5V20.5H22.2A6.3 6.3 0 1 1 20.2 12.6L23.5 9.5Z"
                fill="currentColor"
              />
            </svg>
            <div className="flex items-baseline gap-2">
              <span className="text-sm font-bold tracking-[0.14em] text-white whitespace-nowrap">
                G HUB
              </span>
              <span className="text-[11px] font-medium tracking-widest text-[#6E6E7A] uppercase whitespace-nowrap">
                Linux
              </span>
            </div>
          </div>
        )}
      </div>

      {/* Right: Auto-app badge, Profile dropdown, Show Offline, Settings */}
      <div className="flex items-center gap-2.5">
        {activeAutoApp && (
          <div className="flex items-center gap-1.5 px-2.5 py-1.5 rounded-md bg-[#00B8FC]/10 border border-[#00B8FC]/30 text-[#00B8FC] text-xs font-medium whitespace-nowrap">
            <Sparkles className="w-3.5 h-3.5" />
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

        {/* Show Offline toggle (Home screen only) */}
        {!selectedDeviceName && (
          <button
            type="button"
            onClick={onToggleShowOffline}
            title={
              showOffline ? "Hide offline devices" : "Show offline devices"
            }
            className={`h-9 px-3 rounded-md border flex items-center gap-1.5 text-xs font-medium transition-colors cursor-pointer whitespace-nowrap ${
              showOffline
                ? "bg-[#1C1C22] border-[#383844] text-white"
                : "bg-[#141418] border-[#26262E] text-[#9A9AA6] hover:text-white hover:bg-[#1C1C22]"
            }`}
          >
            {showOffline ? (
              <Eye className="w-3.5 h-3.5 text-[#00B8FC]" />
            ) : (
              <EyeOff className="w-3.5 h-3.5" />
            )}
            <span>Offline</span>
          </button>
        )}

        {/* Settings gear */}
        <button
          type="button"
          onClick={onOpenSettings}
          title="App Settings & Profiles"
          className="w-9 h-9 rounded-md bg-[#141418] hover:bg-[#1C1C22] border border-[#26262E] flex items-center justify-center text-[#9A9AA6] hover:text-white transition-colors cursor-pointer"
        >
          <Settings className="w-4 h-4" />
        </button>
      </div>
    </header>
  );
}
