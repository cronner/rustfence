//! Automatic update check against the latest GitHub release.
//!
//! Runs once in a background thread at startup. It never blocks the desktop, never shows a
//! dialog on failure, and only reports the result to the open settings window.

use std::ffi::c_void;
use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{PCWSTR, w};

const HOST: &str = "api.github.com";
const PATH: &str = "/repos/cronner/rustfence/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Checking,
    UpToDate,
    Newer(String),
    Failed,
}

static STATE: Mutex<UpdateState> = Mutex::new(UpdateState::Checking);

/// The last known result of the automatic update check.
pub fn status() -> UpdateState {
    STATE
        .lock()
        .map(|s| s.clone())
        .unwrap_or(UpdateState::Checking)
}

/// Short text for the About section in the settings window.
pub fn status_text() -> String {
    match status() {
        UpdateState::Checking => "Checking for updates…".to_string(),
        UpdateState::UpToDate => "You have the newest version.".to_string(),
        UpdateState::Newer(tag) => format!(
            "New version {} is available on GitHub.",
            tag.trim_start_matches(['v', 'V'])
        ),
        UpdateState::Failed => "Could not check for updates.".to_string(),
    }
}

/// Start one background check. When it finishes, `message` is posted to `top` so the UI can
/// refresh; the result itself is read with [`status`].
pub fn check_in_background(top: HWND, message: u32) {
    let top_raw = top.0 as isize;
    std::thread::spawn(move || {
        let state = match fetch_latest_tag() {
            Some(tag) => classify(&tag, env!("CARGO_PKG_VERSION")),
            None => UpdateState::Failed,
        };
        if let Ok(mut guard) = STATE.lock() {
            *guard = state;
        }
        // SAFETY: posting to our own host window; if it is gone the call just fails.
        unsafe {
            let hwnd = HWND(top_raw as *mut c_void);
            let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
        }
    });
}

/// Set the state to checking before a new background check starts.
pub fn set_checking() {
    if let Ok(mut guard) = STATE.lock() {
        *guard = UpdateState::Checking;
    }
}

/// Classify a release tag against the running version. An unreadable tag is a failure,
/// never a silent "up to date".
pub fn classify(remote: &str, current: &str) -> UpdateState {
    let (Some(remote_version), Some(current_version)) =
        (parse_version(remote), parse_version(current))
    else {
        return UpdateState::Failed;
    };
    if remote_version > current_version {
        UpdateState::Newer(remote.trim().to_string())
    } else {
        UpdateState::UpToDate
    }
}

/// True when `remote` is a strictly newer calendar version than `current`.
#[cfg(test)]
fn is_newer(remote: &str, current: &str) -> bool {
    matches!(classify(remote, current), UpdateState::Newer(_))
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let s = text.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn fetch_latest_tag() -> Option<String> {
    let host = crate::win::wide(HOST);
    let path = crate::win::wide(PATH);
    let agent = crate::win::wide("RustFence");
    // GitHub requires a User-Agent header; ask for JSON explicitly. The length is passed
    // separately, so this string does not need a trailing NUL.
    let headers: Vec<u16> = "Accept: application/vnd.github+json\r\nUser-Agent: RustFence\r\n"
        .encode_utf16()
        .collect();
    // SAFETY: WinHTTP handles are checked and closed below; all strings outlive the calls.
    unsafe {
        let mut session = WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            session = WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                windows::Win32::Networking::WinHttp::WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
        }
        if session.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session, 3000, 3000, 3000, 5000);
        let result = (|| {
            let connect = WinHttpConnect(session, PCWSTR(host.as_ptr()), 443, 0);
            if connect.is_null() {
                return None;
            }
            let request = WinHttpOpenRequest(
                connect,
                w!("GET"),
                PCWSTR(path.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_SECURE.0),
            );
            let out = if request.is_null() {
                None
            } else {
                read_release_tag(request, &headers)
            };
            if !request.is_null() {
                let _ = WinHttpCloseHandle(request);
            }
            let _ = WinHttpCloseHandle(connect);
            out
        })();
        let _ = WinHttpCloseHandle(session);
        result
    }
}

unsafe fn read_release_tag(request: *mut c_void, headers: &[u16]) -> Option<String> {
    WinHttpSendRequest(request, Some(headers), None, 0, 0, 0).ok()?;
    WinHttpReceiveResponse(request, std::ptr::null_mut()).ok()?;
    let mut status: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    WinHttpQueryHeaders(
        request,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        PCWSTR::null(),
        Some(&mut status as *mut u32 as *mut c_void),
        &mut len,
        std::ptr::null_mut(),
    )
    .ok()?;
    if status != 200 {
        return None;
    }
    let mut body: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let mut n: u32 = 0;
        WinHttpReadData(
            request,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            &mut n,
        )
        .ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n as usize]);
        if body.len() > 131_072 {
            break;
        }
    }
    let value: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let tag = value.get("tag_name")?.as_str()?.trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires network access to api.github.com"]
    fn latest_release_tag_can_be_read() {
        let tag = fetch_latest_tag().expect("GitHub release lookup should succeed");
        assert!(tag.starts_with('v'), "unexpected tag: {tag}");
    }

    #[test]
    fn version_comparison_accepts_v_prefix_and_suffixes() {
        assert!(is_newer("v2027.2.0", "2027.1.1"));
        assert!(is_newer("2027.1.2", "2027.1.1"));
        assert!(is_newer("V2027.10.0", "2027.9.9"));
        assert!(!is_newer("v2027.1.1", "2027.1.1"));
        assert!(!is_newer("v2027.1.0", "2027.1.1"));
        assert!(!is_newer("not-a-version", "2027.1.1"));
        assert!(is_newer("v2027.2.0-beta.1", "2027.1.1"));
        assert_eq!(classify("not-a-version", "2027.1.1"), UpdateState::Failed);
        assert_eq!(classify("v2027.1.1", "2027.1.1"), UpdateState::UpToDate);
        assert_eq!(
            classify("v2027.2.0", "2027.1.1"),
            UpdateState::Newer("v2027.2.0".to_string())
        );
    }
}
