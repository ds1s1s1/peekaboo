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
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE;

use crate::brightness::{
    restore_all_now, BrightnessEngine, BrightnessSnapshotStore, WindowsDdc,
};
use crate::dimmer::DimmerEngine;
use crate::monitors::{enumerate_monitors, DisplayWatcher};
use crate::state::{
    apply_blackout_change, apply_brightness_change, effective_baseline_pct, get_launch_on_startup,
    installer_language, load_settings_from, reconcile_target_monitors, safe_blackout_pct,
    save_settings_to, set_launch_on_startup, settings_file_path, AppSettings, Language,
    MonitorBounds, MonitorInfo, UiSnapshot,
};
use crate::taskbar_widget::{
    post_to_running_copy, TaskbarWidget, WidgetEvent, WidgetViewState, WM_WIDGET_OPEN_CONTROLS,
};
use crate::window_fx::{
    apply_clear_glass, apply_flyout_styles, compute_flyout_position, compute_flyout_size,
    probe_taskbar_geometry, FLYOUT_HWND,
};

const FLYOUT_WIDTH_LOGICAL: f64 = 356.0;
const FLYOUT_HEIGHT_LOGICAL: f64 = 552.0;
const FLYOUT_IDLE_DESTROY_SECS: u64 = 15;

// 0xAABBGGRR tint for Flyout Windows Acrylic glass
const FLYOUT_GLASS_TINT: u32 = 0xD815110D;

static GLOBAL_SNAPSHOT_STORE: OnceLock<Arc<Mutex<BrightnessSnapshotStore>>> = OnceLock::new();

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> i32 {
    if let Some(store) = GLOBAL_SNAPSHOT_STORE.get() {
        restore_all_now(store, &WindowsDdc);
    }
    0
}

/// Original brightness levels of dimmed displays, including any left by a copy that was killed.
fn open_snapshot_store() -> BrightnessSnapshotStore {
    match settings_file_path() {
        Some(p) => BrightnessSnapshotStore::with_journal(p.with_file_name("brightness-restore.json")),
        None => BrightnessSnapshotStore::new(),
    }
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
    tray_items: Mutex<Vec<(MenuItem<tauri::Wry>, TrayText)>>,
}

/// A tray menu label in Arabic and English.
type TrayText = (&'static str, &'static str);

const TRAY_TOGGLE: TrayText = ("تشغيل التعتيم أو إيقافه", "Toggle Peekaboo");
const TRAY_BAR: TrayText = ("إظهار الشريط الزجاجي أو إخفاؤه", "Show / Hide Clear Glass Bar");
const TRAY_OPEN: TrayText = ("فتح لوحة التحكم", "Open Controls");
const TRAY_QUIT: TrayText = ("خروج واستعادة السطوع", "Quit (Restore Brightness)");

fn tray_label(text: TrayText, language: Language) -> &'static str {
    match language {
        Language::Ar => text.0,
        Language::En => text.1,
    }
}

