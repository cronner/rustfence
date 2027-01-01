//! The settings window: fences, the icons in them, and the desktop options.
//!
//! A plain top-level window with native controls, so mouse, keyboard and screen readers work
//! without any UI toolkit. Every change applies at once and is saved to the config file.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET, DEFAULT_GUI_FONT,
    DEFAULT_QUALITY, DeleteObject, FF_DONTCARE, FW_NORMAL, GetStockObject, HBRUSH, HGDIOBJ,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Controls::{BST_CHECKED, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_GROUPBOX,
    BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL, CBN_SELCHANGE,
    CBS_DROPDOWNLIST, CBS_HASSTRINGS, CreateWindowExW, DefWindowProcW, DestroyWindow, EN_KILLFOCUS,
    ES_AUTOHSCROLL, GetClientRect, GetDlgItem, GetWindowTextLengthW, GetWindowTextW, HMENU,
    IDC_ARROW, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, LBN_SELCHANGE,
    LBS_NOINTEGRALHEIGHT, LBS_NOTIFY, LoadCursorW, LoadIconW, MB_ICONINFORMATION, MB_ICONWARNING,
    MB_OK, MINMAXINFO, MessageBoxW, RegisterClassExW, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetWindowPos, SetWindowTextW, ShowWindow, WA_ACTIVE,
    WA_CLICKACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND,
    WM_GETMINMAXINFO, WM_NCDESTROY, WM_SETFONT, WM_SIZE, WNDCLASS_STYLES, WNDCLASSEXW, WS_CAPTION,
    WS_CHILD, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_THICKFRAME, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

use crate::app::{self, App, Effect};
use crate::file_dialog;
use crate::gpu;
use crate::hotkey;
use crate::layout::Metrics;
use crate::model;
use crate::rules_ui;
use crate::update;
use crate::win;

const CLASS: PCWSTR = w!("RustFenceSettings");

const ID_FENCE_LIST: i32 = 101;
const ID_NEW_FENCE: i32 = 102;
const ID_DELETE_FENCE: i32 = 103;
const ID_NAME_EDIT: i32 = 104;
const ID_APPLY_NAME: i32 = 105;
const ID_COLOR_COMBO: i32 = 106;
const ID_LOCKED: i32 = 107;
const ID_ROLLED: i32 = 108;
const ID_ITEM_LIST: i32 = 109;
const ID_TO_DESKTOP: i32 = 110;
const ID_ADD_COMBO: i32 = 111;
const ID_ADD_ITEM: i32 = 112;
const ID_HIDE_ICONS: i32 = 113;
const ID_DOUBLE_CLICK: i32 = 114;
const ID_OPACITY_COMBO: i32 = 115;
const ID_AUTO_ORGANIZE: i32 = 116;
const ID_OPEN_FOLDER: i32 = 117;
const ID_CLOSE: i32 = 118;
const ID_LOCK_ALL: i32 = 119;
const ID_UNLOCK_ALL: i32 = 120;
const ID_FENCE_OPACITY_COMBO: i32 = 121;
const ID_RADIUS_COMBO: i32 = 122;
const ID_ICON_SIZE_COMBO: i32 = 123;
const ID_TITLE_SIZE_COMBO: i32 = 124;
const ID_LABEL_SIZE_COMBO: i32 = 125;
const ID_SHADOW: i32 = 126;
const ID_SHEEN: i32 = 127;
const ID_CENTER_TITLE: i32 = 128;
const ID_SHOW_LABELS: i32 = 129;
const ID_RESET_LOOK: i32 = 130;
const ID_SHADOW_STRENGTH: i32 = 131;
const ID_SHEEN_STRENGTH: i32 = 132;
const ID_TITLE_COLOR: i32 = 133;
const ID_BORDER_COLOR: i32 = 134;
const ID_PRESET_DEFAULT: i32 = 135;
const ID_PRESET_SOFT: i32 = 136;
const ID_PRESET_BOLD: i32 = 137;
const ID_USE_GPU: i32 = 138;
const ID_CPU_COMBO: i32 = 139;
const ID_HOTKEY_EDIT: i32 = 140;
const ID_APPLY_HOTKEY: i32 = 141;
const ID_EXPORT_LAYOUT: i32 = 142;
const ID_IMPORT_LAYOUT: i32 = 143;
const ID_RULES: i32 = 144;
const ID_CHECK_UPDATES: i32 = 145;
const ID_UPDATE_STATUS: i32 = 146;
const ID_TIP_LABEL: i32 = 147;

/// The colors offered in the color box: the model's palette plus the classic teal glass.
fn color_choices() -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = model::COLORS
        .iter()
        .map(|(key, label, _)| (*key, (*label).to_string()))
        .collect();
    v.push((model::TEAL_GLASS, "Teal glass".to_string()));
    v
}

/// Panel opacity choices for all fences; `None` keeps each color's own alpha.
const OPACITY_LABELS: [&str; 9] = [
    "Color default",
    "100 %",
    "90 %",
    "80 %",
    "70 %",
    "60 %",
    "50 %",
    "40 %",
    "30 %",
];
const OPACITY_VALUES: [Option<u8>; 9] = [
    None,
    Some(255),
    Some(230),
    Some(204),
    Some(179),
    Some(153),
    Some(128),
    Some(102),
    Some(77),
];

/// Per-fence opacity choices; `None` follows the global opacity setting.
const FENCE_OPACITY_LABELS: [&str; 9] = [
    "Use default",
    "100 %",
    "90 %",
    "80 %",
    "70 %",
    "60 %",
    "50 %",
    "40 %",
    "30 %",
];

/// Corner radius choices in logical pixels.
const CORNER_LABELS: [&str; 5] = ["Square", "Small", "Medium", "Large", "Round"];
const CORNER_VALUES: [u8; 5] = [0, 6, 12, 18, 24];

/// Icon edge length choices in logical pixels.
const ICON_LABELS: [&str; 5] = ["32 px", "40 px", "48 px", "56 px", "64 px"];
const ICON_VALUES: [u8; 5] = [32, 40, 48, 56, 64];

/// Text size choices in percent of the default.
const TEXT_LABELS: [&str; 4] = ["Small", "Normal", "Large", "Extra large"];
const TEXT_VALUES: [u8; 4] = [85, 100, 115, 130];

/// Drop shadow strength choices in percent.
const SHADOW_LABELS: [&str; 4] = ["Subtle", "Normal", "Strong", "Maximum"];
const SHADOW_VALUES: [u8; 4] = [25, 52, 75, 100];

/// Glass sheen strength choices in percent.
const SHEEN_LABELS: [&str; 3] = ["Subtle", "Normal", "Strong"];
const SHEEN_VALUES: [u8; 3] = [30, 60, 100];

#[derive(Default, Clone)]
struct UiState {
    fence: Option<u64>,
    item: Option<String>,
    fences: Vec<u64>,
    item_keys: Vec<String>,
    add_keys: Vec<String>,
    /// The selected fence's color when it is a custom hex color outside the palette.
    custom: Option<String>,
}

/// How a control follows the right edge when the settings window is made wider.
#[derive(Clone, Copy)]
enum Anchor {
    Fixed,
    /// Move right by the added width, keeping the same size.
    ShiftRight,
    /// Keep the left edge and grow by the added width.
    StretchRight,
}

struct LayoutItem {
    hwnd: HWND,
    rect: (i32, i32, i32, i32),
    anchor: Anchor,
}

thread_local! {
    static STATE: RefCell<UiState> = RefCell::new(UiState::default());
    /// The scaled UI font of the open settings window; 0 when none was created.
    static FONT: Cell<isize> = const { Cell::new(0) };
    /// Every control of the open settings window with its initial rectangle.
    static LAYOUT: RefCell<Vec<LayoutItem>> = const { RefCell::new(Vec::new()) };
    /// Initial client width and height of the open settings window.
    static BASE_CLIENT: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
    /// Smallest outer window size (the initial layout size).
    static MIN_TRACK: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
    /// Width delta used by the last layout pass; 0 at the initial layout size.
    static LAST_DELTA: Cell<i32> = const { Cell::new(0) };
}

struct FenceRow {
    id: u64,
    label: String,
}

