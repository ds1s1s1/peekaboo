use std::collections::HashMap;
use std::mem::size_of;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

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
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, TranslateMessage, MSG, WM_APP, WM_DESTROY,
    WM_DISPLAYCHANGE, WNDCLASSEXW, WS_POPUP,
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

/// Queries Windows DisplayConfig to map GDI device names (`\\.\DISPLAY1`) to EDID friendly names.
fn query_friendly_monitor_names() -> HashMap<String, String> {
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
            let friendly = wide_buf_to_string(&tgt_name.monitorFriendlyDeviceName);
            if !friendly.is_empty() {
                map.insert(gdi_name, friendly);
            }
        }
    }
    map
}

struct EnumContext {
    friendly_names: HashMap<String, String>,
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
        .friendly_names
        .get(&device_name)
        .cloned()
        .unwrap_or(fallback_name);

    let probe = probe_hmonitor_ddc(hmonitor);
    let baseline = ctx
        .baselines
        .get(&device_name)
        .copied()
        .or(probe.current_pct);

    ctx.results.push(EnumeratedMonitor {
        info: MonitorInfo {
            id: device_name.clone(),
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
            supports_ddc: probe.supports_ddc,
            current_hardware_brightness: probe.current_pct,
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
        friendly_names: query_friendly_monitor_names(),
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
                ctx.map.insert(name, hmonitor);
            }
        }
        TRUE
    }

    let mut ctx = MapCtx {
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
static LAST_DISPLAY_EVENT: Mutex<Option<Instant>> = Mutex::new(None);

unsafe extern "system" fn watcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DISPLAYCHANGE => {
            let should_fire = if let Ok(mut last) = LAST_DISPLAY_EVENT.lock() {
                let now = Instant::now();
                let ok = last
                    .map(|prev| now.duration_since(prev) > Duration::from_millis(250))
                    .unwrap_or(true);
                if ok {
                    *last = Some(now);
                }
                ok
            } else {
                false
            };

            if should_fire {
                if let Ok(guard) = DISPLAY_CHANGE_CB.lock() {
                    if let Some(cb) = guard.as_ref() {
                        cb();
                    }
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
