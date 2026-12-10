import { memo } from "react";
import logoSplashUrl from "../assets/logo-splash.webp";

interface SplashScreenProps {
  fadingOut: boolean;
  ready: boolean;
}

export const SplashScreen = memo(function SplashScreen({
  fadingOut,
  ready,
}: SplashScreenProps) {
  return (
    <div
      className={`fixed inset-0 z-50 bg-[#08080A] flex flex-col items-center justify-center transition-opacity duration-300 ${
        fadingOut ? "opacity-0 pointer-events-none" : "opacity-100"
      }`}
    >
      <div className="flex flex-col items-center gap-7 animate-ghub-view">
        <img
          src={logoSplashUrl}
          alt="Logitech Hub Linux"
          decoding="async"
          draggable={false}
          className="h-24 w-auto object-contain select-none"
        />

        <div className="w-60 space-y-3 flex flex-col items-center">
          <div className="w-full h-1 rounded-full bg-[#191921] overflow-hidden">
            <div
              className={`h-full rounded-full transition-all duration-300 ${
                ready ? "w-full" : "animate-ghub-splash-bar"
              }`}
              style={{ backgroundColor: "var(--ghub-accent)" }}
            />
          </div>
          <span className="text-[11px] font-medium tracking-[0.2em] uppercase text-[#8A8A96]">
            {ready ? "Ready" : "Loading Devices..."}
          </span>
        </div>
      </div>
    </div>
  );
});
