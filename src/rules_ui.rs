//! The auto-organize rules dialog: list, add, change and remove rules.
//!
//! Native controls only. Every change is saved and applied at once.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET, DEFAULT_GUI_FONT,
    DEFAULT_QUALITY, DeleteObject, FF_DONTCARE, FW_NORMAL, GetStockObject, HBRUSH, HGDIOBJ,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BN_CLICKED, BS_DEFPUSHBUTTON, BS_GROUPBOX, BS_PUSHBUTTON, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CBS_HASSTRINGS, CreateWindowExW, DefWindowProcW,
    DestroyWindow, ES_AUTOHSCROLL, GetDlgItem, GetWindowTextLengthW, GetWindowTextW, HMENU,
    IDC_ARROW, IsWindow, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, LBN_SELCHANGE,
    LBS_NOINTEGRALHEIGHT, LBS_NOTIFY, LoadCursorW, LoadIconW, MB_ICONERROR, MB_ICONWARNING, MB_OK,
    MessageBoxW, RegisterClassExW, SW_SHOW, SendMessageW, SetForegroundWindow, SetWindowTextW,
    ShowWindow, WA_ACTIVE, WA_CLICKACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE,
    WM_COMMAND, WM_NCDESTROY, WM_SETFONT, WNDCLASS_STYLES, WNDCLASSEXW, WS_CAPTION, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

use crate::app::{self, Effect};
use crate::layout::Metrics;
use crate::rules::{self, Rule, RuleKind};
use crate::win;

const CLASS: PCWSTR = w!("RustFenceRules");

const ID_LIST: i32 = 201;
const ID_FENCE: i32 = 202;
const ID_EXT: i32 = 203;
const ID_NAME: i32 = 204;
const ID_PATH: i32 = 205;
const ID_KIND: i32 = 206;
const ID_ADD: i32 = 207;
const ID_UPDATE: i32 = 208;
const ID_DELETE: i32 = 209;
const ID_ORGANIZE: i32 = 210;
const ID_CLOSE: i32 = 211;

thread_local! {
    static RULES_HWND: Cell<isize> = const { Cell::new(0) };
    static RULES_FONT: Cell<isize> = const { Cell::new(0) };
}

/// The open rules dialog, if any. Used by the message loop for dialog keys.
pub fn window() -> Option<HWND> {
    let raw = RULES_HWND.with(|h| h.get());
    if raw == 0 {
        return None;
    }
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: reads a window handle owned by this thread.
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        Some(hwnd)
    } else {
        None
    }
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
                lpfnWndProc: Some(rules_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: win::hinstance(),
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut c_void),
                lpszMenuName: PCWSTR::null(),
                lpszClassName: CLASS,
                hIconSm: icon,
            };
            RegisterClassExW(&wc);
        }
    });
}

/// Open the rules dialog, owned by `owner`. Shows the existing window when it is open.
pub fn open(owner: HWND) {
    if let Some(hwnd) = window() {
        refresh(hwnd);
        // SAFETY: shows and focuses our own window.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }
    register_class();
    let center = win::primary_work_area();
    let dpi = win::dpi_for_point(center.x + center.w / 2, center.y + center.h / 2);
    let s = (dpi as f32 / 96.0)
        .clamp(1.0, 4.0)
        .min((center.h - 24).max(1) as f32 / 560.0)
        .min((center.w - 24).max(1) as f32 / 640.0)
        .max(0.6);
    let px = |v: f32| (v * s).round() as i32;

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let ex_style = WINDOW_EX_STYLE(0);
    let client_w = px(640.0);
    let client_h = px(560.0);
    // SAFETY: handles created below belong to the window and are released with it.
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
        let title = w!("RustFence Auto-organize Rules");
        let parent = if owner.0.is_null() { None } else { Some(owner) };
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            CLASS,
            title,
            style,
            x,
            y,
            w,
            h,
            parent,
            None,
            Some(win::hinstance()),
            None,
        ) else {
            return;
        };
        RULES_HWND.with(|h| h.set(hwnd.0 as isize));
        create_controls(hwnd, s, (s * 96.0) as u32);
        refresh(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if let Some(list) = ctl(hwnd, ID_LIST) {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(list));
        }
    }
}

fn ctl(hwnd: HWND, id: i32) -> Option<HWND> {
    // SAFETY: reads a child control of our own window.
    let h = unsafe { GetDlgItem(Some(hwnd), id) }.ok()?;
    if h.0.is_null() { None } else { Some(h) }
}

fn set_text(hwnd: HWND, id: i32, text: &str) {
    let Some(c) = ctl(hwnd, id) else { return };
    let w = win::wide(text);
    // SAFETY: sets the text of our own control from a NUL-terminated string.
    unsafe {
        let _ = SetWindowTextW(c, PCWSTR(w.as_ptr()));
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
        let n = GetWindowTextW(c, &mut buf) as usize;
        String::from_utf16_lossy(&buf[..n])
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

fn message(hwnd: HWND, text: &str, warning: bool) {
    let title = win::wide("RustFence");
    let body = win::wide(text);
    let icon = if warning {
        MB_ICONWARNING
    } else {
        MB_ICONERROR
    };
    // SAFETY: modal message box with handles that live for the call.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | icon,
        );
    }
}

