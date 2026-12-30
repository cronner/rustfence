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
    ES_AUTOHSCROLL, GetDlgItem, GetWindowTextLengthW, GetWindowTextW, HMENU, IDC_ARROW,
    LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, LBN_SELCHANGE, LBS_NOINTEGRALHEIGHT,
    LBS_NOTIFY, LoadCursorW, LoadIconW, RegisterClassExW, SW_SHOW, SendMessageW,
    SetForegroundWindow, SetWindowTextW, ShowWindow, WA_ACTIVE, WA_CLICKACTIVE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_NCDESTROY, WM_SETFONT, WNDCLASS_STYLES,
    WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

use crate::app::{self, App, Effect};
use crate::layout::Metrics;
use crate::model;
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

/// The colors offered in the color box: the model's palette plus the classic teal glass.
fn color_choices() -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = model::COLORS
        .iter()
        .map(|(key, label, _)| (*key, (*label).to_string()))
        .collect();
    v.push((model::TEAL_GLASS, "Teal glass".to_string()));
    v
}

/// Panel opacity choices; `None` keeps each color's own alpha.
const OPACITY_LABELS: [&str; 6] = [
    "Color default",
    "Solid (100 %)",
    "90 %",
    "75 %",
    "60 %",
    "45 %",
];
const OPACITY_VALUES: [Option<u8>; 6] =
    [None, Some(255), Some(230), Some(191), Some(153), Some(115)];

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

thread_local! {
    static STATE: RefCell<UiState> = RefCell::new(UiState::default());
    /// The scaled UI font of the open settings window; 0 when none was created.
    static FONT: Cell<isize> = const { Cell::new(0) };
}

struct FenceRow {
    id: u64,
    label: String,
}

struct FenceDetails {
    title: String,
    color: String,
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
    let s = (dpi as f32 / 96.0).clamp(1.0, 4.0);
    let px = |v: f32| (v * s).round() as i32;

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let ex_style = WS_EX_APPWINDOW;
    let client_w = px(860.0);
    let client_h = px(516.0);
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
        create_controls(hwnd, s, dpi);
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
}

