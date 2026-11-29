pub mod brightness;
pub mod dimmer;
pub mod monitors;
pub mod state;
pub mod taskbar_widget;
pub mod window_fx;

use std::collections::HashSet;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, RunEvent, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use crate::brightness::{restore_all_now, BrightnessEngine, BrightnessSnapshotStore};
use crate::dimmer::DimmerEngine;
use crate::monitors::{enumerate_monitors, DisplayWatcher};
use crate::state::{
    apply_blackout_change, apply_brightness_change, effective_baseline_pct, get_launch_on_startup,
    load_settings_from, reconcile_target_monitors, save_settings_to, set_launch_on_startup,
    settings_file_path, AppSettings, Language, MonitorBounds, MonitorInfo, UiSnapshot,
};
use crate::taskbar_widget::{TaskbarWidget, WidgetEvent, WidgetViewState};
use crate::window_fx::{
    apply_clear_glass, apply_flyout_styles, compute_flyout_position, probe_taskbar_geometry,
};

const FLYOUT_WIDTH_LOGICAL: f64 = 356.0;
const FLYOUT_HEIGHT_LOGICAL: f64 = 544.0;
const FLYOUT_IDLE_DESTROY_SECS: u64 = 15;

// 0xAABBGGRR tint for Flyout Windows Acrylic glass
const FLYOUT_GLASS_TINT: u32 = 0xD815110D;

static GLOBAL_SNAPSHOT_STORE: OnceLock<Arc<Mutex<BrightnessSnapshotStore>>> = OnceLock::new();

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> i32 {
    if let Some(store) = GLOBAL_SNAPSHOT_STORE.get() {
        restore_all_now(store);
    }
    0
}

pub struct AppController {
    settings: Mutex<AppSettings>,
    monitors: Mutex<Vec<MonitorInfo>>,
    dimmer: DimmerEngine,
    brightness: BrightnessEngine,
    snapshot_store: Arc<Mutex<BrightnessSnapshotStore>>,
    hotkey_error: Mutex<Option<String>>,
    watcher: Mutex<Option<DisplayWatcher>>,
    bar_widget: Mutex<Option<TaskbarWidget>>,
    last_persist: Mutex<Option<Instant>>,
    last_flyout_blur: Mutex<Option<Instant>>,
    flyout_hide_gen: Arc<AtomicU64>,
    quitting: Arc<AtomicBool>,
}

