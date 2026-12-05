import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  DEFAULT_DEVICE_STATUS,
  type DeviceStatus,
  type IpcCommand,
  type SnapshotDto,
} from "./types";

function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function getSnapshot(): Promise<SnapshotDto> {
  if (!isTauri()) {
    return {
      daemon_online: false,
      status: DEFAULT_DEVICE_STATUS,
      profiles: ["default", "gaming", "work"],
      error: "Running outside Tauri runtime",
    };
  }
  return invoke<SnapshotDto>("get_snapshot");
}

export async function dispatchIpc(command: IpcCommand): Promise<string> {
  if (!isTauri()) {
    throw new Error("Tauri runtime unavailable");
  }
  return invoke<string>("dispatch_ipc", { command });
}

export async function exportProfileToFile(name: string): Promise<string> {
  if (!isTauri()) {
    throw new Error("Tauri runtime unavailable");
  }
  return invoke<string>("export_profile_to_file", { name });
}

export async function importProfileFromFile(path: string): Promise<string> {
  if (!isTauri()) {
    throw new Error("Tauri runtime unavailable");
  }
  return invoke<string>("import_profile_from_file", { path });
}

export async function getStartupStatus(): Promise<boolean> {
  if (!isTauri()) {
    return false;
  }
  return invoke<boolean>("get_startup_status");
}

export async function setStartupEnabled(enabled: boolean): Promise<boolean> {
  if (!isTauri()) {
    return enabled;
  }
  return invoke<boolean>("set_startup_enabled", { enabled });
}

export async function subscribePushEvents(
  onStatus: (status: DeviceStatus) => void,
  onConnection: (online: boolean) => void
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  const unlistenStatus = await listen<DeviceStatus>("device-status", (ev) => {
    onStatus(ev.payload);
  });
  const unlistenConn = await listen<boolean>("daemon-online", (ev) => {
    onConnection(ev.payload);
  });
  return () => {
    unlistenStatus();
    unlistenConn();
  };
}