impl AppController {
    fn new() -> Self {
        let store = Arc::new(Mutex::new(open_snapshot_store()));
        let _ = GLOBAL_SNAPSHOT_STORE.set(Arc::clone(&store));

        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some(s) = GLOBAL_SNAPSHOT_STORE.get() {
                restore_all_now(s, &WindowsDdc);
            }
            prev_hook(info);
        }));

        unsafe {
            SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
        }

        let mut settings = match settings_file_path() {
            Some(p) if p.exists() => load_settings_from(&p),
            _ => AppSettings {
                language: std::env::current_exe()
                    .ok()
                    .and_then(|exe| installer_language(exe.parent()?))
                    .unwrap_or_default(),
                ..Default::default()
            },
        };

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
            brightness: BrightnessEngine::new(store.clone(), Arc::new(WindowsDdc)),
            snapshot_store: store,
            hotkey_error: Mutex::new(None),
            watcher: Mutex::new(None),
            bar_widget: Mutex::new(None),
            last_persist: Mutex::new(None),
            last_flyout_blur: Mutex::new(None),
            flyout_hide_gen: Arc::new(AtomicU64::new(0)),
            quitting: Arc::new(AtomicBool::new(false)),
            tray_items: Mutex::new(Vec::new()),
        };

        controller.apply_outputs();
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

    fn apply_outputs(&self) {
        // Held until the end, so changes from different threads reach the engines in order
        let Ok(monitors) = self.monitors.lock() else {
            return;
        };
        let settings = match self.settings.lock() {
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

        self.dimmer.update(
            overlay_targets,
            settings.enabled,
            safe_blackout_pct(settings.blackout_pct, &monitors, &settings.target_monitors),
        );

        // Does nothing for displays that were not dimmed. Covers one that was deselected while it
        // was unplugged and has just come back.
        let deselected = monitors.iter().filter(|m| !target_set.contains(m.id.as_str()));
        self.brightness.restore_monitors(deselected.map(|m| m.id.clone()).collect());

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

        if let Ok(mut mon_guard) = self.monitors.lock() {
            *mon_guard = fresh.clone();
        }
        if let Ok(mut set_guard) = self.settings.lock() {
            reconcile_target_monitors(&mut set_guard, &fresh);
        }

        self.apply_outputs();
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
        // First, so that nothing below can keep the displays dimmed
        self.brightness.shutdown();
        self.dimmer.shutdown();
        // Taken out of the lock before waiting: their threads use the same lock while they finish
        let widget = self.bar_widget.lock().ok().and_then(|mut g| g.take());
        if let Some(widget) = widget {
            widget.shutdown();
        }
        let watcher = self.watcher.lock().ok().and_then(|mut g| g.take());
        if let Some(mut watcher) = watcher {
            watcher.shutdown();
        }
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

/// The shortcut to give up once `new` is registered.
fn replaced_shortcut(new: Shortcut, previous: Option<&str>) -> Option<Shortcut> {
    previous
        .and_then(|p| parse_hotkey_shortcut(p).ok())
        .filter(|old| *old != new)
}

/// Registers `combo` first and only then drops the old one, so a combo that is taken by another
/// app does not leave the user without any.
fn register_global_hotkey(app: &AppHandle, combo: &str, previous: Option<&str>) -> Result<(), String> {
    let shortcut = parse_hotkey_shortcut(combo)?;
    let gs = app.global_shortcut();
    if gs.is_registered(shortcut) {
        return Ok(());
    }
    gs.on_shortcut(shortcut, |app_handle, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            let ctrl = app_handle.state::<AppController>();
            if let Ok(mut s) = ctrl.settings.lock() {
                s.enabled = !s.enabled;
            }
            ctrl.apply_outputs();
            ctrl.persist_settings();
            ctrl.emit_snapshot(app_handle);
        }
    })
    .map_err(|e| format!("Could not register '{combo}': {e}"))?;
    if let Some(old) = replaced_shortcut(shortcut, previous) {
        let _ = gs.unregister(old);
    }
    Ok(())
}

fn position_flyout_window(flyout: &WebviewWindow) {
    let geom = probe_taskbar_geometry();
    let (w, h) = compute_flyout_size(&geom, FLYOUT_WIDTH_LOGICAL, FLYOUT_HEIGHT_LOGICAL);
    let (x, y) = compute_flyout_position(&geom, w, h);
    let _ = flyout.set_size(PhysicalSize::new(w as u32, h as u32));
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
            FLYOUT_HWND.store(hwnd as isize, Ordering::Relaxed);
        }
        position_flyout_window(&flyout);

        let flyout_clone = flyout.clone();
        let app_for_blur = app.clone();
        flyout.on_window_event(move |event| {
            if let WindowEvent::Destroyed = event {
                FLYOUT_HWND.store(0, Ordering::Relaxed);
            }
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
    ctrl.apply_outputs();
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
        let next = (s.blackout_pct as i16).saturating_add(delta).clamp(0, 100) as u8;
        apply_blackout_change(&mut s, next, baseline);
        if next > 0 && !s.enabled {
            s.enabled = true;
        }
    }
    ctrl.apply_outputs();
    ctrl.persist_settings_throttled();
    ctrl.emit_snapshot(app)
}

#[tauri::command]
fn get_state(ctrl: tauri::State<'_, AppController>) -> UiSnapshot {
    ctrl.snapshot()
}