struct Ctl {
    parent: HWND,
    font: HGDIOBJ,
}

impl Ctl {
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
        RULES_FONT.with(|f| f.set(created.0 as isize));
        HGDIOBJ(created.0)
    };
    let c = Ctl { parent: hwnd, font };

    c.group("Rules", (px(12.0), px(10.0), px(616.0), px(250.0)));
    c.add(
        w!("LISTBOX"),
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WS_VSCROLL
            | WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32),
        WS_EX_CLIENTEDGE,
        ID_LIST,
        (px(24.0), px(36.0), px(592.0), px(164.0)),
    );
    c.button(
        ID_ADD,
        "Add rule",
        (px(24.0), px(212.0), px(100.0), px(28.0)),
    );
    c.default_button(
        ID_UPDATE,
        "Update rule",
        (px(132.0), px(212.0), px(100.0), px(28.0)),
    );
    c.button(
        ID_DELETE,
        "Delete rule",
        (px(240.0), px(212.0), px(100.0), px(28.0)),
    );
    c.button(
        ID_ORGANIZE,
        "Organize now",
        (px(472.0), px(212.0), px(140.0), px(28.0)),
    );

    c.group("Rule", (px(12.0), px(270.0), px(616.0), px(180.0)));
    c.label("Fence name:", (px(26.0), px(301.0), px(74.0), px(20.0)));
    c.edit(ID_FENCE, (px(104.0), px(296.0), px(170.0), px(25.0)));
    c.label("Extensions:", (px(300.0), px(301.0), px(70.0), px(20.0)));
    c.edit(ID_EXT, (px(374.0), px(296.0), px(180.0), px(25.0)));
    c.label(
        "Separate with spaces: .pdf .txt .png",
        (px(564.0), px(301.0), px(60.0), px(20.0)),
    );
    c.label("Name contains:", (px(26.0), px(341.0), px(88.0), px(20.0)));
    c.edit(ID_NAME, (px(116.0), px(336.0), px(438.0), px(25.0)));
    c.label("Path contains:", (px(26.0), px(381.0), px(84.0), px(20.0)));
    c.edit(ID_PATH, (px(116.0), px(376.0), px(438.0), px(25.0)));
    c.label("Kind:", (px(26.0), px(421.0), px(40.0), px(20.0)));
    c.add(
        w!("COMBOBOX"),
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WS_VSCROLL
            | WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_HASSTRINGS) as u32),
        WINDOW_EX_STYLE(0),
        ID_KIND,
        (px(70.0), px(417.0), px(140.0), px(160.0)),
    );
    if let Some(combo) = ctl(hwnd, ID_KIND) {
        combo_add(combo, "Any items");
        combo_add(combo, "Files only");
        combo_add(combo, "Folders only");
    }
    c.label(
        "Leave a field empty to match everything. Kind limits the match to files or folders.",
        (px(26.0), px(452.0), px(560.0), px(18.0)),
    );

    c.label(
        "Rules run on Auto-organize, which creates a missing fence. New matching items join an existing rule fence.",
        (px(14.0), px(466.0), px(612.0), px(18.0)),
    );
    c.button(
        ID_CLOSE,
        "Close",
        (px(526.0), px(506.0), px(90.0), px(28.0)),
    );
}

fn list_selected(hwnd: HWND) -> Option<usize> {
    let list = ctl(hwnd, ID_LIST)?;
    // SAFETY: queries our own list box.
    let i = unsafe { SendMessageW(list, LB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    if i < 0 { None } else { Some(i as usize) }
}

fn load_fields(hwnd: HWND, idx: Option<usize>) {
    let rule = idx.and_then(|i| app::try_with_app(|app| app.cfg.rules.get(i).cloned()).flatten());
    let Some(rule) = rule else {
        set_text(hwnd, ID_FENCE, "");
        set_text(hwnd, ID_EXT, "");
        set_text(hwnd, ID_NAME, "");
        set_text(hwnd, ID_PATH, "");
        if let Some(combo) = ctl(hwnd, ID_KIND) {
            // SAFETY: selects the first entry in our own combo box.
            unsafe {
                let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)));
            }
        }
        return;
    };
    set_text(hwnd, ID_FENCE, &rule.fence);
    set_text(hwnd, ID_EXT, &rules::format_extensions(&rule.extensions));
    set_text(hwnd, ID_NAME, &rule.name_contains);
    set_text(hwnd, ID_PATH, &rule.path_contains);
    if let Some(combo) = ctl(hwnd, ID_KIND) {
        let i = match rule.kind {
            RuleKind::Any => 0,
            RuleKind::Files => 1,
            RuleKind::Folders => 2,
        };
        // SAFETY: selects an entry in our own combo box.
        unsafe {
            let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(i)), Some(LPARAM(0)));
        }
    }
}

