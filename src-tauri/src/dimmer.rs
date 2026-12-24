use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, FillRect, GetMonitorInfoW, GetStockObject, InvalidateRect,
    MonitorFromWindow, BLACK_BRUSH, HBRUSH, HDC, MONITORINFO, MONITOR_DEFAULTTONULL, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, GetWindowRect, IsWindowVisible, PostMessageW, PostQuitMessage,
    RegisterClassExW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, LWA_ALPHA,
    MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND,
    WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::state::{pct_to_alpha, MonitorBounds};
use crate::window_fx::raise_own_windows;

const WM_DIMMER_WAKE: u32 = WM_APP + 11;

#[derive(Debug, Clone)]
enum DimmerCmd {
    Apply {
        targets: Vec<(String, MonitorBounds)>,
        enabled: bool,
        blackout_pct: u8,
    },
    Shutdown,
}

struct WorkerState {
    rx: Receiver<DimmerCmd>,
    overlays: HashMap<String, HWND>,
    class_name: Vec<u16>,
    hinstance: windows_sys::Win32::Foundation::HMODULE,
}

/// Applies exact physical monitor bounds in two passes so Windows never leaves the window
/// scaled at a different monitor's DPI after crossing mixed-DPI boundaries (e.g. 100% -> 150% 4K).
unsafe fn position_overlay_physical(hwnd: HWND, b: MonitorBounds, show: bool) {
    let base_flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    SetWindowPos(hwnd, HWND_TOPMOST, b.x, b.y, b.width, b.height, base_flags);
    let final_flags = if show {
        base_flags | SWP_SHOWWINDOW
    } else {
        base_flags
    };
    SetWindowPos(hwnd, HWND_TOPMOST, b.x, b.y, b.width, b.height, final_flags);
    InvalidateRect(hwnd, std::ptr::null(), 1);
}

/// True when the overlay is already shown over exactly this display.
unsafe fn overlay_in_place(hwnd: HWND, b: MonitorBounds) -> bool {
    let mut rc: RECT = std::mem::zeroed();
    IsWindowVisible(hwnd) != 0
        && GetWindowRect(hwnd, &mut rc) != 0
        && (rc.left, rc.top) == (b.x, b.y)
        && (rc.right - rc.left, rc.bottom - rc.top) == (b.width, b.height)
}

unsafe fn resync_overlay_to_monitor(hwnd: HWND) {
    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
    if hmon.is_null() {
        // Its display is gone. Never slide the blackout onto another one.
        ShowWindow(hwnd, SW_HIDE);
        return;
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(hmon, &mut mi) != 0 {
        let rc = mi.rcMonitor;
        let bounds = MonitorBounds {
            x: rc.left,
            y: rc.top,
            width: rc.right - rc.left,
            height: rc.bottom - rc.top,
        };
        position_overlay_physical(hwnd, bounds, false);
    }
}

unsafe extern "system" fn overlay_surface_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            let mut rc: RECT = std::mem::zeroed();
            if GetClientRect(hwnd, &mut rc) != 0 {
                FillRect(hdc, &rc, GetStockObject(BLACK_BRUSH) as HBRUSH);
            }
            1
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let mut rc: RECT = std::mem::zeroed();
                if GetClientRect(hwnd, &mut rc) != 0 {
                    FillRect(hdc, &rc, GetStockObject(BLACK_BRUSH) as HBRUSH);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            resync_overlay_to_monitor(hwnd);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn ensure_overlay(state: &mut WorkerState, monitor_id: &str, b: MonitorBounds) -> Option<HWND> {
    if let Some(&hwnd) = state.overlays.get(monitor_id) {
        return Some(hwnd);
    }

    let ex_style = WS_EX_LAYERED
        | WS_EX_TRANSPARENT
        | WS_EX_TOPMOST
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE;

    let hwnd = CreateWindowExW(
        ex_style,
        state.class_name.as_ptr(),
        state.class_name.as_ptr(),
        WS_POPUP,
        b.x,
        b.y,
        b.width,
        b.height,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        state.hinstance,
        std::ptr::null(),
    );

    if hwnd.is_null() {
        return None;
    }

    // Start at alpha 0 and enforce exact physical monitor rect before ever showing
    SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA);
    position_overlay_physical(hwnd, b, false);
    state.overlays.insert(monitor_id.to_string(), hwnd);
    Some(hwnd)
}

unsafe fn apply_command(state: &mut WorkerState, cmd: DimmerCmd) -> bool {
    match cmd {
        DimmerCmd::Apply {
            targets,
            enabled,
            blackout_pct,
        } => {
            let alpha = pct_to_alpha(blackout_pct);
            let active_ids: HashSet<&str> = targets.iter().map(|(id, _)| id.as_str()).collect();

            // Destroy overlays for monitors no longer targeted
            let stale: Vec<String> = state
                .overlays
                .keys()
                .filter(|k| !active_ids.contains(k.as_str()))
                .cloned()
                .collect();
            for id in stale {
                if let Some(hwnd) = state.overlays.remove(&id) {
                    DestroyWindow(hwnd);
                }
            }

            if !enabled || alpha == 0 {
                // Hide completely for 0% DWM overhead
                for &hwnd in state.overlays.values() {
                    ShowWindow(hwnd, SW_HIDE);
                }
                return true;
            }

            for (id, bounds) in targets {
                if let Some(hwnd) = ensure_overlay(state, &id, bounds) {
                    SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
                    if overlay_in_place(hwnd, bounds) {
                        SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                        );
                    } else {
                        position_overlay_physical(hwnd, bounds, true);
                    }
                }
            }
            raise_own_windows();
            true
        }
        DimmerCmd::Shutdown => {
            for (_, hwnd) in state.overlays.drain() {
                DestroyWindow(hwnd);
            }
            false
        }
    }
}

