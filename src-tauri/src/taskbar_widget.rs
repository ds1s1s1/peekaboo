use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
    FW_SEMIBOLD, HBITMAP, HDC, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Accessibility::{
    SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK,
};
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::Shell::{
    SHAppBarMessage, ABM_NEW, ABM_REMOVE, APPBARDATA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    FindWindowW, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowThreadProcessId, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, CS_DBLCLKS, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEWE, MA_NOACTIVATE, MSG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WHEEL_DELTA,
    WINEVENT_OUTOFCONTEXT, WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETCURSOR,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::window_fx::{
    apply_inline_taskbar_styles, bar_x_to_offset, compute_taskbar_bar_position,
    probe_taskbar_geometry, taskbar_on_screen, TaskbarGeometry, WIDGET_HWND,
};

const WIDGET_CLASS: &str = "PeekabooNativeTaskbarBar\0";
const WM_WIDGET_WAKE: u32 = WM_APP + 31;
/// Sent by a second copy of the app, which then exits: the user wants to see the controls.
pub const WM_WIDGET_OPEN_CONTROLS: u32 = WM_APP + 32;
/// Shell notices about the taskbar and about full-screen apps coming and going.
const WM_WIDGET_APPBAR: u32 = WM_APP + 33;
const RESYNC_TIMER: usize = 1;
/// One check after the taskbar has stopped moving, not one per animation step.
const RESYNC_MS: u32 = 60;
const WM_MOUSELEAVE: u32 = 0x02A3;
const BAR_WIDTH_LOGICAL: f64 = 168.0;
const BAR_HEIGHT_LOGICAL: f64 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WidgetViewState {
    pub visible: bool,
    pub enabled: bool,
    pub blackout_pct: u8,
    pub linked: bool,
    pub bar_offset_x: Option<i32>,
}

#[derive(Debug, Clone, Copy)]
pub enum WidgetEvent {
    ToggleEnabled,
    SetBlackout(u8),
    AdjustDelta(i16),
    ToggleFlyout,
    OpenFlyout,
    SaveOffsetX(i32),
    ResetOffsetX,
    RequestQuit,
}

enum WidgetCmd {
    Sync(WidgetViewState),
    Reposition,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    Slider,
    Window { start_cursor_x: i32, start_win_x: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitZone {
    Grip,
    Power,
    Slider,
    Expand,
    RestingBody,
}

struct WidgetThreadState {
    rx: Receiver<WidgetCmd>,
    on_event: Arc<dyn Fn(WidgetEvent) + Send + Sync>,
    view: WidgetViewState,
    geom: TaskbarGeometry,
    phys_w: i32,
    phys_h: i32,
    pos_x: i32,
    pos_y: i32,
    hovered: bool,
    tracking_mouse: bool,
    drag_mode: DragMode,
    wheel_rest: i32,
    on_screen: bool,
    taskbar_hook: HWINEVENTHOOK,
    taskbar_created_msg: u32,
}

/// Runs when another window comes to the front or the taskbar moves. Both can put the taskbar over
/// the widget, hide it or move it, so the widget looks at it again a moment later.
unsafe extern "system" fn taskbar_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let widget = WIDGET_HWND.load(Ordering::Relaxed);
    // 0 is OBJID_WINDOW: the window itself, not something drawn inside it
    if widget != 0 && id_object == 0 {
        SetTimer(widget as HWND, RESYNC_TIMER, RESYNC_MS, None);
    }
}

unsafe fn appbar_message(message: u32, hwnd: HWND) {
    let mut data: APPBARDATA = std::mem::zeroed();
    data.cbSize = size_of::<APPBARDATA>() as u32;
    data.hWnd = hwnd;
    data.uCallbackMessage = WM_WIDGET_APPBAR;
    SHAppBarMessage(message, &mut data);
}

/// Follows the current Explorer taskbar. Called again when Explorer has restarted.
unsafe fn watch_taskbar(hwnd: HWND, state: &mut WidgetThreadState) {
    if !state.taskbar_hook.is_null() {
        UnhookWinEvent(state.taskbar_hook);
        state.taskbar_hook = std::ptr::null_mut();
    }
    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    let tray = FindWindowW(class.as_ptr(), std::ptr::null());
    if tray.is_null() {
        return;
    }
    let mut pid = 0u32;
    let tid = GetWindowThreadProcessId(tray, &mut pid);
    state.taskbar_hook = SetWinEventHook(
        EVENT_OBJECT_LOCATIONCHANGE,
        EVENT_OBJECT_LOCATIONCHANGE,
        std::ptr::null_mut(),
        Some(taskbar_event_proc),
        pid,
        tid,
        WINEVENT_OUTOFCONTEXT,
    );
    // Only listens: without ABM_SETPOS no screen space is reserved
    appbar_message(ABM_NEW, hwnd);
}

/// Sends `msg` to the widget window of the copy that is already running.
pub fn post_to_running_copy(msg: u32) {
    let class: Vec<u16> = WIDGET_CLASS.encode_utf16().collect();
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        if !hwnd.is_null() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            AllowSetForegroundWindow(pid);
            PostMessageW(hwnd, msg, 0, 0);
        }
    }
}

