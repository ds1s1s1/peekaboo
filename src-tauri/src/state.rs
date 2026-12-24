use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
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

/// Darkest blackout used when it would cover every connected display (a single screen, or the only
/// other one was unplugged), so the way back is always visible.
pub const MAX_BLACKOUT_WITHOUT_CLEAR_DISPLAY: u8 = 75;

pub fn safe_blackout_pct(pct: u8, monitors: &[MonitorInfo], targets: &[String]) -> u8 {
    if monitors.iter().any(|m| !targets.contains(&m.id)) {
        pct
    } else {
        pct.min(MAX_BLACKOUT_WITHOUT_CLEAR_DISPLAY)
    }
}

/// Reconciles persisted target monitor IDs against currently connected displays.
/// Once initialized, preserves an intentionally empty selection across display hot-plugs.
/// A selected display that is unplugged or asleep keeps its place, so it is dimmed again on return.
pub fn reconcile_target_monitors(
    settings: &mut AppSettings,
    monitors: &[MonitorInfo],
) {
    if !settings.targets_initialized {
        settings.target_monitors = default_target_monitors(monitors);
        // With one display there was nothing to choose yet: decide when a second one appears
        settings.targets_initialized = !settings.target_monitors.is_empty();
        return;
    }

    // 1.0.0 stored `\\.\DISPLAY2`, a number Windows hands out again whenever cables or order change
    let mut seen = std::collections::HashSet::new();
    settings.target_monitors = std::mem::take(&mut settings.target_monitors)
        .into_iter()
        .map(|id| match monitors.iter().find(|m| m.device_name == id) {
            Some(m) => m.id.clone(),
            // Already a lasting id, or a display that is not connected right now
            None => id,
        })
        .filter(|id| seen.insert(id.clone()))
        .collect();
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

/// Language picked in the installer, which leaves it next to the executable. Used on the first run.
pub fn installer_language(exe_dir: &Path) -> Option<Language> {
    let raw = fs::read_to_string(exe_dir.join("installer_prefs.json")).ok()?;
    let prefs: serde_json::Value = serde_json::from_str(&raw).ok()?;
    serde_json::from_value(prefs.get("language")?.clone()).ok()
}

pub fn save_settings_to(path: &Path, settings: &AppSettings) -> io::Result<()> {
    write_json_atomic(path, settings)
}

pub fn write_json_atomic(path: &Path, value: &impl Serialize) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(json.as_bytes())?;
    // Without this a power cut can leave an empty file under the final name
    file.sync_all()?;
    drop(file);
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
pub(crate) fn wait_until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("timed out waiting for: {what}");
}

