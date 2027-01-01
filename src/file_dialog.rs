//! Native Windows open/save file dialogs for layout export and import.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::core::{PCWSTR, PWSTR};

/// Filter pairs: display name, pattern, ending with a double NUL.
const FILTER: &str = "JSON files (*.json)\0*.json\0All files (*.*)\0*.*\0\0";

fn show(
    owner: HWND,
    title: &str,
    initial_dir: Option<&Path>,
    default_name: &str,
    save: bool,
) -> Option<PathBuf> {
    let filter: Vec<u16> = FILTER.encode_utf16().collect();
    let title = crate::win::wide(title);
    let initial_dir = initial_dir.map(|p| crate::win::wide(&p.to_string_lossy()));
    let default_ext = crate::win::wide("json");

    let mut file = vec![0u16; 32768];
    if save && !default_name.is_empty() {
        let name: Vec<u16> = default_name.encode_utf16().collect();
        let n = name.len().min(file.len() - 1);
        file[..n].copy_from_slice(&name[..n]);
    }

    let mut flags = OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if save {
        flags |= OFN_OVERWRITEPROMPT;
    } else {
        flags |= OFN_FILEMUSTEXIST;
    }

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrInitialDir: initial_dir
            .as_ref()
            .map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: flags,
        lpstrDefExt: if save {
            PCWSTR(default_ext.as_ptr())
        } else {
            PCWSTR::null()
        },
        ..Default::default()
    };

    // SAFETY: all pointers in `ofn` refer to buffers that outlive the call, and the
    // structure size is set as required by the Win32 dialog API.
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        }
    };
    if !ok.as_bool() {
        return None;
    }
    let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    if end == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&file[..end])))
}

/// Ask the user for an existing JSON file to open.
pub fn open_json(owner: HWND, title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    show(owner, title, initial_dir, "", false)
}

/// Ask the user where to save a JSON file, suggesting `default_name`.
pub fn save_json(
    owner: HWND,
    title: &str,
    default_name: &str,
    initial_dir: Option<&Path>,
) -> Option<PathBuf> {
    show(owner, title, initial_dir, default_name, true)
}