/// Whole wheel notches so far; the rest is kept. Touchpads send many small deltas per swipe.
fn take_wheel_notches(rest: &mut i32, delta: i16) -> i16 {
    if (*rest < 0) != (delta < 0) {
        *rest = 0;
    }
    *rest += delta as i32;
    let notches = *rest / WHEEL_DELTA as i32;
    *rest %= WHEEL_DELTA as i32;
    notches as i16
}

fn clamp_f32(v: f32, lo: f32, hi: f32) -> f32 {
    v.max(lo).min(hi)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp_f32((x - e0) / (e1 - e0), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - hx + r;
    let qy = (py - cy).abs() - hy + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 1e-6 {
        clamp_f32((pax * bax + pay * bay) / denom, 0.0, 1.0)
    } else {
        0.0
    };
    (pax - bax * h).hypot(pay - bay * h)
}

/// Premultiplied BGRA alpha-over blend into `buf` (width * height * 4 bytes).
#[allow(clippy::too_many_arguments)]
fn blend_px(buf: &mut [u8], w: i32, h: i32, x: i32, y: i32, r: u8, g: u8, b: u8, a: f32) {
    if x < 0 || y < 0 || x >= w || y >= h || a <= 0.001 {
        return;
    }
    let alpha = a.clamp(0.0, 1.0);
    let idx = ((y * w + x) * 4) as usize;
    let src_b = b as f32 * alpha;
    let src_g = g as f32 * alpha;
    let src_r = r as f32 * alpha;
    let src_a = 255.0 * alpha;

    let inv = 1.0 - alpha;
    buf[idx] = (src_b + buf[idx] as f32 * inv).round().min(255.0) as u8;
    buf[idx + 1] = (src_g + buf[idx + 1] as f32 * inv).round().min(255.0) as u8;
    buf[idx + 2] = (src_r + buf[idx + 2] as f32 * inv).round().min(255.0) as u8;
    buf[idx + 3] = (src_a + buf[idx + 3] as f32 * inv).round().min(255.0) as u8;
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_rect(
    buf: &mut [u8],
    w: i32,
    h: i32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
    fill: (u8, u8, u8, f32),
    border: Option<(u8, u8, u8, f32, f32)>,
) {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = ((x1 - x0) * 0.5).max(0.5);
    let hy = ((y1 - y0) * 0.5).max(0.5);
    let r = radius.min(hx).min(hy);

    let min_x = (x0.floor() as i32 - 2).max(0);
    let max_x = (x1.ceil() as i32 + 2).min(w - 1);
    let min_y = (y0.floor() as i32 - 2).max(0);
    let max_y = (y1.ceil() as i32 + 2).min(h - 1);

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let d = sd_rounded_box(x as f32 + 0.5, y as f32 + 0.5, cx, cy, hx, hy, r);
            if fill.3 > 0.0 {
                let cov = 1.0 - smoothstep(-0.6, 0.6, d);
                if cov > 0.001 {
                    blend_px(buf, w, h, x, y, fill.0, fill.1, fill.2, fill.3 * cov);
                }
            }
            if let Some((br, bg, bb, ba, bw)) = border {
                let edge = 1.0 - smoothstep(bw * 0.5 - 0.55, bw * 0.5 + 0.55, (d + bw * 0.5).abs());
                if edge > 0.001 {
                    blend_px(buf, w, h, x, y, br, bg, bb, ba * edge);
                }
            }
        }
    }
}

fn draw_circle(
    buf: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    r: f32,
    color: (u8, u8, u8, f32),
) {
    let min_x = ((cx - r - 2.0).floor() as i32).max(0);
    let max_x = ((cx + r + 2.0).ceil() as i32).min(w - 1);
    let min_y = ((cy - r - 2.0).floor() as i32).max(0);
    let max_y = ((cy + r + 2.0).ceil() as i32).min(h - 1);

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) - r;
            let cov = 1.0 - smoothstep(-0.6, 0.6, d);
            if cov > 0.001 {
                blend_px(buf, w, h, x, y, color.0, color.1, color.2, color.3 * cov);
            }
        }
    }
}

fn draw_eclipse_icon(
    buf: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    r: f32,
    color: (u8, u8, u8, f32),
) {
    let min_x = ((cx - r - 2.0).floor() as i32).max(0);
    let max_x = ((cx + r + 2.0).ceil() as i32).min(w - 1);
    let min_y = ((cy - r - 2.0).floor() as i32).max(0);
    let max_y = ((cy + r + 2.0).ceil() as i32).min(h - 1);
    let stroke = (r * 0.24).max(1.25);

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let dist = (px - cx).hypot(py - cy) - r;
            // Outer ring
            let ring = 1.0 - smoothstep(stroke * 0.5 - 0.55, stroke * 0.5 + 0.55, dist.abs());
            // Filled right half inside circle
            let inside = 1.0 - smoothstep(-0.55, 0.55, dist);
            let right_half = smoothstep(-0.45, 0.45, px - cx);
            let cov = ring.max(inside * right_half);
            if cov > 0.001 {
                blend_px(buf, w, h, x, y, color.0, color.1, color.2, color.3 * cov);
            }
        }
    }
}