impl AppController {
    fn new() -> Self {
        let store = Arc::new(Mutex::new(BrightnessSnapshotStore::new()));
        let _ = GLOBAL_SNAPSHOT_STORE.set(Arc::clone(&store));

        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some(s) = GLOBAL_SNAPSHOT_STORE.get() {
                restore_all_now(s);
            }
            prev_hook(info);
        }));

        unsafe {
            SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
        }

        let mut settings = settings_file_path()
            .map(|p| load_settings_from(&p))
            .unwrap_or_default();

        let enumerated = enumerate_monitors(&store);
        let monitors: Vec<MonitorInfo> = enumerated.into_iter().map(|m| m.info).collect();
        reconcile_target_monitors(&mut settings, &monitors);

        let baseline = effective_baseline_pct(&monitors, &settings.target_monitors);
        if settings.linked {
            settings.hardware_brightness_pct =
                state::linked_brightness_from_dim(settings.blackout_pct, baseline);
        }

        let controller = Self {
            settings: Mutex::new(settings),
            monitors: Mutex::new(monitors),
            dimmer: DimmerEngine::new(),
            brightness: BrightnessEngine::new(store.clone()),
            snapshot_store: store,
            hotkey_error: Mutex::new(None),
            watcher: Mutex::new(None),
            bar_widget: Mutex::new(None),
            last_persist: Mutex::new(None),
            last_flyout_blur: Mutex::new(None),
            flyout_hide_gen: Arc::new(AtomicU64::new(0)),
            quitting: Arc::new(AtomicBool::new(false)),
        };

        controller.apply_outputs(None);
        controller
    }

    fn widget_view(&self) -> WidgetViewState {
        self.settings
            .lock()
            .map(|s| WidgetViewState {
                visible: s.show_taskbar_bar,
                enabled: s.enabled,
                blackout_pct: s.blackout_pct,
                linked: s.linked,
                bar_offset_x: s.bar_offset_x,
            })
            .unwrap_or(WidgetViewState {
                visible: true,
                enabled: false,
                blackout_pct: 75,
                linked: true,
                bar_offset_x: None,
            })
    }

    fn sync_bar_widget(&self) {
        let view = self.widget_view();
        if let Ok(guard) = self.bar_widget.lock() {
            if let Some(widget) = guard.as_ref() {
                widget.sync(view);
            }
        }
    }

    fn snapshot(&self) -> UiSnapshot {
        let settings = self.settings.lock().map(|g| g.clone()).unwrap_or_default();
        let monitors = self.monitors.lock().map(|g| g.clone()).unwrap_or_default();
        let baseline = effective_baseline_pct(&monitors, &settings.target_monitors);
        let hotkey_error = self.hotkey_error.lock().ok().and_then(|g| g.clone());
        UiSnapshot {
            settings,
            monitors,
            launch_on_startup: get_launch_on_startup(),
            effective_baseline_pct: baseline,
            hotkey_error,
        }
    }

    fn persist_settings(&self) {
        if let (Some(path), Ok(settings)) = (settings_file_path(), self.settings.lock()) {
            let _ = save_settings_to(&path, &settings);
            if let Ok(mut last) = self.last_persist.lock() {
                *last = Some(Instant::now());
            }
        }
    }

    fn persist_settings_throttled(&self) {
        let should_write = self
            .last_persist
            .lock()
            .map(|g| {
                g.map(|prev| prev.elapsed() >= Duration::from_millis(250))
                    .unwrap_or(true)
            })
            .unwrap_or(true);
        if should_write {
            self.persist_settings();
        }
    }

    fn apply_outputs(&self, removed_monitor_ids: Option<Vec<String>>) {
        let settings = match self.settings.lock() {
            Ok(g) => g.clone(),
            Err(_) => return,
        };
        let monitors = match self.monitors.lock() {
            Ok(g) => g.clone(),
            Err(_) => return,
        };

        let target_set: HashSet<&str> = settings
            .target_monitors
            .iter()
            .map(|s| s.as_str())
            .collect();

        let overlay_targets: Vec<(String, MonitorBounds)> = monitors
            .iter()
            .filter(|m| target_set.contains(m.id.as_str()))
            .map(|m| (m.id.clone(), m.bounds))
            .collect();

        self.dimmer
            .update(overlay_targets, settings.enabled, settings.blackout_pct);

        if let Some(removed) = removed_monitor_ids {
            if !removed.is_empty() {
                self.brightness.restore_monitors(removed);
            }
        }

        if !settings.enabled || !settings.hardware_brightness_enabled {
            self.brightness.restore_all_async();
            return;
        }

        let ddc_targets: Vec<(String, u8)> = monitors
            .iter()
            .filter(|m| m.supports_ddc && target_set.contains(m.id.as_str()))
            .map(|m| {
                let pct = if settings.linked {
                    let base = m
                        .baseline_brightness
                        .or(m.current_hardware_brightness)
                        .unwrap_or(100);
                    state::linked_brightness_from_dim(settings.blackout_pct, base)
                } else {
                    settings.hardware_brightness_pct
                };
                (m.id.clone(), pct)
            })
            .collect();

        if ddc_targets.is_empty() {
            self.brightness.restore_all_async();
        } else {
            self.brightness.set_targets(ddc_targets);
        }
    }

    fn emit_snapshot(&self, app: &AppHandle) -> UiSnapshot {
        self.sync_bar_widget();
        let snap = self.snapshot();
        if app.get_webview_window("flyout").is_some() {
            let _ = app.emit("peekaboo://state", &snap);
        }
        snap
    }

    fn refresh_monitors(&self, app: &AppHandle) -> UiSnapshot {
        let fresh: Vec<MonitorInfo> = enumerate_monitors(&self.snapshot_store)
            .into_iter()
            .map(|m| m.info)
            .collect();

        let prev_targets: HashSet<String> = self
            .settings
            .lock()
            .map(|s| s.target_monitors.iter().cloned().collect())
            .unwrap_or_default();

        if let Ok(mut mon_guard) = self.monitors.lock() {
            *mon_guard = fresh.clone();
        }
        if let Ok(mut set_guard) = self.settings.lock() {
            reconcile_target_monitors(&mut set_guard, &fresh);
        }

        let new_targets: HashSet<String> = self
            .settings
            .lock()
            .map(|s| s.target_monitors.iter().cloned().collect())
            .unwrap_or_default();

        let removed: Vec<String> = prev_targets.difference(&new_targets).cloned().collect();
        self.apply_outputs(Some(removed));
        self.persist_settings();
        if let Ok(guard) = self.bar_widget.lock() {
            if let Some(widget) = guard.as_ref() {
                widget.reposition();
            }
        }
        self.emit_snapshot(app)
    }

    fn cleanup_and_restore(&self) {
        self.persist_settings();
        if let Ok(mut b) = self.bar_widget.lock() {
            if let Some(widget) = b.take() {
                widget.shutdown();
            }
        }
        if let Ok(mut w) = self.watcher.lock() {
            if let Some(mut watcher) = w.take() {
                watcher.shutdown();
            }
        }
        self.dimmer.shutdown();
        self.brightness.restore_all_sync();
        self.brightness.shutdown();
    }
}

