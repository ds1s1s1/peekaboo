use std::collections::HashMap;
use std::mem::size_of;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer, TranslateMessage, MSG, WM_APP,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_TIMER, WNDCLASSEXW, WS_POPUP,
};

use crate::brightness::{probe_hmonitor_ddc, BrightnessSnapshotStore};
use crate::state::{MonitorBounds, MonitorInfo};

const MONITORINFOF_PRIMARY: u32 = 1;
const WM_WATCHER_STOP: u32 = WM_APP + 77;

#[derive(Debug, Clone)]
pub struct EnumeratedMonitor {
    pub info: MonitorInfo,
    pub hmonitor: isize,
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

struct DisplayTarget {
    friendly_name: String,
    /// `\\?\DISPLAY#<model>#<connection>#...`: stays with the physical display across reboots
    /// and re-ordering, unlike the GDI name.
    device_path: String,
}

/// Queries Windows DisplayConfig for the display behind each GDI device name (`\\.\DISPLAY1`).
fn query_display_targets() -> HashMap<String, DisplayTarget> {
    let mut map = HashMap::new();
    unsafe {
        let mut path_count: u32 = 0;
        let mut mode_count: u32 = 0;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) != 0
            || path_count == 0
        {
            return map;
        }

        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> =
            vec![std::mem::zeroed(); path_count as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> =
            vec![std::mem::zeroed(); mode_count as usize];

        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            std::ptr::null_mut(),
        ) != 0
        {
            return map;
        }

        for path in &paths[..path_count as usize] {
            let mut src_name: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
            src_name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut src_name.header) != 0 {
                continue;
            }
            let gdi_name = wide_buf_to_string(&src_name.viewGdiDeviceName);
            if gdi_name.is_empty() {
                continue;
            }

            let mut tgt_name: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
            tgt_name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut tgt_name.header) != 0 {
                continue;
            }
            // Cloned displays share one GDI name; the first one stands for the group
            map.entry(gdi_name).or_insert_with(|| DisplayTarget {
                friendly_name: wide_buf_to_string(&tgt_name.monitorFriendlyDeviceName),
                device_path: wide_buf_to_string(&tgt_name.monitorDevicePath),
            });
        }
    }
    map
}

/// The id kept in settings: the device path, or the GDI name when Windows does not give one.
fn stable_id(gdi_name: &str, targets: &HashMap<String, DisplayTarget>) -> String {
    match targets.get(gdi_name) {
        Some(t) if !t.device_path.is_empty() => t.device_path.clone(),
        _ => gdi_name.to_string(),
    }
}

struct EnumContext {
    targets: HashMap<String, DisplayTarget>,
    baselines: HashMap<String, u8>,
    results: Vec<EnumeratedMonitor>,
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let ctx = &mut *(lparam as *mut EnumContext);

    let mut info: MONITORINFOEXW = std::mem::zeroed();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _ as *mut _) == 0 {
        return TRUE;
    }

    let device_name = wide_buf_to_string(&info.szDevice);
    let rc = info.monitorInfo.rcMonitor;
    let width = rc.right - rc.left;
    let height = rc.bottom - rc.top;
    let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let dpi_scale = if dpi_x > 0 {
        dpi_x as f32 / 96.0
    } else {
        1.0
    };

    let fallback_name = device_name
        .strip_prefix("\\\\.\\")
        .unwrap_or(&device_name)
        .to_string();
    let friendly_name = ctx
        .targets
        .get(&device_name)
        .map(|t| t.friendly_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback_name);
    let id = stable_id(&device_name, &ctx.targets);

    let current_pct = probe_hmonitor_ddc(hmonitor);
    let baseline = ctx.baselines.get(&id).copied().or(current_pct);

    ctx.results.push(EnumeratedMonitor {
        info: MonitorInfo {
            id,
            device_name,
            friendly_name,
            width,
            height,
            dpi_scale,
            bounds: MonitorBounds {
                x: rc.left,
                y: rc.top,
                width,
                height,
            },
            is_primary,
            // One we have dimmed before does support it, even if it is still waking up
            supports_ddc: baseline.is_some(),
            current_hardware_brightness: current_pct,
            baseline_brightness: baseline,
        },
        hmonitor: hmonitor as isize,
    });

    TRUE
}

/// RAII guard enforcing Per-Monitor V2 DPI awareness for physical-pixel Win32 queries.
pub(crate) struct PerMonitorDpiGuard {
    prev: DPI_AWARENESS_CONTEXT,
}

impl PerMonitorDpiGuard {
    pub(crate) fn enter() -> Self {
        let prev = unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        };
        Self { prev }
    }
}

impl Drop for PerMonitorDpiGuard {
    fn drop(&mut self) {
        if !self.prev.is_null() {
            unsafe {
                let _ = SetThreadDpiAwarenessContext(self.prev);
            }
        }
    }
}