unsafe extern "system" fn ctrl_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DIMMER_WAKE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize;
            if ptr != 0 {
                let state = &mut *(ptr as *mut WorkerState);
                // Drain queued commands and coalesce rapid Apply calls
                let mut latest_apply: Option<DimmerCmd> = None;
                let mut should_shutdown = false;
                while let Ok(cmd) = state.rx.try_recv() {
                    match cmd {
                        DimmerCmd::Shutdown => {
                            should_shutdown = true;
                            break;
                        }
                        other => latest_apply = Some(other),
                    }
                }
                if should_shutdown {
                    let _ = apply_command(state, DimmerCmd::Shutdown);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    DestroyWindow(hwnd);
                    return 0;
                }
                if let Some(cmd) = latest_apply {
                    let _ = apply_command(state, cmd);
                }
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub struct DimmerEngine {
    tx: Sender<DimmerCmd>,
    ctrl_hwnd: Arc<Mutex<isize>>,
    handle: Mutex<Option<thread::JoinHandle<()>>>,
}

impl DimmerEngine {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<DimmerCmd>();
        let (ready_tx, ready_rx) = mpsc::channel::<isize>();

        let handle = thread::Builder::new()
            .name("peekaboo-win32-dimmer".into())
            .spawn(move || unsafe {
                // Critical: enforce Per-Monitor V2 DPI awareness on this worker thread before creating any HWND
                let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

                let hinstance = GetModuleHandleW(std::ptr::null());
                let overlay_class: Vec<u16> = "PeekabooBlackoutOverlay\0".encode_utf16().collect();
                let ctrl_class: Vec<u16> = "PeekabooBlackoutCtrl\0".encode_utf16().collect();

                let overlay_wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(overlay_surface_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: overlay_class.as_ptr(),
                    hIconSm: std::ptr::null_mut(),
                };
                RegisterClassExW(&overlay_wc);

                let ctrl_wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(ctrl_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: ctrl_class.as_ptr(),
                    hIconSm: std::ptr::null_mut(),
                };
                RegisterClassExW(&ctrl_wc);

                let ctrl_hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    ctrl_class.as_ptr(),
                    ctrl_class.as_ptr(),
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

                let mut state = Box::new(WorkerState {
                    rx,
                    overlays: HashMap::new(),
                    class_name: overlay_class,
                    hinstance,
                });

                if !ctrl_hwnd.is_null() {
                    SetWindowLongPtrW(
                        ctrl_hwnd,
                        GWLP_USERDATA,
                        (&mut *state as *mut WorkerState) as isize,
                    );
                }

                let _ = ready_tx.send(ctrl_hwnd as isize);

                if !ctrl_hwnd.is_null() {
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    SetWindowLongPtrW(ctrl_hwnd, GWLP_USERDATA, 0);
                }

                for (_, hwnd) in state.overlays.drain() {
                    DestroyWindow(hwnd);
                }
            })
            .ok();

        let hwnd = ready_rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
        Self {
            tx,
            ctrl_hwnd: Arc::new(Mutex::new(hwnd)),
            handle: Mutex::new(handle),
        }
    }

    pub fn update(&self, targets: Vec<(String, MonitorBounds)>, enabled: bool, blackout_pct: u8) {
        let _ = self.tx.send(DimmerCmd::Apply {
            targets,
            enabled,
            blackout_pct: blackout_pct.min(100),
        });
        self.wake();
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(DimmerCmd::Shutdown);
        self.wake();
        if let Ok(mut h) = self.handle.lock() {
            if let Some(join) = h.take() {
                let _ = join.join();
            }
        }
        if let Ok(mut guard) = self.ctrl_hwnd.lock() {
            *guard = 0;
        }
    }

    fn wake(&self) {
        if let Ok(guard) = self.ctrl_hwnd.lock() {
            let hwnd = *guard;
            if hwnd != 0 {
                unsafe {
                    PostMessageW(hwnd as HWND, WM_DIMMER_WAKE, 0, 0);
                }
            }
        }
    }
}

