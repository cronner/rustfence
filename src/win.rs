//! Small Win32 helpers shared by the rest of the app.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForMonitor;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetClassNameW, GetClientRect, GetCursorPos, IsWindowVisible,
};
use windows::core::PCWSTR;

use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI;
use windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics;
use windows::core::BOOL;

use crate::layout::Rect;

/// Wrap a raw handle value stored in app state as an `HWND`.
pub fn hwnd(value: usize) -> HWND {
    HWND(value as *mut c_void)
}

/// Raw handle value for storing an `HWND` in app state.
pub fn hval(hwnd: HWND) -> usize {
    hwnd.0 as usize
}

/// UTF-16 with a trailing NUL, for Win32 string parameters.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 without a NUL, for GDI+ calls that take an explicit length.
pub fn wide_raw(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The module handle of this executable, typed as `HINSTANCE`.
pub fn hinstance() -> HINSTANCE {
    // SAFETY: `GetModuleHandleW(None)` asks for the current module and never fails in a normal process.
    let module = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    HINSTANCE(module.0)
}

pub fn lparam_x(lp: LPARAM) -> i32 {
    (lp.0 & 0xffff) as u16 as i16 as i32
}

pub fn lparam_y(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xffff) as u16 as i16 as i32
}

pub fn rect_from_win(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    // SAFETY: `p` is a valid out-pointer for the lifetime of the call.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

pub fn client_to_screen(hwnd: HWND, x: i32, y: i32) -> (i32, i32) {
    let mut p = POINT { x, y };
    // SAFETY: `p` is a valid in/out point for the lifetime of the call.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
    }
    (p.x, p.y)
}

pub fn screen_to_client(hwnd: HWND, x: i32, y: i32) -> (i32, i32) {
    let mut p = POINT { x, y };
    // SAFETY: `p` is a valid in/out point for the lifetime of the call.
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    (p.x, p.y)
}

/// Size of the client area of `hwnd`.
pub fn client_size(hwnd: HWND) -> Rect {
    let mut r = RECT::default();
    // SAFETY: `r` is a valid out-pointer for the lifetime of the call.
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    Rect::new(0, 0, (r.right - r.left).max(1), (r.bottom - r.top).max(1))
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: `buf` is a valid writable slice for the lifetime of the call.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
    if monitor.0.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is set and `info` outlives the call.
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        Some(info)
    } else {
        None
    }
}

fn monitor_for_point(
    x: i32,
    y: i32,
    flags: windows::Win32::Graphics::Gdi::MONITOR_FROM_FLAGS,
) -> HMONITOR {
    // SAFETY: plain coordinate lookup, no pointers involved.
    unsafe { MonitorFromPoint(POINT { x, y }, flags) }
}

/// Work area (screen rectangle without the taskbar) of the monitor that contains the point.
pub fn work_area_for_point(x: i32, y: i32) -> Rect {
    monitor_info(monitor_for_point(x, y, MONITOR_DEFAULTTONEAREST))
        .map(|i| rect_from_win(i.rcWork))
        .unwrap_or_else(fallback_work_area)
}

/// Full rectangles of every monitor in the current display layout.
pub fn monitor_rects() -> Vec<Rect> {
    unsafe extern "system" fn cb(hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the Vec<Rect> pointer passed to EnumDisplayMonitors below.
        let list = &mut *(data.0 as *mut Vec<Rect>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a valid MONITORINFO buffer with cbSize set.
        if GetMonitorInfoW(hmon, &mut info as *mut MONITORINFO).as_bool() {
            list.push(rect_from_win(info.rcMonitor));
        }
        BOOL(1)
    }
    let mut list: Vec<Rect> = Vec::new();
    // SAFETY: the callback only touches `list` through the pointer passed as lParam.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(cb),
            LPARAM(&mut list as *mut Vec<Rect> as isize),
        );
    }
    if list.is_empty() {
        list.push(virtual_screen_rect());
    }
    list
}

/// Work areas (screen rectangles without the taskbar) of every monitor in the current layout.
pub fn monitor_work_areas() -> Vec<Rect> {
    unsafe extern "system" fn cb(hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the Vec<Rect> pointer passed to EnumDisplayMonitors below.
        let list = &mut *(data.0 as *mut Vec<Rect>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a valid MONITORINFO buffer with cbSize set.
        if GetMonitorInfoW(hmon, &mut info as *mut MONITORINFO).as_bool() {
            list.push(rect_from_win(info.rcWork));
        }
        BOOL(1)
    }
    let mut list: Vec<Rect> = Vec::new();
    // SAFETY: the callback only touches `list` through the pointer passed as lParam.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(cb),
            LPARAM(&mut list as *mut Vec<Rect> as isize),
        );
    }
    if list.is_empty() {
        list.push(primary_work_area());
    }
    list
}

/// Work area of the primary monitor.
pub fn primary_work_area() -> Rect {
    monitor_info(monitor_for_point(0, 0, MONITOR_DEFAULTTOPRIMARY))
        .map(|i| rect_from_win(i.rcWork))
        .unwrap_or_else(fallback_work_area)
}