/// Converts physical KeyboardEvent.code combo (e.g. "Control+Alt+KeyD") into a Tauri Shortcut.
pub fn parse_hotkey_shortcut(combo: &str) -> Result<Shortcut, String> {
    let normalized = combo
        .split('+')
        .map(|part| match part.trim() {
            "Control" | "ControlLeft" | "ControlRight" => "Ctrl",
            "Meta" | "MetaLeft" | "MetaRight" => "Super",
            "ShiftLeft" | "ShiftRight" => "Shift",
            "AltLeft" | "AltRight" => "Alt",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("+");

    Shortcut::from_str(&normalized).map_err(|e| format!("Invalid shortcut '{combo}': {e}"))
}

fn register_global_hotkey(app: &AppHandle, combo: &str) -> Result<(), String> {
    let shortcut = parse_hotkey_shortcut(combo)?;
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    gs.on_shortcut(shortcut, |app_handle, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            let ctrl = app_handle.state::<AppController>();
            if let Ok(mut s) = ctrl.settings.lock() {
                s.enabled = !s.enabled;
            }
            ctrl.apply_outputs(None);
            ctrl.persist_settings();
            ctrl.emit_snapshot(app_handle);
        }
    })
    .map_err(|e| format!("Could not register '{combo}': {e}"))
}

fn physical_window_size(
    win: &WebviewWindow,
    logical_w: f64,
    logical_h: f64,
    scale: f64,
) -> (i32, i32) {
    if let Ok(sz) = win.outer_size() {
        if sz.width > 0 && sz.height > 0 {
            return (sz.width as i32, sz.height as i32);
        }
    }
    (
        (logical_w * scale).round() as i32,
        (logical_h * scale).round() as i32,
    )
}

fn position_flyout_window(flyout: &WebviewWindow) {
    let geom = probe_taskbar_geometry();
    let (phys_w, phys_h) = physical_window_size(
        flyout,
        FLYOUT_WIDTH_LOGICAL,
        FLYOUT_HEIGHT_LOGICAL,
        geom.dpi_scale,
    );
    let (x, y) = compute_flyout_position(&geom, phys_w, phys_h);
    let _ = flyout.set_position(PhysicalPosition::new(x, y));
}

fn schedule_flyout_idle_destroy(app: &AppHandle) {
    let ctrl = app.state::<AppController>();
    let gen = ctrl.flyout_hide_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let gen_ref = Arc::clone(&ctrl.flyout_hide_gen);
    let quitting = Arc::clone(&ctrl.quitting);
    let handle = app.clone();

    let _ = std::thread::Builder::new()
        .name("peekaboo-flyout-reaper".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(FLYOUT_IDLE_DESTROY_SECS));
            if quitting.load(Ordering::Relaxed) {
                return;
            }
            if gen_ref.load(Ordering::SeqCst) != gen {
                return;
            }
            if let Some(flyout) = handle.get_webview_window("flyout") {
                if !flyout.is_visible().unwrap_or(false) {
                    let _ = flyout.destroy();
                }
            }
        });
}