fn draw_power_icon(
    buf: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    r: f32,
    color: (u8, u8, u8, f32),
) {
    let stroke = (r * 0.30).max(1.4);
    let min_x = ((cx - r - 3.0).floor() as i32).max(0);
    let max_x = ((cx + r + 3.0).ceil() as i32).min(w - 1);
    let min_y = ((cy - r - 3.0).floor() as i32).max(0);
    let max_y = ((cy + r + 3.0).ceil() as i32).min(h - 1);

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let dx = px - cx;
            let dy = py - cy;
            // Open-top arc (gap at top -PI/2 +- 0.55 rad)
            let ang = dy.atan2(dx);
            let top_diff = (ang + std::f32::consts::FRAC_PI_2).abs();
            let ring_cov = if top_diff > 0.55 {
                let d = dx.hypot(dy) - r;
                1.0 - smoothstep(stroke * 0.5 - 0.55, stroke * 0.5 + 0.55, d.abs())
            } else {
                0.0
            };
            // Vertical stem
            let stem_d = sd_segment(px, py, cx, cy - r * 1.15, cx, cy - r * 0.05);
            let stem_cov = 1.0 - smoothstep(stroke * 0.5 - 0.55, stroke * 0.5 + 0.55, stem_d);
            let cov = ring_cov.max(stem_cov);
            if cov > 0.001 {
                blend_px(buf, w, h, x, y, color.0, color.1, color.2, color.3 * cov);
            }
        }
    }
}

fn draw_chevron_up(
    buf: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    size: f32,
    color: (u8, u8, u8, f32),
) {
    let stroke = (size * 0.34).max(1.4);
    let min_x = ((cx - size - 2.0).floor() as i32).max(0);
    let max_x = ((cx + size + 2.0).ceil() as i32).min(w - 1);
    let min_y = ((cy - size - 2.0).floor() as i32).max(0);
    let max_y = ((cy + size + 2.0).ceil() as i32).min(h - 1);

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let d1 = sd_segment(px, py, cx - size, cy + size * 0.45, cx, cy - size * 0.45);
            let d2 = sd_segment(px, py, cx, cy - size * 0.45, cx + size, cy + size * 0.45);
            let cov = 1.0 - smoothstep(stroke * 0.5 - 0.55, stroke * 0.5 + 0.55, d1.min(d2));
            if cov > 0.001 {
                blend_px(buf, w, h, x, y, color.0, color.1, color.2, color.3 * cov);
            }
        }
    }
}

/// Renders crisp antialiased text via GDI grayscale mask onto premultiplied BGRA buffer
/// with optional subtle dark drop-shadow for legibility over translucent/light taskbars.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_text_alpha(
    buf: &mut [u8],
    w: i32,
    h: i32,
    text: &str,
    rect: RECT,
    font_px: i32,
    color: (u8, u8, u8, f32),
    shadow: bool,
) {
    let tw = (rect.right - rect.left).max(1);
    let th = (rect.bottom - rect.top).max(1);

    let mem_dc: HDC = CreateCompatibleDC(std::ptr::null_mut());
    if mem_dc.is_null() {
        return;
    }

    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = tw;
    bmi.bmiHeader.biHeight = -th; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let hbm: HBITMAP = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, std::ptr::null_mut(), 0);
    if hbm.is_null() || bits_ptr.is_null() {
        DeleteDC(mem_dc);
        return;
    }

    let old_bm = SelectObject(mem_dc, hbm);
    let slice = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (tw * th * 4) as usize);
    slice.fill(0);

    let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
    let hfont = CreateFontW(
        -font_px,
        0,
        0,
        0,
        FW_SEMIBOLD as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        ANTIALIASED_QUALITY as u32,
        (DEFAULT_PITCH | FF_DONTCARE) as u32,
        face.as_ptr(),
    );
    let old_font = if !hfont.is_null() {
        SelectObject(mem_dc, hfont)
    } else {
        std::ptr::null_mut()
    };

    SetBkMode(mem_dc, TRANSPARENT as i32);
    SetTextColor(mem_dc, 0x00FF_FFFF);

    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut local_rc = RECT {
        left: 0,
        top: 0,
        right: tw,
        bottom: th,
    };
    DrawTextW(
        mem_dc,
        wide.as_mut_ptr(),
        wide.len() as i32,
        &mut local_rc,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    if shadow {
        for ty in 0..th {
            for tx in 0..tw {
                let sidx = ((ty * tw + tx) * 4) as usize;
                let lum = slice[sidx].max(slice[sidx + 1]).max(slice[sidx + 2]);
                if lum > 2 {
                    let a = (lum as f32 / 255.0) * 0.58;
                    blend_px(buf, w, h, rect.left + tx, rect.top + ty + 1, 0, 0, 0, a);
                }
            }
        }
    }

    for ty in 0..th {
        for tx in 0..tw {
            let sidx = ((ty * tw + tx) * 4) as usize;
            let lum = slice[sidx].max(slice[sidx + 1]).max(slice[sidx + 2]);
            if lum > 2 {
                let a = (lum as f32 / 255.0) * color.3;
                blend_px(
                    buf,
                    w,
                    h,
                    rect.left + tx,
                    rect.top + ty,
                    color.0,
                    color.1,
                    color.2,
                    a,
                );
            }
        }
    }

    if !old_font.is_null() {
        SelectObject(mem_dc, old_font);
    }
    if !hfont.is_null() {
        DeleteObject(hfont);
    }
    SelectObject(mem_dc, old_bm);
    DeleteObject(hbm);
    DeleteDC(mem_dc);
}

