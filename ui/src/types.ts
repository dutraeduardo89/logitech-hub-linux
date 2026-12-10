import g403Img from "./assets/devices/g403.webp";
import g733Img from "./assets/devices/g733.webp";
import genericHeadsetImg from "./assets/devices/generic-headset.svg";
import genericKeyboardImg from "./assets/devices/generic-keyboard.svg";
import genericMouseImg from "./assets/devices/generic-mouse.svg";

export type ChargingState = "discharging" | "charging" | "full" | "unknown";

export type UiDensity = "comfortable" | "compact";

export interface UiPreferences {
  accent: string;
  density: UiDensity;
}

export const DEFAULT_UI_PREFERENCES: UiPreferences = {
  accent: "#00B8FC",
  density: "comfortable",
};

export type RgbEffect =
  | "fixed"
  | "breathing"
  | "cycle"
  | "battery_reactive"
  | "off";

export type DeviceCategory =
  | "mouse"
  | "headset"
  | "keyboard"
  | "webcam"
  | "other";

export type ConnectionKind = "lightspeed" | "usb";

export interface BatteryState {
  percentage: number | null;
  voltage_mv: number | null;
  charging: ChargingState;
  estimated_minutes: number | null;
  estimated_charge_minutes?: number | null;
}

export interface RgbConfig {
  enabled: boolean;
  effect: RgbEffect;
  color_hex: string;
  speed: number;
  battery_reactive: boolean;
  brightness?: number;
  sync_zones?: boolean;
  secondary_color_hex?: string | null;
}

export interface G733State {
  connected: boolean;
  usb_charging_connected?: boolean;
  battery: BatteryState;
  sidetone: number | null;
  inactive_timeout_min: number | null;
  rgb: RgbConfig;
}

export interface ButtonMapping {
  index: number;
  action: string;
}

export interface G403State {
  connected: boolean;
  dpi_stages: number[];
  active_dpi: number | null;
  polling_rate_hz: number | null;
  active_profile: number | null;
  available_profiles?: number[];
  rgb: RgbConfig;
  buttons: ButtonMapping[];
}

export interface AudioNode {
  id: number;
  name: string;
  is_default: boolean;
}

export interface AudioState {
  output_volume: number | null;
  output_muted: boolean;
  input_volume: number | null;
  input_muted: boolean;
  outputs: AudioNode[];
  inputs: AudioNode[];
  pipewire_available?: boolean;
  easyeffects_available?: boolean;
  active_eq_preset?: string | null;
  eq_presets?: string[];
  warning?: string | null;
}

export interface NotificationSettings {
  enabled: boolean;
  thresholds: number[];
  notify_full: boolean;
  notify_power_events: boolean;
}

/** Single rule mapping an active application matcher to a target profile. */
export interface AutoProfileRule {
  app_matcher: string;
  profile_name: string;
  enabled: boolean;
}

/** Auto-Profile Switching preferences and ordered rule list. */
export interface AutoProfileSettings {
  enabled: boolean;
  rules: AutoProfileRule[];
}

export interface DetectedDevice {
  id: string;
  name: string;
  vid: string;
  pid: string;
  category: DeviceCategory;
  connection: ConnectionKind;
  image_key: string;
  online: boolean;
  capabilities: string[];
}

export interface DeviceStatus {
  g733: G733State;
  g403: G403State;
  audio: AudioState;
  notifications: NotificationSettings;
  auto_profile: AutoProfileSettings;
  devices: DetectedDevice[];
  active_auto_app: string | null;
  sync_lightsync_devices?: boolean;
  active_profile: string;
}

export interface SnapshotDto {
  daemon_online: boolean;
  status: DeviceStatus;
  profiles: string[];
  error: string | null;
}

export interface AppInfoDto {
  version: string;
  socket_path: string;
  config_path: string;
}

export interface ExportConfigResult {
  path: string;
  toml: string;
}