fn hide_and_schedule_flyout(app: &AppHandle, flyout: &WebviewWindow) {
    let _ = flyout.hide();
    schedule_flyout_idle_destroy(app);
}

fn ensure_and_show_flyout(app: &AppHandle) {
    let ctrl = app.state::<AppController>();
    // Cancel any pending idle WebView2 destruction
    ctrl.flyout_hide_gen.fetch_add(1, Ordering::SeqCst);

    if let Some(flyout) = app.get_webview_window("flyout") {
        position_flyout_window(&flyout);
        let _ = flyout.show();
        position_flyout_window(&flyout);
        let _ = flyout.set_focus();
        return;
    }

    let handle_for_load = app.clone();
    let builder = WebviewWindowBuilder::new(
        app,
        "flyout",
        WebviewUrl::App("index.html?view=flyout".into()),
    )
    .title("Peekaboo")
    .inner_size(FLYOUT_WIDTH_LOGICAL, FLYOUT_HEIGHT_LOGICAL)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(false)
    .visible(false)
    .on_page_load(move |win, payload| {
        if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
            position_flyout_window(&win);
            let _ = win.show();
            position_flyout_window(&win);
            let _ = win.set_focus();
            let c = handle_for_load.state::<AppController>();
            let _ = c.emit_snapshot(&handle_for_load);
        }
    });

    if let Ok(flyout) = builder.build() {
        if let Ok(raw) = flyout.hwnd() {
            let hwnd = raw.0 as HWND;
            apply_flyout_styles(hwnd);
            apply_clear_glass(hwnd, FLYOUT_GLASS_TINT);
        }
        position_flyout_window(&flyout);

        let flyout_clone = flyout.clone();
        let app_for_blur = app.clone();
        flyout.on_window_event(move |event| {
            if let WindowEvent::Focused(false) = event {
                if let Ok(mut guard) = app_for_blur
                    .state::<AppController>()
                    .last_flyout_blur
                    .lock()
                {
                    *guard = Some(Instant::now());
                }
                hide_and_schedule_flyout(&app_for_blur, &flyout_clone);
            }
        });
    }
}

fn toggle_flyout_window(app: &AppHandle, force_open: bool) {
    let ctrl = app.state::<AppController>();
    if let Some(flyout) = app.get_webview_window("flyout") {
        let is_visible = flyout.is_visible().unwrap_or(false);
        if is_visible && !force_open {
            hide_and_schedule_flyout(app, &flyout);
            return;
        }
    }

    if !force_open {
        let recently_blurred = ctrl
            .last_flyout_blur
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|t| t.elapsed() < Duration::from_millis(220))
            .unwrap_or(false);
        if recently_blurred {
            return;
        }
    }

    ensure_and_show_flyout(app);
}

fn request_clean_exit(app: &AppHandle) {
    let ctrl = app.state::<AppController>();
    if ctrl.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = app.remove_tray_by_id("peekaboo-tray");
    if let Some(flyout) = app.get_webview_window("flyout") {
        let _ = flyout.destroy();
    }
    ctrl.cleanup_and_restore();
    app.exit(0);
}

fn apply_blackout_pct(app: &AppHandle, pct: u8) -> UiSnapshot {
    let ctrl = app.state::<AppController>();
    let baseline = {
        let monitors = ctrl.monitors.lock().map(|g| g.clone()).unwrap_or_default();
        let targets = ctrl
            .settings
            .lock()
            .map(|s| s.target_monitors.clone())
            .unwrap_or_default();
        effective_baseline_pct(&monitors, &targets)
    };
    if let Ok(mut s) = ctrl.settings.lock() {
        apply_blackout_change(&mut s, pct, baseline);
        if pct > 0 && !s.enabled {
            s.enabled = true;
        }
    }
    ctrl.apply_outputs(None);
    ctrl.persist_settings_throttled();
    ctrl.emit_snapshot(app)
}

