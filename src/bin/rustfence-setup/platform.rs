//! Thin Win32 and COM helpers for the installer: dialogs, registry, shortcuts and processes.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, SetFileAttributesW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, HWND_BROADCAST, IDYES, MB_ICONERROR, MB_ICONINFORMATION,
    MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW,
    PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CLOSE, WM_SETTINGCHANGE,
};
use windows::core::{Interface, PCWSTR, PWSTR, w};

use crate::APP_NAME;

/// Attach to the parent console (when there is one) and initialize COM for this thread,
/// which shortcut creation through `IShellLinkW` needs.
pub fn init() {
    // SAFETY: both calls are harmless process/thread setup.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

pub fn ask_yes_no(text: &str) -> bool {
    show(text, MB_YESNO | MB_ICONQUESTION).0 == IDYES.0
}

pub fn info_box(text: &str) {
    show(text, MB_OK | MB_ICONINFORMATION);
}

pub fn error_box(text: &str) {
    show(text, MB_OK | MB_ICONERROR);
}

fn show(
    text: &str,
    style: MESSAGEBOX_STYLE,
) -> windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_RESULT {
    let body = wide(text);
    let title = wide(&format!("{APP_NAME} setup"));
    // SAFETY: both strings are valid NUL-terminated buffers for the duration of the call.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            style | MB_SETFOREGROUND,
        )
    }
}

/// UTF-16 with a trailing NUL, for Win32 string parameters.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn decode_utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

pub struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: closes a key handle owned by this wrapper.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

pub fn reg_open(subkey: &str, sam: REG_SAM_FLAGS) -> Option<RegKey> {
    let w = wide(subkey);
    let mut key = HKEY::default();
    // SAFETY: valid root key; `w` is NUL-terminated; `key` is a valid out-pointer.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(w.as_ptr()),
            Some(0),
            sam,
            &mut key,
        )
    };
    if rc.0 == 0 { Some(RegKey(key)) } else { None }
}

pub fn reg_create(subkey: &str) -> Result<RegKey, String> {
    let w = wide(subkey);
    let mut key = HKEY::default();
    // SAFETY: valid root key; `w` is NUL-terminated; `key` is a valid out-pointer.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut key,
            None,
        )
    };
    if rc.0 == 0 {
        Ok(RegKey(key))
    } else {
        Err(format!(
            "cannot create the registry key {subkey} (code {})",
            rc.0
        ))
    }
}

/// Delete a key with all its values and subkeys. A missing key is not an error.
pub fn reg_delete_tree(subkey: &str) -> Result<(), String> {
    let w = wide(subkey);
    // SAFETY: valid root key and NUL-terminated subkey string.
    let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(w.as_ptr())) };
    if rc.0 == 0 || rc.0 == 2 {
        Ok(())
    } else {
        Err(format!(
            "cannot remove the registry key {subkey} (code {})",
            rc.0
        ))
    }
}

impl RegKey {
    fn write(&self, name: &str, ty: REG_VALUE_TYPE, bytes: &[u8]) -> Result<(), String> {
        let wname = wide(name);
        // SAFETY: valid key handle, NUL-terminated value name and a byte buffer of known size.
        let rc = unsafe { RegSetValueExW(self.0, PCWSTR(wname.as_ptr()), None, ty, Some(bytes)) };
        if rc.0 == 0 {
            Ok(())
        } else {
            Err(format!(
                "cannot write the registry value {name} (code {})",
                rc.0
            ))
        }
    }

    /// Raw bytes and type of a value, without expanding environment variables.
    pub fn get_raw(&self, name: &str) -> Option<(Vec<u8>, REG_VALUE_TYPE)> {
        let wname = wide(name);
        let mut ty = REG_VALUE_TYPE(0);
        let mut len = 0u32;
        // SAFETY: first call asks for the size only; both out-pointers are valid.
        let rc = unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(wname.as_ptr()),
                None,
                Some(&mut ty),
                None,
                Some(&mut len),
            )
        };
        if rc.0 != 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        // SAFETY: `buf` has room for `len` bytes and lives for the duration of the call.
        let rc = unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(wname.as_ptr()),
                None,
                Some(&mut ty),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
        };
        if rc.0 != 0 {
            return None;
        }
        buf.truncate(len as usize);
        Some((buf, ty))
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let (buf, ty) = self.get_raw(name)?;
        if ty != REG_SZ && ty != windows::Win32::System::Registry::REG_EXPAND_SZ {
            return None;
        }
        Some(decode_utf16(&buf))
    }

    pub fn set_string(&self, name: &str, value: &str, ty: REG_VALUE_TYPE) -> Result<(), String> {
        let data = wide(value);
        let mut bytes = Vec::with_capacity(data.len() * 2);
        for unit in &data {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        self.write(name, ty, &bytes)
    }

    pub fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        self.write(name, REG_DWORD, &value.to_le_bytes())
    }

    pub fn delete_value(&self, name: &str) -> Result<(), String> {
        let wname = wide(name);
        // SAFETY: valid key handle and NUL-terminated value name.
        let rc = unsafe {
            windows::Win32::System::Registry::RegDeleteValueW(self.0, PCWSTR(wname.as_ptr()))
        };
        if rc.0 == 0 || rc.0 == 2 {
            Ok(())
        } else {
            Err(format!(
                "cannot delete the registry value {name} (code {})",
                rc.0
            ))
        }
    }
}

