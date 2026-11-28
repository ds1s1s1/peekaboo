use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Ar,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: String,
    pub device_name: String,
    pub friendly_name: String,
    pub width: i32,
    pub height: i32,
    pub dpi_scale: f32,
    pub bounds: MonitorBounds,
    pub is_primary: bool,
    pub supports_ddc: bool,
    pub current_hardware_brightness: Option<u8>,
    pub baseline_brightness: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub enabled: bool,
    pub blackout_pct: u8,
    pub hardware_brightness_pct: u8,
    pub hardware_brightness_enabled: bool,
    pub linked: bool,
    pub target_monitors: Vec<String>,
    pub targets_initialized: bool,
    pub show_taskbar_bar: bool,
    pub bar_offset_x: Option<i32>,
    pub hotkey: String,
    pub language: Language,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            blackout_pct: 75,
            hardware_brightness_pct: 25,
            hardware_brightness_enabled: true,
            linked: true,
            target_monitors: Vec::new(),
            targets_initialized: false,
            show_taskbar_bar: true,
            bar_offset_x: None,
            hotkey: "Control+Alt+KeyD".to_string(),
            language: Language::Ar,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSnapshot {
    pub settings: AppSettings,
    pub monitors: Vec<MonitorInfo>,
    pub launch_on_startup: bool,
    pub effective_baseline_pct: u8,
    pub hotkey_error: Option<String>,
}

/// Maps 0..=100 blackout percentage to Win32 layered window alpha 0..=255.
pub fn pct_to_alpha(pct: u8) -> u8 {
    let clamped = pct.min(100) as u16;
    ((clamped * 255 + 50) / 100) as u8
}

/// In linked ("مع بعض") mode: as blackout increases 0% -> 100%, hardware backlight
/// scales proportionally from the monitor's baseline down to 0%.
pub fn linked_brightness_from_dim(blackout_pct: u8, baseline_pct: u8) -> u8 {
    let dim = blackout_pct.min(100) as u32;
    let base = baseline_pct.min(100) as u32;
    ((base * (100 - dim) + 50) / 100).min(100) as u8
}

/// Inverse linked calculation: moving hardware brightness computes the matching blackout %.
pub fn linked_blackout_from_brightness(brightness_pct: u8, baseline_pct: u8) -> u8 {
    let base = baseline_pct.min(100) as u32;
    let bright = brightness_pct.min(100) as u32;
    if base == 0 {
        return if bright == 0 { 100 } else { 0 };
    }
    let clamped = bright.min(base);
    (((base - clamped) * 100 + (base / 2)) / base).min(100) as u8
}

/// Applies a change to blackout percentage, syncing hardware brightness when `linked == true`.
pub fn apply_blackout_change(settings: &mut AppSettings, blackout_pct: u8, baseline_pct: u8) {
    let clamped = blackout_pct.min(100);
    settings.blackout_pct = clamped;
    if settings.linked {
        settings.hardware_brightness_pct = linked_brightness_from_dim(clamped, baseline_pct);
    }
}

/// Applies a change to hardware brightness percentage, syncing blackout when `linked == true`.
pub fn apply_brightness_change(settings: &mut AppSettings, brightness_pct: u8, baseline_pct: u8) {
    let clamped = brightness_pct.min(100);
    settings.hardware_brightness_pct = clamped;
    if settings.linked {
        settings.blackout_pct = linked_blackout_from_brightness(clamped, baseline_pct);
    }
}

/// Auto-selects all non-primary monitors by default.
/// On single-monitor systems returns empty so we never black out the sole screen unprompted.
pub fn default_target_monitors(monitors: &[MonitorInfo]) -> Vec<String> {
    monitors
        .iter()
        .filter(|m| !m.is_primary)
        .map(|m| m.id.clone())
        .collect()
}