fn apply_quick_delta_internal(app: &AppHandle, delta: i16) -> UiSnapshot {
    let ctrl = app.state::<AppController>();
    let baseline = {
        let monitors = ctrl.monitors.lock().map(|g| g.clone()).unwrap_or_default();
        let targets = ctrl
            .settings
            .lock()
            .map(|s| s.target_monitors.clone())
            .unwrap_or_default();
        effective_baseline_pct(&monitors, &targets)
    };
    if let Ok(mut s) = ctrl.settings.lock() {
        let next = (s.blackout_pct as i16 + delta).clamp(0, 100) as u8;
        apply_blackout_change(&mut s, next, baseline);
        if next > 0 && !s.enabled {
            s.enabled = true;
        }
    }
    ctrl.apply_outputs(None);
    ctrl.persist_settings_throttled();
    ctrl.emit_snapshot(app)
}

#[tauri::command]
fn get_state(ctrl: tauri::State<'_, AppController>) -> UiSnapshot {
    ctrl.snapshot()
}

#[tauri::command]
fn refresh_monitors_cmd(app: AppHandle, ctrl: tauri::State<'_, AppController>) -> UiSnapshot {
    ctrl.refresh_monitors(&app)
}

#[tauri::command]
fn set_enabled(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    enabled: bool,
) -> UiSnapshot {
    if let Ok(mut s) = ctrl.settings.lock() {
        s.enabled = enabled;
    }
    ctrl.apply_outputs(None);
    ctrl.persist_settings();
    ctrl.emit_snapshot(&app)
}

#[tauri::command]
fn set_blackout(app: AppHandle, pct: u8) -> UiSnapshot {
    apply_blackout_pct(&app, pct)
}

#[tauri::command]
fn set_hardware_brightness(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    pct: u8,
) -> UiSnapshot {
    let baseline = {
        let monitors = ctrl.monitors.lock().map(|g| g.clone()).unwrap_or_default();
        let targets = ctrl
            .settings
            .lock()
            .map(|s| s.target_monitors.clone())
            .unwrap_or_default();
        effective_baseline_pct(&monitors, &targets)
    };
    if let Ok(mut s) = ctrl.settings.lock() {
        apply_brightness_change(&mut s, pct, baseline);
        if s.hardware_brightness_enabled && !s.enabled {
            s.enabled = true;
        }
    }
    ctrl.apply_outputs(None);
    ctrl.persist_settings_throttled();
    ctrl.emit_snapshot(&app)
}

#[tauri::command]
fn adjust_quick_delta(app: AppHandle, delta: i16) -> UiSnapshot {
    apply_quick_delta_internal(&app, delta)
}

#[tauri::command]
fn set_linked(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    linked: bool,
) -> UiSnapshot {
    let baseline = {
        let monitors = ctrl.monitors.lock().map(|g| g.clone()).unwrap_or_default();
        let targets = ctrl
            .settings
            .lock()
            .map(|s| s.target_monitors.clone())
            .unwrap_or_default();
        effective_baseline_pct(&monitors, &targets)
    };
    if let Ok(mut s) = ctrl.settings.lock() {
        s.linked = linked;
        if linked {
            s.hardware_brightness_pct =
                state::linked_brightness_from_dim(s.blackout_pct, baseline);
        }
    }
    ctrl.apply_outputs(None);
    ctrl.persist_settings();
    ctrl.emit_snapshot(&app)
}

#[tauri::command]
fn set_hardware_brightness_enabled(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    enabled: bool,
) -> UiSnapshot {
    if let Ok(mut s) = ctrl.settings.lock() {
        s.hardware_brightness_enabled = enabled;
    }
    ctrl.apply_outputs(None);
    ctrl.persist_settings();
    ctrl.emit_snapshot(&app)
}

#[tauri::command]
fn toggle_target_monitor(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    monitor_id: String,
) -> UiSnapshot {
    let valid_monitor = ctrl
        .monitors
        .lock()
        .map(|mons| mons.iter().any(|m| m.id == monitor_id))
        .unwrap_or(false);

    let mut removed = Vec::new();
    if let Ok(mut s) = ctrl.settings.lock() {
        if let Some(pos) = s.target_monitors.iter().position(|id| id == &monitor_id) {
            s.target_monitors.remove(pos);
            removed.push(monitor_id);
        } else if valid_monitor {
            s.target_monitors.push(monitor_id);
        }
        s.targets_initialized = true;
    }
    ctrl.apply_outputs(Some(removed));
    ctrl.persist_settings();
    ctrl.emit_snapshot(&app)
}