impl Ctl {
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
        self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_GROUPBOX as u32),
            WINDOW_EX_STYLE(0),
            0,
            r,
        );
    }

    fn label(&self, text: &str, r: (i32, i32, i32, i32)) {
        self.add(
            w!("STATIC"),
            text,
            WS_CHILD | WS_VISIBLE,
            WINDOW_EX_STYLE(0),
            0,
            r,
        );
    }

    fn button(&self, id: i32, text: &str, r: (i32, i32, i32, i32)) {
        self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
    }

    /// A push button that Enter activates, so Enter in the name box applies the name.
    fn default_button(&self, id: i32, text: &str, r: (i32, i32, i32, i32)) {
        self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
    }

    fn checkbox(&self, id: i32, text: &str, r: (i32, i32, i32, i32)) {
        self.add(
            w!("BUTTON"),
            text,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            WINDOW_EX_STYLE(0),
            id,
            r,
        );
    }

    fn listbox(&self, id: i32, r: (i32, i32, i32, i32)) {
        self.add(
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
    }

    fn combobox(&self, id: i32, r: (i32, i32, i32, i32)) {
        self.add(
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
    }

    fn edit(&self, id: i32, r: (i32, i32, i32, i32)) {
        self.add(
            w!("EDIT"),
            "",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            id,
            r,
        );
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
    let c = Ctl { parent: hwnd, font };

    // Left: the fences.
    c.group("Fences", (px(12.0), px(10.0), px(418.0), px(332.0)));
    c.listbox(ID_FENCE_LIST, (px(22.0), px(32.0), px(398.0), px(170.0)));
    c.button(
        ID_NEW_FENCE,
        "New fence",
        (px(22.0), px(208.0), px(104.0), px(28.0)),
    );
    c.button(
        ID_DELETE_FENCE,
        "Delete fence",
        (px(132.0), px(208.0), px(96.0), px(28.0)),
    );
    c.label("Name:", (px(22.0), px(251.0), px(46.0), px(20.0)));
    c.edit(ID_NAME_EDIT, (px(70.0), px(247.0), px(250.0), px(25.0)));
    c.default_button(
        ID_APPLY_NAME,
        "Apply",
        (px(326.0), px(245.0), px(94.0), px(28.0)),
    );
    c.label("Color:", (px(22.0), px(290.0), px(46.0), px(20.0)));
    c.combobox(ID_COLOR_COMBO, (px(70.0), px(286.0), px(170.0), px(200.0)));
    c.checkbox(
        ID_LOCKED,
        "Locked",
        (px(254.0), px(290.0), px(78.0), px(22.0)),
    );
    c.checkbox(
        ID_ROLLED,
        "Rolled up",
        (px(334.0), px(290.0), px(92.0), px(22.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_COLOR_COMBO) {
        for (_, label) in color_choices() {
            combo_add(combo, &label);
        }
    }

    // Right: the icons in the selected fence.
    c.group(
        "Icons in the selected fence",
        (px(442.0), px(10.0), px(406.0), px(332.0)),
    );
    c.listbox(ID_ITEM_LIST, (px(452.0), px(32.0), px(386.0), px(178.0)));
    c.button(
        ID_TO_DESKTOP,
        "Move to desktop",
        (px(452.0), px(218.0), px(132.0), px(28.0)),
    );
    c.label("Add icon:", (px(452.0), px(263.0), px(66.0), px(20.0)));
    c.combobox(ID_ADD_COMBO, (px(522.0), px(259.0), px(208.0), px(240.0)));
    c.button(
        ID_ADD_ITEM,
        "Add",
        (px(738.0), px(257.0), px(100.0), px(28.0)),
    );
    c.label(
        "Tip: drag icons between fences on the desktop to reorder them.",
        (px(452.0), px(303.0), px(386.0), px(18.0)),
    );

    // Bottom: desktop options.
    c.group("Desktop", (px(12.0), px(350.0), px(836.0), px(136.0)));
    c.checkbox(
        ID_HIDE_ICONS,
        "Hide the Windows desktop icons while RustFence runs",
        (px(26.0), px(374.0), px(520.0), px(22.0)),
    );
    c.checkbox(
        ID_DOUBLE_CLICK,
        "Double-click the empty desktop to show or hide the fences",
        (px(26.0), px(398.0), px(520.0), px(22.0)),
    );
    c.label("Panel opacity:", (px(26.0), px(429.0), px(92.0), px(20.0)));
    c.combobox(
        ID_OPACITY_COMBO,
        (px(126.0), px(425.0), px(140.0), px(200.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_OPACITY_COMBO) {
        for label in OPACITY_LABELS {
            combo_add(combo, label);
        }
    }
    c.button(
        ID_AUTO_ORGANIZE,
        "Auto-organize all icons",
        (px(26.0), px(452.0), px(166.0), px(28.0)),
    );
    c.button(
        ID_OPEN_FOLDER,
        "Open settings folder",
        (px(200.0), px(452.0), px(150.0), px(28.0)),
    );
    c.button(
        ID_CLOSE,
        "Close",
        (px(748.0), px(452.0), px(90.0), px(28.0)),
    );

    c.label(
        concat!(
            "RustFence ",
            env!("CARGO_PKG_VERSION"),
            " — changes are saved automatically"
        ),
        (px(14.0), px(492.0), px(500.0), px(18.0)),
    );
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
            locked: f.locked,
            collapsed: f.collapsed,
            items,
            add,
        }
    });
    Snapshot {
        fences,
        selected,
        details,
        hide_icons: app.cfg.hide_desktop_icons,
        double_click: app.cfg.double_click_peek,
        opacity: app.cfg.opacity,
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
                let m = Metrics::new(dpi as f32 / 96.0);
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
                let m = Metrics::new(dpi as f32 / 96.0);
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
        ID_AUTO_ORGANIZE if code == BN_CLICKED => {
            let effects = app::try_with_app(|app| {
                let area = app::default_area(app);
                let dpi = win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2);
                let m = Metrics::new(dpi as f32 / 96.0);
                app.cfg.disabled_categories.clear();
                app.cfg.auto_organize(&app.items, &area, &m);
                vec![Effect::SaveConfig, Effect::SyncWindows]
            })
            .unwrap_or_default();
            app::run_effects(effects);
            refresh(hwnd);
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
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            app::try_with_app(|app| app.settings = None);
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
        assert_eq!(opacity_index(Some(100)), 5);
        assert!(OPACITY_VALUES[opacity_index(Some(250))].unwrap() >= 230);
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