pub fn broadcast_environment_change() {
    let param = wide("Environment");
    // SAFETY: `param` is a valid NUL-terminated string for the duration of the call.
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(param.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            5000,
            None,
        );
    }
}

pub fn create_shortcut(
    lnk: &Path,
    target: &Path,
    workdir: &Path,
    description: &str,
    icon: &Path,
) -> Result<(), String> {
    let target_w = wide(&target.to_string_lossy());
    let workdir_w = wide(&workdir.to_string_lossy());
    let desc_w = wide(description);
    let icon_w = wide(&icon.to_string_lossy());
    let lnk_w = wide(&lnk.to_string_lossy());
    let fail = |what: &str, e: windows::core::Error| {
        format!("cannot create the shortcut {} ({what}: {e})", lnk.display())
    };
    // SAFETY: COM is initialized for this thread in `init`; every string is a valid
    // NUL-terminated buffer that outlives the call.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| fail("ShellLink", e))?;
        link.SetPath(PCWSTR(target_w.as_ptr()))
            .map_err(|e| fail("SetPath", e))?;
        link.SetWorkingDirectory(PCWSTR(workdir_w.as_ptr()))
            .map_err(|e| fail("SetWorkingDirectory", e))?;
        link.SetDescription(PCWSTR(desc_w.as_ptr()))
            .map_err(|e| fail("SetDescription", e))?;
        link.SetIconLocation(PCWSTR(icon_w.as_ptr()), 0)
            .map_err(|e| fail("SetIconLocation", e))?;
        let file: IPersistFile = link.cast().map_err(|e| fail("IPersistFile", e))?;
        file.Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| fail("Save", e))?;
    }
    Ok(())
}

pub fn host_window() -> Option<HWND> {
    // SAFETY: plain window lookup by class and title.
    unsafe {
        FindWindowW(w!("RustFenceHost"), w!("RustFence Host"))
            .ok()
            .filter(|h| !h.0.is_null())
    }
}

pub fn window_process_path(hwnd: HWND) -> Option<PathBuf> {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    // SAFETY: opens a query-only handle to the process that owns the window.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is a writable buffer with its length passed in `len`.
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    // SAFETY: closes the handle opened above.
    unsafe {
        let _ = CloseHandle(process);
    }
    result.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}

/// Ask the RustFence host window to close; the app then exits normally.
pub fn close_windows_host(hwnd: HWND) {
    // SAFETY: posts WM_CLOSE to the running app's host window.
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// True when the file exists and cannot be opened for writing, which is what Windows does
/// to the image file of a running program.
pub fn is_locked(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .is_err()
}

/// Clear a read-only attribute so the file can be replaced.
pub fn clear_readonly(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        let wpath = wide(&path.to_string_lossy());
        // SAFETY: `wpath` is a valid NUL-terminated path; failure is reported by the write.
        unsafe {
            let _ = SetFileAttributesW(PCWSTR(wpath.as_ptr()), FILE_ATTRIBUTE_NORMAL);
        }
    }
}

/// Today's local date as `YYYYMMDD`, the form the uninstall registry value `InstallDate` uses.
pub fn install_date() -> String {
    // SAFETY: plain out-struct call.
    let st = unsafe { GetLocalTime() };
    format!("{:04}{:02}{:02}", st.wYear, st.wMonth, st.wDay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf16_registry_strings() {
        let mut bytes = Vec::new();
        for unit in wide("hej") {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&[0, 0]);
        assert_eq!(decode_utf16(&bytes), "hej");
        assert_eq!(decode_utf16(&[]), "");
    }

    #[test]
    fn install_date_has_eight_digits() {
        let date = install_date();
        assert_eq!(date.len(), 8, "unexpected date: {date}");
        assert!(date.starts_with("20"));
        assert!(date.chars().all(|c| c.is_ascii_digit()));
    }
}
