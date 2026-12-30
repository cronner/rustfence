//! Finding Explorer's desktop windows.
//!
//! On Windows 11 the desktop is the top-level `Progman` window; its children are
//! `SHELLDLL_DefView` (the icon view) and a `WorkerW` that paints the wallpaper. On Windows 10
//! `SHELLDLL_DefView` lives inside a top-level `WorkerW`.
//!
//! RustFence's fences, free icons and overlay are child windows of `SHELLDLL_DefView`, so they
//! are part of the desktop itself: they stay behind normal windows, they show and hide with
//! "Show desktop", and Explorer never raises the desktop above them. While RustFence runs, the
//! icon list `SysListView32` inside the view is hidden so Explorer's own icons do not show
//! under our copies. A small guard process puts the list back if RustFence dies hard.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, SW_HIDE, SW_SHOWNA, ShowWindow,
};
use windows::core::{PCWSTR, w};

use crate::win;

#[derive(Clone, Copy, Debug)]
pub struct DesktopLayer {
    pub progman: usize,
    /// The icon view (`SHELLDLL_DefView`): the parent of every RustFence window.
    pub defview: usize,
    /// Explorer's icon list (`SysListView32`) inside the view; 0 when it is not there.
    pub list: usize,
}

impl DesktopLayer {
    pub fn defview_window(&self) -> HWND {
        win::hwnd(self.defview)
    }

    pub fn list_window(&self) -> HWND {
        win::hwnd(self.list)
    }
}

/// Locate Explorer's desktop windows.
pub fn setup() -> Option<DesktopLayer> {
    inspect().filter(|l| l.defview != 0)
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
        let list = defview
            .and_then(|dv| {
                FindWindowExW(Some(dv), None, w!("SysListView32"), PCWSTR::null())
                    .ok()
                    .filter(|h| !h.0.is_null())
            })
            .unwrap_or_default();
        Some(DesktopLayer {
            progman: win::hval(progman),
            defview: defview.map(win::hval).unwrap_or(0),
            list: win::hval(list),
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

/// Raw handle of Explorer's icon list while we hide it, so crash handlers can restore it
/// without allocating or looking anything up.
static HIDDEN_LIST: AtomicIsize = AtomicIsize::new(0);

/// Show or hide Explorer's desktop icon list.
pub fn set_icons_visible(list: HWND, visible: bool) {
    if list.0.is_null() {
        return;
    }
    // SAFETY: toggling visibility of Explorer's desktop icon list window.
    unsafe {
        let _ = ShowWindow(list, if visible { SW_SHOWNA } else { SW_HIDE });
    }
    HIDDEN_LIST.store(
        if visible { 0 } else { win::hval(list) as isize },
        Ordering::SeqCst,
    );
}

/// Make Explorer's hidden icon list visible again. Allocation-free; safe to call from a panic
/// hook or an unhandled-exception filter.
pub fn restore_hidden_icons_now() {
    let raw = HIDDEN_LIST.swap(0, Ordering::SeqCst);
    if raw != 0 {
        // SAFETY: plain ShowWindow on the handle stored when we hid the icon list.
        unsafe {
            let _ = ShowWindow(win::hwnd(raw as usize), SW_SHOWNA);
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

/// Find Explorer's icon list afresh (used by `--restore-icons`, the guard and on shutdown).
pub fn find_current_list() -> Option<HWND> {
    // SAFETY: plain window lookup.
    let progman = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) }.ok()?;
    let defview = find_defview(progman)?;
    // SAFETY: plain child lookup inside the view.
    unsafe { FindWindowExW(Some(defview), None, w!("SysListView32"), PCWSTR::null()) }
        .ok()
        .filter(|h| !h.0.is_null())
}

/// Put Explorer's desktop icons back. Safe to call when they were never hidden.
pub fn restore_icons() -> bool {
    match find_current_list() {
        Some(list) => {
            set_icons_visible(list, true);
            true
        }
        None => false,
    }
}