#[tauri::command]
fn set_language(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    language: Language,
) -> UiSnapshot {
    if let Ok(mut s) = ctrl.settings.lock() {
        s.language = language;
    }
    ctrl.persist_settings();
    ctrl.emit_snapshot(&app)
}

#[tauri::command]
fn set_show_taskbar_bar(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    show: bool,
) -> UiSnapshot {
    if let Ok(mut s) = ctrl.settings.lock() {
        s.show_taskbar_bar = show;
    }
    ctrl.persist_settings();
    ctrl.emit_snapshot(&app)
}

#[tauri::command]
fn set_hotkey(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    hotkey: String,
) -> Result<UiSnapshot, String> {
    let trimmed = hotkey.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("Invalid shortcut length".to_string());
    }
    register_global_hotkey(&app, trimmed)?;
    if let Ok(mut s) = ctrl.settings.lock() {
        s.hotkey = trimmed.to_string();
    }
    if let Ok(mut err) = ctrl.hotkey_error.lock() {
        *err = None;
    }
    ctrl.persist_settings();
    Ok(ctrl.emit_snapshot(&app))
}

#[tauri::command]
fn set_startup_enabled(
    app: AppHandle,
    ctrl: tauri::State<'_, AppController>,
    enabled: bool,
) -> Result<UiSnapshot, String> {
    set_launch_on_startup(enabled)?;
    Ok(ctrl.emit_snapshot(&app))
}

#[tauri::command]
fn toggle_flyout(app: AppHandle) {
    toggle_flyout_window(&app, false);
}

#[tauri::command]
fn hide_flyout(app: AppHandle) {
    if let Some(flyout) = app.get_webview_window("flyout") {
        hide_and_schedule_flyout(&app, &flyout);
    }
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    request_clean_exit(&app);
}

fn acquire_single_instance_mutex() -> bool {
    let name: Vec<u16> = "Local\\PeekabooDimmerSingleInstance\0"
        .encode_utf16()
        .collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            return false;
        }
        true
    }
}

