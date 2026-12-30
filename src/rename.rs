//! A small modal dialog that asks for a fence title.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, DEFAULT_GUI_FONT, GetStockObject, HBRUSH};
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetDlgItem, GetMessageW, GetWindowTextW, HICON, HMENU, IDC_ARROW, IsDialogMessageW, IsWindow,
    LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SW_SHOW, SendMessageW, SetCursor,
    SetForegroundWindow, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE,
    WM_COMMAND, WM_SETFONT, WNDCLASS_STYLES, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE,
    WS_EX_DLGMODALFRAME, WS_EX_TOOLWINDOW, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::layout::Rect;
use crate::win;

const ID_OK: i32 = 1;
const ID_CANCEL: i32 = 2;
const ID_EDIT: i32 = 101;
const ID_LABEL: i32 = 102;
const CLASS_NAME: PCWSTR = w!("RustFenceDialog");

thread_local! {
    static RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn register_class() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // SAFETY: registers a window class once with static strings and a valid wndproc.
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: WNDCLASS_STYLES(0),
                lpfnWndProc: Some(dialog_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: win::hinstance(),
                hIcon: HICON::default(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                // System brush for COLOR_BTNFACE: "(COLOR_BTNFACE + 1)" per Win32 docs.
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut c_void),
                lpszMenuName: PCWSTR::null(),
                lpszClassName: CLASS_NAME,
                hIconSm: HICON::default(),
            };
            RegisterClassExW(&wc);
        }
    });
}

fn menu_handle(id: i32) -> HMENU {
    HMENU(id as usize as *mut c_void)
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp.0 & 0xffff) as i32;
            if id == ID_OK {
                if let Ok(edit) = GetDlgItem(Some(hwnd), ID_EDIT) {
                    let mut buf = [0u16; 512];
                    let len = GetWindowTextW(edit, &mut buf);
                    if len > 0 {
                        let text = String::from_utf16_lossy(&buf[..len as usize]);
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            RESULT.with(|r| *r.borrow_mut() = Some(trimmed.to_string()));
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                }
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Show the rename dialog centred over `anchor` (panel rect in screen coordinates).
/// Returns the new title, or `None` when cancelled or left empty.
pub fn edit_title(owner: HWND, initial: &str, anchor: Rect, scale: f32) -> Option<String> {
    register_class();
    RESULT.with(|r| *r.borrow_mut() = None);
    let s = scale.clamp(1.0, 4.0);
    let px = |v: f32| (v * s).round() as i32;

    let client_w = px(340.0);
    let client_h = px(118.0);
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
    let ex_style = WS_EX_TOOLWINDOW | WS_EX_DLGMODALFRAME;

    // SAFETY: all handles created below belong to the dialog and are released with it.
    unsafe {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: client_h,
        };
        let _ = AdjustWindowRectEx(&mut rc, style, false, ex_style);
        let win_w = rc.right - rc.left;
        let win_h = rc.bottom - rc.top;
        let area = win::work_area_for_point(anchor.x + anchor.w / 2, anchor.y + anchor.h / 2);
        let x =
            (anchor.x + (anchor.w - win_w) / 2).clamp(area.x, (area.right() - win_w).max(area.x));
        let y =
            (anchor.y + (anchor.h - win_h) / 2).clamp(area.y, (area.bottom() - win_h).max(area.y));
        let title = win::wide("Rename fence");
        let dlg = CreateWindowExW(
            ex_style,
            CLASS_NAME,
            PCWSTR(title.as_ptr()),
            style,
            x,
            y,
            win_w,
            win_h,
            Some(owner),
            None,
            Some(win::hinstance()),
            None,
        )
        .ok()?;

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            dlg,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const c_void,
            4,
        );

        let label = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Fence name"),
            WS_CHILD | WS_VISIBLE,
            px(16.0),
            px(14.0),
            px(220.0),
            px(18.0),
            Some(dlg),
            Some(menu_handle(ID_LABEL)),
            Some(win::hinstance()),
            None,
        )
        .ok()?;
        let initial_w = win::wide(initial);
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            PCWSTR(initial_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(0x0080), // ES_AUTOHSCROLL
            px(16.0),
            px(36.0),
            client_w - px(32.0),
            px(26.0),
            Some(dlg),
            Some(menu_handle(ID_EDIT)),
            Some(win::hinstance()),
            None,
        )
        .ok()?;
        let btn_w = px(88.0);
        let btn_h = px(28.0);
        let btn_y = client_h - btn_h - px(14.0);
        let ok = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("OK"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(1), // BS_DEFPUSHBUTTON
            client_w - px(16.0) - btn_w * 2 - px(8.0),
            btn_y,
            btn_w,
            btn_h,
            Some(dlg),
            Some(menu_handle(ID_OK)),
            Some(win::hinstance()),
            None,
        )
        .ok()?;
        let cancel = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("Cancel"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(0), // BS_PUSHBUTTON
            client_w - px(16.0) - btn_w,
            btn_y,
            btn_w,
            btn_h,
            Some(dlg),
            Some(menu_handle(ID_CANCEL)),
            Some(win::hinstance()),
            None,
        )
        .ok()?;

        let font = GetStockObject(DEFAULT_GUI_FONT);
        for ctrl in [label, edit, ok, cancel] {
            SendMessageW(
                ctrl,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }
        let _ = SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = SetForegroundWindow(dlg);
        let _ = SetFocus(Some(edit));

        // Modal loop: keep pumping so the window paints, but only the dialog is usable.
        let mut msg = MSG::default();
        while IsWindow(Some(dlg)).as_bool() {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 <= 0 {
                if r.0 == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                break;
            }
            if IsDialogMessageW(dlg, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = SetCursor(Some(LoadCursorW(None, IDC_ARROW).unwrap_or_default()));
    }
    RESULT.with(|r| r.borrow_mut().take())
}