struct FenceDetails {
    title: String,
    color: String,
    opacity: Option<u8>,
    locked: bool,
    collapsed: bool,
    /// (item key, display name) for the icons in the fence.
    items: Vec<(String, String)>,
    /// (item key, display name) for desktop items that are not in this fence yet.
    add: Vec<(String, String)>,
}

struct Snapshot {
    fences: Vec<FenceRow>,
    selected: Option<u64>,
    details: Option<FenceDetails>,
    hide_icons: bool,
    double_click: bool,
    opacity: Option<u8>,
    corner_radius: u8,
    icon_size: u8,
    title_scale: u8,
    label_scale: u8,
    shadow: bool,
    sheen: bool,
    center_title: bool,
    show_labels: bool,
    shadow_strength: u8,
    sheen_strength: u8,
    title_color: String,
    border_color: String,
    use_gpu: bool,
    cpu_affinity: Option<u32>,
    hotkey: String,
    update_text: String,
}

fn register_class() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // SAFETY: registers a window class once with static strings and a valid wndproc.
        unsafe {
            let icon = LoadIconW(Some(win::hinstance()), win::int_resource(1)).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: WNDCLASS_STYLES(0),
                lpfnWndProc: Some(settings_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: win::hinstance(),
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                // System brush for COLOR_BTNFACE: "(COLOR_BTNFACE + 1)" per Win32 docs.
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut c_void),
                lpszMenuName: PCWSTR::null(),
                lpszClassName: CLASS,
                hIconSm: icon,
            };
            RegisterClassExW(&wc);
        }
    });
}

fn ctl(hwnd: HWND, id: i32) -> Option<HWND> {
    // SAFETY: plain child-window lookup on our own window.
    unsafe { GetDlgItem(Some(hwnd), id).ok() }.filter(|h| !h.0.is_null())
}

fn set_text(hwnd: HWND, id: i32, text: &str) {
    if let Some(c) = ctl(hwnd, id) {
        let w = win::wide(text);
        // SAFETY: NUL-terminated string that outlives the call.
        unsafe {
            let _ = SetWindowTextW(c, PCWSTR(w.as_ptr()));
        }
    }
}

