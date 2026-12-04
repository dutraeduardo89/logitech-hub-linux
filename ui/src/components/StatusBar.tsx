interface StatusBarProps {
  daemonOnline: boolean;
  activeProfile: string;
  toast: string | null;
}

export function StatusBar({
  daemonOnline,
  activeProfile,
  toast,
}: StatusBarProps) {
  return (
    <footer className="h-7 shrink-0 px-4 bg-[#0A0A0D] border-t border-[#1A1A21] flex items-center justify-between text-[11px] text-[#8A8A96]">
      <div className="flex items-center gap-2.5 min-w-0">
        <span className="flex items-center gap-1.5 font-semibold whitespace-nowrap">
          <span
            className={`w-1.5 h-1.5 rounded-full ${
              daemonOnline ? "bg-[#00E676]" : "bg-[#FF4D6D]"
            }`}
          />
          <span className={daemonOnline ? "text-[#00E676]" : "text-[#FF4D6D]"}>
            {daemonOnline ? "IPC: LIVE" : "IPC: OFFLINE"}
          </span>
        </span>
        {toast && (
          <span className="text-[#9A9AA6] truncate border-l border-[#26262E] pl-2.5">
            {toast}
          </span>
        )}
      </div>
      <div className="flex items-center gap-3 whitespace-nowrap">
        <span>
          Profile:{" "}
          <strong className="text-[#D1D1DA] capitalize">{activeProfile}</strong>
        </span>
      </div>
    </footer>
  );
}
