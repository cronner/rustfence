//! Reading the real desktop folders (user + public) via the shell known folders.

use std::collections::HashSet;
use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};
use windows::core::GUID;

use crate::model::{self, DesktopItem};

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: `id` is a valid known-folder GUID; the returned string is freed with `CoTaskMemFree`.
    unsafe {
        let pw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let text = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
        text.map(PathBuf::from)
    }
}

/// The folders whose top-level entries make up the desktop: user first, then public.
pub fn desktop_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in [
        known_folder(&FOLDERID_Desktop),
        known_folder(&FOLDERID_PublicDesktop),
    ]
    .into_iter()
    .flatten()
    {
        if dir.is_dir() && !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

/// Where the JSON config lives by default (`%APPDATA%\RustFence`).
pub fn default_config_dir() -> PathBuf {
    known_folder(&FOLDERID_RoamingAppData)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("RustFence")
}

/// Scan the desktop folders for visible items, sorted folders-first then by name.
pub fn scan_items() -> Vec<DesktopItem> {
    scan_items_in(&desktop_dirs())
}

/// Scan the given folders for visible items, sorted folders-first then by name.
/// `--scan-dir` passes its folders here so diagnostics and tests can run on a sample folder
/// without touching the real desktop.
pub fn scan_items_in(dirs: &[PathBuf]) -> Vec<DesktopItem> {
    let mut out: Vec<DesktopItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let lower = file_name.to_ascii_lowercase();
            if lower == "desktop.ini" || lower == "thumbs.db" {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            let attrs = std::os::windows::fs::MetadataExt::file_attributes(&meta);
            if attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 {
                continue;
            }
            let is_dir = meta.is_dir();
            let key = path.to_string_lossy().into_owned();
            if !seen.insert(key.clone()) {
                continue;
            }
            let ext = if is_dir {
                String::new()
            } else {
                file_name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default()
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let size = if is_dir { 0 } else { meta.len() };
            out.push(DesktopItem {
                key,
                name: model::display_name(&file_name, is_dir),
                is_dir,
                category: model::classify(&file_name, is_dir),
                ext,
                modified,
                size,
            });
        }
    }
    model::sort_items(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_dirs_contains_the_user_desktop() {
        let dirs = desktop_dirs();
        assert!(!dirs.is_empty());
        assert!(dirs[0].is_dir());
    }

    #[test]
    fn scan_returns_unique_keys() {
        let items = scan_items();
        let mut keys: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        let total = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), total);
    }
}
