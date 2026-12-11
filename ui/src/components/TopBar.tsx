import { memo, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ChevronDown,
  Monitor,
  Settings,
  Sparkles,
} from "lucide-react";
import logoBrandUrl from "../assets/logo-splash.webp";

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
    <header className="h-[68px] shrink-0 px-7 flex items-center justify-between bg-[#101216] border-b border-[#22262E] select-none">
      <div className="flex items-center gap-4 min-w-0">
        {headerTitle ? (
          <button
            type="button"
            onClick={onBack}
            className="flex items-center gap-3.5 text-[#D5DAE2] hover:text-white transition-colors cursor-pointer group"
            title={settingsOpen ? "Back" : "Back to Devices"}
          >
            <span className="w-10 h-10 rounded-sm bg-[#181B21] border border-[#282D37] group-hover:border-[var(--ghub-accent)] flex items-center justify-center transition-colors">
              <ArrowLeft className="w-4 h-4" />
            </span>
            <span className="text-[15px] font-bold tracking-[0.08em] uppercase truncate">
              {headerTitle}
            </span>
          </button>
        ) : (
          <div className="flex items-center gap-3.5">
            <img
              src={logoBrandUrl}
              alt="Logitech G HUB Linux"
              decoding="async"
              draggable={false}
              className="h-11 w-auto object-contain select-none"
            />
            <span className="w-px h-6 bg-[#2A2F3A]" aria-hidden="true" />
            <div className="flex items-baseline gap-2 whitespace-nowrap">
              <span className="text-[15px] font-extrabold tracking-[0.14em] text-white uppercase">
                G HUB
              </span>
              <span className="text-[11px] font-semibold tracking-[0.16em] text-[#7F8794] uppercase">
                LINUX
              </span>
            </div>
          </div>
        )}
      </div>

      <div className="flex items-center gap-3">
        {activeAutoApp && (
          <div
            title={`Active profile switched automatically for ${activeAutoApp}`}
            style={{
              borderColor: "var(--ghub-accent)",
              color: "var(--ghub-accent)",
            }}
            className="h-10 flex items-center gap-2 px-3.5 rounded-sm bg-[#161920] border text-xs font-semibold whitespace-nowrap"
          >
            <Sparkles className="w-3.5 h-3.5 shrink-0" />
            <span>{activeAutoApp}</span>
          </div>
        )}

        <div className="relative" ref={menuRef}>
          <button
            type="button"
            onClick={() => setMenuOpen((o) => !o)}
            className="h-10 px-4 rounded-sm bg-[#161920] hover:bg-[#1C2028] border border-[#282D37] flex items-center gap-2.5 text-[13px] font-medium text-white transition-colors cursor-pointer whitespace-nowrap"
          >
            <Monitor className="w-4 h-4 text-[var(--ghub-accent)]" />
            <span className="text-[#8E96A4] text-xs uppercase tracking-wider">
              Profile
            </span>
            <span className="font-semibold text-white">{displayProfile}</span>
            <ChevronDown
              className={`w-4 h-4 text-[#8E96A4] transition-transform ${
                menuOpen ? "rotate-180" : ""
              }`}
            />
          </button>

          {menuOpen && (
            <div className="absolute right-0 mt-1.5 w-56 py-1.5 rounded-sm bg-[#161920] border border-[#282D37] shadow-2xl shadow-black/80 z-50">
              <div className="px-4 py-2 text-[11px] font-bold uppercase tracking-[0.12em] text-[#7A828F]">
                Active Profile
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
                    className={`w-full px-4 py-2.5 text-left text-[13px] flex items-center justify-between transition-colors cursor-pointer ${
                      active
                        ? "bg-[#00B8FC]/12 text-[var(--ghub-accent)] font-semibold"
                        : "text-[#D5DAE2] hover:bg-[#1E222B] hover:text-white"
                    }`}
                  >
                    <span className="capitalize">{p}</span>
                    {active && (
                      <span
                        className="w-1.5 h-1.5 rounded-full"
                        style={{ backgroundColor: "var(--ghub-accent)" }}
                      />
                    )}
                  </button>
                );
              })}
            </div>
          )}
        </div>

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
          className={`w-10 h-10 rounded-sm border flex items-center justify-center transition-colors cursor-pointer ${
            settingsOpen
              ? "bg-[#1C2028]"
              : "bg-[#161920] hover:bg-[#1C2028] border-[#282D37] text-[#9AA2AF] hover:text-white"
          }`}
        >
          <Settings className="w-[18px] h-[18px]" />
        </button>
      </div>
    </header>
  );
});