fn refresh(hwnd: HWND) {
    let summaries: Vec<String> =
        app::try_with_app(|app| app.cfg.rules.iter().map(rules::Rule::summary).collect())
            .unwrap_or_default();
    let keep = list_selected(hwnd);
    if let Some(list) = ctl(hwnd, ID_LIST) {
        // SAFETY: updates our own list box with strings that outlive each call.
        unsafe {
            let _ = SendMessageW(list, LB_RESETCONTENT, Some(WPARAM(0)), Some(LPARAM(0)));
            for text in &summaries {
                let w = win::wide(text);
                SendMessageW(
                    list,
                    LB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(w.as_ptr() as isize)),
                );
            }
            if let Some(i) = keep.filter(|i| *i < summaries.len()) {
                let _ = SendMessageW(list, LB_SETCURSEL, Some(WPARAM(i)), Some(LPARAM(0)));
            }
        }
    }
    load_fields(hwnd, keep.filter(|i| *i < summaries.len()));
}

fn read_form(hwnd: HWND) -> Option<Rule> {
    let fence = text_of(hwnd, ID_FENCE).trim().to_string();
    if fence.is_empty() {
        message(hwnd, "Enter a fence name for the rule.", true);
        return None;
    }
    let kind = ctl(hwnd, ID_KIND)
        .map(|combo| {
            // SAFETY: queries our own combo box.
            unsafe { SendMessageW(combo, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0
        })
        .map(|i| match i {
            1 => RuleKind::Files,
            2 => RuleKind::Folders,
            _ => RuleKind::Any,
        })
        .unwrap_or(RuleKind::Any);
    let mut rule = Rule {
        id: 0,
        fence,
        extensions: rules::parse_extensions(&text_of(hwnd, ID_EXT)),
        name_contains: text_of(hwnd, ID_NAME).trim().to_string(),
        path_contains: text_of(hwnd, ID_PATH).trim().to_string(),
        kind,
    };
    rule.normalize();
    Some(rule)
}

fn handle_command(hwnd: HWND, id: i32, code: u32) {
    match id {
        ID_LIST if code == LBN_SELCHANGE => {
            load_fields(hwnd, list_selected(hwnd));
        }
        ID_ADD if code == BN_CLICKED => {
            let Some(rule) = read_form(hwnd) else { return };
            let new_id = app::try_with_app(move |app| {
                let id = app.cfg.allocate_rule_id();
                let mut rule = rule;
                rule.id = id;
                app.cfg.rules.push(rule);
                app.cfg.normalize_loaded();
                id
            });
            if new_id.is_some() {
                app::run_effects(vec![Effect::SaveConfig]);
                refresh(hwnd);
                let idx = app::try_with_app(|app| {
                    app.cfg.rules.iter().position(|r| Some(r.id) == new_id)
                })
                .flatten();
                if let (Some(list), Some(idx)) = (ctl(hwnd, ID_LIST), idx) {
                    // SAFETY: selects the new rule in our own list box.
                    unsafe {
                        let _ =
                            SendMessageW(list, LB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0)));
                    }
                    load_fields(hwnd, Some(idx));
                }
            }
        }
        ID_UPDATE if code == BN_CLICKED => {
            let Some(idx) = list_selected(hwnd) else {
                message(hwnd, "Select a rule to update.", true);
                return;
            };
            let Some(mut rule) = read_form(hwnd) else {
                return;
            };
            let ok = app::try_with_app(|app| {
                let existing = app.cfg.rules.get(idx)?;
                rule.id = existing.id;
                app.cfg.rules[idx] = rule;
                app.cfg.normalize_loaded();
                Some(())
            })
            .flatten()
            .is_some();
            if ok {
                app::run_effects(vec![Effect::SaveConfig]);
                refresh(hwnd);
            }
        }
        ID_DELETE if code == BN_CLICKED => {
            let Some(idx) = list_selected(hwnd) else {
                return;
            };
            let removed = app::try_with_app(|app| {
                if idx >= app.cfg.rules.len() {
                    return false;
                }
                app.cfg.rules.remove(idx);
                app.cfg.normalize_loaded();
                true
            })
            .unwrap_or(false);
            if removed {
                app::run_effects(vec![Effect::SaveConfig]);
                refresh(hwnd);
                let count = app::try_with_app(|app| app.cfg.rules.len()).unwrap_or(0);
                let next = if count == 0 {
                    None
                } else {
                    Some(idx.min(count - 1))
                };
                if let (Some(list), Some(i)) = (ctl(hwnd, ID_LIST), next) {
                    // SAFETY: selects the next rule in our own list box.
                    unsafe {
                        let _ = SendMessageW(list, LB_SETCURSEL, Some(WPARAM(i)), Some(LPARAM(0)));
                    }
                }
                load_fields(hwnd, next);
            }
        }
        ID_ORGANIZE if code == BN_CLICKED => {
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
        ID_CLOSE | 2 if code == BN_CLICKED => {
            // SAFETY: closes our own rules window.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn rules_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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
            RULES_HWND.with(|h| h.set(0));
            RULES_FONT.with(|f| {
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