fn text_of(hwnd: HWND, id: i32) -> String {
    let Some(c) = ctl(hwnd, id) else {
        return String::new();
    };
    // SAFETY: reads the text of our own control into a buffer of the reported length.
    unsafe {
        let len = GetWindowTextLengthW(c);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(c, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn combo_sel(hwnd: HWND, id: i32) -> Option<usize> {
    let c = ctl(hwnd, id)?;
    // SAFETY: plain combo box query.
    let idx = unsafe { SendMessageW(c, CB_GETCURSEL, None, None) }.0;
    if idx < 0 { None } else { Some(idx as usize) }
}

fn list_add(c: HWND, text: &str) {
    let w = win::wide(text);
    // SAFETY: NUL-terminated string that outlives the call.
    unsafe {
        SendMessageW(
            c,
            LB_ADDSTRING,
            Some(WPARAM(0)),
            Some(LPARAM(w.as_ptr() as isize)),
        );
    }
}

fn combo_add(c: HWND, text: &str) {
    let w = win::wide(text);
    // SAFETY: NUL-terminated string that outlives the call.
    unsafe {
        SendMessageW(
            c,
            CB_ADDSTRING,
            Some(WPARAM(0)),
            Some(LPARAM(w.as_ptr() as isize)),
        );
    }
}

/// Open the settings window. Does nothing when it is already open (`refresh` handles that).
pub fn open() {
    register_class();
    let center = win::primary_work_area();
    let dpi = win::dpi_for_point(center.x + center.w / 2, center.y + center.h / 2);
    // Scale with the monitor, but shrink a little when the work area is too small for the
    // whole window, so the bottom controls never end up off-screen.
    let s = (dpi as f32 / 96.0)
        .clamp(1.0, 4.0)
        .min((center.h - 64).max(1) as f32 / 1080.0)
        .min((center.w - 48).max(1) as f32 / 860.0)
        .max(0.6);
    let px = |v: f32| (v * s).round() as i32;

    let style =
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MAXIMIZEBOX | WS_MINIMIZEBOX;
    let ex_style = WS_EX_APPWINDOW;
    let client_w = px(860.0);
    let client_h = px(1080.0);
    // SAFETY: all handles created below belong to the window and are released with it.
    unsafe {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: client_h,
        };
        let _ = AdjustWindowRectEx(&mut rc, style, false, ex_style);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        let x = (center.x + (center.w - w) / 2).max(center.x);
        let y = (center.y + (center.h - h) / 2).max(center.y);
        let title = w!("RustFence Settings");
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            CLASS,
            title,
            style,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(win::hinstance()),
            None,
        ) else {
            return;
        };
        LAYOUT.with(|l| l.borrow_mut().clear());
        create_controls(hwnd, s, (s * 96.0).round() as u32);
        BASE_CLIENT.with(|b| b.set((client_w, client_h)));
        MIN_TRACK.with(|m| m.set((w, h)));
        LAST_DELTA.with(|d| d.set(0));
        app::try_with_app(|app| app.settings = Some(hwnd));
        refresh(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        // Start with the keyboard on the fences list, so Tab and the arrow keys work at once.
        if let Some(list) = ctl(hwnd, ID_FENCE_LIST) {
            let _ = SetFocus(Some(list));
        }
    }
}

struct Ctl {
    parent: HWND,
    font: HGDIOBJ,
    base_w: i32,
    margin: i32,
}

impl Ctl {
    fn remember(&self, hwnd: HWND, rect: (i32, i32, i32, i32), anchor: Anchor) {
        // Fixed controls never move, so only anchored controls need a layout entry.
        if !hwnd.0.is_null() && !matches!(anchor, Anchor::Fixed) {
            LAYOUT.with(|l| l.borrow_mut().push(LayoutItem { hwnd, rect, anchor }));
        }
    }

    /// Create one child control and give it the scaled UI font.
    fn add(
        &self,
        class: PCWSTR,
        text: &str,
        style: WINDOW_STYLE,
        ex: WINDOW_EX_STYLE,
        id: i32,
        (x, y, w, h): (i32, i32, i32, i32),
    ) -> HWND {
        let text_w = win::wide(text);
        // SAFETY: creates a child of our own window with valid strings and handles.
        let c = unsafe {
            CreateWindowExW(
                ex,
                class,
                PCWSTR(text_w.as_ptr()),
                style,
                x,
                y,
                w,
                h,
                Some(self.parent),
                Some(HMENU(id as usize as *mut c_void)),
                Some(win::hinstance()),
                None,
            )
        }
        .unwrap_or_default();
        if !c.0.is_null() {
            // SAFETY: applies the font to our own control.
            unsafe {
                SendMessageW(
                    c,
                    WM_SETFONT,
                    Some(WPARAM(self.font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
        c
    }

    fn group(&self, text: &str, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_GROUPBOX as u32),
            WINDOW_EX_STYLE(0),
            0,
            r,
        );
        // Groups that end at the right margin grow with the window.
        let anchor = if r.2 >= self.base_w - self.margin {
            Anchor::StretchRight
        } else {
            Anchor::Fixed
        };
        self.remember(h, r, anchor);
    }

    fn label(&self, text: &str, r: (i32, i32, i32, i32)) {
        self.label_id(0, text, r);
    }

    fn label_id(&self, id: i32, text: &str, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("STATIC"),
            text,
            WS_CHILD | WS_VISIBLE,
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
        let anchor = if id == ID_UPDATE_STATUS || id == ID_TIP_LABEL {
            Anchor::StretchRight
        } else {
            Anchor::Fixed
        };
        self.remember(h, r, anchor);
    }

    fn button(&self, id: i32, text: &str, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
        let anchor = if matches!(id, ID_ADD_ITEM | ID_RESET_LOOK | ID_CLOSE) {
            Anchor::ShiftRight
        } else {
            Anchor::Fixed
        };
        self.remember(h, r, anchor);
    }

    /// A push button that Enter activates, so Enter in the name box applies the name.
    fn default_button(&self, id: i32, text: &str, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
        self.remember(h, r, Anchor::Fixed);
    }

    fn checkbox(&self, id: i32, text: &str, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
        self.remember(h, r, Anchor::Fixed);
    }

    fn listbox(&self, id: i32, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("LISTBOX"),
            "",
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WS_VSCROLL
                | WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32),
            WS_EX_CLIENTEDGE,
            id,
            r,
        );
        let anchor = if id == ID_ITEM_LIST {
            Anchor::StretchRight
        } else {
            Anchor::Fixed
        };
        self.remember(h, r, anchor);
    }

    fn combobox(&self, id: i32, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("COMBOBOX"),
            "",
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WS_VSCROLL
                | WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_HASSTRINGS) as u32),
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
        let anchor = if id == ID_ADD_COMBO {
            Anchor::StretchRight
        } else {
            Anchor::Fixed
        };
        self.remember(h, r, anchor);
    }

    fn edit(&self, id: i32, r: (i32, i32, i32, i32)) {
        let h = self.add(
            w!("EDIT"),
            "",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            id,
            r,
        );
        self.remember(h, r, Anchor::Fixed);
    }
}

unsafe fn create_controls(hwnd: HWND, s: f32, dpi: u32) {
    let px = |v: f32| (v * s).round() as i32;
    // A 9 pt Segoe UI at the DPI of the monitor the window opens on.
    let created = CreateFontW(
        -(9 * dpi as i32) / 72,
        0,
        0,
        0,
        FW_NORMAL.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        DEFAULT_QUALITY,
        FF_DONTCARE.0 as u32,
        w!("Segoe UI"),
    );
    let font = if created.0.is_null() {
        GetStockObject(DEFAULT_GUI_FONT)
    } else {
        FONT.with(|f| f.set(created.0 as isize));
        HGDIOBJ(created.0)
    };
    let c = Ctl {
        parent: hwnd,
        font,
        base_w: px(860.0),
        margin: px(12.0),
    };

    // Left: the fences and their own settings.
    c.group("Fences", (px(12.0), px(10.0), px(418.0), px(386.0)));
    c.listbox(ID_FENCE_LIST, (px(22.0), px(32.0), px(398.0), px(152.0)));
    c.button(
        ID_NEW_FENCE,
        "New fence",
        (px(22.0), px(192.0), px(96.0), px(28.0)),
    );
    c.button(
        ID_DELETE_FENCE,
        "Delete fence",
        (px(124.0), px(192.0), px(96.0), px(28.0)),
    );
    c.button(
        ID_LOCK_ALL,
        "Lock all",
        (px(226.0), px(192.0), px(92.0), px(28.0)),
    );
    c.button(
        ID_UNLOCK_ALL,
        "Unlock all",
        (px(324.0), px(192.0), px(94.0), px(28.0)),
    );
    c.label("Name:", (px(22.0), px(234.0), px(46.0), px(20.0)));
    c.edit(ID_NAME_EDIT, (px(70.0), px(230.0), px(250.0), px(25.0)));
    c.default_button(
        ID_APPLY_NAME,
        "Apply",
        (px(326.0), px(228.0), px(94.0), px(28.0)),
    );
    c.label("Color:", (px(22.0), px(273.0), px(46.0), px(20.0)));
    c.combobox(ID_COLOR_COMBO, (px(70.0), px(269.0), px(170.0), px(200.0)));
    if let Some(combo) = ctl(hwnd, ID_COLOR_COMBO) {
        for (_, label) in color_choices() {
            combo_add(combo, &label);
        }
    }
    c.label("Fence opacity:", (px(22.0), px(311.0), px(84.0), px(20.0)));
    c.combobox(
        ID_FENCE_OPACITY_COMBO,
        (px(110.0), px(307.0), px(120.0), px(200.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_FENCE_OPACITY_COMBO) {
        for label in FENCE_OPACITY_LABELS {
            combo_add(combo, label);
        }
    }
    c.checkbox(
        ID_LOCKED,
        "Locked (no move or resize)",
        (px(22.0), px(342.0), px(200.0), px(22.0)),
    );
    c.checkbox(
        ID_ROLLED,
        "Rolled up",
        (px(240.0), px(342.0), px(104.0), px(22.0)),
    );

    // Right: the icons in the selected fence.
    c.group(
        "Icons in the selected fence",
        (px(442.0), px(10.0), px(406.0), px(386.0)),
    );
    c.listbox(ID_ITEM_LIST, (px(452.0), px(32.0), px(386.0), px(230.0)));
    c.button(
        ID_TO_DESKTOP,
        "Move to desktop",
        (px(452.0), px(270.0), px(132.0), px(28.0)),
    );
    c.label("Add icon:", (px(452.0), px(314.0), px(66.0), px(20.0)));
    c.combobox(ID_ADD_COMBO, (px(522.0), px(310.0), px(208.0), px(240.0)));
    c.button(
        ID_ADD_ITEM,
        "Add",
        (px(738.0), px(308.0), px(100.0), px(28.0)),
    );
    c.label_id(
        ID_TIP_LABEL,
        "Tip: drag icons between fences on the desktop to reorder them.",
        (px(452.0), px(346.0), px(386.0), px(18.0)),
    );

    // Middle: how all fences look.
    c.group("Appearance", (px(12.0), px(406.0), px(836.0), px(232.0)));
    c.label("Panel opacity:", (px(26.0), px(433.0), px(86.0), px(20.0)));
    c.combobox(
        ID_OPACITY_COMBO,
        (px(114.0), px(429.0), px(120.0), px(200.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_OPACITY_COMBO) {
        for label in OPACITY_LABELS {
            combo_add(combo, label);
        }
    }
    c.label("Corners:", (px(266.0), px(433.0), px(48.0), px(20.0)));
    c.combobox(
        ID_RADIUS_COMBO,
        (px(316.0), px(429.0), px(120.0), px(200.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_RADIUS_COMBO) {
        for label in CORNER_LABELS {
            combo_add(combo, label);
        }
    }
    c.label("Icon size:", (px(480.0), px(433.0), px(56.0), px(20.0)));
    c.combobox(
        ID_ICON_SIZE_COMBO,
        (px(538.0), px(429.0), px(110.0), px(200.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_ICON_SIZE_COMBO) {
        for label in ICON_LABELS {
            combo_add(combo, label);
        }
    }
    c.label("Title size:", (px(26.0), px(471.0), px(62.0), px(20.0)));
    c.combobox(
        ID_TITLE_SIZE_COMBO,
        (px(90.0), px(467.0), px(120.0), px(200.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_TITLE_SIZE_COMBO) {
        for label in TEXT_LABELS {
            combo_add(combo, label);
        }
    }
    c.label("Label size:", (px(266.0), px(471.0), px(62.0), px(20.0)));
    c.combobox(
        ID_LABEL_SIZE_COMBO,
        (px(330.0), px(467.0), px(120.0), px(200.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_LABEL_SIZE_COMBO) {
        for label in TEXT_LABELS {
            combo_add(combo, label);
        }
    }
    c.checkbox(
        ID_CENTER_TITLE,
        "Center title",
        (px(480.0), px(469.0), px(140.0), px(22.0)),
    );
    c.checkbox(
        ID_SHADOW,
        "Drop shadow",
        (px(26.0), px(509.0), px(120.0), px(22.0)),
    );
    c.checkbox(
        ID_SHEEN,
        "Glass sheen",
        (px(156.0), px(509.0), px(120.0), px(22.0)),
    );
    c.checkbox(
        ID_SHOW_LABELS,
        "Show icon labels",
        (px(286.0), px(509.0), px(150.0), px(22.0)),
    );
    c.button(
        ID_RESET_LOOK,
        "Reset appearance",
        (px(688.0), px(505.0), px(146.0), px(28.0)),
    );
    c.label("Shadow:", (px(26.0), px(547.0), px(56.0), px(20.0)));
    c.combobox(
        ID_SHADOW_STRENGTH,
        (px(84.0), px(543.0), px(96.0), px(160.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_SHADOW_STRENGTH) {
        for label in SHADOW_LABELS {
            combo_add(combo, label);
        }
    }
    c.label("Sheen:", (px(194.0), px(547.0), px(44.0), px(20.0)));
    c.combobox(
        ID_SHEEN_STRENGTH,
        (px(240.0), px(543.0), px(96.0), px(160.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_SHEEN_STRENGTH) {
        for label in SHEEN_LABELS {
            combo_add(combo, label);
        }
    }
    c.label("Title color:", (px(350.0), px(547.0), px(68.0), px(20.0)));
    c.edit(ID_TITLE_COLOR, (px(420.0), px(543.0), px(72.0), px(25.0)));
    c.label("Border:", (px(506.0), px(547.0), px(44.0), px(20.0)));
    c.edit(ID_BORDER_COLOR, (px(552.0), px(543.0), px(72.0), px(25.0)));
    c.label(
        "#RRGGBB, empty = auto",
        (px(632.0), px(547.0), px(200.0), px(20.0)),
    );
    c.label("Presets:", (px(26.0), px(586.0), px(56.0), px(20.0)));
    c.button(
        ID_PRESET_DEFAULT,
        "Default",
        (px(86.0), px(581.0), px(84.0), px(28.0)),
    );
    c.button(
        ID_PRESET_SOFT,
        "Soft",
        (px(176.0), px(581.0), px(84.0), px(28.0)),
    );
    c.button(
        ID_PRESET_BOLD,
        "Bold",
        (px(266.0), px(581.0), px(84.0), px(28.0)),
    );

    // Bottom: desktop options.
    c.group("Desktop", (px(12.0), px(648.0), px(836.0), px(188.0)));
    c.checkbox(
        ID_HIDE_ICONS,
        "Hide the Windows desktop icons while RustFence runs",
        (px(26.0), px(673.0), px(560.0), px(22.0)),
    );
    c.checkbox(
        ID_DOUBLE_CLICK,
        "Double-click the empty desktop to show or hide the fences",
        (px(26.0), px(697.0), px(560.0), px(22.0)),
    );
    c.button(
        ID_AUTO_ORGANIZE,
        "Auto-organize all icons",
        (px(26.0), px(722.0), px(166.0), px(28.0)),
    );
    c.button(
        ID_RULES,
        "Rules…",
        (px(200.0), px(722.0), px(110.0), px(28.0)),
    );
    c.button(
        ID_OPEN_FOLDER,
        "Open settings folder",
        (px(318.0), px(722.0), px(150.0), px(28.0)),
    );
    c.button(
        ID_CLOSE,
        "Close",
        (px(748.0), px(722.0), px(90.0), px(28.0)),
    );
    c.label("Hotkey:", (px(26.0), px(766.0), px(54.0), px(20.0)));
    c.edit(ID_HOTKEY_EDIT, (px(84.0), px(761.0), px(140.0), px(25.0)));
    c.button(
        ID_APPLY_HOTKEY,
        "Apply",
        (px(232.0), px(759.0), px(64.0), px(28.0)),
    );
    c.label(
        "Examples: Ctrl+Alt+Space, Ctrl+Shift+F9",
        (px(310.0), px(766.0), px(300.0), px(20.0)),
    );
    c.button(
        ID_EXPORT_LAYOUT,
        "Export layout…",
        (px(26.0), px(796.0), px(130.0), px(28.0)),
    );
    c.button(
        ID_IMPORT_LAYOUT,
        "Import layout…",
        (px(162.0), px(796.0), px(130.0), px(28.0)),
    );
    c.label(
        "Automatic backups are kept in the backups folder.",
        (px(306.0), px(801.0), px(360.0), px(20.0)),
    );

    // Bottom: performance options (off by default).
    c.group("Performance", (px(12.0), px(846.0), px(836.0), px(104.0)));
    c.checkbox(
        ID_USE_GPU,
        "Use the GPU for the panel backdrop and shadow (falls back to CPU)",
        (px(26.0), px(872.0), px(560.0), px(22.0)),
    );
    if !gpu::probe()
        && let Some(box_hwnd) = ctl(hwnd, ID_USE_GPU)
    {
        set_text(
            hwnd,
            ID_USE_GPU,
            "Use the GPU for the panel backdrop and shadow (unavailable on this PC)",
        );
        // SAFETY: disables our own checkbox when Direct3D 11 is not available.
        unsafe {
            let _ = EnableWindow(box_hwnd, false);
        }
    }
    c.label("CPU:", (px(26.0), px(907.0), px(34.0), px(20.0)));
    c.combobox(ID_CPU_COMBO, (px(64.0), px(903.0), px(140.0), px(240.0)));
    if let Some(combo) = ctl(hwnd, ID_CPU_COMBO) {
        combo_add(combo, "All CPUs");
        for i in 0..win::logical_cpu_count().min(64) {
            combo_add(combo, &format!("CPU {i}"));
        }
    }
    c.label(
        "All CPUs uses every logical processor. Applies at once.",
        (px(216.0), px(907.0), px(420.0), px(20.0)),
    );

    // About: version and a manual update check on GitHub.
    c.group(
        "About RustFence",
        (px(12.0), px(960.0), px(836.0), px(96.0)),
    );
    c.label(
        concat!("RustFence ", env!("CARGO_PKG_VERSION")),
        (px(26.0), px(987.0), px(240.0), px(20.0)),
    );
    c.button(
        ID_CHECK_UPDATES,
        "Check for updates on GitHub",
        (px(266.0), px(982.0), px(200.0), px(28.0)),
    );
    c.label_id(
        ID_UPDATE_STATUS,
        &update::status_text(),
        (px(478.0), px(987.0), px(356.0), px(20.0)),
    );
}

/// Reposition controls after a resize: groups, the icon list and right-side buttons follow
/// the new width, so nothing is left outside the right edge when the window grows.
unsafe fn apply_layout(hwnd: HWND) {
    let mut rc = RECT::default();
    // SAFETY: `rc` is a valid out-pointer for our own window.
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() || rc.right <= rc.left {
        return;
    }
    let (base_w, _) = BASE_CLIENT.with(|b| b.get());
    if base_w <= 0 {
        return;
    }
    let delta = (rc.right - rc.left) - base_w;
    if LAST_DELTA.with(|d| d.get()) == delta {
        return;
    }
    LAST_DELTA.with(|d| d.set(delta));
    LAYOUT.with(|items| {
        for item in items.borrow().iter() {
            let (x, y, w, h) = match item.anchor {
                Anchor::Fixed => item.rect,
                Anchor::ShiftRight => (item.rect.0 + delta, item.rect.1, item.rect.2, item.rect.3),
                Anchor::StretchRight => (
                    item.rect.0,
                    item.rect.1,
                    (item.rect.2 + delta).max(item.rect.2),
                    item.rect.3,
                ),
            };
            // SAFETY: moves/resizes one of our own child controls without changing z-order.
            let _ =
                unsafe { SetWindowPos(item.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
        }
    });
}

fn item_name(app: &App, key: &str) -> String {
    app.items
        .iter()
        .find(|i| i.key == key)
        .map(|i| i.name.clone())
        .unwrap_or_else(|| key.rsplit(['\\', '/']).next().unwrap_or(key).to_string())
}

fn build_snapshot(app: &App, wanted: Option<u64>) -> Snapshot {
    let fences: Vec<FenceRow> = app
        .cfg
        .fences
        .iter()
        .map(|f| FenceRow {
            id: f.id,
            label: format!("{}   ({})", f.title, f.items.len()),
        })
        .collect();
    let selected = wanted
        .filter(|id| app.cfg.find(*id).is_some())
        .or_else(|| app.cfg.fences.first().map(|f| f.id));
    let details = selected.and_then(|id| app.cfg.find(id)).map(|f| {
        let items = f
            .items
            .iter()
            .map(|k| (k.clone(), item_name(app, k)))
            .collect();
        let add = app
            .items
            .iter()
            .filter(|i| !f.items.iter().any(|k| k == &i.key))
            .map(|i| (i.key.clone(), i.name.clone()))
            .collect();
        FenceDetails {
            title: f.title.clone(),
            color: f.color.clone(),
            opacity: f.opacity,
            locked: f.locked,
            collapsed: f.collapsed,
            items,
            add,
        }
    });
    let look = &app.cfg.look;
    Snapshot {
        fences,
        selected,
        details,
        hide_icons: app.cfg.hide_desktop_icons,
        double_click: app.cfg.double_click_peek,
        opacity: app.cfg.opacity,
        corner_radius: look.corner_radius,
        icon_size: look.icon_size,
        title_scale: look.title_scale,
        label_scale: look.label_scale,
        shadow: look.shadow,
        sheen: look.sheen,
        center_title: look.center_title,
        show_labels: look.show_labels,
        shadow_strength: look.shadow_strength,
        sheen_strength: look.sheen_strength,
        title_color: look.title_color.clone(),
        border_color: look.border_color.clone(),
        use_gpu: app.cfg.use_gpu,
        cpu_affinity: app.cfg.cpu_affinity,
        hotkey: app.cfg.hotkey.clone(),
        update_text: update::status_text(),
    }
}

/// Show a short message box that belongs to the settings window.
fn message(hwnd: HWND, text: &str, warning: bool) {
    let title = win::wide("RustFence");
    let body = win::wide(text);
    let icon = if warning {
        MB_ICONWARNING
    } else {
        MB_ICONINFORMATION
    };
    // SAFETY: modal message box with handles that live for the call.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            windows::core::PCWSTR(body.as_ptr()),
            windows::core::PCWSTR(title.as_ptr()),
            MB_OK | icon,
        );
    }
}

/// Index in the CPU box: 0 is "All CPUs", `n + 1` is "CPU n".
fn cpu_choice_index(cpu: Option<u32>, count: u32) -> usize {
    match cpu {
        Some(i) if i < count => i as usize + 1,
        _ => 0,
    }
}

fn opacity_index(v: Option<u8>) -> usize {
    match v {
        None => 0,
        Some(a) => (1..OPACITY_VALUES.len())
            .min_by_key(|i| (OPACITY_VALUES[*i].unwrap_or(0) as i32 - a as i32).abs())
            .unwrap_or(0),
    }
}

/// Index in the per-fence opacity box: `None` (use default) is the first entry.
fn fence_opacity_index(v: Option<u8>) -> usize {
    match v {
        None => 0,
        Some(a) => opacity_index(Some(a)),
    }
}

/// Index of the value in `values` closest to `v`, for the look dropdown boxes.
fn nearest_index(values: &[u8], v: u8) -> usize {
    values
        .iter()
        .enumerate()
        .min_by_key(|(_, x)| (**x as i32 - v as i32).abs())
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn focus_name_edit(hwnd: HWND) {
    if let Some(edit) = ctl(hwnd, ID_NAME_EDIT) {
        // SAFETY: focus and selection on our own edit control.
        unsafe {
            let _ = SetFocus(Some(edit));
            let _ = SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }
}

/// Fill every control from the app state: fences list, selected fence, icons and options.
/// Update only the About status line, without rebuilding the other fields.
pub fn refresh_update_status(hwnd: HWND) {
    set_text(hwnd, ID_UPDATE_STATUS, &update::status_text());
}

pub fn refresh(hwnd: HWND) {
    let wanted = STATE.with(|s| s.borrow().fence);
    let Some(snap) = app::try_with_app(|app| build_snapshot(app, wanted)) else {
        return;
    };
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.fences = snap.fences.iter().map(|f| f.id).collect();
        st.fence = snap.selected;
        match &snap.details {
            Some(d) => {
                st.item_keys = d.items.iter().map(|(k, _)| k.clone()).collect();
                st.add_keys = d.add.iter().map(|(k, _)| k.clone()).collect();
                st.custom = if color_choices().iter().any(|(k, _)| *k == d.color) {
                    None
                } else {
                    Some(d.color.clone())
                };
                if !st
                    .item
                    .as_ref()
                    .is_some_and(|k| st.item_keys.iter().any(|x| x == k))
                {
                    st.item = None;
                }
            }
            None => {
                st.item = None;
                st.item_keys.clear();
                st.add_keys.clear();
                st.custom = None;
            }
        }
    });
    // SAFETY: updates our own controls; programmatic changes send no notifications.
    unsafe {
        if let Some(list) = ctl(hwnd, ID_FENCE_LIST) {
            let _ = SendMessageW(list, LB_RESETCONTENT, None, None);
            for f in &snap.fences {
                list_add(list, &f.label);
            }
            let idx = snap
                .fences
                .iter()
                .position(|f| Some(f.id) == snap.selected)
                .map(|i| i as isize)
                .unwrap_or(-1);
            let _ = SendMessageW(
                list,
                LB_SETCURSEL,
                Some(WPARAM(idx as usize)),
                Some(LPARAM(0)),
            );
        }
        refresh_details(hwnd, &snap);
    }
}

unsafe fn refresh_details(hwnd: HWND, snap: &Snapshot) {
    let has = snap.details.is_some();
    if let Some(d) = &snap.details {
        set_text(hwnd, ID_NAME_EDIT, &d.title);
        if let Some(list) = ctl(hwnd, ID_ITEM_LIST) {
            let _ = SendMessageW(list, LB_RESETCONTENT, None, None);
            for (_, name) in &d.items {
                list_add(list, name);
            }
        }
    } else {
        set_text(hwnd, ID_NAME_EDIT, "");
        if let Some(list) = ctl(hwnd, ID_ITEM_LIST) {
            let _ = SendMessageW(list, LB_RESETCONTENT, None, None);
        }
    }
    // Color box: the palette, plus a "Custom (…)" entry for fences with a hex color.
    if let Some(combo) = ctl(hwnd, ID_COLOR_COMBO) {
        let _ = SendMessageW(combo, CB_RESETCONTENT, None, None);
        let choices = color_choices();
        for (_, label) in &choices {
            combo_add(combo, label);
        }
        let idx =
            snap.details
                .as_ref()
                .map(|d| match choices.iter().position(|(k, _)| *k == d.color) {
                    Some(i) => i,
                    None => {
                        combo_add(combo, &format!("Custom ({})", d.color));
                        choices.len()
                    }
                });
        let sel = idx.map(|i| i as isize).unwrap_or(-1);
        let _ = SendMessageW(
            combo,
            CB_SETCURSEL,
            Some(WPARAM(sel as usize)),
            Some(LPARAM(0)),
        );
    }
    if let Some(combo) = ctl(hwnd, ID_FENCE_OPACITY_COMBO) {
        let idx = snap
            .details
            .as_ref()
            .map(|d| fence_opacity_index(d.opacity))
            .unwrap_or(0);
        let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0)));
    }
    let (locked, rolled) = snap
        .details
        .as_ref()
        .map(|d| (d.locked, d.collapsed))
        .unwrap_or((false, false));
    for (id, on) in [(ID_LOCKED, locked), (ID_ROLLED, rolled)] {
        if let Some(c) = ctl(hwnd, id) {
            let state = if on { BST_CHECKED.0 as usize } else { 0 };
            let _ = SendMessageW(c, BM_SETCHECK, Some(WPARAM(state)), Some(LPARAM(0)));
        }
    }
    for id in [
        ID_NAME_EDIT,
        ID_APPLY_NAME,
        ID_COLOR_COMBO,
        ID_FENCE_OPACITY_COMBO,
        ID_LOCKED,
        ID_ROLLED,
        ID_DELETE_FENCE,
        ID_ITEM_LIST,
    ] {
        if let Some(c) = ctl(hwnd, id) {
            let _ = EnableWindow(c, has);
        }
    }
    let item_selected = has && STATE.with(|s| s.borrow().item.is_some());
    if let Some(c) = ctl(hwnd, ID_TO_DESKTOP) {
        let _ = EnableWindow(c, item_selected);
    }
    if let Some(combo) = ctl(hwnd, ID_ADD_COMBO) {
        let _ = SendMessageW(combo, CB_RESETCONTENT, None, None);
        if let Some(d) = &snap.details {
            for (_, name) in &d.add {
                combo_add(combo, name);
            }
        }
        let idx = if !has || snap.details.as_ref().is_some_and(|d| d.add.is_empty()) {
            usize::MAX
        } else {
            0
        };
        let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0)));
    }
    if let Some(c) = ctl(hwnd, ID_ADD_ITEM) {
        let _ = EnableWindow(
            c,
            has && snap.details.as_ref().is_some_and(|d| !d.add.is_empty()),
        );
    }
    for (id, on) in [
        (ID_HIDE_ICONS, snap.hide_icons),
        (ID_DOUBLE_CLICK, snap.double_click),
        (ID_SHADOW, snap.shadow),
        (ID_SHEEN, snap.sheen),
        (ID_CENTER_TITLE, snap.center_title),
        (ID_SHOW_LABELS, snap.show_labels),
        (ID_USE_GPU, snap.use_gpu),
    ] {
        if let Some(c) = ctl(hwnd, id) {
            let _ = SendMessageW(
                c,
                BM_SETCHECK,
                Some(WPARAM(if on { 1 } else { 0 })),
                Some(LPARAM(0)),
            );
        }
    }
    if let Some(combo) = ctl(hwnd, ID_OPACITY_COMBO) {
        let idx = opacity_index(snap.opacity);
        let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0)));
    }
    if let Some(combo) = ctl(hwnd, ID_CPU_COMBO) {
        let count = win::logical_cpu_count().min(64);
        let idx = cpu_choice_index(snap.cpu_affinity, count);
        let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0)));
    }
    set_text(hwnd, ID_TITLE_COLOR, &snap.title_color);
    set_text(hwnd, ID_BORDER_COLOR, &snap.border_color);
    set_text(hwnd, ID_HOTKEY_EDIT, &snap.hotkey);
    set_text(hwnd, ID_UPDATE_STATUS, &snap.update_text);
    for (id, idx) in [
        (
            ID_SHADOW_STRENGTH,
            nearest_index(&SHADOW_VALUES, snap.shadow_strength),
        ),
        (
            ID_SHEEN_STRENGTH,
            nearest_index(&SHEEN_VALUES, snap.sheen_strength),
        ),
        (
            ID_RADIUS_COMBO,
            nearest_index(&CORNER_VALUES, snap.corner_radius),
        ),
        (
            ID_ICON_SIZE_COMBO,
            nearest_index(&ICON_VALUES, snap.icon_size),
        ),
        (
            ID_TITLE_SIZE_COMBO,
            nearest_index(&TEXT_VALUES, snap.title_scale),
        ),
        (
            ID_LABEL_SIZE_COMBO,
            nearest_index(&TEXT_VALUES, snap.label_scale),
        ),
    ] {
        if let Some(combo) = ctl(hwnd, id) {
            let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0)));
        }
    }
}

/// Save the edited fence name when it is not empty and really changed.
fn apply_name(hwnd: HWND) {
    let text = text_of(hwnd, ID_NAME_EDIT).trim().to_string();
    if text.is_empty() {
        return;
    }
    let sel = STATE.with(|s| s.borrow().fence);
    let effects = app::try_with_app(|app| {
        let Some(id) = sel else {
            return Vec::new();
        };
        let Some(f) = app.cfg.find_mut(id) else {
            return Vec::new();
        };
        if f.title == text {
            return Vec::new();
        }
        f.title = text.clone();
        vec![Effect::SaveConfig, Effect::Redraw(id)]
    })
    .unwrap_or_default();
    if !effects.is_empty() {
        app::run_effects(effects);
        refresh(hwnd);
    }
}

fn handle_command(hwnd: HWND, id: i32, code: u32) {
    match id {
        ID_FENCE_LIST if code == LBN_SELCHANGE => {
            let Some(list) = ctl(hwnd, ID_FENCE_LIST) else {
                return;
            };
            let idx = unsafe { SendMessageW(list, LB_GETCURSEL, None, None) }.0 as i32;
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.fence = st.fences.get(idx.max(0) as usize).copied();
                st.item = None;
            });
            refresh(hwnd);
        }
        ID_ITEM_LIST if code == LBN_SELCHANGE => {
            let Some(list) = ctl(hwnd, ID_ITEM_LIST) else {
                return;
            };
            let idx = unsafe { SendMessageW(list, LB_GETCURSEL, None, None) }.0 as i32;
            let selected = STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.item = st.item_keys.get(idx.max(0) as usize).cloned();
                st.item.is_some()
            });
            if let Some(c) = ctl(hwnd, ID_TO_DESKTOP) {
                unsafe {
                    let _ = EnableWindow(c, selected);
                }
            }
        }
        ID_NEW_FENCE if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                let area = app::default_area(app);
                let dpi = win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2);
                let m = Metrics::with_look(dpi as f32 / 96.0, &app.cfg.look);
                let w = 3 * m.cell_w + 2 * m.pad_x;
                let h = m.title_h + m.pad_top + 2 * m.cell_h + m.pad_bottom;
                let id = app.cfg.new_fence_at(
                    area.x + (area.w - w) / 2,
                    area.y + (area.h - h) / 2,
                    &m,
                    &area,
                );
                STATE.with(|s| s.borrow_mut().fence = Some(id));
                vec![Effect::SaveConfig, Effect::SyncWindows]
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
            focus_name_edit(hwnd);
        }
        ID_DELETE_FENCE if code == BN_CLICKED => {
            let sel = STATE.with(|s| s.borrow().fence);
            let effects = app::try_with_app(|app| {
                let Some(id) = sel else {
                    return Vec::new();
                };
                let area = app::default_area(app);
                let dpi = win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2);
                let m = Metrics::with_look(dpi as f32 / 96.0, &app.cfg.look);
                if !app.cfg.remove_fence(id, &app.items, &area, &m) {
                    return Vec::new();
                }
                STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.fence = None;
                    st.item = None;
                });
                vec![Effect::SaveConfig, Effect::SyncWindows]
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
        }
        ID_APPLY_NAME if code == BN_CLICKED => apply_name(hwnd),
        ID_NAME_EDIT if code == EN_KILLFOCUS => apply_name(hwnd),
        ID_COLOR_COMBO if code == CBN_SELCHANGE => {
            let choices = color_choices();
            let key = combo_sel(hwnd, ID_COLOR_COMBO).and_then(|i| match choices.get(i) {
                Some((k, _)) => Some(k.to_string()),
                // The extra entry is the fence's own custom hex color: keep it.
                None => STATE.with(|s| s.borrow().custom.clone()),
            });
            let Some(key) = key else { return };
            apply_to_selected(hwnd, |app, id| {
                let Some(f) = app.cfg.find_mut(id) else {
                    return Vec::new();
                };
                if f.color == key {
                    return Vec::new();
                }
                f.color = key;
                vec![Effect::SaveConfig, Effect::Redraw(id)]
            });
        }
        ID_LOCKED if code == BN_CLICKED => {
            apply_to_selected(hwnd, |app, id| {
                let Some(f) = app.cfg.find_mut(id) else {
                    return Vec::new();
                };
                f.locked = !f.locked;
                vec![Effect::SaveConfig, Effect::Redraw(id)]
            });
        }
        ID_ROLLED if code == BN_CLICKED => {
            apply_to_selected(hwnd, |app, id| {
                let Some(f) = app.cfg.find_mut(id) else {
                    return Vec::new();
                };
                f.collapsed = !f.collapsed;
                vec![Effect::SaveConfig, Effect::Redraw(id)]
            });
        }
        ID_TO_DESKTOP if code == BN_CLICKED => {
            let key = STATE.with(|s| s.borrow().item.clone());
            let Some(key) = key else { return };
            let effects = app::try_with_app(|app| {
                if app.cfg.move_item_to_desktop(&key) {
                    vec![Effect::SaveConfig, Effect::SyncWindows]
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
        }
        ID_ADD_ITEM if code == BN_CLICKED => {
            let sel = combo_sel(hwnd, ID_ADD_COMBO)
                .and_then(|i| STATE.with(|s| s.borrow().add_keys.get(i).cloned()));
            let (Some(key), fence) = (sel, STATE.with(|s| s.borrow().fence)) else {
                return;
            };
            let Some(fence) = fence else { return };
            let effects = app::try_with_app(|app| {
                let moved = app.cfg.move_item(&key, fence, usize::MAX)
                    || app.cfg.move_item_from_desktop(&key, fence, usize::MAX);
                if moved {
                    vec![Effect::SaveConfig, Effect::SyncWindows]
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
        }
        ID_HIDE_ICONS if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                app.cfg.hide_desktop_icons = !app.cfg.hide_desktop_icons;
                app::sync_icons_visibility(app);
                vec![Effect::SaveConfig]
            })
            .unwrap_or_default();
            app::run_effects(effects);
        }
        ID_DOUBLE_CLICK if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                app.cfg.double_click_peek = !app.cfg.double_click_peek;
                app::update_mouse_hook(app);
                vec![Effect::SaveConfig]
            })
            .unwrap_or_default();
            app::run_effects(effects);
        }
        ID_USE_GPU if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                // Do not switch the option on when Direct3D 11 is unavailable.
                if !app.cfg.use_gpu && !gpu::probe() {
                    return Vec::new();
                }
                app.cfg.use_gpu = !app.cfg.use_gpu;
                vec![Effect::SaveConfig, Effect::RedrawAll]
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
        }
        ID_CPU_COMBO if code == CBN_SELCHANGE => {
            let Some(idx) = combo_sel(hwnd, ID_CPU_COMBO) else {
                return;
            };
            let cpu = if idx == 0 {
                None
            } else {
                Some((idx - 1) as u32)
            };
            if win::set_cpu_affinity(cpu) {
                let effects = app::try_with_app(|app| {
                    if app.cfg.cpu_affinity == cpu {
                        return Vec::new();
                    }
                    app.cfg.cpu_affinity = cpu;
                    vec![Effect::SaveConfig]
                })
                .unwrap_or_default();
                app::run_effects(effects);
            } else {
                // The CPU could not be selected: show the stored choice again.
                refresh(hwnd);
            }
        }
        ID_LOCK_ALL | ID_UNLOCK_ALL if code == BN_CLICKED => {
            let locked = id == ID_LOCK_ALL;
            let effects = app::try_with_app(|app| {
                if app.cfg.set_all_locked(locked) {
                    vec![Effect::SaveConfig, Effect::RedrawAll]
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
        }
        ID_FENCE_OPACITY_COMBO if code == CBN_SELCHANGE => {
            let Some(value) = combo_sel(hwnd, ID_FENCE_OPACITY_COMBO)
                .and_then(|i| OPACITY_VALUES.get(i).copied())
            else {
                return;
            };
            apply_to_selected(hwnd, |app, id| {
                let Some(f) = app.cfg.find_mut(id) else {
                    return Vec::new();
                };
                if f.opacity == value {
                    return Vec::new();
                }
                f.opacity = value;
                vec![Effect::SaveConfig, Effect::Redraw(id)]
            });
        }
        ID_OPACITY_COMBO if code == CBN_SELCHANGE => {
            let Some(value) =
                combo_sel(hwnd, ID_OPACITY_COMBO).and_then(|i| OPACITY_VALUES.get(i).copied())
            else {
                return;
            };
            let effects = app::try_with_app(|app| {
                if app.cfg.opacity == value {
                    return Vec::new();
                }
                app.cfg.opacity = value;
                vec![Effect::SaveConfig, Effect::RedrawAll]
            })
            .unwrap_or_default();
            app::run_effects(effects);
        }
        ID_RADIUS_COMBO if code == CBN_SELCHANGE => {
            let Some(v) =
                combo_sel(hwnd, ID_RADIUS_COMBO).and_then(|i| CORNER_VALUES.get(i).copied())
            else {
                return;
            };
            update_look(hwnd, |l| {
                if l.corner_radius == v {
                    return false;
                }
                l.corner_radius = v;
                true
            });
        }
        ID_ICON_SIZE_COMBO if code == CBN_SELCHANGE => {
            let Some(v) =
                combo_sel(hwnd, ID_ICON_SIZE_COMBO).and_then(|i| ICON_VALUES.get(i).copied())
            else {
                return;
            };
            update_look(hwnd, |l| {
                if l.icon_size == v {
                    return false;
                }
                l.icon_size = v;
                true
            });
        }
        ID_TITLE_SIZE_COMBO if code == CBN_SELCHANGE => {
            let Some(v) =
                combo_sel(hwnd, ID_TITLE_SIZE_COMBO).and_then(|i| TEXT_VALUES.get(i).copied())
            else {
                return;
            };
            update_look(hwnd, |l| {
                if l.title_scale == v {
                    return false;
                }
                l.title_scale = v;
                true
            });
        }
        ID_LABEL_SIZE_COMBO if code == CBN_SELCHANGE => {
            let Some(v) =
                combo_sel(hwnd, ID_LABEL_SIZE_COMBO).and_then(|i| TEXT_VALUES.get(i).copied())
            else {
                return;
            };
            update_look(hwnd, |l| {
                if l.label_scale == v {
                    return false;
                }
                l.label_scale = v;
                true
            });
        }
        ID_SHADOW | ID_SHEEN | ID_CENTER_TITLE | ID_SHOW_LABELS if code == BN_CLICKED => {
            update_look(hwnd, |l| {
                match id {
                    ID_SHADOW => l.shadow = !l.shadow,
                    ID_SHEEN => l.sheen = !l.sheen,
                    ID_CENTER_TITLE => l.center_title = !l.center_title,
                    _ => l.show_labels = !l.show_labels,
                }
                true
            });
        }
        ID_SHADOW_STRENGTH if code == CBN_SELCHANGE => {
            let Some(v) =
                combo_sel(hwnd, ID_SHADOW_STRENGTH).and_then(|i| SHADOW_VALUES.get(i).copied())
            else {
                return;
            };
            update_look(hwnd, |l| {
                if l.shadow_strength == v {
                    return false;
                }
                l.shadow_strength = v;
                true
            });
        }
        ID_SHEEN_STRENGTH if code == CBN_SELCHANGE => {
            let Some(v) =
                combo_sel(hwnd, ID_SHEEN_STRENGTH).and_then(|i| SHEEN_VALUES.get(i).copied())
            else {
                return;
            };
            update_look(hwnd, |l| {
                if l.sheen_strength == v {
                    return false;
                }
                l.sheen_strength = v;
                true
            });
        }
        ID_TITLE_COLOR | ID_BORDER_COLOR if code == EN_KILLFOCUS => {
            let raw = text_of(hwnd, id);
            let Some(text) = clean_color_text(&raw) else {
                // Invalid text: show the stored value again.
                refresh(hwnd);
                return;
            };
            if text == raw {
                return;
            }
            let ok = if id == ID_TITLE_COLOR {
                update_look_value(hwnd, |l| {
                    if l.title_color == text {
                        return false;
                    }
                    l.title_color = text;
                    true
                })
            } else {
                update_look_value(hwnd, |l| {
                    if l.border_color == text {
                        return false;
                    }
                    l.border_color = text;
                    true
                })
            };
            if !ok {
                refresh(hwnd);
            }
        }
        ID_PRESET_DEFAULT | ID_PRESET_SOFT | ID_PRESET_BOLD if code == BN_CLICKED => {
            let name = match id {
                ID_PRESET_SOFT => "soft",
                ID_PRESET_BOLD => "bold",
                _ => "default",
            };
            let Some(preset) = model::Look::preset(name) else {
                return;
            };
            update_look(hwnd, |l| {
                if *l == preset {
                    return false;
                }
                *l = preset;
                true
            });
        }
        ID_RESET_LOOK if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                let defaults = model::Look::default();
                let mut changed = false;
                if app.cfg.look != defaults {
                    app.cfg.look = defaults;
                    changed = true;
                }
                // Panel opacity is the first control in the group, so reset it too.
                if app.cfg.opacity.is_some() {
                    app.cfg.opacity = None;
                    changed = true;
                }
                if changed {
                    vec![Effect::SaveConfig, Effect::RedrawAll]
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
        }
        ID_AUTO_ORGANIZE if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                let area = app::default_area(app);
                let dpi = win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2);
                let m = Metrics::with_look(dpi as f32 / 96.0, &app.cfg.look);
                app.cfg.disabled_categories.clear();
                app.cfg.auto_organize(&app.items, &area, &m);
                vec![Effect::SaveConfig, Effect::SyncWindows]
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
        }
        ID_APPLY_HOTKEY if code == BN_CLICKED => {
            let text = text_of(hwnd, ID_HOTKEY_EDIT);
            if let Some(canon) = hotkey::canonical(&text) {
                let effects = app::try_with_app(|app| {
                    if app.cfg.hotkey == canon {
                        return Vec::new();
                    }
                    app.cfg.hotkey = canon;
                    vec![Effect::SaveConfig, Effect::RegisterHotkey]
                })
                .unwrap_or_default();
                app::run_effects(effects);
                let ok = app::try_with_app(|app| app.hotkey).unwrap_or(false);
                if !ok {
                    message(
                        hwnd,
                        "Windows could not register this hotkey. Another program may already use it. The tray and desktop menus still work.",
                        true,
                    );
                }
                refresh(hwnd);
            } else {
                message(
                    hwnd,
                    "Unknown hotkey. Use Ctrl, Alt, Shift and a letter, number or F-key, for example Ctrl+Alt+Space.",
                    true,
                );
                refresh(hwnd);
            }
        }
        ID_EXPORT_LAYOUT if code == BN_CLICKED => {
            let plan = app::try_with_app(|app| (app.config_dir.clone(), app.cfg.clone()));
            if let Some((dir, cfg)) = plan
                && let Some(path) = file_dialog::save_json(
                    hwnd,
                    "Export RustFence layout",
                    "rustfence-layout.json",
                    Some(&dir),
                )
            {
                match model::write_config_file(&path, &cfg) {
                    Ok(()) => message(
                        hwnd,
                        &format!("Layout exported to {}", path.display()),
                        false,
                    ),
                    Err(e) => message(hwnd, &format!("Could not export layout: {e}"), true),
                }
            }
        }
        ID_IMPORT_LAYOUT if code == BN_CLICKED => {
            if let Some(path) = file_dialog::open_json(hwnd, "Import RustFence layout", None) {
                match model::import_config(&path) {
                    Ok(cfg) => {
                        app::run_effects(vec![Effect::ApplyConfig(Box::new(cfg))]);
                        refresh(hwnd);
                        message(hwnd, "Layout imported.", false);
                    }
                    Err(e) => message(hwnd, &format!("Could not import layout: {e}"), true),
                }
            }
        }
        ID_RULES if code == BN_CLICKED => rules_ui::open(hwnd),
        ID_CHECK_UPDATES if code == BN_CLICKED => {
            app::start_update_check();
            refresh_update_status(hwnd);
            app::run_effects(vec![Effect::OpenPath(
                "https://github.com/cronner/rustfence/releases/latest".to_string(),
            )]);
        }
        ID_OPEN_FOLDER if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                vec![Effect::OpenPath(
                    app.config_dir.to_string_lossy().into_owned(),
                )]
            })
            .unwrap_or_default();
            app::run_effects(effects);
        }
        // Esc closes the window; IsDialogMessage sends IDCANCEL for it.
        ID_CLOSE | 2 if code == BN_CLICKED => {
            // SAFETY: closes our own settings window.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        _ => {}
    }
}