fn fallback_work_area() -> Rect {
    // SAFETY: plain metrics queries.
    unsafe {
        Rect::new(
            0,
            0,
            GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN),
            GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN),
        )
    }
}

/// Union of every monitor, in physical pixels.
pub fn virtual_screen_rect() -> Rect {
    use windows::Win32::UI::WindowsAndMessaging::{
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    // SAFETY: plain metrics queries.
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    }
}

/// Effective DPI of the monitor that contains the point.
pub fn dpi_for_point(x: i32, y: i32) -> u32 {
    let monitor = monitor_for_point(x, y, MONITOR_DEFAULTTONEAREST);
    let mut dx = 96u32;
    let mut dy = 96u32;
    // SAFETY: both out-pointers are valid for the lifetime of the call.
    let ok = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.is_ok();
    if ok && dx >= 48 { dx } else { 96 }
}

/// Ask Windows to post `WM_MOUSELEAVE` when the mouse leaves `hwnd`.
pub fn track_mouse_leave(hwnd: HWND) {
    let mut event = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: `event` is a valid TRACKMOUSEEVENT with cbSize set, for the duration of the call.
    unsafe {
        let _ = TrackMouseEvent(&mut event);
    }
}

/// Number of logical processors in this process's processor group (at least 1).
pub fn logical_cpu_count() -> u32 {
    use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    let mut info = SYSTEM_INFO::default();
    // SAFETY: `info` is a valid out-pointer for the call.
    unsafe {
        GetSystemInfo(&mut info);
    }
    info.dwNumberOfProcessors.max(1)
}

/// Restrict every thread in this process to one logical CPU, or to all CPUs when `cpu` is
/// `None`. Returns false without changing the mask when `cpu` does not exist.
pub fn set_cpu_affinity(cpu: Option<u32>) -> bool {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetProcessAffinityMask, SetProcessAffinityMask,
    };
    // SAFETY: the current process pseudo-handle needs no cleanup and both masks are valid
    // out-pointers.
    unsafe {
        let process = GetCurrentProcess();
        let mut process_mask = 0usize;
        let mut system_mask = 0usize;
        if GetProcessAffinityMask(process, &mut process_mask, &mut system_mask).is_err() {
            return false;
        }
        let mask = match cpu {
            None => system_mask,
            Some(i) => {
                if i as usize >= usize::BITS as usize {
                    return false;
                }
                let bit = 1usize << i;
                if system_mask & bit == 0 {
                    return false;
                }
                bit
            }
        };
        if mask == 0 {
            return false;
        }
        SetProcessAffinityMask(process, mask).is_ok()
    }
}

/// Make an integer resource id (such as `1`) usable as a `PCWSTR`.
pub fn int_resource(id: usize) -> windows::core::PCWSTR {
    windows::core::PCWSTR(id as *const u16)
}

/// Set the current mouse cursor.
pub fn set_cursor(cursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR) {
    // SAFETY: plain cursor change for the calling thread's input.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(Some(cursor));
    }
}

/// Capture the mouse to `hwnd`.
pub fn set_capture(hwnd: HWND) {
    // SAFETY: plain mouse-capture call on a window we own.
    unsafe {
        let _ = SetCapture(hwnd);
    }
}

/// Release the mouse capture if `hwnd` holds it (sends WM_CAPTURECHANGED to that window).
pub fn release_capture(hwnd: HWND) {
    // SAFETY: plain mouse-capture call; only releases when this window holds it.
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
}

/// First top-level window of the given class whose child of class `child_class` exists.
/// Used to find `SHELLDLL_DefView` when Explorer hosts it inside a `WorkerW`.
pub fn find_window_with_child_class(root_class: &str, child_class: &str) -> Option<HWND> {
    struct Search<'a> {
        root: &'a str,
        child: &'a str,
        found: HWND,
    }
    unsafe extern "system" fn cb(top: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the `&mut Search` passed by `find_window_with_child_class` below.
        let search = &mut *(lp.0 as *mut Search);
        if class_name(top) != search.root || !IsWindowVisible(top).as_bool() {
            return BOOL(1);
        }
        let child = wide(search.child);
        // SAFETY: valid class name and NUL-terminated strings.
        if let Ok(inner) =
            unsafe { FindWindowExW(Some(top), None, PCWSTR(child.as_ptr()), PCWSTR::null()) }
            && !inner.0.is_null()
        {
            search.found = inner;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search {
        root: root_class,
        child: child_class,
        found: HWND::default(),
    };
    // SAFETY: the callback and context pointer are valid for the duration of the enumeration.
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut search as *mut Search as isize));
    }
    if search.found.0.is_null() {
        None
    } else {
        Some(search.found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lparam_round_trip() {
        let x = -5i32;
        let y = 120i32;
        let lp = LPARAM((((y as u16 as u32) << 16) | (x as u16 as u32)) as isize);
        assert_eq!(lparam_x(lp), x);
        assert_eq!(lparam_y(lp), y);
    }

    #[test]
    fn wide_is_nul_terminated() {
        let w = wide("abc");
        assert_eq!(w, vec![97, 98, 99, 0]);
        assert!(wide_raw("abc") == vec![97, 98, 99]);
    }
}