/// Reconciles persisted target monitor IDs against currently connected displays.
/// Once initialized, preserves an intentionally empty selection across display hot-plugs.
pub fn reconcile_target_monitors(
    settings: &mut AppSettings,
    monitors: &[MonitorInfo],
) {
    if !settings.targets_initialized {
        settings.target_monitors = default_target_monitors(monitors);
        settings.targets_initialized = true;
        return;
    }

    let valid_ids: std::collections::HashSet<&str> =
        monitors.iter().map(|m| m.id.as_str()).collect();
    settings
        .target_monitors
        .retain(|id| valid_ids.contains(id.as_str()));
}

/// Computes the representative baseline brightness (0..=100) for targeted DDC-capable monitors.
pub fn effective_baseline_pct(monitors: &[MonitorInfo], targets: &[String]) -> u8 {
    let target_set: std::collections::HashSet<&str> =
        targets.iter().map(|s| s.as_str()).collect();

    let mut sum: u32 = 0;
    let mut count: u32 = 0;
    for m in monitors {
        if target_set.contains(m.id.as_str()) && m.supports_ddc {
            if let Some(b) = m.baseline_brightness.or(m.current_hardware_brightness) {
                sum += b.min(100) as u32;
                count += 1;
            }
        }
    }
    (sum + count / 2)
        .checked_div(count)
        .map(|v| v.min(100) as u8)
        .unwrap_or(100)
}

pub fn settings_file_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("Peekaboo").join("settings.json"))
}

pub fn load_settings_from(path: &Path) -> AppSettings {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<AppSettings>(&raw)
            .map(sanitize_settings)
            .unwrap_or_default(),
        Err(_) => AppSettings::default(),
    }
}

pub fn sanitize_settings(mut s: AppSettings) -> AppSettings {
    s.blackout_pct = s.blackout_pct.min(100);
    s.hardware_brightness_pct = s.hardware_brightness_pct.min(100);
    if s.hotkey.trim().is_empty() || s.hotkey.len() > 64 {
        s.hotkey = AppSettings::default().hotkey;
    }
    s
}

pub fn save_settings_to(path: &Path, settings: &AppSettings) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE_NAME: &str = "Peekaboo";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn get_launch_on_startup() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };

    let subkey = to_wide_null(RUN_SUBKEY);
    let value_name = to_wide_null(RUN_VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();

    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut data_type: u32 = 0;
        let mut data_len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut data_type,
            std::ptr::null_mut(),
            &mut data_len,
        );
        RegCloseKey(hkey);
        status == 0 && data_len > 2
    }
}