pub fn run() {
    // Enable Per-Monitor V2 DPI awareness BEFORE initial monitor enumeration
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    if !acquire_single_instance_mutex() {
        return;
    }

    let controller = AppController::new();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(controller)
        .invoke_handler(tauri::generate_handler![
            get_state,
            refresh_monitors_cmd,
            set_enabled,
            set_blackout,
            set_hardware_brightness,
            adjust_quick_delta,
            set_linked,
            set_hardware_brightness_enabled,
            toggle_target_monitor,
            set_language,
            set_show_taskbar_bar,
            set_hotkey,
            set_startup_enabled,
            toggle_flyout,
            hide_flyout,
            quit_app,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let ctrl = app.state::<AppController>();

            // Start zero-WebView2 native Rust layered Win32 inline taskbar widget
            let widget_handle = handle.clone();
            let widget = TaskbarWidget::start(ctrl.widget_view(), move |event| match event {
                WidgetEvent::ToggleEnabled => {
                    let c = widget_handle.state::<AppController>();
                    if let Ok(mut s) = c.settings.lock() {
                        s.enabled = !s.enabled;
                    }
                    c.apply_outputs(None);
                    c.persist_settings();
                    c.emit_snapshot(&widget_handle);
                }
                WidgetEvent::SetBlackout(pct) => {
                    let _ = apply_blackout_pct(&widget_handle, pct);
                }
                WidgetEvent::AdjustDelta(delta) => {
                    let _ = apply_quick_delta_internal(&widget_handle, delta);
                }
                WidgetEvent::ToggleFlyout => {
                    let h = widget_handle.clone();
                    let _ = widget_handle.run_on_main_thread(move || {
                        toggle_flyout_window(&h, false);
                    });
                }
                WidgetEvent::SaveOffsetX(offset) => {
                    let c = widget_handle.state::<AppController>();
                    if let Ok(mut s) = c.settings.lock() {
                        s.bar_offset_x = Some(offset);
                    }
                    c.persist_settings();
                }
                WidgetEvent::ResetOffsetX => {
                    let c = widget_handle.state::<AppController>();
                    if let Ok(mut s) = c.settings.lock() {
                        s.bar_offset_x = None;
                    }
                    c.persist_settings();
                }
                WidgetEvent::RequestQuit => {
                    let h = widget_handle.clone();
                    let _ = widget_handle.run_on_main_thread(move || {
                        request_clean_exit(&h);
                    });
                }
            });
            if let Ok(mut guard) = ctrl.bar_widget.lock() {
                *guard = Some(widget);
            }

            // Register global hotkey
            let hotkey = ctrl
                .settings
                .lock()
                .map(|s| s.hotkey.clone())
                .unwrap_or_else(|_| AppSettings::default().hotkey);
            if let Err(err) = register_global_hotkey(&handle, &hotkey) {
                if let Ok(mut guard) = ctrl.hotkey_error.lock() {
                    *guard = Some(err);
                }
            }

            // Start hot-plug monitor watcher
            let watch_handle = handle.clone();
            let watcher = DisplayWatcher::start(move || {
                let ctrl_state = watch_handle.state::<AppController>();
                let _ = ctrl_state.refresh_monitors(&watch_handle);
            });
            if let Ok(mut guard) = ctrl.watcher.lock() {
                *guard = Some(watcher);
            }

            // Build System Tray icon & menu
            let toggle_item =
                MenuItem::with_id(app, "toggle", "Toggle Peekaboo", true, None::<&str>)?;
            let bar_item = MenuItem::with_id(
                app,
                "bar",
                "Show / Hide Clear Glass Bar",
                true,
                None::<&str>,
            )?;
            let open_item =
                MenuItem::with_id(app, "open", "Open Controls", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit_item = MenuItem::with_id(
                app,
                "quit",
                "Quit (Restore Brightness)",
                true,
                None::<&str>,
            )?;
            let menu =
                Menu::with_items(app, &[&toggle_item, &bar_item, &open_item, &sep, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::with_id("peekaboo-tray")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .tooltip("Peekaboo")
                .on_menu_event(|app_handle, event| match event.id.as_ref() {
                    "toggle" => {
                        let c = app_handle.state::<AppController>();
                        if let Ok(mut s) = c.settings.lock() {
                            s.enabled = !s.enabled;
                        }
                        c.apply_outputs(None);
                        c.persist_settings();
                        c.emit_snapshot(app_handle);
                    }
                    "bar" => {
                        let c = app_handle.state::<AppController>();
                        if let Ok(mut s) = c.settings.lock() {
                            s.show_taskbar_bar = !s.show_taskbar_bar;
                        }
                        c.persist_settings();
                        c.emit_snapshot(app_handle);
                    }
                    "open" => {
                        toggle_flyout_window(app_handle, true);
                    }
                    "quit" => {
                        request_clean_exit(app_handle);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_flyout_window(tray.app_handle(), false);
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            tray_builder.build(app)?;

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Failed to build Peekaboo application");

    app.run(|app_handle, event| match event {
        RunEvent::ExitRequested { api, .. } => {
            let ctrl = app_handle.state::<AppController>();
            if !ctrl.quitting.load(Ordering::Relaxed) {
                // Keep tray + native taskbar widget alive after lazy Flyout WebView2 destroys itself
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            let _ = app_handle.remove_tray_by_id("peekaboo-tray");
            let ctrl = app_handle.state::<AppController>();
            ctrl.cleanup_and_restore();
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_parser_accepts_physical_codes() {
        assert!(parse_hotkey_shortcut("Control+Alt+KeyD").is_ok());
        assert!(parse_hotkey_shortcut("Control+Shift+Digit1").is_ok());
        assert!(parse_hotkey_shortcut("Alt+F9").is_ok());
    }

    #[test]
    fn live_monitor_enumeration_does_not_panic() {
        let store = Arc::new(Mutex::new(BrightnessSnapshotStore::new()));
        let mons = enumerate_monitors(&store);
        for m in &mons {
            println!(
                "MONITOR: id={} name='{}' res={}x{} dpi={:.2} primary={} ddc={} brightness={:?}",
                m.info.id,
                m.info.friendly_name,
                m.info.width,
                m.info.height,
                m.info.dpi_scale,
                m.info.is_primary,
                m.info.supports_ddc,
                m.info.current_hardware_brightness
            );
        }
        assert!(!mons.is_empty(), "Expected at least one connected display");
    }
}
