//! Notification-area (tray) icon.

use std::sync::OnceLock;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{HICON, LoadIconW, RegisterWindowMessageW};
use windows::core::w;

use crate::win;

const TRAY_UID: u32 = 1;
const TIP: &str = "RustFence — click for settings, right-click for options";

fn base(owner: HWND) -> NOTIFYICONDATAW {
    // SAFETY: NOTIFYICONDATAW is a plain C struct; all-zero is a valid starting value.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = owner;
    nid.uID = TRAY_UID;
    nid
}

/// Add the tray icon. `callback_message` is posted to `owner` with the mouse event in lParam.
pub fn add(owner: HWND, icon: HICON, tooltip: &str, callback_message: u32) -> bool {
    let mut nid = base(owner);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = callback_message;
    nid.hIcon = icon;
    for (dst, ch) in nid.szTip.iter_mut().zip(tooltip.encode_utf16()) {
        *dst = ch;
    }
    // SAFETY: `nid` is fully initialized and lives for the duration of the call.
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() }
}

/// Add the tray icon, loading RustFence's embedded icon (resource id 1).
pub fn add_default(owner: HWND, callback_message: u32) -> bool {
    // SAFETY: loading our own embedded icon resource.
    let icon =
        unsafe { LoadIconW(Some(win::hinstance()), win::int_resource(1)) }.unwrap_or_default();
    add(owner, icon, TIP, callback_message)
}

/// The message Explorer broadcasts after the taskbar has been (re)created.
pub fn taskbar_created_message() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| {
        // SAFETY: plain message registration.
        unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
    })
}

pub fn remove(owner: HWND) {
    let nid = base(owner);
    // SAFETY: removing the icon we added for this owner window.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}