/// Change the shared look settings, save, repaint every fence and refresh the window.
fn update_look(hwnd: HWND, f: impl FnOnce(&mut model::Look) -> bool) {
    update_look_value(hwnd, f);
}

/// Like [`update_look`] but reports whether anything changed (false also when the state could
/// not be borrowed).
fn update_look_value(hwnd: HWND, f: impl FnOnce(&mut model::Look) -> bool) -> bool {
    let changed = app::try_with_app(|app| {
        if f(&mut app.cfg.look) {
            vec![Effect::SaveConfig, Effect::RedrawAll]
        } else {
            Vec::new()
        }
    });
    match changed {
        Some(effects) if !effects.is_empty() => {
            app::run_effects(effects);
            refresh(hwnd);
            true
        }
        _ => false,
    }
}

/// An empty string (automatic) or a strict `#RRGGBB` hex color; anything else is rejected.
fn clean_color_text(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        Some(String::new())
    } else if model::parse_rgb_hex(t).is_some() {
        Some(t.to_string())
    } else {
        None
    }
}

/// Run `f` on the selected fence, then run its effects and refresh the window.
fn apply_to_selected(hwnd: HWND, f: impl FnOnce(&mut App, u64) -> Vec<Effect>) {
    let sel = STATE.with(|s| s.borrow().fence);
    let effects = app::try_with_app(|app| {
        let Some(id) = sel else {
            return Vec::new();
        };
        f(app, id)
    })
    .unwrap_or_default();
    app::run_effects(effects);
    refresh(hwnd);
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp.0 & 0xffff) as i32;
            let code = ((wp.0 >> 16) & 0xffff) as u32;
            handle_command(hwnd, id, code);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let how = (wp.0 & 0xffff) as u32;
            if how == WA_ACTIVE || how == WA_CLICKACTIVE {
                refresh(hwnd);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_GETMINMAXINFO => {
            // Never let the window become smaller than its initial layout, so controls in the
            // right column cannot be cut off.
            let (mw, mh) = MIN_TRACK.with(|m| m.get());
            if mw > 0 && mh > 0 {
                // SAFETY: Windows passes a valid MINMAXINFO pointer in lParam.
                let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize.x = info.ptMinTrackSize.x.max(mw);
                info.ptMinTrackSize.y = info.ptMinTrackSize.y.max(mh);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            // SAFETY: repositions our own child controls after the window size changed.
            unsafe { apply_layout(hwnd) };
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            app::try_with_app(|app| app.settings = None);
            LAYOUT.with(|l| l.borrow_mut().clear());
            BASE_CLIENT.with(|b| b.set((0, 0)));
            MIN_TRACK.with(|m| m.set((0, 0)));
            LAST_DELTA.with(|d| d.set(0));
            FONT.with(|f| {
                let raw = f.replace(0);
                if raw != 0 {
                    // SAFETY: deletes the UI font created for this window.
                    let _ = DeleteObject(HGDIOBJ(raw as *mut c_void));
                }
            });
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_index_matches_every_choice_and_picks_the_nearest() {
        for (i, v) in OPACITY_VALUES.iter().enumerate() {
            assert_eq!(opacity_index(*v), i);
        }
        assert_eq!(opacity_index(Some(228)), 2);
        assert_eq!(opacity_index(Some(100)), 7);
        assert!(OPACITY_VALUES[opacity_index(Some(250))].unwrap() >= 230);
        assert_eq!(fence_opacity_index(None), 0);
        assert_eq!(fence_opacity_index(Some(204)), 3);
    }

    #[test]
    fn look_boxes_pick_the_nearest_choice() {
        for (i, v) in CORNER_VALUES.iter().enumerate() {
            assert_eq!(nearest_index(&CORNER_VALUES, *v), i);
        }
        for (i, v) in ICON_VALUES.iter().enumerate() {
            assert_eq!(nearest_index(&ICON_VALUES, *v), i);
        }
        for (i, v) in TEXT_VALUES.iter().enumerate() {
            assert_eq!(nearest_index(&TEXT_VALUES, *v), i);
        }
        assert_eq!(nearest_index(&CORNER_VALUES, 0), 0);
        assert_eq!(nearest_index(&CORNER_VALUES, 99), 4);
        assert_eq!(nearest_index(&TEXT_VALUES, 95), 1);
        assert_eq!(nearest_index(&ICON_VALUES, 46), 2);
    }

    #[test]
    fn cpu_choice_maps_all_cpus_to_zero_and_cpu_n_to_n_plus_one() {
        assert_eq!(cpu_choice_index(None, 8), 0);
        assert_eq!(cpu_choice_index(Some(0), 8), 1);
        assert_eq!(cpu_choice_index(Some(7), 8), 8);
        assert_eq!(cpu_choice_index(Some(8), 8), 0);
        assert_eq!(cpu_choice_index(Some(3), 0), 0);
    }

    #[test]
    fn color_choices_are_the_model_palette_plus_teal() {
        let choices = color_choices();
        assert_eq!(choices.len(), model::COLORS.len() + 1);
        for (i, (key, label, _)) in model::COLORS.iter().enumerate() {
            assert_eq!(choices[i].0, *key);
            assert_eq!(choices[i].1, *label);
        }
        assert_eq!(choices.last().unwrap().0, model::TEAL_GLASS);
    }
}
