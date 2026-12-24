use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetAncestor, GetWindowLongPtrW, GetWindowRect, SetWindowLongPtrW,
    SetWindowPos, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, HWND_TOPMOST, SWP_ASYNCWINDOWPOS,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYOUTRTL, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32, // 0xAABBGGRR
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn is_valid(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }
}

impl From<RECT> for RectPx {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

/// Our own windows. The blackout is placed under them, so the controls stay visible on a covered display.
pub(crate) static WIDGET_HWND: AtomicIsize = AtomicIsize::new(0);
pub(crate) static FLYOUT_HWND: AtomicIsize = AtomicIsize::new(0);

pub(crate) fn raise_own_windows() {
    for slot in [&WIDGET_HWND, &FLYOUT_HWND] {
        let hwnd = slot.load(Ordering::Relaxed);
        if hwnd != 0 {
            unsafe {
                SetWindowPos(
                    hwnd as HWND,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    // Async: the window belongs to a thread that may be waiting for the caller
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TaskbarGeometry {
    pub monitor: RectPx,
    pub work: RectPx,
    pub taskbar: RectPx,
    pub tray_notify: RectPx,
    pub dpi_scale: f64,
    pub is_rtl: bool,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn is_rtl_ui_language() -> bool {
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03FF;
    // Arabic (0x01), Hebrew (0x0D), Urdu (0x20), Persian (0x29)
    matches!(primary, 0x01 | 0x0D | 0x20 | 0x29)
}

use crate::monitors::PerMonitorDpiGuard;

/// Inspects real Windows taskbar (`Shell_TrayWnd` + `TrayNotifyWnd`), primary monitor
/// `rcMonitor` & `rcWork`, DPI scale, and RTL/LTR layout in physical pixels.
pub fn probe_taskbar_geometry() -> TaskbarGeometry {
    let _dpi_guard = PerMonitorDpiGuard::enter();
    unsafe {
        let tray_cls = to_wide_null("Shell_TrayWnd");
        let notify_cls = to_wide_null("TrayNotifyWnd");

        let tray_hwnd = FindWindowW(tray_cls.as_ptr(), std::ptr::null());
        let hmon = if !tray_hwnd.is_null() {
            MonitorFromWindow(tray_hwnd, MONITOR_DEFAULTTOPRIMARY)
        } else {
            MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
        };

        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        let _ = GetMonitorInfoW(hmon, &mut mi);
        let monitor = RectPx::from(mi.rcMonitor);
        let work = RectPx::from(mi.rcWork);

        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let dpi_scale = if dpi_x > 0 { dpi_x as f64 / 96.0 } else { 1.0 };

        let mut taskbar = RectPx {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut tray_notify = RectPx {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };

        if !tray_hwnd.is_null() {
            let mut tr: RECT = std::mem::zeroed();
            if GetWindowRect(tray_hwnd, &mut tr) != 0 {
                taskbar = RectPx::from(tr);
            }
            let notify_hwnd = FindWindowExW(
                tray_hwnd,
                std::ptr::null_mut(),
                notify_cls.as_ptr(),
                std::ptr::null(),
            );
            if !notify_hwnd.is_null() {
                let mut nr: RECT = std::mem::zeroed();
                if GetWindowRect(notify_hwnd, &mut nr) != 0 {
                    tray_notify = RectPx::from(nr);
                }
            }
        }

        // Derive taskbar strip from rcMonitor - rcWork if Shell_TrayWnd is unavailable
        if !taskbar.is_valid() {
            taskbar = derive_taskbar_from_workarea(monitor, work, dpi_scale);
        }

        let monitor_center_x = monitor.left + monitor.width() / 2;
        let is_rtl = if tray_notify.is_valid() {
            tray_notify.left < monitor_center_x
        } else if !tray_hwnd.is_null() {
            let ex = GetWindowLongPtrW(tray_hwnd, GWL_EXSTYLE) as u32;
            (ex & WS_EX_LAYOUTRTL) != 0 || is_rtl_ui_language()
        } else {
            is_rtl_ui_language()
        };

        if !tray_notify.is_valid() {
            let est_w = (210.0 * dpi_scale).round() as i32;
            tray_notify = if is_rtl {
                RectPx {
                    left: taskbar.left,
                    top: taskbar.top,
                    right: (taskbar.left + est_w).min(taskbar.right),
                    bottom: taskbar.bottom,
                }
            } else {
                RectPx {
                    left: (taskbar.right - est_w).max(taskbar.left),
                    top: taskbar.top,
                    right: taskbar.right,
                    bottom: taskbar.bottom,
                }
            };
        }

        TaskbarGeometry {
            monitor,
            work,
            taskbar,
            tray_notify,
            dpi_scale,
            is_rtl,
        }
    }
}

impl TaskbarGeometry {
    /// Docked to the left or right edge (Windows 10).
    pub fn is_vertical(&self) -> bool {
        self.taskbar.height() > self.taskbar.width()
    }

    /// False while auto-hide keeps the taskbar slid out, with only a thin line left on screen.
    fn is_slid_in(&self) -> bool {
        let (tb, mon) = (self.taskbar, self.monitor);
        let (shown, full) = if self.is_vertical() {
            (tb.right.min(mon.right) - tb.left.max(mon.left), tb.width())
        } else {
            (tb.bottom.min(mon.bottom) - tb.top.max(mon.top), tb.height())
        };
        shown * 2 > full
    }
}

/// Whether the taskbar can be seen: not slid out by auto-hide and not under a full-screen window.
pub(crate) fn taskbar_on_screen(geom: &TaskbarGeometry) -> bool {
    let _dpi_guard = PerMonitorDpiGuard::enter();
    if !geom.is_slid_in() {
        return false;
    }
    let tb = geom.taskbar;
    unsafe {
        let tray = FindWindowW(to_wide_null("Shell_TrayWnd").as_ptr(), std::ptr::null());
        if tray.is_null() {
            return true;
        }
        // Several points, as other tools may sit on part of the taskbar. Covered means every one is.
        let mut covered = false;
        for i in 1..=5 {
            let point = POINT {
                x: tb.left + tb.width() * i / 6,
                y: tb.top + tb.height() * i / 6,
            };
            let hit = GetAncestor(WindowFromPoint(point), GA_ROOT);
            if hit == tray {
                return true;
            }
            covered |= !hit.is_null() && hit as isize != WIDGET_HWND.load(Ordering::Relaxed);
        }
        !covered
    }
}

fn derive_taskbar_from_workarea(monitor: RectPx, work: RectPx, dpi_scale: f64) -> RectPx {
    if monitor.bottom > work.bottom {
        RectPx {
            left: monitor.left,
            top: work.bottom,
            right: monitor.right,
            bottom: monitor.bottom,
        }
    } else if work.top > monitor.top {
        RectPx {
            left: monitor.left,
            top: monitor.top,
            right: monitor.right,
            bottom: work.top,
        }
    } else if work.left > monitor.left {
        RectPx {
            right: work.left,
            ..monitor
        }
    } else if work.right < monitor.right {
        RectPx {
            left: work.right,
            ..monitor
        }
    } else {
        let fallback_h = (48.0 * dpi_scale).round() as i32;
        RectPx {
            left: monitor.left,
            top: monitor.bottom - fallback_h,
            right: monitor.right,
            bottom: monitor.bottom,
        }
    }
}

/// Computes physical `(x, y)` placing the inline widget vertically centered INSIDE the taskbar strip.
pub fn compute_taskbar_bar_position(
    geom: &TaskbarGeometry,
    phys_w: i32,
    phys_h: i32,
    saved_offset_x: Option<i32>,
) -> (i32, i32) {
    let tb = geom.taskbar;
    let pad_x = (4.0 * geom.dpi_scale).round() as i32;

    if geom.is_vertical() {
        // Wider than the taskbar, so keep it on the same monitor, just above the tray
        let mon = geom.monitor;
        let gap = (12.0 * geom.dpi_scale).round() as i32;
        let min_x = mon.left + pad_x;
        let x = (tb.left + (tb.width() - phys_w) / 2)
            .clamp(min_x, (mon.right - phys_w - pad_x).max(min_x));
        let y = (geom.tray_notify.top - phys_h - gap)
            .clamp(tb.top, (tb.bottom - phys_h).max(tb.top));
        return (x, y);
    }

    let max_x = (tb.right - phys_w - pad_x).max(tb.left + pad_x);
    let raw_x = match saved_offset_x {
        Some(offset) => {
            if geom.is_rtl {
                tb.left.saturating_add(offset)
            } else {
                (tb.right - phys_w).saturating_sub(offset)
            }
        }
        None => {
            if geom.is_rtl {
                // Place cleanly beside RTL TrayNotifyWnd chevron & any existing battery widgets
                geom.tray_notify.right + (140.0 * geom.dpi_scale).round() as i32
            } else {
                geom.tray_notify.left - phys_w - (12.0 * geom.dpi_scale).round() as i32
            }
        }
    };

    let x = raw_x.clamp(tb.left + pad_x, max_x);
    let centered_y = tb.top + (tb.height() - phys_h) / 2;
    let max_y = (tb.bottom - phys_h).max(tb.top);
    let y = centered_y.clamp(tb.top, max_y);
    (x, y)
}

/// Converts a dragged physical `x` back into a taskbar-edge-relative horizontal offset.
pub fn bar_x_to_offset(geom: &TaskbarGeometry, x: i32, phys_w: i32) -> i32 {
    let tb = geom.taskbar;
    let pad_x = (4.0 * geom.dpi_scale).round() as i32;
    let max_x = (tb.right - phys_w - pad_x).max(tb.left + pad_x);
    let clamped_x = x.clamp(tb.left + pad_x, max_x);
    if geom.is_rtl {
        clamped_x - tb.left
    } else {
        tb.right - phys_w - clamped_x
    }
}

/// Physical flyout size, shortened to fit the work area on small or highly scaled screens.
pub fn compute_flyout_size(geom: &TaskbarGeometry, logical_w: f64, logical_h: f64) -> (i32, i32) {
    let margin = (12.0 * geom.dpi_scale).round() as i32;
    let w = (logical_w * geom.dpi_scale).round() as i32;
    let h = (logical_h * geom.dpi_scale).round() as i32;
    let fits = geom.work.height() - 2 * margin;
    (w, if fits > 0 { h.min(fits) } else { h })
}

/// Computes physical `(x, y)` for the Flyout anchored to the detected RTL/LTR tray side,
/// strictly clamped inside `rcWork` using actual physical `(phys_w, phys_h)`.
pub fn compute_flyout_position(
    geom: &TaskbarGeometry,
    phys_w: i32,
    phys_h: i32,
) -> (i32, i32) {
    let w = geom.work;
    let margin = (12.0 * geom.dpi_scale).round() as i32;

    let min_x = w.left + margin;
    let max_x = (w.right - phys_w - margin).max(min_x);
    let raw_x = if geom.is_rtl {
        // Arabic RTL Windows: System Tray is on bottom-left -> anchor Flyout bottom-left
        min_x
    } else {
        // English LTR Windows: System Tray is on bottom-right -> anchor Flyout bottom-right
        max_x
    };

    let min_y = w.top + margin;
    let max_y = (w.bottom - phys_h - margin).max(min_y);
    let taskbar_at_top = geom.taskbar.bottom <= w.top + 4;
    let raw_y = if taskbar_at_top { min_y } else { max_y };

    (raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
}

/// Applies native Windows Acrylic blur + Windows 11 rounded corners (used for the Flyout).
pub(crate) fn apply_clear_glass(hwnd: HWND, tint_abgr: u32) {
    unsafe {
        let pref: u32 = DWMWCP_ROUND as u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );

        let user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast::<u8>());
        if user32.is_null() {
            return;
        }
        let proc = GetProcAddress(
            user32,
            c"SetWindowCompositionAttribute".as_ptr().cast::<u8>(),
        );
        if let Some(func) = proc {
            let set_wca: SetWindowCompositionAttributeFn = std::mem::transmute(func);
            let mut policy = AccentPolicy {
                accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
                accent_flags: 2,
                gradient_color: tint_abgr,
                animation_id: 0,
            };
            let mut data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: &mut policy as *mut AccentPolicy as *mut c_void,
                cb_data: size_of::<AccentPolicy>(),
            };
            let _ = set_wca(hwnd, &mut data);
        }
    }
}

/// Configures the inline Taskbar widget as 100% frameless transparent (no Acrylic slab, no DWM border),
/// always topmost above the taskbar strip, never in Alt+Tab/Taskbar, and never stealing focus.
pub(crate) fn apply_inline_taskbar_styles(hwnd: HWND) {
    unsafe {
        // Disable Windows 11 DWM rounded border chrome so resting state is 100% invisible transparency
        let pref: u32 = DWMWCP_DONOTROUND as u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );

        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = ex
            | (WS_EX_TOOLWINDOW as isize)
            | (WS_EX_NOACTIVATE as isize)
            | (WS_EX_TOPMOST as isize);
        if desired != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
        }
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Ensures the Flyout never appears in Alt+Tab or Taskbar while allowing keyboard focus when opened.
pub(crate) fn apply_flyout_styles(hwnd: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = ex | (WS_EX_TOOLWINDOW as isize);
        if desired != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rtl_geom(w: i32, h: i32, scale: f64) -> TaskbarGeometry {
        let tb_h = (48.0 * scale).round() as i32;
        let tray_w = (220.0 * scale).round() as i32;
        TaskbarGeometry {
            monitor: RectPx {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            },
            work: RectPx {
                left: 0,
                top: 0,
                right: w,
                bottom: h - tb_h,
            },
            taskbar: RectPx {
                left: 0,
                top: h - tb_h,
                right: w,
                bottom: h,
            },
            tray_notify: RectPx {
                left: 0,
                top: h - tb_h,
                right: tray_w,
                bottom: h,
            },
            dpi_scale: scale,
            is_rtl: true,
        }
    }

    fn ltr_geom(w: i32, h: i32, scale: f64) -> TaskbarGeometry {
        let tb_h = (48.0 * scale).round() as i32;
        let tray_w = (220.0 * scale).round() as i32;
        TaskbarGeometry {
            monitor: RectPx {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            },
            work: RectPx {
                left: 0,
                top: 0,
                right: w,
                bottom: h - tb_h,
            },
            taskbar: RectPx {
                left: 0,
                top: h - tb_h,
                right: w,
                bottom: h,
            },
            tray_notify: RectPx {
                left: w - tray_w,
                top: h - tb_h,
                right: w,
                bottom: h,
            },
            dpi_scale: scale,
            is_rtl: false,
        }
    }

    #[test]
    fn flyout_stays_strictly_in_bounds_across_dpi_scales_rtl_and_ltr() {
        for &(res_w, res_h, scale) in &[
            (1920, 1080, 1.0_f64),
            (2560, 1440, 1.25_f64),
            (3840, 2160, 1.5_f64),
            (3840, 2160, 1.75_f64),
        ] {
            let phys_w = (356.0_f64 * scale).round() as i32;
            let phys_h = (544.0_f64 * scale).round() as i32;
            let margin = (12.0_f64 * scale).round() as i32;

            // RTL anchors bottom-left
            let rtl = rtl_geom(res_w, res_h, scale);
            let (rx, ry) = compute_flyout_position(&rtl, phys_w, phys_h);
            assert_eq!(rx, rtl.work.left + margin);
            assert!(rx + phys_w <= rtl.work.right - margin);
            assert!(ry >= rtl.work.top + margin);
            assert!(ry + phys_h <= rtl.work.bottom - margin);

            // LTR anchors bottom-right
            let ltr = ltr_geom(res_w, res_h, scale);
            let (lx, ly) = compute_flyout_position(&ltr, phys_w, phys_h);
            assert_eq!(lx + phys_w, ltr.work.right - margin);
            assert!(lx >= ltr.work.left + margin);
            assert!(ly >= ltr.work.top + margin);
            assert!(ly + phys_h <= ltr.work.bottom - margin);
        }
    }

    #[test]
    fn inline_bar_sits_strictly_inside_taskbar_band_and_persists_offset() {
        for &(res_w, res_h, scale) in &[(2560, 1440, 1.0_f64), (3840, 2160, 1.5_f64)] {
            let phys_w = (168.0_f64 * scale).round() as i32;
            let phys_h = (32.0_f64 * scale).round() as i32;

            let rtl = rtl_geom(res_w, res_h, scale);
            let (bx, by) = compute_taskbar_bar_position(&rtl, phys_w, phys_h, None);
            assert!(bx >= rtl.tray_notify.right);
            assert!(bx + phys_w <= rtl.taskbar.right);
            assert!(by >= rtl.taskbar.top);
            assert!(by + phys_h <= rtl.taskbar.bottom);

            // Roundtrip horizontal drag offset
            let dragged_x = bx + 200;
            let offset = bar_x_to_offset(&rtl, dragged_x, phys_w);
            let (bx2, by2) = compute_taskbar_bar_position(&rtl, phys_w, phys_h, Some(offset));
            assert_eq!(bx2, dragged_x);
            assert_eq!(by2, by);

            let ltr = ltr_geom(res_w, res_h, scale);
            let (lbx, lby) = compute_taskbar_bar_position(&ltr, phys_w, phys_h, None);
            assert!(lbx + phys_w <= ltr.tray_notify.left);
            assert!(lby >= ltr.taskbar.top);
            assert!(lby + phys_h <= ltr.taskbar.bottom);
        }
    }

    fn vertical_geom(on_right: bool) -> TaskbarGeometry {
        let monitor = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
        let taskbar = if on_right {
            RectPx { left: 1858, ..monitor }
        } else {
            RectPx { right: 62, ..monitor }
        };
        TaskbarGeometry {
            monitor,
            work: if on_right {
                RectPx { right: 1858, ..monitor }
            } else {
                RectPx { left: 62, ..monitor }
            },
            taskbar,
            tray_notify: RectPx { top: 900, ..taskbar },
            dpi_scale: 1.0,
            is_rtl: !on_right,
        }
    }

    #[test]
    fn bar_stays_on_the_monitor_with_a_taskbar_on_the_side() {
        for on_right in [false, true] {
            let geom = vertical_geom(on_right);
            let (x, y) = compute_taskbar_bar_position(&geom, 168, 32, Some(300));
            assert!(x >= 0 && x + 168 <= 1920, "x={x} on_right={on_right}");
            assert!(y + 32 <= geom.tray_notify.top, "covers the tray: y={y}");
        }
    }

    #[test]
    fn taskbar_edge_is_found_from_the_work_area_on_all_four_sides() {
        let monitor = RectPx { left: 100, top: 50, right: 2020, bottom: 1130 };
        for (work, expected) in [
            (RectPx { bottom: 1090, ..monitor }, RectPx { top: 1090, ..monitor }),
            (RectPx { top: 90, ..monitor }, RectPx { bottom: 90, ..monitor }),
            (RectPx { left: 162, ..monitor }, RectPx { right: 162, ..monitor }),
            (RectPx { right: 1958, ..monitor }, RectPx { left: 1958, ..monitor }),
            // Auto-hide: the work area is the whole monitor
            (monitor, RectPx { top: 1082, ..monitor }),
        ] {
            assert_eq!(derive_taskbar_from_workarea(monitor, work, 1.0), expected);
        }
    }

    #[test]
    fn auto_hidden_taskbar_counts_as_off_screen() {
        let shown = ltr_geom(1920, 1080, 1.0);
        assert!(shown.is_slid_in());
        let bottom = RectPx { top: 1078, bottom: 1126, ..shown.taskbar };
        assert!(!TaskbarGeometry { taskbar: bottom, ..shown }.is_slid_in());
        let top = RectPx { top: -46, bottom: 2, ..shown.taskbar };
        assert!(!TaskbarGeometry { taskbar: top, ..shown }.is_slid_in());

        let side = vertical_geom(false);
        assert!(side.is_slid_in());
        let left = RectPx { left: -60, right: 2, ..side.taskbar };
        assert!(!TaskbarGeometry { taskbar: left, ..side }.is_slid_in());
    }

    #[test]
    fn flyout_fits_small_and_highly_scaled_screens() {
        for (w, h, scale) in [
            (1366, 768, 1.0),
            (1366, 768, 1.5),
            (1920, 1080, 2.0),
            (1920, 1200, 2.0),
            (2560, 1440, 3.0),
            (3840, 2160, 3.0),
            (7680, 4320, 2.0),
        ] {
            for geom in [ltr_geom(w, h, scale), rtl_geom(w, h, scale)] {
                let (fw, fh) = compute_flyout_size(&geom, 356.0, 544.0);
                let (x, y) = compute_flyout_position(&geom, fw, fh);
                let work = geom.work;
                assert!(x >= work.left && x + fw <= work.right, "{w}x{h}@{scale}: x={x}");
                assert!(y >= work.top && y + fh <= work.bottom, "{w}x{h}@{scale}: y={y} h={fh}");
            }
        }
        assert_eq!(compute_flyout_size(&ltr_geom(1920, 1080, 1.0), 356.0, 544.0), (356, 544));
    }

    #[test]
    fn a_damaged_bar_offset_cannot_push_the_bar_off_the_taskbar() {
        for geom in [ltr_geom(1920, 1080, 1.0), rtl_geom(1920, 1080, 1.0)] {
            for offset in [i32::MIN, -5000, 0, 5000, i32::MAX] {
                let (x, _) = compute_taskbar_bar_position(&geom, 168, 32, Some(offset));
                assert!(x >= 0 && x + 168 <= 1920, "offset {offset} gave x={x}");
            }
        }
    }
}
