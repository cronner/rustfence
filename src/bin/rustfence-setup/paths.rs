//! Path rules for the installer: normalization, safety checks and PATH editing.

use std::path::{Path, PathBuf};

use crate::APP_NAME;

/// Lower-case path text with forward slashes and quotes normalized and trailing separators
/// removed, for comparing paths and PATH entries.
pub fn norm_path(s: &str) -> String {
    let t = s.trim().trim_matches('"').replace('/', "\\");
    let t = if t.len() > 3 {
        t.trim_end_matches('\\')
    } else {
        t.as_str()
    };
    t.to_lowercase()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    norm_path(&a.to_string_lossy()) == norm_path(&b.to_string_lossy())
}

/// Turn forward slashes into backslashes and drop trailing separators, so the install folder
/// has one canonical form wherever it is written: registry, PATH and shortcuts.
pub fn clean_path(s: &str) -> String {
    let t = s.trim().replace('/', "\\");
    let root_len = if t.starts_with("\\\\") {
        2
    } else if t.len() >= 3 && t.as_bytes()[1] == b':' {
        3
    } else {
        1
    };
    if t.len() > root_len {
        t.trim_end_matches('\\').to_string()
    } else {
        t
    }
}

pub fn default_install_dir_in(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Programs").join(APP_NAME)
}

fn absolutize(dir: &Path) -> Result<PathBuf, String> {
    if dir.is_absolute() {
        Ok(dir.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(dir))
            .map_err(|e| format!("cannot resolve {}: {e}", dir.display()))
    }
}

/// Check an install folder and return it in canonical form: a full, cleaned path that is not
/// a drive root, a system folder or inside the Windows folder.
pub fn validate_install_dir(dir: &Path) -> Result<PathBuf, String> {
    if dir.as_os_str().is_empty() {
        return Err("the install folder is empty".to_string());
    }
    let path = absolutize(dir)?;
    let path = PathBuf::from(clean_path(&path.to_string_lossy()));
    if !path.is_absolute() {
        return Err(format!(
            "the install folder must be a full path: {}",
            dir.display()
        ));
    }
    if path.parent().is_none() {
        return Err(format!(
            "refusing to use a drive root as install folder: {}",
            path.display()
        ));
    }
    let norm = norm_path(&path.to_string_lossy());
    for var in [
        "WINDIR",
        "SystemRoot",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "PUBLIC",
    ] {
        if let Some(value) = std::env::var_os(var)
            && norm == norm_path(&value.to_string_lossy())
        {
            return Err(format!(
                "refusing to use a system folder as install folder: {}",
                path.display()
            ));
        }
    }
    if let Some(windir) = std::env::var_os("WINDIR") {
        let windows = norm_path(&windir.to_string_lossy());
        if norm.starts_with(&format!("{windows}\\")) {
            return Err(format!(
                "refusing to install inside the Windows folder: {}",
                path.display()
            ));
        }
    }
    Ok(path)
}

/// Add `dir` to a PATH value unless it is already there. Returns `None` when nothing changes.
pub fn path_with_dir(current: &str, dir: &str) -> Option<String> {
    let want = norm_path(dir);
    if current
        .split(';')
        .any(|e| !e.trim().is_empty() && norm_path(e) == want)
    {
        return None;
    }
    let trimmed = current.trim_end_matches(';');
    let updated = if trimmed.is_empty() {
        dir.to_string()
    } else {
        format!("{trimmed};{dir}")
    };
    Some(updated)
}

/// Remove every `dir` entry from a PATH value. Returns `None` when nothing changes.
pub fn path_without_dir(current: &str, dir: &str) -> Option<String> {
    let want = norm_path(dir);
    let entries: Vec<&str> = current.split(';').collect();
    if !entries
        .iter()
        .any(|e| !e.trim().is_empty() && norm_path(e) == want)
    {
        return None;
    }
    let updated = entries
        .into_iter()
        .filter(|e| !e.trim().is_empty() && norm_path(e) != want)
        .collect::<Vec<_>>()
        .join(";");
    Some(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths() {
        assert_eq!(norm_path(r"C:\Apps\RustFence"), r"c:\apps\rustfence");
        assert_eq!(norm_path("c:/apps/rustfence/"), r"c:\apps\rustfence");
        assert_eq!(norm_path(r#""C:\Apps\RustFence""#), r"c:\apps\rustfence");
        assert_eq!(norm_path(r"C:\"), r"c:\");
        assert!(same_path(
            Path::new(r"C:\Apps\RustFence"),
            Path::new("c:/apps/rustfence/")
        ));
    }

    #[test]
    fn cleans_paths() {
        assert_eq!(clean_path("C:/Apps/RustFence/"), r"C:\Apps\RustFence");
        assert_eq!(clean_path(r"C:\Apps\RustFence\\"), r"C:\Apps\RustFence");
        assert_eq!(clean_path(r"C:\"), r"C:\");
        assert_eq!(clean_path(r"\\server\share\"), r"\\server\share");
    }

    #[test]
    fn default_dir_is_under_local_app_data() {
        let base = Path::new(r"C:\Users\me\AppData\Local");
        assert_eq!(
            default_install_dir_in(base),
            PathBuf::from(r"C:\Users\me\AppData\Local\Programs\RustFence")
        );
    }

    #[test]
    fn refuses_unsafe_install_dirs() {
        assert!(validate_install_dir(Path::new(r"C:\")).is_err());
        assert!(validate_install_dir(Path::new("C:")).is_err());
        if std::env::var_os("WINDIR").is_some() {
            assert!(validate_install_dir(Path::new(r"C:\Windows\System32")).is_err());
            assert!(validate_install_dir(Path::new(r"C:\Windows")).is_err());
        }
        let ok = std::env::temp_dir().join("rf-setup-unit-test");
        assert!(validate_install_dir(&ok).is_ok());
    }

    #[test]
    fn validate_returns_a_canonical_path() {
        let dir = std::env::temp_dir().join("rf-setup-unit-test");
        let raw = format!("{}/", dir.to_string_lossy().replace('\\', "/"));
        assert_eq!(validate_install_dir(Path::new(&raw)).unwrap(), dir);
    }

    #[test]
    fn adds_and_removes_path_entries() {
        let dir = r"C:\Apps\RustFence";
        assert_eq!(path_with_dir("", dir), Some(dir.to_string()));
        assert_eq!(
            path_with_dir(r"C:\Windows;C:\Tools", dir),
            Some(format!(r"C:\Windows;C:\Tools;{dir}"))
        );
        assert_eq!(
            path_with_dir(r"C:\Windows;", dir),
            Some(format!(r"C:\Windows;{dir}"))
        );
        // Already present, regardless of case, slashes, quotes or trailing separator.
        assert_eq!(path_with_dir(r"C:\Windows;c:/apps/rustfence/", dir), None);
        assert_eq!(path_with_dir(r#""C:\Apps\RustFence""#, dir), None);

        assert_eq!(
            path_without_dir(&format!(r"C:\Windows;{dir};D:\X"), dir),
            Some(r"C:\Windows;D:\X".to_string())
        );
        assert_eq!(path_without_dir(dir, dir), Some(String::new()));
        assert_eq!(path_without_dir(r"C:\Windows;C:\Tools", dir), None);
    }
}