impl Default for DimmerEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DimmerEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::wait_until;
    use crate::window_fx::WIDGET_HWND;
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetLayeredWindowAttributes, GetWindow, GetWindowThreadProcessId, PeekMessageW,
        GW_HWNDPREV, PM_REMOVE, WS_VISIBLE,
    };

    // 4x4 pixels in the corner at 1% black: enough to check real windows without covering anything
    const SPOT: MonitorBounds = MonitorBounds { x: 0, y: 0, width: 4, height: 4 };

    /// (window, rect, alpha, visible) of every overlay in this process.
    fn overlays() -> Vec<(HWND, MonitorBounds, u8, bool)> {
        let class: Vec<u16> = "PeekabooBlackoutOverlay\0".encode_utf16().collect();
        let mut found = Vec::new();
        let mut hwnd: HWND = std::ptr::null_mut();
        unsafe {
            loop {
                hwnd = FindWindowExW(std::ptr::null_mut(), hwnd, class.as_ptr(), std::ptr::null());
                if hwnd.is_null() {
                    return found;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid != std::process::id() {
                    continue;
                }
                let mut rc: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut rc);
                let mut alpha = 0u8;
                GetLayeredWindowAttributes(hwnd, std::ptr::null_mut(), &mut alpha, std::ptr::null_mut());
                let rect = MonitorBounds {
                    x: rc.left,
                    y: rc.top,
                    width: rc.right - rc.left,
                    height: rc.bottom - rc.top,
                };
                found.push((hwnd, rect, alpha, IsWindowVisible(hwnd) != 0));
            }
        }
    }

    fn is_above(upper: HWND, lower: HWND) -> bool {
        let mut above = lower;
        while !above.is_null() {
            above = unsafe { GetWindow(above, GW_HWNDPREV) };
            if above == upper {
                return true;
            }
        }
        false
    }

    /// One test, because the windows it looks at belong to the whole process.
    #[test]
    fn overlays_follow_commands_and_stay_under_our_own_windows() {
        // Real pixels, like the app: a DPI-unaware thread would measure scaled ones
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let dimmer = DimmerEngine::new();
        dimmer.update(vec![("a".into(), SPOT)], false, 1);
        thread::sleep(Duration::from_millis(150));
        assert!(overlays().is_empty(), "nothing is created while switched off");

        // Stands in for the taskbar widget: topmost, and run by another thread than the overlays
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let own = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                4,
                4,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        WIDGET_HWND.store(own as isize, Ordering::SeqCst);
        for pct in 0..=1 {
            dimmer.update(vec![("a".into(), SPOT)], true, pct);
        }
        wait_until("the overlay, under our own window", || {
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
                unsafe { DispatchMessageW(&msg) };
            }
            matches!(overlays()[..], [(hwnd, SPOT, 3, true)] if is_above(own, hwnd))
        });

        // Moves with its display, is hidden when off and destroyed when deselected
        let moved = MonitorBounds { x: 8, ..SPOT };
        dimmer.update(vec![("a".into(), moved)], true, 1);
        wait_until("the move", || matches!(overlays()[..], [(_, rect, ..)] if rect == moved));
        dimmer.update(vec![("a".into(), moved)], false, 1);
        wait_until("hiding", || matches!(overlays()[..], [(.., false)]));
        dimmer.update(vec![], true, 1);
        wait_until("removal", || overlays().is_empty());

        dimmer.update(vec![("a".into(), SPOT), ("b".into(), moved)], true, 1);
        wait_until("two displays", || overlays().len() == 2);
        WIDGET_HWND.store(0, Ordering::SeqCst);
        dimmer.shutdown();
        assert!(overlays().is_empty(), "blackout left behind after exit");
    }
}
