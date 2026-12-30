//! Finding Explorer's desktop windows.
//!
//! On Windows 11 the desktop is the top-level `Progman` window; its children are
//! `SHELLDLL_DefView` (the icon list) and a `WorkerW` that paints the wallpaper. On Windows 10
//! `SHELLDLL_DefView` lives inside a top-level `WorkerW`. Our fences are top-level layered
//! windows kept directly above the desktop `anchor` (the top-level window that owns
//! `SHELLDLL_DefView`, or `Progman`), so they render on every monitor, stay visible with
//! "Show desktop", and disappear behind normal windows. We hide `SHELLDLL_DefView` while
//! RustFence runs so Explorer's icons do not show between our windows.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GA_ROOT, GetAncestor, SW_HIDE, SW_SHOW, ShowWindow,
};
use windows::core::{PCWSTR, w};

use crate::win;

#[derive(Clone, Copy, Debug)]
pub struct DesktopLayer {
    pub progman: usize,
    pub defview: usize,
    /// Top-level desktop window; our windows sit directly above it in the z-order.
    pub host: usize,
}

impl DesktopLayer {
    pub fn host_window(&self) -> HWND {
        win::hwnd(self.host)
    }

    pub fn defview_window(&self) -> HWND {
        win::hwnd(self.defview)
    }
}

/// Locate Explorer's desktop windows.
pub fn setup() -> Option<DesktopLayer> {
    inspect()
}

/// Locate Explorer's desktop windows without touching Explorer (read-only).
pub fn inspect() -> Option<DesktopLayer> {
    // SAFETY: plain window lookups.
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).ok()?;
        if progman.0.is_null() {
            return None;
        }
        let defview = find_defview(progman);
        // The anchor is the top-level window that hosts the desktop icon view: `Progman` on
        // Windows 11, a top-level `WorkerW` on Windows 10. Our windows go directly above it.
        let anchor = defview
            .map(|dv| GetAncestor(dv, GA_ROOT))
            .filter(|root| !root.0.is_null())
            .unwrap_or(progman);
        Some(DesktopLayer {
            progman: win::hval(progman),
            defview: defview.map(win::hval).unwrap_or(0),
            host: win::hval(anchor),
        })
    }
}

fn find_defview(progman: HWND) -> Option<HWND> {
    // SAFETY: plain window-tree lookups.
    unsafe {
        if let Ok(dv) = FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null())
            && !dv.0.is_null()
        {
            return Some(dv);
        }
    }
    // Some Explorer builds keep the icon view inside a top-level WorkerW instead.
    win::find_window_with_child_class("WorkerW", "SHELLDLL_DefView")
}

/// Raw handle of `SHELLDLL_DefView` while we hide it, so crash handlers can restore it
/// without allocating or looking anything up.
static HIDDEN_DEFVIEW: AtomicIsize = AtomicIsize::new(0);

/// Show or hide Explorer's desktop icon view.
pub fn set_defview_visible(defview: HWND, visible: bool) {
    if defview.0.is_null() {
        return;
    }
    // SAFETY: toggling visibility of Explorer's desktop icon window.
    unsafe {
        let _ = ShowWindow(defview, if visible { SW_SHOW } else { SW_HIDE });
    }
    HIDDEN_DEFVIEW.store(
        if visible {
            0
        } else {
            win::hval(defview) as isize
        },
        Ordering::SeqCst,
    );
}

/// Make the hidden icon view visible again. Allocation-free; safe to call from a panic hook
/// or an unhandled-exception filter.
pub fn restore_hidden_defview_now() {
    let raw = HIDDEN_DEFVIEW.swap(0, Ordering::SeqCst);
    if raw != 0 {
        // SAFETY: plain ShowWindow on the handle stored when we hid the icon view.
        unsafe {
            let _ = ShowWindow(win::hwnd(raw as usize), SW_SHOW);
        }
    }
}

/// Marker file that records that RustFence hid the desktop icons, so a hard kill
/// (Task Manager "End task", power loss) gets repaired on the next start.
pub fn marker_path(config_dir: &Path) -> PathBuf {
    config_dir.join("icons_hidden.flag")
}

pub fn write_hidden_marker(config_dir: &Path) {
    let _ = std::fs::create_dir_all(config_dir);
    let _ = std::fs::write(marker_path(config_dir), b"hidden\n");
}

pub fn clear_hidden_marker(config_dir: &Path) {
    let _ = std::fs::remove_file(marker_path(config_dir));
}

pub fn hidden_marker_exists(config_dir: &Path) -> bool {
    marker_path(config_dir).exists()
}

/// Find `SHELLDLL_DefView` afresh (used by `--restore-icons` and on shutdown).
pub fn find_current_defview() -> Option<HWND> {
    // SAFETY: plain window lookup.
    let progman = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) }.ok()?;
    find_defview(progman)
}

/// Put Explorer's desktop icons back. Safe to call when they were never hidden.
pub fn restore_icons() -> bool {
    match find_current_defview() {
        Some(dv) => {
            set_defview_visible(dv, true);
            true
        }
        None => false,
    }
}