fn hover_slider_bounds(w: i32, scale: f32) -> (f32, f32) {
    let x0 = (44.0 * scale).round();
    let x1 = (w as f32 - 50.0 * scale).max(x0 + 24.0 * scale);
    (x0, x1)
}

fn hit_test(state: &WidgetThreadState, lx: i32) -> HitZone {
    let s = state.geom.dpi_scale as f32;
    if !state.hovered && state.drag_mode == DragMode::None {
        return HitZone::RestingBody;
    }
    let x = lx as f32;
    if x < 18.0 * s {
        HitZone::Grip
    } else if x < 42.0 * s {
        HitZone::Power
    } else if x > state.phys_w as f32 - 24.0 * s {
        HitZone::Expand
    } else {
        HitZone::Slider
    }
}

fn slider_pct_from_x(state: &WidgetThreadState, lx: i32) -> u8 {
    slider_pct(state.phys_w, state.geom.dpi_scale as f32, lx)
}

fn slider_pct(phys_w: i32, scale: f32, lx: i32) -> u8 {
    let (x0, x1) = hover_slider_bounds(phys_w, scale);
    let t = clamp_f32((lx as f32 - x0) / (x1 - x0).max(1.0), 0.0, 1.0);
    (t * 100.0).round() as u8
}

/// Renders the entire widget into a 32-bit premultiplied BGRA DIB and presents via `UpdateLayeredWindow`.
unsafe fn render_widget(hwnd: HWND, state: &WidgetThreadState) {
    let w = state.phys_w.max(1);
    let h = state.phys_h.max(1);
    let s = state.geom.dpi_scale as f32;

    let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
    if mem_dc.is_null() {
        return;
    }

    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, std::ptr::null_mut(), 0);
    if hbm.is_null() || bits_ptr.is_null() {
        DeleteDC(mem_dc);
        return;
    }

    let old_bm = SelectObject(mem_dc, hbm);
    let buf = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);
    buf.fill(0);

    let amber = (0xF0u8, 0xB4u8, 0x4Cu8, 1.0f32);
    let amber_hi = (0xF5u8, 0xC5u8, 0x69u8, 1.0f32);
    let ink_white = (0xF4u8, 0xF6u8, 0xFAu8, 0.96f32);
    let pct_text = format!("{}%", state.view.blackout_pct);

    if state.hovered || state.drag_mode != DragMode::None {
        // Feather-light Clear Glass hover capsule (subtle specular rim, zero opaque slab)
        draw_rounded_rect(
            buf,
            w,
            h,
            1.0 * s,
            1.0 * s,
            w as f32 - 1.0 * s,
            h as f32 - 1.0 * s,
            (h as f32) * 0.5,
            (18, 22, 30, 0.58),
            Some((255, 255, 255, 0.16, 1.0 * s)),
        );

        // Grip dots (left)
        let gx = 10.5 * s;
        for dy in [-3.5f32, 0.0, 3.5] {
            for dx in [-1.8f32, 1.8] {
                draw_circle(
                    buf,
                    w,
                    h,
                    gx + dx * s,
                    h as f32 * 0.5 + dy * s,
                    1.05 * s,
                    (255, 255, 255, 0.45),
                );
            }
        }

        // Power button circle
        let pcx = 29.0 * s;
        let pcy = h as f32 * 0.5;
        let pr = 10.0 * s;
        if state.view.enabled {
            draw_circle(buf, w, h, pcx, pcy, pr, amber);
            draw_power_icon(buf, w, h, pcx, pcy, 4.6 * s, (20, 16, 8, 0.98));
        } else {
            draw_circle(buf, w, h, pcx, pcy, pr, (255, 255, 255, 0.11));
            draw_power_icon(buf, w, h, pcx, pcy, 4.6 * s, (244, 246, 250, 0.86));
        }

        // Inline slider track + filled bar + thumb
        let (sx0, sx1) = hover_slider_bounds(w, s);
        let sy = h as f32 * 0.5;
        let track_h = 3.2 * s;
        draw_rounded_rect(
            buf,
            w,
            h,
            sx0,
            sy - track_h * 0.5,
            sx1,
            sy + track_h * 0.5,
            track_h * 0.5,
            (255, 255, 255, 0.18),
            None,
        );
        let frac = state.view.blackout_pct.min(100) as f32 / 100.0;
        let fill_x1 = sx0 + (sx1 - sx0) * frac;
        if fill_x1 > sx0 + 1.0 {
            draw_rounded_rect(
                buf,
                w,
                h,
                sx0,
                sy - track_h * 0.5,
                fill_x1,
                sy + track_h * 0.5,
                track_h * 0.5,
                if state.view.enabled {
                    amber
                } else {
                    (220, 226, 236, 0.7)
                },
                None,
            );
        }
        draw_circle(buf, w, h, fill_x1, sy, 4.8 * s, (248, 250, 252, 0.98));
        draw_circle(buf, w, h, fill_x1, sy, 2.2 * s, amber);

        // Compact % readout
        let txt_rc = RECT {
            left: (sx1 + 3.0 * s).round() as i32,
            top: 0,
            right: (w as f32 - 22.0 * s).round() as i32,
            bottom: h,
        };
        draw_text_alpha(buf, w, h, &pct_text, txt_rc, (11.5 * s).round() as i32, ink_white, false);

        // Expand chevron button (right)
        let ecx = w as f32 - 13.5 * s;
        draw_circle(buf, w, h, ecx, sy, 9.0 * s, (255, 255, 255, 0.08));
        draw_chevron_up(buf, w, h, ecx, sy, 3.8 * s, (244, 246, 250, 0.85));
    } else {
        // Resting state: 100% frameless transparent (alpha = 1 on hit area so mouse-enter/wheel always register cleanly)
        // Minimal invisible hit alpha (alpha = 1/255 is visually indistinguishable from 0 while receiving WM_MOUSEMOVE/WM_MOUSEWHEEL)
        for px in buf.as_chunks_mut::<4>().0 {
            px[3] = 1;
        }

        let center_x = w as f32 * 0.5;
        let row_y = h as f32 * 0.39;

        // Eclipse icon
        draw_eclipse_icon(
            buf,
            w,
            h,
            center_x - 22.0 * s,
            row_y,
            5.6 * s,
            if state.view.enabled {
                amber_hi
            } else {
                (244, 246, 250, 0.85)
            },
        );

        // Crisp percentage readout
        let txt_rc = RECT {
            left: (center_x - 14.0 * s).round() as i32,
            top: (1.0 * s).round() as i32,
            right: (center_x + 22.0 * s).round() as i32,
            bottom: (h as f32 * 0.72).round() as i32,
        };
        draw_text_alpha(buf, w, h, &pct_text, txt_rc, (13.0 * s).round() as i32, ink_white, true);

        // Subtle مع بعض link dot
        if state.view.linked {
            draw_circle(
                buf,
                w,
                h,
                center_x + 25.0 * s,
                row_y,
                2.2 * s,
                if state.view.enabled {
                    amber
                } else {
                    (255, 255, 255, 0.42)
                },
            );
        }

        // Ultra-thin 2px accent underline progress bar
        let bar_w = 58.0 * s;
        let bx0 = center_x - bar_w * 0.5;
        let bx1 = center_x + bar_w * 0.5;
        let by0 = h as f32 * 0.78;
        let bh = (2.0 * s).max(2.0);
        draw_rounded_rect(
            buf,
            w,
            h,
            bx0,
            by0,
            bx1,
            by0 + bh,
            bh * 0.5,
            (255, 255, 255, 0.22),
            None,
        );
        let fill_x1 = bx0 + bar_w * (state.view.blackout_pct.min(100) as f32 / 100.0);
        if fill_x1 > bx0 + 1.0 {
            draw_rounded_rect(
                buf,
                w,
                h,
                bx0,
                by0,
                fill_x1,
                by0 + bh,
                bh * 0.5,
                if state.view.enabled {
                    amber
                } else {
                    (255, 255, 255, 0.55)
                },
                None,
            );
        }
    }

    let pt_dst = POINT {
        x: state.pos_x,
        y: state.pos_y,
    };
    let size = SIZE { cx: w, cy: h };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    UpdateLayeredWindow(
        hwnd,
        std::ptr::null_mut(),
        &pt_dst,
        &size,
        mem_dc,
        &pt_src,
        0,
        &blend,
        ULW_ALPHA,
    );

    SelectObject(mem_dc, old_bm);
    DeleteObject(hbm);
    DeleteDC(mem_dc);
}