pub fn set_launch_on_startup(enabled: bool) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_WRITE, REG_SZ,
    };

    let subkey = to_wide_null(RUN_SUBKEY);
    let value_name = to_wide_null(RUN_VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();

    unsafe {
        let open_res = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if open_res != 0 {
            return Err(format!("Failed to open HKCU Run key (code {open_res})"));
        }

        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
            let quoted = format!("\"{}\"", exe.display());
            let wide = to_wide_null(&quoted);
            let byte_len = (wide.len() * std::mem::size_of::<u16>()) as u32;
            let set_res = RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr() as *const u8,
                byte_len,
            );
            if set_res == 0 {
                Ok(())
            } else {
                Err(format!("Failed to write startup entry (code {set_res})"))
            }
        } else {
            let del_res = RegDeleteValueW(hkey, value_name.as_ptr());
            // ERROR_FILE_NOT_FOUND (2) is fine when disabling
            if del_res == 0 || del_res == 2 {
                Ok(())
            } else {
                Err(format!("Failed to remove startup entry (code {del_res})"))
            }
        };

        RegCloseKey(hkey);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                id: "\\\\.\\DISPLAY1".into(),
                device_name: "\\\\.\\DISPLAY1".into(),
                friendly_name: "LG ULTRAGEAR".into(),
                width: 2560,
                height: 1440,
                dpi_scale: 1.0,
                bounds: MonitorBounds {
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                is_primary: true,
                supports_ddc: true,
                current_hardware_brightness: Some(80),
                baseline_brightness: Some(80),
            },
            MonitorInfo {
                id: "\\\\.\\DISPLAY2".into(),
                device_name: "\\\\.\\DISPLAY2".into(),
                friendly_name: "VX2458 series".into(),
                width: 1920,
                height: 1080,
                dpi_scale: 1.0,
                bounds: MonitorBounds {
                    x: 2560,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
                is_primary: false,
                supports_ddc: true,
                current_hardware_brightness: Some(80),
                baseline_brightness: Some(80),
            },
        ]
    }

    #[test]
    fn alpha_mapping_covers_full_range() {
        assert_eq!(pct_to_alpha(0), 0);
        assert_eq!(pct_to_alpha(50), 128);
        assert_eq!(pct_to_alpha(85), 217);
        assert_eq!(pct_to_alpha(100), 255);
        assert_eq!(pct_to_alpha(150), 255);
    }

    #[test]
    fn linked_mode_syncs_proportionally_both_directions() {
        assert_eq!(linked_brightness_from_dim(0, 80), 80);
        assert_eq!(linked_brightness_from_dim(50, 80), 40);
        assert_eq!(linked_brightness_from_dim(100, 80), 0);

        assert_eq!(linked_blackout_from_brightness(80, 80), 0);
        assert_eq!(linked_blackout_from_brightness(40, 80), 50);
        assert_eq!(linked_blackout_from_brightness(0, 80), 100);
        assert_eq!(linked_blackout_from_brightness(0, 0), 100);

        let mut s = AppSettings {
            linked: true,
            ..Default::default()
        };
        apply_blackout_change(&mut s, 60, 80);
        assert_eq!(s.blackout_pct, 60);
        assert_eq!(s.hardware_brightness_pct, 32);

        apply_brightness_change(&mut s, 20, 80);
        assert_eq!(s.hardware_brightness_pct, 20);
        assert_eq!(s.blackout_pct, 75);
    }

    #[test]
    fn unlinked_mode_moves_sliders_independently() {
        let mut s = AppSettings {
            linked: false,
            blackout_pct: 65,
            hardware_brightness_pct: 20,
            ..Default::default()
        };
        apply_blackout_change(&mut s, 85, 80);
        assert_eq!(s.blackout_pct, 85);
        assert_eq!(s.hardware_brightness_pct, 20);

        apply_brightness_change(&mut s, 10, 80);
        assert_eq!(s.blackout_pct, 85);
        assert_eq!(s.hardware_brightness_pct, 10);
    }

    #[test]
    fn monitor_filtering_selects_secondary_only_by_default() {
        let monitors = sample_monitors();
        let targets = default_target_monitors(&monitors);
        assert_eq!(targets, vec!["\\\\.\\DISPLAY2".to_string()]);

        let single = vec![monitors[0].clone()];
        assert!(default_target_monitors(&single).is_empty());
    }

    #[test]
    fn empty_target_selection_persists_across_hotplug() {
        let monitors = sample_monitors();
        let mut settings = AppSettings::default();

        // First run auto-selects secondary monitor
        reconcile_target_monitors(&mut settings, &monitors);
        assert!(settings.targets_initialized);
        assert_eq!(settings.target_monitors, vec!["\\\\.\\DISPLAY2".to_string()]);

        // User intentionally clears all target monitors
        settings.target_monitors.clear();

        // Subsequent display hot-plug must NOT silently re-select secondary displays
        reconcile_target_monitors(&mut settings, &monitors);
        assert!(settings.target_monitors.is_empty());
    }

    #[test]
    fn settings_json_roundtrip_preserves_values() {
        let tmp_dir = std::env::temp_dir().join(format!("peekaboo_test_{}", std::process::id()));
        let path = tmp_dir.join("settings.json");

        let original = AppSettings {
            enabled: true,
            blackout_pct: 65,
            hardware_brightness_pct: 20,
            hardware_brightness_enabled: true,
            linked: false,
            target_monitors: vec!["\\\\.\\DISPLAY2".into()],
            targets_initialized: true,
            show_taskbar_bar: true,
            bar_offset_x: Some(420),
            hotkey: "Control+Alt+KeyP".into(),
            language: Language::En,
        };

        save_settings_to(&path, &original).expect("save settings");
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, original);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
