use std::ffi::c_void;
use std::mem::size_of;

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
    FindWindowExW, FindWindowW, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
    SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYOUTRTL, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST,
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

    let max_x = (tb.right - phys_w - pad_x).max(tb.left + pad_x);
    let raw_x = match saved_offset_x {
        Some(offset) => {
            if geom.is_rtl {
                tb.left + offset
            } else {
                tb.right - phys_w - offset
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

/// Re-asserts HWND_TOPMOST cleanly without stealing focus if the Windows Taskbar was clicked.
pub(crate) fn reassert_inline_topmost(hwnd: HWND) {
    unsafe {
        let tray_cls = to_wide_null("Shell_TrayWnd");
        let tray_hwnd = FindWindowW(tray_cls.as_ptr(), std::ptr::null());
        let fg = GetForegroundWindow();
        if (!tray_hwnd.is_null() && fg == tray_hwnd) || tray_hwnd.is_null() {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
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
}