/// Off the UI thread: asking every display over DDC/CI can take seconds.
#[tauri::command(async)]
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
    ctrl.apply_outputs();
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
    ctrl.apply_outputs();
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
    ctrl.apply_outputs();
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
    ctrl.apply_outputs();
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

    if let Ok(mut s) = ctrl.settings.lock() {
        if let Some(pos) = s.target_monitors.iter().position(|id| id == &monitor_id) {
            s.target_monitors.remove(pos);
        } else if valid_monitor {
            s.target_monitors.push(monitor_id);
        }
        s.targets_initialized = true;
    }
    ctrl.apply_outputs();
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
    if let Ok(items) = ctrl.tray_items.lock() {
        for (item, text) in items.iter() {
            let _ = item.set_text(tray_label(*text, language));
        }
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
    let previous = ctrl.settings.lock().ok().map(|s| s.hotkey.clone());
    register_global_hotkey(&app, trimmed, previous.as_deref())?;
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
    // Used by the uninstaller: closes the running copy the normal way, which restores brightness
    if std::env::args().any(|a| a == "--quit") {
        post_to_running_copy(WM_CLOSE);
        for _ in 0..100 {
            if acquire_single_instance_mutex() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Does nothing after a normal exit; one that was killed or hangs left displays dimmed
        restore_all_now(&Mutex::new(open_snapshot_store()), &WindowsDdc);
        return;
    }

    // Enable Per-Monitor V2 DPI awareness BEFORE initial monitor enumeration
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    if !acquire_single_instance_mutex() {
        post_to_running_copy(WM_WIDGET_OPEN_CONTROLS);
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
                    c.apply_outputs();
                    c.persist_settings();
                    c.emit_snapshot(&widget_handle);
                }
                WidgetEvent::SetBlackout(pct) => {
                    let _ = apply_blackout_pct(&widget_handle, pct);
                }
                WidgetEvent::AdjustDelta(delta) => {
                    let _ = apply_quick_delta_internal(&widget_handle, delta);
                }
                WidgetEvent::ToggleFlyout | WidgetEvent::OpenFlyout => {
                    let force_open = matches!(event, WidgetEvent::OpenFlyout);
                    let h = widget_handle.clone();
                    let _ = widget_handle.run_on_main_thread(move || {
                        toggle_flyout_window(&h, force_open);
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
            let (hotkey, language) = ctrl
                .settings
                .lock()
                .map(|s| (s.hotkey.clone(), s.language))
                .unwrap_or_else(|_| (AppSettings::default().hotkey, Language::default()));
            if let Err(err) = register_global_hotkey(&handle, &hotkey, None) {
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
            let item = |id: &str, text: TrayText| {
                MenuItem::with_id(app, id, tray_label(text, language), true, None::<&str>)
            };
            let toggle_item = item("toggle", TRAY_TOGGLE)?;
            let bar_item = item("bar", TRAY_BAR)?;
            let open_item = item("open", TRAY_OPEN)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit_item = item("quit", TRAY_QUIT)?;
            let menu =
                Menu::with_items(app, &[&toggle_item, &bar_item, &open_item, &sep, &quit_item])?;
            if let Ok(mut items) = ctrl.tray_items.lock() {
                *items = vec![
                    (toggle_item, TRAY_TOGGLE),
                    (bar_item, TRAY_BAR),
                    (open_item, TRAY_OPEN),
                    (quit_item, TRAY_QUIT),
                ];
            }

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
                        c.apply_outputs();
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
        for bad in ["", "+", "Control+Alt", "Control+Alt+KeyDD", "None"] {
            assert!(parse_hotkey_shortcut(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn every_hotkey_the_controls_can_record_is_accepted() {
        // Same list as buildPhysicalHotkey in src/i18n.ts
        let keys = ('A'..='Z')
            .map(|c| format!("Key{c}"))
            .chain((0..=9).map(|n| format!("Digit{n}")))
            .chain((1..=12).map(|n| format!("F{n}")))
            .chain(["Space", "Backquote", "Minus", "Equal"].map(String::from));
        for key in keys {
            for mods in ["Control", "Alt", "Meta", "Control+Alt+Shift"] {
                let combo = format!("{mods}+{key}");
                assert!(parse_hotkey_shortcut(&combo).is_ok(), "{combo}");
            }
        }
    }

    #[test]
    fn recording_the_same_hotkey_again_keeps_it() {
        let new = parse_hotkey_shortcut("Control+Alt+KeyD").unwrap();
        assert_eq!(replaced_shortcut(new, Some("Control+Alt+KeyD")), None);
        assert_eq!(replaced_shortcut(new, None), None);
        assert_eq!(replaced_shortcut(new, Some("broken")), None);
        let old = parse_hotkey_shortcut("Alt+F9").unwrap();
        assert_eq!(replaced_shortcut(new, Some("Alt+F9")), Some(old));
    }

    #[test]
    fn tray_menu_has_both_languages() {
        for text in [TRAY_TOGGLE, TRAY_BAR, TRAY_OPEN, TRAY_QUIT] {
            let arabic = tray_label(text, Language::Ar);
            assert!(arabic.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)), "{arabic}");
            assert!(tray_label(text, Language::En).is_ascii());
        }
    }

    #[test]
    #[ignore = "asks the real displays over DDC/CI (read only)"]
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
