export type Language = "ar" | "en";

export interface MonitorBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface MonitorInfo {
  id: string;
  device_name: string;
  friendly_name: string;
  width: number;
  height: number;
  dpi_scale: number;
  bounds: MonitorBounds;
  is_primary: boolean;
  supports_ddc: boolean;
  current_hardware_brightness: number | null;
  baseline_brightness: number | null;
}

export interface AppSettings {
  enabled: boolean;
  blackout_pct: number;
  hardware_brightness_pct: number;
  hardware_brightness_enabled: boolean;
  linked: boolean;
  target_monitors: string[];
  targets_initialized: boolean;
  show_taskbar_bar: boolean;
  bar_offset_x: number | null;
  hotkey: string;
  language: Language;
}

export interface UiSnapshot {
  settings: AppSettings;
  monitors: MonitorInfo[];
  launch_on_startup: boolean;
  effective_baseline_pct: number;
  hotkey_error: string | null;
}