unsafe fn sync_geometry_and_visibility(hwnd: HWND, state: &mut WidgetThreadState) {
    state.geom = probe_taskbar_geometry();
    state.phys_w = (BAR_WIDTH_LOGICAL * state.geom.dpi_scale).round() as i32;
    state.phys_h = (BAR_HEIGHT_LOGICAL * state.geom.dpi_scale).round() as i32;
    let (x, y) = compute_taskbar_bar_position(
        &state.geom,
        state.phys_w,
        state.phys_h,
        state.view.bar_offset_x,
    );
    state.pos_x = x;
    state.pos_y = y;
    state.on_screen = taskbar_on_screen(&state.geom);

    if state.view.visible && state.on_screen {
        render_widget(hwnd, state);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            state.pos_x,
            state.pos_y,
            state.phys_w,
            state.phys_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    } else {
        ShowWindow(hwnd, SW_HIDE);
    }
}

/// After something happened to the taskbar: redraw if it changed, otherwise only stay above it.
unsafe fn resync_with_taskbar(hwnd: HWND, state: &mut WidgetThreadState) {
    let geom = probe_taskbar_geometry();
    if geom != state.geom || taskbar_on_screen(&geom) != state.on_screen {
        sync_geometry_and_visibility(hwnd, state);
    } else if state.view.visible && state.on_screen {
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

unsafe extern "system" fn widget_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return 0;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize;
    if ptr == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *(ptr as *mut WidgetThreadState);

    if msg == state.taskbar_created_msg && msg != 0 {
        watch_taskbar(hwnd, state);
        SetTimer(hwnd, RESYNC_TIMER, RESYNC_MS, None);
        return 0;
    }

    match msg {
        WM_WIDGET_WAKE => {
            let mut should_shutdown = false;
            let mut needs_sync = false;
            while let Ok(cmd) = state.rx.try_recv() {
                match cmd {
                    WidgetCmd::Sync(v) => {
                        // Usually the echo of a change made here, which is already drawn
                        needs_sync |= state.view != v;
                        state.view = v;
                    }
                    WidgetCmd::Reposition => {
                        needs_sync = true;
                    }
                    WidgetCmd::Shutdown => {
                        should_shutdown = true;
                        break;
                    }
                }
            }
            if should_shutdown {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                appbar_message(ABM_REMOVE, hwnd);
                DestroyWindow(hwnd);
                return 0;
            }
            if needs_sync {
                sync_geometry_and_visibility(hwnd, state);
            }
            0
        }
        WM_WIDGET_OPEN_CONTROLS => {
            (state.on_event)(WidgetEvent::OpenFlyout);
            0
        }
        WM_WIDGET_APPBAR => {
            SetTimer(hwnd, RESYNC_TIMER, RESYNC_MS, None);
            0
        }
        WM_TIMER if wparam == RESYNC_TIMER => {
            // While dragging, the timer simply runs again and catches up afterwards
            if state.drag_mode == DragMode::None {
                KillTimer(hwnd, RESYNC_TIMER);
                resync_with_taskbar(hwnd, state);
            }
            0
        }
        WM_CAPTURECHANGED => {
            // Also when the lock screen or an elevation prompt takes the mouse mid-drag
            state.drag_mode = DragMode::None;
            0
        }
        WM_MOUSEMOVE => {
            let lx = (lparam & 0xFFFF) as i16 as i32;
            if !state.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
                state.tracking_mouse = true;
            }
            if !state.hovered {
                state.hovered = true;
                render_widget(hwnd, state);
            }
            match state.drag_mode {
                DragMode::Slider => {
                    let pct = slider_pct_from_x(state, lx);
                    if pct != state.view.blackout_pct {
                        state.view.blackout_pct = pct;
                        if pct > 0 {
                            state.view.enabled = true;
                        }
                        render_widget(hwnd, state);
                        (state.on_event)(WidgetEvent::SetBlackout(pct));
                    }
                }
                DragMode::Window {
                    start_cursor_x,
                    start_win_x,
                } => {
                    let mut pt = POINT { x: 0, y: 0 };
                    if GetCursorPos(&mut pt) != 0 {
                        let pad = (4.0 * state.geom.dpi_scale).round() as i32;
                        let tb = state.geom.taskbar;
                        let max_x = (tb.right - state.phys_w - pad).max(tb.left + pad);
                        let next_x = (start_win_x + (pt.x - start_cursor_x)).clamp(tb.left + pad, max_x);
                        if next_x != state.pos_x {
                            state.pos_x = next_x;
                            SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                state.pos_x,
                                state.pos_y,
                                state.phys_w,
                                state.phys_h,
                                SWP_NOACTIVATE,
                            );
                        }
                    }
                }
                DragMode::None => {}
            }
            0
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            if state.drag_mode == DragMode::None && state.hovered {
                state.hovered = false;
                render_widget(hwnd, state);
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            let lx = (lparam & 0xFFFF) as i16 as i32;
            if hit_test(state, lx) == HitZone::Grip {
                state.drag_mode = DragMode::None;
                let _ = ReleaseCapture();
                state.view.bar_offset_x = None;
                sync_geometry_and_visibility(hwnd, state);
                (state.on_event)(WidgetEvent::ResetOffsetX);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let lx = (lparam & 0xFFFF) as i16 as i32;
            match hit_test(state, lx) {
                HitZone::Grip if state.geom.is_vertical() => {}
                HitZone::Grip => {
                    let mut pt = POINT { x: 0, y: 0 };
                    if GetCursorPos(&mut pt) != 0 {
                        SetCapture(hwnd);
                        state.drag_mode = DragMode::Window {
                            start_cursor_x: pt.x,
                            start_win_x: state.pos_x,
                        };
                    }
                }
                HitZone::Power => {
                    (state.on_event)(WidgetEvent::ToggleEnabled);
                }
                HitZone::Slider => {
                    SetCapture(hwnd);
                    state.drag_mode = DragMode::Slider;
                    let pct = slider_pct_from_x(state, lx);
                    state.view.blackout_pct = pct;
                    if pct > 0 {
                        state.view.enabled = true;
                    }
                    render_widget(hwnd, state);
                    (state.on_event)(WidgetEvent::SetBlackout(pct));
                }
                HitZone::Expand | HitZone::RestingBody => {
                    (state.on_event)(WidgetEvent::ToggleFlyout);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            let mode = state.drag_mode;
            state.drag_mode = DragMode::None;
            if mode != DragMode::None {
                let _ = ReleaseCapture();
            }
            if let DragMode::Window { .. } = mode {
                let offset = bar_x_to_offset(&state.geom, state.pos_x, state.phys_w);
                state.view.bar_offset_x = Some(offset);
                (state.on_event)(WidgetEvent::SaveOffsetX(offset));
            }
            // Collapse hover capsule if pointer ended up outside widget
            let mut pt = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut pt) != 0 {
                let inside = pt.x >= state.pos_x
                    && pt.x <= state.pos_x + state.phys_w
                    && pt.y >= state.pos_y
                    && pt.y <= state.pos_y + state.phys_h;
                if !inside && state.hovered {
                    state.hovered = false;
                    render_widget(hwnd, state);
                }
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as u16) as i16;
            let notches = take_wheel_notches(&mut state.wheel_rest, delta);
            if notches != 0 {
                (state.on_event)(WidgetEvent::AdjustDelta(5 * notches));
            }
            0
        }
        WM_SETCURSOR => {
            let mut pt = POINT { x: 0, y: 0 };
            let cursor_id = if GetCursorPos(&mut pt) != 0 {
                match hit_test(state, pt.x - state.pos_x) {
                    HitZone::Grip => IDC_SIZEWE,
                    HitZone::Power | HitZone::Slider | HitZone::Expand | HitZone::RestingBody => {
                        IDC_HAND
                    }
                }
            } else {
                IDC_ARROW
            };
            let hcur = LoadCursorW(std::ptr::null_mut(), cursor_id);
            if !hcur.is_null() {
                SetCursor(hcur);
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_CLOSE => {
            (state.on_event)(WidgetEvent::RequestQuit);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub struct TaskbarWidget {
    tx: Sender<WidgetCmd>,
    hwnd: Arc<Mutex<isize>>,
    handle: Mutex<Option<thread::JoinHandle<()>>>,
}

impl TaskbarWidget {
    pub fn start<F>(initial: WidgetViewState, on_event: F) -> Self
    where
        F: Fn(WidgetEvent) + Send + Sync + 'static,
    {
        let (tx, rx) = mpsc::channel::<WidgetCmd>();
        let (ready_tx, ready_rx) = mpsc::channel::<isize>();
        let cb: Arc<dyn Fn(WidgetEvent) + Send + Sync> = Arc::new(on_event);

        let handle = thread::Builder::new()
            .name("peekaboo-native-bar".into())
            .spawn(move || unsafe {
                let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let hinstance = GetModuleHandleW(std::ptr::null());
                let class_name: Vec<u16> = WIDGET_CLASS.encode_utf16().collect();
                let title: Vec<u16> = "Peekaboo Bar\0".encode_utf16().collect();

                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(widget_wnd_proc),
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

                let geom = probe_taskbar_geometry();
                let phys_w = (BAR_WIDTH_LOGICAL * geom.dpi_scale).round() as i32;
                let phys_h = (BAR_HEIGHT_LOGICAL * geom.dpi_scale).round() as i32;
                let (pos_x, pos_y) =
                    compute_taskbar_bar_position(&geom, phys_w, phys_h, initial.bar_offset_x);

                let ex_style =
                    WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP,
                    pos_x,
                    pos_y,
                    phys_w,
                    phys_h,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinstance,
                    std::ptr::null(),
                );

                let mut state = Box::new(WidgetThreadState {
                    rx,
                    on_event: cb,
                    view: initial,
                    geom,
                    phys_w,
                    phys_h,
                    pos_x,
                    pos_y,
                    hovered: false,
                    tracking_mouse: false,
                    drag_mode: DragMode::None,
                    wheel_rest: 0,
                    on_screen: true,
                    taskbar_hook: std::ptr::null_mut(),
                    taskbar_created_msg: {
                        let name: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
                        RegisterWindowMessageW(name.as_ptr())
                    },
                });

                let mut win_hook: HWINEVENTHOOK = std::ptr::null_mut();
                if !hwnd.is_null() {
                    apply_inline_taskbar_styles(hwnd);
                    SetWindowLongPtrW(
                        hwnd,
                        GWLP_USERDATA,
                        (&mut *state as *mut WidgetThreadState) as isize,
                    );
                    WIDGET_HWND.store(hwnd as isize, Ordering::Relaxed);
                    // Zero-polling foreground hook: keeps widget above Shell_TrayWnd with 0% idle CPU
                    win_hook = SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        std::ptr::null_mut(),
                        Some(taskbar_event_proc),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    );
                    watch_taskbar(hwnd, &mut state);
                    sync_geometry_and_visibility(hwnd, &mut state);
                }

                let _ = ready_tx.send(hwnd as isize);

                if !hwnd.is_null() {
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }

                WIDGET_HWND.store(0, Ordering::Relaxed);
                for hook in [win_hook, state.taskbar_hook] {
                    if !hook.is_null() {
                        UnhookWinEvent(hook);
                    }
                }
            })
            .ok();

        let hwnd = ready_rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
        Self {
            tx,
            hwnd: Arc::new(Mutex::new(hwnd)),
            handle: Mutex::new(handle),
        }
    }

    pub fn sync(&self, view: WidgetViewState) {
        let _ = self.tx.send(WidgetCmd::Sync(view));
        self.wake();
    }

    pub fn reposition(&self) {
        let _ = self.tx.send(WidgetCmd::Reposition);
        self.wake();
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(WidgetCmd::Shutdown);
        self.wake();
        if let Ok(mut h) = self.handle.lock() {
            if let Some(join) = h.take() {
                let _ = join.join();
            }
        }
        if let Ok(mut g) = self.hwnd.lock() {
            *g = 0;
        }
    }

    fn wake(&self) {
        if let Ok(g) = self.hwnd.lock() {
            let raw = *g;
            if raw != 0 {
                unsafe {
                    PostMessageW(raw as HWND, WM_WIDGET_WAKE, 0, 0);
                }
            }
        }
    }
}

impl Drop for TaskbarWidget {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_counts_whole_notches_and_keeps_the_rest() {
        let mut rest = 0;
        assert_eq!(take_wheel_notches(&mut rest, 120), 1);
        assert_eq!(take_wheel_notches(&mut rest, -240), -2);
        assert_eq!(rest, 0);
        // A touchpad swipe of 30 small steps is 1.5 notches, not 30
        let total: i16 = (0..30).map(|_| take_wheel_notches(&mut rest, 6)).sum();
        assert_eq!((total, rest), (1, 60));
        // Turning back starts from zero, so the first step is not swallowed
        assert_eq!(take_wheel_notches(&mut rest, -120), -1);
        assert_eq!(take_wheel_notches(&mut rest, i16::MIN), -273);
    }

    #[test]
    fn drawing_outside_the_bitmap_is_clipped() {
        let (w, h) = (40, 20);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let white = (255, 255, 255, 1.0);
        draw_circle(&mut buf, w, h, -5.0, -5.0, 30.0, white);
        draw_rounded_rect(&mut buf, w, h, -10.0, -10.0, 100.0, 100.0, 8.0, white, Some((0, 0, 0, 1.0, 1.0)));
        draw_eclipse_icon(&mut buf, w, h, 45.0, 25.0, 12.0, white);
        draw_power_icon(&mut buf, w, h, 0.0, 0.0, 9.0, white);
        draw_chevron_up(&mut buf, w, h, 39.0, 19.0, 9.0, white);
        assert!(buf.iter().any(|&b| b != 0));
    }

    #[test]
    fn blended_pixels_stay_premultiplied() {
        // UpdateLayeredWindow draws bright fringes when a colour is above its alpha
        let (w, h) = (24, 24);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        draw_rounded_rect(&mut buf, w, h, 1.0, 1.0, 23.0, 23.0, 6.0, (18, 22, 30, 0.58), None);
        draw_circle(&mut buf, w, h, 12.0, 12.0, 6.0, (240, 180, 76, 0.7));
        for px in buf.chunks(4) {
            assert!(px[..3].iter().all(|&c| c <= px[3]), "{px:?}");
        }
    }

    #[test]
    fn slider_covers_0_to_100_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let w = (BAR_WIDTH_LOGICAL * scale).round() as i32;
            let (x0, x1) = hover_slider_bounds(w, scale as f32);
            assert!(x0 >= 42.0 * scale as f32 - 1.0 && x1 <= w as f32 - 24.0 * scale as f32);
            assert_eq!(slider_pct(w, scale as f32, 0), 0);
            assert_eq!(slider_pct(w, scale as f32, x0 as i32), 0);
            assert_eq!(slider_pct(w, scale as f32, ((x0 + x1) / 2.0) as i32), 50);
            assert_eq!(slider_pct(w, scale as f32, x1.ceil() as i32), 100);
            assert_eq!(slider_pct(w, scale as f32, w), 100);
        }
    }
}