/// A new empty folder under the temp directory for one test.
#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("peekaboo_test_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH1: &str = r"\\?\DISPLAY#GSM5B09#5&1&0&UID4352#{x}";
    const PATH2: &str = r"\\?\DISPLAY#VSC4D3E#5&1&0&UID4353#{x}";

    fn sample_monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                id: PATH1.into(),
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
                id: PATH2.into(),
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
        assert_eq!(targets, vec![PATH2.to_string()]);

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
        assert_eq!(settings.target_monitors, vec![PATH2.to_string()]);

        // User intentionally clears all target monitors
        settings.target_monitors.clear();

        // Subsequent display hot-plug must NOT silently re-select secondary displays
        reconcile_target_monitors(&mut settings, &monitors);
        assert!(settings.target_monitors.is_empty());
    }

    #[test]
    fn unplugged_display_keeps_its_selection() {
        let monitors = sample_monitors();
        let mut settings = AppSettings::default();
        reconcile_target_monitors(&mut settings, &monitors);
        reconcile_target_monitors(&mut settings, &monitors[..1]);
        reconcile_target_monitors(&mut settings, &monitors);
        assert_eq!(settings.target_monitors, vec![PATH2.to_string()]);
    }

    #[test]
    fn selection_follows_the_display_when_windows_renumbers_it() {
        let mut monitors = sample_monitors();
        let mut settings = AppSettings::default();
        reconcile_target_monitors(&mut settings, &monitors);
        monitors[0].device_name = r"\\.\DISPLAY2".into();
        monitors[1].device_name = r"\\.\DISPLAY1".into();
        reconcile_target_monitors(&mut settings, &monitors);
        assert_eq!(settings.target_monitors, vec![PATH2.to_string()]);
    }

    #[test]
    fn display_names_saved_by_1_0_0_are_converted() {
        let mut settings = AppSettings {
            targets_initialized: true,
            target_monitors: [r"\\.\DISPLAY2", r"\\.\DISPLAY9", r"\\.\DISPLAY2"]
                .map(String::from)
                .to_vec(),
            ..Default::default()
        };
        // Updated while undocked: nothing to convert to yet, so the choice waits
        reconcile_target_monitors(&mut settings, &sample_monitors()[..1]);
        assert_eq!(settings.target_monitors, [r"\\.\DISPLAY2", r"\\.\DISPLAY9"]);
        reconcile_target_monitors(&mut settings, &sample_monitors());
        assert_eq!(settings.target_monitors, [PATH2, r"\\.\DISPLAY9"]);
    }

    #[test]
    fn a_second_display_is_selected_when_it_first_appears() {
        let monitors = sample_monitors();
        let mut settings = AppSettings::default();
        reconcile_target_monitors(&mut settings, &monitors[..1]);
        assert!(settings.target_monitors.is_empty());
        reconcile_target_monitors(&mut settings, &monitors);
        assert_eq!(settings.target_monitors, vec![PATH2.to_string()]);
    }

    #[test]
    fn blackout_never_hides_every_display() {
        let monitors = sample_monitors();
        let (first, second) = (PATH1.to_string(), PATH2.to_string());
        assert_eq!(safe_blackout_pct(100, &monitors, std::slice::from_ref(&second)), 100);
        assert_eq!(safe_blackout_pct(100, &monitors, &[first.clone(), second.clone()]), 75);
        assert_eq!(safe_blackout_pct(40, &monitors, &[first.clone(), second.clone()]), 40);
        // One-screen PC that selected its own screen
        assert_eq!(safe_blackout_pct(100, &monitors[..1], &[first]), 75);
        // The clear display was unplugged and only the blacked-out one is left
        assert_eq!(safe_blackout_pct(100, &monitors[1..], &[second]), 75);
    }

    #[test]
    fn baseline_averages_selected_displays_with_ddc_only() {
        let mut monitors = sample_monitors();
        monitors[0].baseline_brightness = Some(40);
        let all = [PATH1.to_string(), PATH2.to_string()];
        assert_eq!(effective_baseline_pct(&monitors, &all), 60);
        monitors[1].supports_ddc = false;
        assert_eq!(effective_baseline_pct(&monitors, &all), 40);
        assert_eq!(effective_baseline_pct(&monitors, &all[1..]), 100);
        assert_eq!(effective_baseline_pct(&monitors, &[]), 100);
    }

    #[test]
    fn unreadable_settings_fall_back_to_defaults_switched_off() {
        let dir = test_dir("bad_settings");
        let path = dir.join("settings.json");
        assert_eq!(load_settings_from(&path), AppSettings::default());
        for bad in ["", "null", "{\"enabled\":", "\0\0\0\0", r#"{"blackout_pct":900}"#] {
            fs::write(&path, bad).unwrap();
            assert_eq!(load_settings_from(&path), AppSettings::default(), "input: {bad:?}");
        }
        assert!(!AppSettings::default().enabled);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn partial_and_out_of_range_settings_are_repaired() {
        let dir = test_dir("partial_settings");
        let path = dir.join("settings.json");
        let hotkey = "x".repeat(65);
        fs::write(
            &path,
            format!(r#"{{"blackout_pct":200,"hotkey":"{hotkey}","language":"en","from_the_future":1}}"#),
        )
        .unwrap();
        let s = load_settings_from(&path);
        assert_eq!(s.blackout_pct, 100);
        assert_eq!(s.hotkey, "Control+Alt+KeyD");
        assert_eq!(s.language, Language::En);
        assert!(s.linked && s.show_taskbar_bar);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn first_run_uses_the_language_picked_in_the_installer() {
        let dir = test_dir("installer_language");
        assert_eq!(installer_language(&dir), None);
        let prefs = dir.join("installer_prefs.json");
        fs::write(&prefs, r#"{"language":"en","desktopShortcut":true}"#).unwrap();
        assert_eq!(installer_language(&dir), Some(Language::En));
        fs::write(&prefs, r#"{"language":"fr"}"#).unwrap();
        assert_eq!(installer_language(&dir), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_json_roundtrip_preserves_values() {
        let tmp_dir = test_dir("roundtrip إعدادات");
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