export type IpcCommand =
  | { type: "ping" }
  | { type: "get_status" }
  | { type: "set_g733_sidetone"; level: number }
  | { type: "set_g733_inactive_timeout"; minutes: number }
  | { type: "set_g403_dpi"; dpi: number }
  | { type: "set_g403_dpi_stages"; stages: number[] }
  | { type: "set_g403_polling_rate"; rate_hz: number }
  | { type: "set_g403_profile"; index: number }
  | { type: "set_g403_button"; index: number; action: string }
  | { type: "set_rgb"; device: string; config: RgbConfig }
  | {
      type: "set_sync_lightsync_devices";
      enabled: boolean;
      source_device?: string | null;
    }
  | { type: "load_profile"; name: string }
  | { type: "set_output_volume"; volume: number }
  | { type: "set_output_mute"; muted: boolean }
  | { type: "toggle_output_mute" }
  | { type: "set_input_volume"; volume: number }
  | { type: "set_input_mute"; muted: boolean }
  | { type: "toggle_input_mute" }
  | { type: "set_eq_preset"; preset: string | null }
  | { type: "set_default_output"; id: number }
  | { type: "set_default_input"; id: number }
  | { type: "update_notification_settings"; settings: NotificationSettings }
  | { type: "update_auto_profile_settings"; settings: AutoProfileSettings }
  | { type: "export_config" }
  | { type: "import_config"; toml_data: string }
  | { type: "reset_defaults" };

export function deviceImageUrl(imageKey: string): string {
  switch (imageKey) {
    case "g403":
      return g403Img;
    case "g733":
    case "g733-usb":
    case "0ab6":
      return g733Img;
    case "generic-headset":
      return genericHeadsetImg;
    case "generic-keyboard":
      return genericKeyboardImg;
    default:
      return genericMouseImg;
  }
}

export function formatRemainingTime(minutes: number | null): string {
  if (minutes === null || minutes === undefined) return "Estimating...";
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return h > 0 ? `~${h}h ${m}m left` : `~${m}m left`;
}

export function formatTimeToFull(minutes: number | null): string {
  if (minutes === null || minutes === undefined) return "Charging via USB-C";
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return h > 0 ? `~${h}h ${m}m to full` : `~${m}m to full`;
}

export function formatBatteryStatus(battery: BatteryState): string {
  if (battery.charging === "full") return "Fully Charged";
  if (battery.charging === "charging") {
    return formatTimeToFull(
      battery.estimated_charge_minutes ?? battery.estimated_minutes
    );
  }
  return formatRemainingTime(battery.estimated_minutes);
}

export function formatActionLabel(action: string): string {
  switch (action) {
    case "button 1":
      return "Primary Click";
    case "button 2":
      return "Secondary Click";
    case "button 3":
      return "Middle Click";
    case "button 4":
      return "Back";
    case "button 5":
      return "Forward";
    case "dpi_cycle_up":
      return "DPI Cycle Up";
    case "dpi_cycle_down":
      return "DPI Cycle Down";
    case "disabled":
      return "Disabled";
    default:
      return action;
  }
}

export const DEFAULT_DEVICE_STATUS: DeviceStatus = {
  g733: {
    connected: false,
    usb_charging_connected: false,
    battery: {
      percentage: null,
      voltage_mv: null,
      charging: "unknown",
      estimated_minutes: null,
      estimated_charge_minutes: null,
    },
    sidetone: null,
    inactive_timeout_min: null,
    rgb: {
      enabled: true,
      effect: "fixed",
      color_hex: "#00B8FC",
      speed: 5,
      battery_reactive: false,
      brightness: 100,
      sync_zones: true,
      secondary_color_hex: null,
    },
  },
  g403: {
    connected: false,
    dpi_stages: [400, 800, 1600, 3200],
    active_dpi: 800,
    polling_rate_hz: 1000,
    active_profile: 0,
    available_profiles: [0],
    rgb: {
      enabled: true,
      effect: "fixed",
      color_hex: "#00B8FC",
      speed: 5,
      battery_reactive: false,
      brightness: 100,
      sync_zones: true,
      secondary_color_hex: null,
    },
    buttons: [
      { index: 0, action: "button 1" },
      { index: 1, action: "button 2" },
      { index: 2, action: "button 3" },
      { index: 3, action: "button 4" },
      { index: 4, action: "button 5" },
      { index: 5, action: "dpi_cycle_up" },
    ],
  },
  audio: {
    output_volume: null,
    output_muted: false,
    input_volume: null,
    input_muted: false,
    outputs: [],
    inputs: [],
  },
  notifications: {
    enabled: true,
    thresholds: [75, 50, 25, 10, 5],
    notify_full: true,
    notify_power_events: true,
  },
  auto_profile: {
    enabled: false,
    rules: [],
  },
  devices: [],
  active_auto_app: null,
  sync_lightsync_devices: false,
  active_profile: "default",
};