pub fn enumerate_monitors(snapshot_store: &Arc<Mutex<BrightnessSnapshotStore>>) -> Vec<EnumeratedMonitor> {
    let _dpi_guard = PerMonitorDpiGuard::enter();
    let baselines = snapshot_store
        .lock()
        .map(|s| s.baseline_percentages())
        .unwrap_or_default();

    let mut ctx = EnumContext {
        targets: query_display_targets(),
        baselines,
        results: Vec::new(),
    };

    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_monitor_proc),
            &mut ctx as *mut EnumContext as LPARAM,
        );
    }

    // Sort deterministically: secondary monitors left-to-right, primary last or by x coordinate
    ctx.results.sort_by(|a, b| {
        a.info
            .is_primary
            .cmp(&b.info.is_primary)
            .then_with(|| a.info.bounds.x.cmp(&b.info.bounds.x))
            .then_with(|| a.info.id.cmp(&b.info.id))
    });

    ctx.results
}

pub fn find_hmonitors_by_id() -> HashMap<String, HMONITOR> {
    let _dpi_guard = PerMonitorDpiGuard::enter();
    struct MapCtx {
        targets: HashMap<String, DisplayTarget>,
        map: HashMap<String, HMONITOR>,
    }

    unsafe extern "system" fn cb(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = &mut *(lparam as *mut MapCtx);
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _ as *mut _) != 0 {
            let name = wide_buf_to_string(&info.szDevice);
            if !name.is_empty() {
                ctx.map.insert(stable_id(&name, &ctx.targets), hmonitor);
            }
        }
        TRUE
    }

    let mut ctx = MapCtx {
        targets: query_display_targets(),
        map: HashMap::new(),
    };
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(cb),
            &mut ctx as *mut MapCtx as LPARAM,
        );
    }
    ctx.map
}

static DISPLAY_CHANGE_CB: Mutex<Option<Box<dyn Fn() + Send + 'static>>> = Mutex::new(None);
const SETTLE_TIMER: usize = 1;
/// Plugging in, waking up or docking sends several WM_DISPLAYCHANGE messages; act after the last one.
const SETTLE_MS: u32 = 500;

unsafe extern "system" fn watcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DISPLAYCHANGE => {
            SetTimer(hwnd, SETTLE_TIMER, SETTLE_MS, None);
            0
        }
        WM_TIMER if wparam == SETTLE_TIMER => {
            KillTimer(hwnd, SETTLE_TIMER);
            if let Ok(guard) = DISPLAY_CHANGE_CB.lock() {
                if let Some(cb) = guard.as_ref() {
                    cb();
                }
            }
            0
        }
        WM_WATCHER_STOP => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub struct DisplayWatcher {
    hwnd: isize,
    handle: Option<thread::JoinHandle<()>>,
}

impl DisplayWatcher {
    pub fn start<F: Fn() + Send + 'static>(on_change: F) -> Self {
        if let Ok(mut guard) = DISPLAY_CHANGE_CB.lock() {
            *guard = Some(Box::new(on_change));
        }

        let (tx, rx) = std::sync::mpsc::channel::<isize>();
        let handle = thread::Builder::new()
            .name("peekaboo-display-watcher".into())
            .spawn(move || unsafe {
                let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let hinstance = GetModuleHandleW(std::ptr::null());
                let class_name: Vec<u16> = "PeekabooDisplayWatcher\0".encode_utf16().collect();

                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(watcher_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: class_name.as_ptr(),
                    hIconSm: std::ptr::null_mut(),
                };
                RegisterClassExW(&wc);

                // Top-level hidden window receives WM_DISPLAYCHANGE broadcasts
                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinstance,
                    std::ptr::null(),
                );
                let _ = tx.send(hwnd as isize);
                if hwnd.is_null() {
                    return;
                }

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            })
            .ok();

        let hwnd = rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
        Self { hwnd, handle }
    }

    pub fn shutdown(&mut self) {
        if self.hwnd != 0 {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_WATCHER_STOP, 0, 0);
            }
            self.hwnd = 0;
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        if let Ok(mut guard) = DISPLAY_CHANGE_CB.lock() {
            *guard = None;
        }
    }
}

impl Drop for DisplayWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn id_is_the_device_path_and_falls_back_to_the_gdi_name() {
        let target = |device_path: &str| DisplayTarget {
            friendly_name: "Screen".into(),
            device_path: device_path.into(),
        };
        let targets = HashMap::from([
            (r"\\.\DISPLAY1".to_string(), target(r"\\?\DISPLAY#GSM5B09#1")),
            (r"\\.\DISPLAY2".to_string(), target("")),
        ]);
        assert_eq!(stable_id(r"\\.\DISPLAY1", &targets), r"\\?\DISPLAY#GSM5B09#1");
        assert_eq!(stable_id(r"\\.\DISPLAY2", &targets), r"\\.\DISPLAY2");
        assert_eq!(stable_id(r"\\.\DISPLAY3", &targets), r"\\.\DISPLAY3");
    }

    #[test]
    fn a_burst_of_display_changes_causes_one_refresh_after_the_last() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let mut watcher = DisplayWatcher::start(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        // Only to our own hidden window, never broadcast
        let hwnd = watcher.hwnd as HWND;
        for _ in 0..4 {
            unsafe { PostMessageW(hwnd, WM_DISPLAYCHANGE, 32, 0) };
            thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0, "refreshed before the change settled");
        thread::sleep(Duration::from_millis(SETTLE_MS as u64 + 300));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        watcher.shutdown();
    }
}
