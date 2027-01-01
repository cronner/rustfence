//! Change notifications for the desktop folders.
//!
//! `SHChangeNotifyRegister` tells us when Explorer sees a file, folder or association change.
//! The app then rescans the desktop at once instead of waiting for the next poll.
//!
//! The desktop and public desktop known-folder PIDLs are registered in one call. The shell
//! keeps using the PIDLs until the registration is removed, so they stay allocated here and
//! are freed in `Drop`.
//!
//! The `windows` crate only exposes `SHChangeNotifyRegister` and `SHGetKnownFolderIDList` when
//! its `Win32_UI_Shell_Common` feature is enabled. That feature is not enabled in this
//! project, so the three shell32 calls and their small C structs are declared here. The
//! layout matches the Windows SDK `shellapi.h` declarations.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, SHCNE_DISKEVENTS,
};
use windows::core::{BOOL, GUID, HRESULT};

const SHCNRF_INTERRUPT_LEVEL: i32 = 0x0001;
const SHCNRF_SHELL_LEVEL: i32 = 0x0002;

/// One entry in the array passed to `SHChangeNotifyRegister`.
#[repr(C)]
struct ShChangeNotifyEntry {
    pidl: *mut c_void,
    recursive: BOOL,
}

// `SHGetKnownFolderIDList` returns a PIDL allocated with the COM task allocator; `CoTaskMemFree`
// releases it. The PPIDL out-parameter is the fourth argument.
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderIDList(
        rfid: *const GUID,
        dwflags: u32,
        htoken: *mut c_void,
        ppidl: *mut *mut c_void,
    ) -> HRESULT;

    fn SHChangeNotifyRegister(
        hwnd: HWND,
        fsources: i32,
        fevents: i32,
        wmsg: u32,
        centries: i32,
        pshcne: *const ShChangeNotifyEntry,
    ) -> u32;

    fn SHChangeNotifyDeregister(ulid: u32) -> BOOL;
}

/// A live shell change-notification registration. Dropping it removes the registration and
/// frees the PIDLs it was registered with.
pub struct ShellNotify {
    registration: u32,
    pidls: Vec<*mut c_void>,
}

/// Register `hwnd` to receive `message` whenever the Desktop or Public Desktop changes.
/// Returns `None` when the window is null or the shell rejects the registration.
pub fn register(hwnd: HWND, message: u32) -> Option<ShellNotify> {
    if hwnd.0.is_null() {
        return None;
    }

    let mut pidls: Vec<*mut c_void> = Vec::with_capacity(2);
    for folder in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
        let mut pidl: *mut c_void = null_mut();
        // SAFETY: `folder` points to a valid known-folder GUID and `pidl` is a valid out
        // pointer. A failure leaves `pidl` null, which is skipped below.
        let hr = unsafe {
            SHGetKnownFolderIDList(
                folder as *const GUID,
                KF_FLAG_DEFAULT.0 as u32,
                null_mut(),
                &mut pidl,
            )
        };
        if hr.0 >= 0 && !pidl.is_null() {
            pidls.push(pidl);
        }
    }
    if pidls.is_empty() {
        return None;
    }

    let entries: Vec<ShChangeNotifyEntry> = pidls
        .iter()
        .map(|&pidl| ShChangeNotifyEntry {
            pidl,
            recursive: BOOL(0),
        })
        .collect();

    // SAFETY: `hwnd` is a valid window or null (checked above), `entries` is a live array of
    // `centries` entries and the shell copies what it needs for the callback registration.
    let registration = unsafe {
        SHChangeNotifyRegister(
            hwnd,
            SHCNRF_SHELL_LEVEL | SHCNRF_INTERRUPT_LEVEL,
            SHCNE_DISKEVENTS.0 as i32,
            message,
            entries.len() as i32,
            entries.as_ptr(),
        )
    };
    if registration == 0 {
        for pidl in pidls {
            // SAFETY: PIDLs allocated by the COM task allocator above.
            unsafe {
                CoTaskMemFree(Some(pidl as *const c_void));
            }
        }
        return None;
    }

    Some(ShellNotify {
        registration,
        pidls,
    })
}

impl Drop for ShellNotify {
    fn drop(&mut self) {
        if self.registration != 0 {
            // SAFETY: removes the registration created for this value.
            unsafe {
                let _ = SHChangeNotifyDeregister(self.registration);
            }
            self.registration = 0;
        }
        for pidl in self.pidls.drain(..) {
            // SAFETY: each PIDL was allocated by `SHGetKnownFolderIDList` and freed once here.
            unsafe {
                CoTaskMemFree(Some(pidl as *const c_void));
            }
        }
    }
}
