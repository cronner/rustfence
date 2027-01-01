//! Application state, window procedures, menus, commands and effects.
//!
//! The whole UI runs on one thread. App state lives in a thread-local `RefCell`; window
//! procedures never pump messages while the state is borrowed. Anything that can re-enter
//! the message loop (menus, the rename dialog, creating/destroying windows) is queued as an
//! [`Effect`] and run after the borrow is released by [`run_effects`].

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, HBRUSH, PAINTSTRUCT};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetKeyState, MOD_NOREPEAT, RegisterHotKey, SetFocus, UnregisterHotKey,
    VK_BACK, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_DBLCLKS, CallNextHookEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, GWLP_USERDATA, GetMessageW, GetSystemMetrics, HC_ACTION, HCURSOR,
    HMENU, HTCLIENT, HWND_BOTTOM, HWND_TOP, IDC_ARROW, IDC_HAND, IDC_SIZEALL, IDC_SIZENWSE,
    KillTimer, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, PostThreadMessageW, RegisterClassExW, SM_CXDOUBLECLK, SM_CYDOUBLECLK, SW_HIDE,
    SW_SHOWNA, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos,
    SetWindowsHookExW, ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE,
    WM_CREATE, WM_DESTROY, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN,
    WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_MOVE, WM_NCCREATE, WM_NCDESTROY, WM_NULL, WM_PAINT, WM_QUERYENDSESSION,
    WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SETTINGCHANGE,
    WM_SHOWWINDOW, WM_SIZE, WM_TIMER, WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING, WNDCLASS_STYLES,
    WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE, WindowFromPoint,
};
use windows::core::{PCWSTR, w};

use crate::commands;
use crate::desktop::{self, DesktopLayer};
use crate::hotkey;
use crate::icons;
use crate::ipc;
use crate::items;
use crate::layout::{self, Hot, Metrics, Rect};
use crate::model::{self, Config, DesktopItem, Fence};
use crate::notify::{self, ShellNotify};
use crate::paint::{self, FencePaint, FreeIconPaint, GhostPaint};
use crate::rename;
use crate::settings_ui;
use crate::tray;
use crate::win;

pub const WM_TRAY: u32 = WM_APP + 1;
pub const WM_HOOK_TOGGLE: u32 = WM_APP + 2;
pub const WM_PING: u32 = WM_APP + 3;
pub const WM_SETTINGS: u32 = WM_APP + 4;
pub const WM_ICONS_READY: u32 = WM_APP + 5;
/// First window sync and paint, queued so the message loop is already running.
pub const WM_START: u32 = WM_APP + 6;
/// Shell change notification for the desktop folders.
pub const WM_SHELL_CHANGE: u32 = WM_APP + 7;
const WM_UPDATE_STATUS: u32 = WM_APP + 8;
pub const TIMER_POLL: usize = 1;
pub const POLL_MS: u32 = 2000;
/// Safety-net rescan interval; normal updates arrive through shell notifications.
const SCAN_FALLBACK_MS: u64 = 15_000;
/// Timer for the collapse/unfold height animation.
pub const TIMER_ANIM: usize = 2;
/// Timer for the quick-hide fade animation.
pub const TIMER_FADE: usize = 3;
/// One-shot timer that coalesces icon-ready repaints.
pub const TIMER_ICONS: usize = 4;
const ANIM_TICK_MS: u32 = 15;
const ICON_REDRAW_MS: u32 = 100;
const COLLAPSE_MS: u64 = 150;
const FADE_MS: u64 = 120;
/// Hotkey id for Ctrl+Alt+Space (show or hide the fences).
pub const HOTKEY_PEEK: i32 = 1;
/// Pseudo fence id used while dragging a free desktop icon.
const DESKTOP_SOURCE: u64 = 0;

const CMD_NEW_FENCE: u32 = 100;
const CMD_AUTO_ORGANIZE: u32 = 101;
const CMD_TOGGLE_HIDE_ICONS: u32 = 102;
const CMD_PEEK: u32 = 103;
const CMD_OPEN_CONFIG: u32 = 104;
const CMD_EXIT: u32 = 105;
const CMD_SETTINGS: u32 = 106;
const CMD_RENAME: u32 = 110;
const CMD_ROLL: u32 = 111;
const CMD_SORT_BASE: u32 = 160;
const CMD_SORT_REV: u32 = 164;
const CMD_LOCK: u32 = 113;
const CMD_REMOVE_FENCE: u32 = 114;
const CMD_LOCK_ALL: u32 = 115;
const CMD_UNLOCK_ALL: u32 = 116;
const CMD_SOLO: u32 = 117;
const CMD_COLOR_BASE: u32 = 120;
const CMD_COLOR_TEAL: u32 = CMD_COLOR_BASE + model::COLORS.len() as u32;
const CMD_OPEN_ITEM: u32 = 190;
const CMD_REVEAL_ITEM: u32 = 191;
const CMD_ITEM_MOVE_BASE: u32 = 200;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static HOOK_LAST: Cell<(u64, i32, i32)> = const { Cell::new((0, 0, 0)) };
}

/// Run `f` with mutable access to the app state. Panics if the app is not started.
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let app = borrow
            .as_mut()
            .expect("RustFence app state is not initialized");
        f(app)
    })
}

/// Like [`with_app`], but returns `None` instead of panicking when the state is not
/// initialized or is already borrowed. Window procedures use this: Windows can deliver a
/// message synchronously while the state is borrowed (for example from `ShowWindow`).
pub(crate) fn try_with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut borrow) => borrow.as_mut().map(f),
        Err(_) => None,
    })
}

/// Run `f` on the app state when it is free, then run the effects it returns.
pub(crate) fn with_effects(f: impl FnOnce(&mut App) -> Vec<Effect>) {
    if let Some(effects) = try_with_app(f) {
        run_effects(effects);
    }
}

pub fn app_present() -> bool {
    // `try_borrow`: a re-entrant message must never panic the process.
    APP.with(|cell| cell.try_borrow().map(|b| b.is_some()).unwrap_or(false))
}

fn set_app(app: App) {
    APP.with(|cell| *cell.borrow_mut() = Some(app));
}

#[derive(Clone, Copy)]
struct Cursors {
    arrow: HCURSOR,
    hand: HCURSOR,
    size_all: HCURSOR,
    size_nwse: HCURSOR,
}

impl Cursors {
    fn load() -> Cursors {
        // SAFETY: loading stock cursors; a null result falls back to the default cursor.
        unsafe {
            Cursors {
                arrow: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hand: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                size_all: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
                size_nwse: LoadCursorW(None, IDC_SIZENWSE).unwrap_or_default(),
            }
        }
    }
}

/// Per-fence runtime state (not persisted).
#[derive(Clone, Debug)]
struct ViewState {
    hwnd: HWND,
    scroll: i32,
    hover: Hot,
    tracking: bool,
    /// Type-to-find query for this fence.
    search: String,
}

/// Runtime state for one free desktop icon window (not persisted).
#[derive(Clone, Copy, Debug)]
struct FreeView {
    hwnd: HWND,
    hover: bool,
    tracking: bool,
}

#[derive(Clone, Debug)]
enum Drag {
    None,
    Fence {
        id: u64,
        start: (i32, i32),
        orig: (i32, i32),
        moved: bool,
    },
    Resize {
        id: u64,
        start: (i32, i32),
        orig: (i32, i32),
        changed: bool,
    },
    Icon {
        key: String,
        from: u64,
        from_index: usize,
        start: (i32, i32),
        active: bool,
        hover: Option<(u64, usize)>,
    },
}

#[derive(Clone, Default)]
struct MenuCtx {
    fence: Option<u64>,
    item: Option<String>,
    /// All selected item keys the menu action applies to.
    items: Vec<String>,
    move_targets: Vec<(u64, String)>,
}

pub struct App {
    pub(crate) cfg: Config,
    pub(crate) items: Vec<DesktopItem>,
    views: HashMap<u64, ViewState>,
    free: HashMap<String, FreeView>,
    z_order: Vec<u64>,
    top: HWND,
    layer: DesktopLayer,
    overlay: HWND,
    /// The settings window while it is open.
    pub(crate) settings: Option<HWND>,
    pub(crate) peek: bool,
    /// Fence shown alone while all other fences and free icons are hidden.
    solo: Option<u64>,
    /// Selected item keys across fences and free icons.
    selected: HashSet<String>,
    /// Start of a Shift-click range selection: `(fence id, item key)`.
    selection_anchor: Option<(u64, String)>,
    /// Last known DPI per fence, used to rescale geometry on DPI changes.
    fence_dpi: HashMap<u64, u32>,
    /// Last known monitor work areas, used to catch missed display messages.
    work_areas: Vec<Rect>,
    /// Live shell change notification registration for the desktop folders.
    shell_notify: Option<ShellNotify>,
    /// True when a shell notification asked for a rescan.
    scan_dirty: bool,
    /// Tick time of the last desktop scan.
    last_scan_ms: u64,
    /// True while the global show/hide hotkey is registered.
    pub(crate) hotkey: bool,
    pub(crate) icons_hidden: bool,
    drag: Drag,
    ghost: Option<HWND>,
    ghost_cursor: (i32, i32),
    /// Snap-guide windows: [vertical, horizontal]. Created lazily while dragging.
    guides: [Option<HWND>; 2],
    hook: Option<MouseHook>,
    /// True while the one-shot icon repaint timer is armed.
    icons_scheduled: bool,
    cursors: Cursors,
    pub(crate) config_path: PathBuf,
    pub(crate) config_dir: PathBuf,
    no_hide_icons: bool,
    area_override: Option<Rect>,
    /// Fixed scan folders (`--scan-dir`); empty means the real desktop.
    scan_dirs: Vec<PathBuf>,
    menu_pos: (i32, i32),
    menu_ctx: MenuCtx,
    tray_added: bool,
    exiting: bool,
    /// Running collapse/unfold animations per fence: `(from_h, to_h, start_ms)`.
    collapse_anims: HashMap<u64, (i32, i32, u64)>,
    /// Running quick-hide fade: `(from_alpha, to_alpha, start_ms, hide_when_done)`.
    peek_fade: Option<(f32, f32, u64, bool)>,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: Config,
        items: Vec<DesktopItem>,
        top: HWND,
        layer: DesktopLayer,
        overlay: HWND,
        config_path: PathBuf,
        config_dir: PathBuf,
        no_hide_icons: bool,
        area_override: Option<Rect>,
        scan_dirs: Vec<PathBuf>,
    ) -> App {
        let shell_notify = notify::register(top, WM_SHELL_CHANGE);
        let app = App {
            cfg,
            items,
            views: HashMap::new(),
            free: HashMap::new(),
            z_order: Vec::new(),
            top,
            layer,
            overlay,
            settings: None,
            peek: false,
            solo: None,
            selected: HashSet::new(),
            selection_anchor: None,
            fence_dpi: HashMap::new(),
            work_areas: win::monitor_work_areas(),
            shell_notify,
            scan_dirty: true,
            last_scan_ms: 0,
            hotkey: false,
            icons_hidden: false,
            drag: Drag::None,
            ghost: None,
            ghost_cursor: (0, 0),
            guides: [None, None],
            hook: None,
            icons_scheduled: false,
            cursors: Cursors::load(),
            config_path,
            config_dir,
            no_hide_icons,
            area_override,
            scan_dirs,
            menu_pos: (0, 0),
            menu_ctx: MenuCtx::default(),
            tray_added: false,
            exiting: false,
            collapse_anims: HashMap::new(),
            peek_fade: None,
        };
        crate::update::check_in_background(top, WM_UPDATE_STATUS);
        app
    }

    /// True when the user wants Explorer's own desktop icons hidden while RustFence runs.
    pub(crate) fn hides_explorer_icons(&self) -> bool {
        self.cfg.hide_desktop_icons && !self.no_hide_icons
    }

    /// Clear the selection and scroll offset of one fence view.
    pub(crate) fn reset_view(&mut self, id: u64) {
        let keys: HashSet<String> = self
            .cfg
            .find(id)
            .map(|f| f.items.iter().cloned().collect())
            .unwrap_or_default();
        if let Some(v) = self.views.get_mut(&id) {
            v.scroll = 0;
            v.search.clear();
        }
        self.selected.retain(|k| !keys.contains(k));
        if self
            .selection_anchor
            .as_ref()
            .is_some_and(|(fid, _)| *fid == id)
        {
            self.selection_anchor = None;
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Effect {
    Redraw(u64),
    RedrawAll,
    RedrawFree,
    SyncWindows,
    SaveConfig,
    ShowGhost,
    MoveGhost(i32, i32),
    HideGhost,
    /// Show the snap guide lines; an empty list hides them.
    Guides(Vec<layout::Guide>),
    FenceMenu {
        fence: u64,
        item: Option<String>,
    },
    DesktopMenu,
    TrayMenu,
    Rename(u64),
    OpenPath(String),
    RevealPath(String),
    Poll,
    Capture(HWND),
    ReleaseCapture(HWND),
    /// Show or hide fence and free-icon windows; runs outside the state borrow so window
    /// messages delivered synchronously by `ShowWindow` cannot re-enter borrowed state.
    ShowFences {
        handles: Vec<HWND>,
        show: bool,
    },
    /// Per-window visibility (used by "Show only this fence").
    SetVisible(Vec<(HWND, bool)>),
    /// Open (or bring back) the settings window.
    OpenSettings,
    /// Apply an imported config, save it and rebuild the live windows.
    ApplyConfig(Box<Config>),
    /// Re-register the global hotkey after the config changed it.
    RegisterHotkey,
    /// Monitors, DPI or taskbar work area changed.
    DisplayChanged,
    Exit,
}

pub(crate) fn fence_metrics(cfg: &Config, f: &Fence) -> Metrics {
    let dpi = win::dpi_for_point(f.x + f.width / 2, f.y + f.height / 2);
    Metrics::with_look(dpi as f32 / 96.0, &cfg.look)
}

pub(crate) fn area_metrics(cfg: &Config, area: &Rect) -> Metrics {
    let dpi = win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2);
    Metrics::with_look(dpi as f32 / 96.0, &cfg.look)
}

pub(crate) fn default_area(app: &App) -> Rect {
    app.area_override.unwrap_or_else(win::primary_work_area)
}

fn area_for_fence(app: &App, f: &Fence) -> Rect {
    app.area_override
        .unwrap_or_else(|| win::work_area_for_point(f.x + f.width / 2, f.y + f.height / 2))
}

fn resolve_items(f: &Fence, items: &[DesktopItem]) -> Vec<DesktopItem> {
    let map: HashMap<&str, &DesktopItem> = items.iter().map(|i| (i.key.as_str(), i)).collect();
    f.items
        .iter()
        .filter_map(|k| map.get(k.as_str()).map(|i| (*i).clone()))
        .collect()
}

/// Snapshot everything needed to paint one fence, so painting runs without borrowing state.
fn paint_job(app: &App, id: u64) -> Option<(HWND, FencePaint)> {
    let view = app.views.get(&id)?;
    let fence = app.cfg.find(id)?.clone();
    let m = fence_metrics(&app.cfg, &fence);
    let items = resolve_items(&fence, &app.items);
    let n = items.len();
    let scroll = layout::clamp_scroll(view.scroll, &fence, n, &m);
    let hover = match view.hover {
        Hot::Icon(i) if i < n => Hot::Icon(i),
        Hot::Icon(_) => Hot::None,
        other => other,
    };
    let selected: HashSet<String> = app.selected.clone();
    let drag_source = match &app.drag {
        Drag::Icon {
            from, from_index, ..
        } if *from == id => Some(*from_index),
        _ => None,
    };
    let drop_slot = match &app.drag {
        Drag::Icon {
            hover: Some((fid, slot)),
            ..
        } if *fid == id => Some(*slot),
        _ => None,
    };
    let accent = model::color_rgb(&fence.color);
    let alpha = app.cfg.fence_opacity(&fence);
    let sheen = app.cfg.look.sheen;
    let use_gpu = app.cfg.use_gpu;
    let anim_height = app.collapse_anims.get(&id).map(|&(from, to, start)| {
        let t = ((now_ms().saturating_sub(start)) as f32 / COLLAPSE_MS as f32).clamp(0.0, 1.0);
        (from as f32 + (to - from) as f32 * ease_out(t)).round() as i32
    });
    let fade = fade_byte(app);
    Some((
        view.hwnd,
        FencePaint {
            fence,
            items,
            hover,
            selected,
            search: view.search.clone(),
            drag_source,
            drop_slot,
            scroll,
            m,
            accent,
            alpha,
            sheen,
            use_gpu,
            anim_height,
            fade,
        },
    ))
}

fn ghost_job(app: &App) -> Option<(HWND, GhostPaint)> {
    let ghost = app.ghost?;
    let Drag::Icon { key, from, .. } = &app.drag else {
        return None;
    };
    let item = app.items.iter().find(|i| &i.key == key)?;
    // A free desktop icon has no fence metrics; it uses the area metrics.
    let m = app
        .cfg
        .find(*from)
        .map(|f| fence_metrics(&app.cfg, f))
        .unwrap_or_else(|| area_metrics(&app.cfg, &default_area(app)));
    Some((
        ghost,
        GhostPaint {
            key: key.clone(),
            name: item.name.clone(),
            m,
            cursor: app.ghost_cursor,
        },
    ))
}

/// Screen cell top-left positions for all free desktop icons, in `cfg.desktop_icons` order.
/// Stored free-icon positions are kept; the other icons fill the first free grid cells.
fn free_cells(app: &App) -> Vec<(i32, i32)> {
    let area = default_area(app);
    let m = area_metrics(&app.cfg, &area);
    let blocked: Vec<Rect> = app
        .cfg
        .fences
        .iter()
        .map(|f| {
            let fm = fence_metrics(&app.cfg, f);
            Rect::new(f.x, f.y, f.width, fm.panel_height(f))
        })
        .collect();
    let fixed: Vec<Option<(i32, i32)>> = app
        .cfg
        .desktop_icons
        .iter()
        .map(|k| app.cfg.free_positions.get(k).copied())
        .collect();
    let monitors = win::monitor_rects();
    layout::free_cells(&area, &monitors, &blocked, &fixed, &m)
}

/// Grid cell nearest to the drop point `(sx, sy)` for the free icon `key`, avoiding fences
/// and the cells of all other free icons.
fn free_drop_cell(app: &App, key: &str, sx: i32, sy: i32) -> Option<(i32, i32)> {
    let area = default_area(app);
    let m = area_metrics(&app.cfg, &area);
    let monitors = win::monitor_rects();
    let cells = free_cells(app);
    let mut taken: Vec<Rect> = app
        .cfg
        .fences
        .iter()
        .map(|f| {
            let fm = fence_metrics(&app.cfg, f);
            Rect::new(f.x, f.y, f.width, fm.panel_height(f))
        })
        .collect();
    for (i, other) in app.cfg.desktop_icons.iter().enumerate() {
        if other == key {
            continue;
        }
        if let Some((x, y)) = cells.get(i) {
            taken.push(Rect::new(*x, *y, m.free_cell_w, m.free_cell_h));
        }
    }
    layout::nearest_free_cell(sx, sy, &area, &monitors, &taken, &m)
}

/// Snapshot every free desktop icon window with its paint data and cell position. The cell
/// grid is computed once for the whole batch.
fn free_jobs(app: &App) -> Vec<(HWND, FreeIconPaint, String, i32, i32)> {
    let area = default_area(app);
    let m = area_metrics(&app.cfg, &area);
    let cells = free_cells(app);
    app.cfg
        .desktop_icons
        .iter()
        .enumerate()
        .filter_map(|(i, key)| {
            let view = app.free.get(key)?;
            let item = app.items.iter().find(|it| &it.key == key)?;
            let (x, y) = *cells.get(i)?;
            Some((
                view.hwnd,
                FreeIconPaint {
                    name: item.name.clone(),
                    m,
                    hover: view.hover,
                    selected: app.selected.contains(key),
                    fade: fade_byte(app),
                },
                key.clone(),
                x,
                y,
            ))
        })
        .collect()
}

fn redraw_free_icons() {
    let jobs = with_app(|app| free_jobs(app));
    for (hwnd, fp, key, x, y) in jobs {
        paint::redraw_free_icon(hwnd, &fp, &key, x, y);
    }
}

// ---------------------------------------------------------------------------------------------
// Class registration and window procedures

pub fn register_classes() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // SAFETY: registers window classes once with static class names and valid wndprocs.
        unsafe {
            let hinst = win::hinstance();
            type ClassSpec = (
                PCWSTR,
                WNDCLASS_STYLES,
                Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
            );
            let classes: [ClassSpec; 6] = [
                (w!("RustFenceHost"), WNDCLASS_STYLES(0), Some(host_proc)),
                (w!("RustFenceWindow"), CS_DBLCLKS, Some(fence_proc)),
                (
                    w!("RustFenceOverlay"),
                    WNDCLASS_STYLES(0),
                    Some(overlay_proc),
                ),
                (w!("RustFenceGhost"), WNDCLASS_STYLES(0), Some(ghost_proc)),
                (w!("RustFenceGuide"), WNDCLASS_STYLES(0), Some(guide_proc)),
                (w!("RustFenceFreeIcon"), CS_DBLCLKS, Some(free_proc)),
            ];
            for (name, style, proc_) in classes {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style,
                    lpfnWndProc: proc_,
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: Default::default(),
                    // Give every class the standard arrow so Windows never inherits Explorer's
                    // busy (app-starting) cursor through the desktop parent window.
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    hbrBackground: HBRUSH::default(),
                    lpszMenuName: PCWSTR::null(),
                    lpszClassName: name,
                    hIconSm: Default::default(),
                };
                RegisterClassExW(&wc);
            }
        }
    });
}

/// Transparent, nearly invisible child window of the desktop icon view, covering its client
/// area. It stays below the fences and catches right-clicks on the empty wallpaper while
/// Explorer's own icons are hidden.
pub fn create_overlay(parent: HWND) -> HWND {
    let size = win::client_size(parent);
    // SAFETY: creates our own layered child window inside the desktop view.
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE,
            w!("RustFenceOverlay"),
            w!(""),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            size.w,
            size.h,
            Some(parent),
            None,
            Some(win::hinstance()),
            None,
        )
        .unwrap_or_default();
        if !hwnd.0.is_null() {
            // Alpha 1/255 is invisible but still receives mouse input.
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
        hwnd
    }
}

unsafe extern "system" fn ghost_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn guide_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCHITTEST {
        return LRESULT(windows::Win32::UI::WindowsAndMessaging::HTTRANSPARENT as isize);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_RBUTTONUP | WM_LBUTTONDOWN => {
            with_effects(|app| {
                let mut effects = clear_selections(app);
                if msg == WM_RBUTTONUP {
                    app.menu_pos = win::cursor_pos();
                    effects.push(Effect::DesktopMenu);
                }
                effects
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        m if m != 0 && m == WM_SHELL_CHANGE => {
            with_effects(|app| {
                if app.exiting {
                    return Vec::new();
                }
                app.scan_dirty = true;
                vec![Effect::Poll]
            });
            LRESULT(0)
        }
        // The background update check finished: update only the status line if the
        // settings window is open, so unsaved typing in other fields is not touched.
        m if m != 0 && m == WM_UPDATE_STATUS => {
            if let Some(hwnd) = try_with_app(|app| app.settings).flatten()
                && !hwnd.0.is_null()
            {
                crate::settings_ui::refresh_update_status(hwnd);
            }
            LRESULT(0)
        }
        // Monitor layout, resolution or work area changed: keep every fence reachable.
        WM_DISPLAYCHANGE => {
            with_effects(|_| vec![Effect::DisplayChanged]);
            LRESULT(0)
        }
        // WM_DPICHANGED: the window moved to a monitor with another scale.
        0x02E0 => {
            with_effects(|_| vec![Effect::DisplayChanged]);
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wp.0 == 0x002A => {
            with_effects(|_| vec![Effect::DisplayChanged]);
            LRESULT(0)
        }
        m if m != 0 && m == tray::taskbar_created_message() => {
            // Explorer restarted: the notification area is new, so add our icon again.
            if let Some(top) = try_with_app(|app| {
                app.tray_added = false;
                app.top
            }) {
                let ok = tray::add_default(top, WM_TRAY);
                let _ = try_with_app(|app| app.tray_added = ok);
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let event = (lp.0 as u32) & 0xffff;
            match event {
                // A left click on the tray icon opens the settings; right-click opens the menu.
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => run_effects(vec![Effect::OpenSettings]),
                WM_RBUTTONUP => with_effects(|app| {
                    app.menu_pos = win::cursor_pos();
                    vec![Effect::TrayMenu]
                }),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOOK_TOGGLE => {
            with_effects(|app| {
                if app.exiting {
                    return Vec::new();
                }
                let want = !app.peek;
                apply_peek(app, want)
            });
            LRESULT(0)
        }
        WM_HOTKEY if wp.0 as i32 == HOTKEY_PEEK => {
            with_effects(|app| {
                let want = !app.peek;
                apply_peek(app, want)
            });
            LRESULT(0)
        }
        WM_SETTINGS => {
            run_effects(vec![Effect::OpenSettings]);
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA, lParam points to a COPYDATASTRUCT valid for this call.
            let cds =
                unsafe { &*(lp.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT) };
            let handled = if cds.dwData == ipc::IPC_MAGIC
                && cds.cbData > 0
                && cds.cbData <= 1 << 20
                && !cds.lpData.is_null()
            {
                // SAFETY: the sender guarantees lpData holds cbData bytes for this call.
                let bytes = unsafe {
                    std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
                };
                handle_ipc(&String::from_utf8_lossy(bytes))
            } else {
                false
            };
            LRESULT(if handled { 1 } else { 0 })
        }
        WM_PING => {
            // A second launch asks us to show the fences again and return to the desktop.
            // (Opening the settings is a separate request, `--settings` / WM_SETTINGS.)
            with_effects(|app| apply_peek(app, false));
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_POLL => {
            run_effects(vec![Effect::Poll]);
            schedule_icon_prefetch();
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_ANIM => {
            let effects = try_with_app(tick_anim).unwrap_or_default();
            run_effects(effects);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FADE => {
            let effects = try_with_app(tick_fade).unwrap_or_default();
            run_effects(effects);
            LRESULT(0)
        }
        WM_START => {
            run_effects(vec![Effect::SyncWindows]);
            schedule_icon_prefetch();
            LRESULT(0)
        }
        WM_ICONS_READY => {
            // Icons loaded by the background thread arrive in batches. Paint once every
            // 100 ms instead of repainting all fences for each batch.
            let top = try_with_app(|app| {
                if app.icons_scheduled || !icons::has_ready() {
                    return None;
                }
                app.icons_scheduled = true;
                Some(app.top)
            })
            .flatten();
            if let Some(top) = top {
                // SAFETY: starts a one-shot timer on this process's own host window.
                let id = unsafe { SetTimer(Some(top), TIMER_ICONS, ICON_REDRAW_MS, None) };
                if id == 0 {
                    // No timer: paint right away instead of leaving the icons hidden.
                    if try_with_app(|app| app.icons_scheduled = false).is_some() {
                        paint_ready_icons();
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_ICONS => {
            let armed = try_with_app(|app| {
                app.icons_scheduled = false;
                // SAFETY: stops the one-shot timer this process started on its own window.
                unsafe {
                    let _ = KillTimer(Some(app.top), TIMER_ICONS);
                }
                true
            });
            if armed.is_some() {
                paint_ready_icons();
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wp.0 != 0 {
                let _ = try_with_app(|app| {
                    let _ = model::save_config(&app.config_path, &app.cfg);
                    restore_icons_if_hidden(app);
                });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if app_present() {
                run_effects(vec![Effect::Exit]);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Cursor for a fence hit-test target. Used by both mouse moves and WM_SETCURSOR so the
/// fence never inherits Explorer's busy/app-starting cursor.
fn cursor_for_hot(app: &App, hot: Hot, locked: bool) -> HCURSOR {
    match hot {
        Hot::Collapse | Hot::Icon(_) => app.cursors.hand,
        Hot::Resize => app.cursors.size_nwse,
        Hot::Title | Hot::Body if !locked => app.cursors.size_all,
        _ => app.cursors.arrow,
    }
}

unsafe extern "system" fn fence_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            // Non-client hit tests keep the default system cursor.
            if (lp.0 & 0xffff) != HTCLIENT as isize {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            let handled = try_with_app(|app| {
                let id = app
                    .views
                    .iter()
                    .find(|(_, v)| v.hwnd == hwnd)
                    .map(|(id, _)| *id)?;
                let fence = app.cfg.find(id)?.clone();
                let view = app.views.get(&id)?.clone();
                let m = fence_metrics(&app.cfg, &fence);
                let (sx, sy) = win::cursor_pos();
                let (cx, cy) = win::screen_to_client(hwnd, sx, sy);
                let hot = layout::hit_test(
                    &fence,
                    fence.items.len(),
                    view.scroll,
                    &m,
                    cx - m.shadow,
                    cy - m.shadow,
                );
                win::set_cursor(cursor_for_hot(app, hot, fence.locked));
                Some(())
            });
            if handled.is_some() {
                return LRESULT(1);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_NCCREATE | WM_CREATE | WM_NCDESTROY | WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED
        | WM_SHOWWINDOW | WM_SIZE | WM_MOVE | WM_ACTIVATE | WM_SETFOCUS | WM_KILLFOCUS => {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        _ => {}
    }
    match try_with_app(|app| fence_msg(app, hwnd, msg, wp, lp)) {
        Some(Some(list)) => {
            run_effects(list);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------------------------
// Free desktop icon window

/// The free icon key whose window is `hwnd`.
fn free_key_by_hwnd(app: &App, hwnd: HWND) -> Option<String> {
    app.free
        .iter()
        .find(|(_, v)| v.hwnd == hwnd)
        .map(|(k, _)| k.clone())
}

unsafe extern "system" fn free_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            if (lp.0 & 0xffff) != HTCLIENT as isize {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            if let Some(cursor) = try_with_app(|app| app.cursors.hand) {
                win::set_cursor(cursor);
                return LRESULT(1);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_NCCREATE | WM_CREATE | WM_NCDESTROY | WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED
        | WM_SHOWWINDOW | WM_SIZE | WM_MOVE | WM_ACTIVATE | WM_SETFOCUS | WM_KILLFOCUS => {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        _ => {}
    }
    match try_with_app(|app| free_msg(app, hwnd, msg, wp, lp)) {
        Some(Some(list)) => {
            run_effects(list);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn free_msg(app: &mut App, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Vec<Effect>> {
    let _ = wp;
    let key = free_key_by_hwnd(app, hwnd)?;
    let view = *app.free.get(&key)?;
    match msg {
        WM_MOUSEMOVE => {
            let cx = win::lparam_x(lp);
            let cy = win::lparam_y(lp);
            let screen = win::client_to_screen(hwnd, cx, cy);
            if let Drag::Icon {
                key: drag_key,
                from,
                ..
            } = app.drag.clone()
                && from == DESKTOP_SOURCE
                && drag_key == key
            {
                return Some(drag_icon_move(app, screen, DESKTOP_SOURCE));
            }
            let mut effects = Vec::new();
            if !view.hover {
                if let Some(v) = app.free.get_mut(&key) {
                    v.hover = true;
                }
                effects.push(Effect::RedrawFree);
            }
            win::set_cursor(app.cursors.hand);
            if !view.tracking {
                win::track_mouse_leave(hwnd);
                if let Some(v) = app.free.get_mut(&key) {
                    v.tracking = true;
                }
            }
            Some(effects)
        }
        WM_MOUSELEAVE => {
            let mut effects = Vec::new();
            if let Some(v) = app.free.get_mut(&key) {
                v.tracking = false;
                if v.hover {
                    v.hover = false;
                    effects.push(Effect::RedrawFree);
                }
            }
            Some(effects)
        }
        WM_LBUTTONDOWN => {
            let screen = win::client_to_screen(hwnd, win::lparam_x(lp), win::lparam_y(lp));
            let ordered = app.cfg.desktop_icons.clone();
            let ctrl = ctrl_down();
            let shift = shift_down();
            let mut effects = select_click(app, DESKTOP_SOURCE, &ordered, &key, ctrl, shift);
            if !ctrl && !shift {
                app.drag = Drag::Icon {
                    key,
                    from: DESKTOP_SOURCE,
                    from_index: 0,
                    start: screen,
                    active: false,
                    hover: None,
                };
                effects.push(Effect::Capture(hwnd));
            }
            Some(effects)
        }
        WM_LBUTTONUP => {
            let mut effects = Vec::new();
            if !matches!(app.drag, Drag::None) {
                finish_drag(app, &mut effects);
                effects.push(Effect::ReleaseCapture(hwnd));
            }
            Some(effects)
        }
        WM_CAPTURECHANGED => {
            let mut effects = Vec::new();
            let owns = matches!(
                &app.drag,
                Drag::Icon { from, key: k, .. } if *from == DESKTOP_SOURCE && *k == key
            );
            if owns {
                finish_drag(app, &mut effects);
            }
            Some(effects)
        }
        WM_LBUTTONDBLCLK => {
            app.drag = Drag::None;
            Some(vec![Effect::OpenPath(key)])
        }
        WM_RBUTTONDOWN => Some(vec![]),
        WM_RBUTTONUP => {
            app.menu_pos = win::client_to_screen(hwnd, win::lparam_x(lp), win::lparam_y(lp));
            let mut effects = if app.selected.contains(&key) && !app.selected.is_empty() {
                Vec::new()
            } else {
                select_only(app, DESKTOP_SOURCE, &key)
            };
            effects.push(Effect::FenceMenu {
                fence: DESKTOP_SOURCE,
                item: Some(key),
            });
            Some(effects)
        }
        _ => None,
    }
}

/// Move handling shared by all icon drags: start the ghost after a small threshold and look
/// for a fence under the pointer.
fn drag_icon_move(app: &mut App, screen: (i32, i32), source: u64) -> Vec<Effect> {
    let mut effects = Vec::new();
    app.ghost_cursor = screen;
    let m = area_metrics(&app.cfg, &default_area(app));
    let threshold = (4.0 * m.scale).round().max(3.0) as i32;
    let (start, was_active, old_hover) = match &app.drag {
        Drag::Icon {
            start,
            active,
            hover,
            ..
        } => (*start, *active, *hover),
        _ => return effects,
    };
    let mut active = was_active;
    if !active {
        let dist = (screen.0 - start.0).abs().max((screen.1 - start.1).abs());
        if dist >= threshold {
            active = true;
            effects.push(Effect::ShowGhost);
        }
    }
    if !active {
        return effects;
    }
    let new_hover = find_drop_target(app, screen.0, screen.1, source);
    if let Drag::Icon {
        active: a, hover, ..
    } = &mut app.drag
    {
        *a = true;
        *hover = new_hover;
    }
    if new_hover != old_hover {
        if let Some((fid, _)) = old_hover {
            effects.push(Effect::Redraw(fid));
        }
        if let Some((fid, _)) = new_hover {
            effects.push(Effect::Redraw(fid));
        }
    }
    effects.push(Effect::MoveGhost(screen.0, screen.1));
    effects
}

// ---------------------------------------------------------------------------------------------
// Fence window message handling

fn fence_msg(app: &mut App, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Vec<Effect>> {
    let id = app
        .views
        .iter()
        .find(|(_, v)| v.hwnd == hwnd)
        .map(|(id, _)| *id)?;
    let fidx = app.cfg.fences.iter().position(|f| f.id == id)?;
    let f = app.cfg.fences[fidx].clone();
    let m = fence_metrics(&app.cfg, &f);
    let view = app.views.get(&id)?.clone();
    let n = f.items.len();

    match msg {
        WM_MOUSEMOVE => {
            let cx = win::lparam_x(lp);
            let cy = win::lparam_y(lp);
            let screen = win::client_to_screen(hwnd, cx, cy);
            match app.drag.clone() {
                Drag::Fence {
                    id: did,
                    start,
                    orig,
                    ..
                } if did == id => {
                    let dx = screen.0 - start.0;
                    let dy = screen.1 - start.1;
                    let moved_now = dx.abs() > 2 || dy.abs() > 2;
                    let others: Vec<Rect> = app
                        .cfg
                        .fences
                        .iter()
                        .filter(|o| o.id != id)
                        .map(|o| {
                            let om = fence_metrics(&app.cfg, o);
                            Rect::new(o.x, o.y, o.width, om.panel_height(o))
                        })
                        .collect();
                    let area = area_for_fence(app, &f);
                    let (sx, sy, guides) = layout::snap_move_guides(
                        orig.0 + dx,
                        orig.1 + dy,
                        f.width,
                        m.panel_height(&f),
                        &others,
                        &area,
                        m.snap_dist,
                    );
                    {
                        let f = &mut app.cfg.fences[fidx];
                        f.x = sx;
                        f.y = sy;
                    }
                    if let Drag::Fence { moved, .. } = &mut app.drag {
                        *moved |= moved_now;
                    }
                    let f = &app.cfg.fences[fidx];
                    let mm = fence_metrics(&app.cfg, f);
                    let outer = mm.outer_rect(f);
                    // SAFETY: moving our own fence window without changing z-order. Child
                    // windows use their parent's client coordinates.
                    let _ = unsafe {
                        let defview = app.layer.defview_window();
                        let (lx, ly) = win::screen_to_client(defview, outer.x, outer.y);
                        SetWindowPos(
                            hwnd,
                            None,
                            lx,
                            ly,
                            outer.w,
                            outer.h,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        )
                    };
                    return Some(vec![Effect::Guides(guides)]);
                }
                Drag::Resize {
                    id: did,
                    start,
                    orig,
                    ..
                } if did == id => {
                    let raw_w = (orig.0 + screen.0 - start.0).max(m.min_w);
                    let raw_h = (orig.1 + screen.1 - start.1).max(m.min_h);
                    let others: Vec<Rect> = app
                        .cfg
                        .fences
                        .iter()
                        .filter(|o| o.id != id)
                        .map(|o| {
                            let om = fence_metrics(&app.cfg, o);
                            Rect::new(o.x, o.y, o.width, om.panel_height(o))
                        })
                        .collect();
                    let area = area_for_fence(app, &f);
                    let (nw, nh, guides) = layout::snap_resize_guides(
                        f.x,
                        f.y,
                        raw_w,
                        raw_h,
                        m.min_w,
                        m.min_h,
                        &others,
                        &area,
                        m.snap_dist,
                    );
                    let f = &mut app.cfg.fences[fidx];
                    let changed_now = f.width != nw || f.height != nh;
                    if changed_now {
                        f.width = nw;
                        f.height = nh;
                        if let Drag::Resize { changed, .. } = &mut app.drag {
                            *changed = true;
                        }
                    }
                    let mut effects = vec![Effect::Guides(guides)];
                    if changed_now {
                        effects.insert(0, Effect::Redraw(id));
                    }
                    return Some(effects);
                }
                Drag::Icon { .. } => {
                    return Some(drag_icon_move(app, screen, id));
                }
                _ => {}
            }

            // No drag: hover feedback and cursor.
            let hot = layout::hit_test(&f, n, view.scroll, &m, cx - m.shadow, cy - m.shadow);
            let mut effects = Vec::new();
            if hot != view.hover {
                let visual = matches!(hot, Hot::Icon(_) | Hot::Collapse | Hot::Resize)
                    || matches!(view.hover, Hot::Icon(_) | Hot::Collapse | Hot::Resize);
                if let Some(v) = app.views.get_mut(&id) {
                    v.hover = hot;
                }
                if visual {
                    effects.push(Effect::Redraw(id));
                }
            }
            win::set_cursor(cursor_for_hot(app, hot, f.locked));
            if let Some(v) = app.views.get_mut(&id)
                && !v.tracking
            {
                win::track_mouse_leave(hwnd);
                v.tracking = true;
            }
            Some(effects)
        }
        WM_MOUSELEAVE => {
            let mut effects = Vec::new();
            if let Some(v) = app.views.get_mut(&id) {
                let was = v.hover;
                v.hover = Hot::None;
                v.tracking = false;
                if matches!(was, Hot::Icon(_) | Hot::Collapse | Hot::Resize) {
                    effects.push(Effect::Redraw(id));
                }
            }
            Some(effects)
        }
        WM_LBUTTONDOWN => {
            let cx = win::lparam_x(lp);
            let cy = win::lparam_y(lp);
            let screen = win::client_to_screen(hwnd, cx, cy);
            // Clicking a fence gives it keyboard focus so type-to-find works.
            // SAFETY: focus call on our own fence window.
            let _ = unsafe { SetFocus(Some(hwnd)) };
            let hot = layout::hit_test(&f, n, view.scroll, &m, cx - m.shadow, cy - m.shadow);
            let mut effects = Vec::new();
            raise_fence(app, id);
            match hot {
                Hot::Collapse => {
                    toggle_collapse(app, fidx);
                    effects.push(Effect::Redraw(id));
                    effects.push(Effect::SaveConfig);
                }
                Hot::Icon(i) => {
                    if i < n {
                        let key = f.items[i].clone();
                        let ctrl = ctrl_down();
                        let shift = shift_down();
                        effects.extend(select_click(app, id, &f.items, &key, ctrl, shift));
                        if !f.locked && !ctrl && !shift {
                            app.drag = Drag::Icon {
                                key,
                                from: id,
                                from_index: i,
                                start: screen,
                                active: false,
                                hover: None,
                            };
                            effects.push(Effect::Capture(hwnd));
                        }
                    }
                }
                Hot::Title => {
                    if !f.locked {
                        app.drag = Drag::Fence {
                            id,
                            start: screen,
                            orig: (f.x, f.y),
                            moved: false,
                        };
                        effects.push(Effect::Capture(hwnd));
                    }
                }
                Hot::Body => {
                    effects.extend(clear_selections(app));
                    if !f.locked {
                        app.drag = Drag::Fence {
                            id,
                            start: screen,
                            orig: (f.x, f.y),
                            moved: false,
                        };
                        effects.push(Effect::Capture(hwnd));
                    }
                }
                Hot::Resize => {
                    if !f.locked {
                        app.drag = Drag::Resize {
                            id,
                            start: screen,
                            orig: (f.width, f.height.max(m.min_h)),
                            changed: false,
                        };
                        effects.push(Effect::Capture(hwnd));
                    }
                }
                Hot::None => {
                    effects.extend(clear_selections(app));
                }
            }
            Some(effects)
        }
        WM_LBUTTONDBLCLK => {
            let cx = win::lparam_x(lp);
            let cy = win::lparam_y(lp);
            let hot = layout::hit_test(&f, n, view.scroll, &m, cx - m.shadow, cy - m.shadow);
            let mut effects = Vec::new();
            // The first click of the pair may have started a drag; drop it before acting.
            let had_drag = !matches!(app.drag, Drag::None);
            app.drag = Drag::None;
            if had_drag {
                effects.push(Effect::ReleaseCapture(hwnd));
            }
            match hot {
                Hot::Icon(i) => {
                    if let Some(key) = f.items.get(i) {
                        effects.push(Effect::OpenPath(key.clone()));
                    }
                }
                Hot::Title => {
                    // Double-click on the title bar rolls the fence up or down.
                    // Renaming stays in the context menu.
                    toggle_collapse(app, fidx);
                    effects.push(Effect::Redraw(id));
                    effects.push(Effect::SaveConfig);
                }
                Hot::Collapse => {
                    toggle_collapse(app, fidx);
                    effects.push(Effect::Redraw(id));
                    effects.push(Effect::SaveConfig);
                }
                _ => {}
            }
            Some(effects)
        }
        WM_LBUTTONUP => {
            let mut effects = Vec::new();
            if !matches!(app.drag, Drag::None) {
                finish_drag(app, &mut effects);
                effects.push(Effect::ReleaseCapture(hwnd));
            }
            Some(effects)
        }
        WM_CAPTURECHANGED => {
            let mut effects = Vec::new();
            let owns_drag = match &app.drag {
                Drag::Fence { id: did, .. } | Drag::Resize { id: did, .. } => *did == id,
                Drag::Icon { from, .. } => *from == id,
                Drag::None => false,
            };
            if owns_drag {
                finish_drag(app, &mut effects);
            }
            Some(effects)
        }
        WM_MOUSEWHEEL => {
            if !f.collapsed {
                let delta = ((wp.0 >> 16) & 0xffff) as u16 as i16 as i32;
                let step = -(delta / 120) * m.cell_h;
                let new_scroll = layout::clamp_scroll(view.scroll + step, &f, n, &m);
                if new_scroll != view.scroll {
                    if let Some(v) = app.views.get_mut(&id) {
                        v.scroll = new_scroll;
                        v.hover = Hot::None;
                    }
                    return Some(vec![Effect::Redraw(id)]);
                }
            }
            Some(vec![])
        }
        WM_RBUTTONDOWN => Some(vec![]),
        WM_RBUTTONUP => {
            let cx = win::lparam_x(lp);
            let cy = win::lparam_y(lp);
            let hot = layout::hit_test(&f, n, view.scroll, &m, cx - m.shadow, cy - m.shadow);
            let mut effects = Vec::new();
            raise_fence(app, id);
            app.menu_pos = win::client_to_screen(hwnd, cx, cy);
            match hot {
                Hot::Icon(i) => {
                    let key = f.items.get(i).cloned();
                    if let Some(k) = &key {
                        if !(app.selected.contains(k) && !app.selected.is_empty()) {
                            effects.extend(select_only(app, id, k));
                        }
                        app.selection_anchor = Some((id, k.clone()));
                    }
                    effects.push(Effect::FenceMenu {
                        fence: id,
                        item: key,
                    });
                }
                _ => effects.push(Effect::FenceMenu {
                    fence: id,
                    item: None,
                }),
            }
            Some(effects)
        }
        WM_CHAR => {
            let ch = char::from_u32(wp.0 as u32)?;
            if ch.is_control() || ctrl_down() {
                return Some(vec![]);
            }
            let items = resolve_items(&f, &app.items);
            let mut next = view.clone();
            next.search.push(ch);
            next.scroll = search_scroll(&f, &items, &m, &next, false);
            if let Some(v) = app.views.get_mut(&id) {
                *v = next;
            }
            Some(vec![Effect::Redraw(id)])
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u16 as i32;
            if vk == VK_ESCAPE.0 as i32 {
                if view.search.is_empty() {
                    return Some(clear_selections(app));
                }
                if let Some(v) = app.views.get_mut(&id) {
                    v.search.clear();
                    v.scroll = 0;
                }
                return Some(vec![Effect::Redraw(id)]);
            }
            if vk == VK_BACK.0 as i32 {
                let items = resolve_items(&f, &app.items);
                let mut next = view.clone();
                next.search.pop();
                next.scroll = search_scroll(&f, &items, &m, &next, false);
                if let Some(v) = app.views.get_mut(&id) {
                    *v = next;
                }
                return Some(vec![Effect::Redraw(id)]);
            }
            if vk == VK_RETURN.0 as i32 && !view.search.is_empty() {
                let items = resolve_items(&f, &app.items);
                let mut next = view.clone();
                next.scroll = search_scroll(&f, &items, &m, &next, true);
                if let Some(v) = app.views.get_mut(&id) {
                    *v = next;
                }
                return Some(vec![Effect::Redraw(id)]);
            }
            None
        }
        _ => None,
    }
}

fn search_hits(items: &[DesktopItem], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.name.to_lowercase().contains(&q) || it.key.to_lowercase().contains(&q))
        .map(|(i, _)| i)
        .collect()
}

/// Scroll so a search match is centered; with `next`, move to the match after the viewport.
fn search_scroll(
    f: &Fence,
    items: &[DesktopItem],
    m: &Metrics,
    view: &ViewState,
    next: bool,
) -> i32 {
    let hits = search_hits(items, &view.search);
    let Some(&hit) = hits.first() else {
        return 0;
    };
    let cols = layout::cols(f, m);
    let visible = layout::body_height(f, m);
    let center = (visible - m.cell_h) / 2;
    let chosen = if next {
        hits.iter()
            .copied()
            .find(|i| ((*i / cols) as i32) * m.cell_h > view.scroll + center)
            .unwrap_or(hit)
    } else {
        hit
    };
    let row = (chosen / cols) as i32;
    let target = row * m.cell_h - center;
    layout::clamp_scroll(target.max(0), f, items.len(), m)
}

fn raise_fence(app: &mut App, id: u64) {
    if app.z_order.last() == Some(&id) {
        return;
    }
    app.z_order.retain(|x| *x != id);
    app.z_order.push(id);
    if let Some(v) = app.views.get(&id) {
        let hwnd = v.hwnd;
        // SAFETY: z-order move of our own fence among its siblings on the desktop.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

fn toggle_collapse(app: &mut App, fidx: usize) {
    // Start the height animation from what is on screen now (a running animation's target or
    // the fence's normal height) to the new target height.
    let from_h = {
        let f = &app.cfg.fences[fidx];
        match app.collapse_anims.get(&f.id) {
            Some(&(_, to, _)) => to,
            None => fence_metrics(&app.cfg, f).panel_height(f),
        }
    };
    let f = &mut app.cfg.fences[fidx];
    f.collapsed = !f.collapsed;
    let id = f.id;
    let to_h = {
        let f = &app.cfg.fences[fidx];
        fence_metrics(&app.cfg, f).panel_height(f)
    };
    if let Some(v) = app.views.get_mut(&id) {
        v.scroll = 0;
        v.hover = Hot::None;
    }
    if to_h != from_h {
        app.collapse_anims.insert(id, (from_h, to_h, now_ms()));
        // SAFETY: starts a timer on our own host window.
        unsafe {
            let _ = SetTimer(Some(app.top), TIMER_ANIM, ANIM_TICK_MS, None);
        }
    } else {
        app.collapse_anims.remove(&id);
    }
}

/// Redraw every fence and free icon that contains any key in `keys`.
fn selection_redraw(app: &App, keys: &HashSet<String>) -> Vec<Effect> {
    let mut effects = Vec::new();
    for f in &app.cfg.fences {
        if app.views.contains_key(&f.id) && f.items.iter().any(|k| keys.contains(k)) {
            effects.push(Effect::Redraw(f.id));
        }
    }
    if app.cfg.desktop_icons.iter().any(|k| keys.contains(k)) {
        effects.push(Effect::RedrawFree);
    }
    effects
}

fn set_selection(app: &mut App, next: HashSet<String>) -> Vec<Effect> {
    if app.selected == next {
        return Vec::new();
    }
    let mut affected = app.selected.clone();
    affected.extend(next.iter().cloned());
    app.selected = next;
    selection_redraw(app, &affected)
}

fn clear_selections(app: &mut App) -> Vec<Effect> {
    app.selection_anchor = None;
    set_selection(app, HashSet::new())
}

fn ctrl_down() -> bool {
    // SAFETY: reads the keyboard state for the current thread.
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

fn shift_down() -> bool {
    // SAFETY: reads the keyboard state for the current thread.
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

/// Handle a left click on one item (fence or free desktop) with Ctrl/Shift multi-selection.
/// A click on an already selected item keeps the whole selection so the drag moves it all.
fn select_click(
    app: &mut App,
    source: u64,
    ordered: &[String],
    key: &str,
    ctrl: bool,
    shift: bool,
) -> Vec<Effect> {
    if shift {
        let mut next = if ctrl {
            app.selected.clone()
        } else {
            HashSet::new()
        };
        if let Some((anchor_source, anchor_key)) = app.selection_anchor.clone()
            && anchor_source == source
            && let (Some(a), Some(b)) = (
                ordered.iter().position(|k| k == &anchor_key),
                ordered.iter().position(|k| k == key),
            )
        {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            for k in &ordered[lo..=hi] {
                next.insert(k.clone());
            }
        } else {
            next.insert(key.to_string());
            app.selection_anchor = Some((source, key.to_string()));
        }
        return set_selection(app, next);
    }
    if ctrl {
        let mut next = app.selected.clone();
        if !next.remove(key) {
            next.insert(key.to_string());
        }
        app.selection_anchor = Some((source, key.to_string()));
        return set_selection(app, next);
    }
    app.selection_anchor = Some((source, key.to_string()));
    if app.selected.contains(key) && app.selected.len() > 1 {
        // Keep the selection so dragging any selected icon moves the whole group.
        return Vec::new();
    }
    set_selection(app, HashSet::from([key.to_string()]))
}

/// Select one item and clear every other selection (right-click behaviour).
fn select_only(app: &mut App, source: u64, key: &str) -> Vec<Effect> {
    if app.selected.len() == 1 && app.selected.contains(key) {
        return Vec::new();
    }
    app.selection_anchor = Some((source, key.to_string()));
    set_selection(app, HashSet::from([key.to_string()]))
}

/// Drop selected keys whose items disappeared and return the redraw effects.
fn prune_selection(app: &mut App) -> Vec<Effect> {
    let valid: HashSet<String> = app
        .cfg
        .fences
        .iter()
        .flat_map(|f| f.items.iter().cloned())
        .chain(app.cfg.desktop_icons.iter().cloned())
        .collect();
    let old = app.selected.clone();
    app.selected.retain(|k| valid.contains(k));
    if let Some((_, anchor)) = &app.selection_anchor
        && !valid.contains(anchor)
    {
        app.selection_anchor = None;
    }
    let mut affected = old;
    affected.extend(app.selected.iter().cloned());
    selection_redraw(app, &affected)
}

/// The topmost expanded, unlocked fence whose panel contains the screen point; returns the
/// fence id and the insertion slot for that point.
fn find_drop_target(app: &App, sx: i32, sy: i32, source: u64) -> Option<(u64, usize)> {
    for fid in app.z_order.iter().rev() {
        let Some(v) = app.views.get(fid) else {
            continue;
        };
        let Some(f) = app.cfg.find(*fid) else {
            continue;
        };
        if f.collapsed || (f.locked && *fid != source) {
            continue;
        }
        let m = fence_metrics(&app.cfg, f);
        let panel = m.panel_rect(f);
        if !panel.contains(sx, sy) {
            continue;
        }
        let slot = layout::slot_at(f, f.items.len(), v.scroll, &m, sx - f.x, sy - f.y);
        return Some((*fid, slot));
    }
    None
}

/// Commit (or cancel the ghost of) the current drag. Called on mouse-up and when the mouse
/// capture is lost.
fn finish_drag(app: &mut App, effects: &mut Vec<Effect>) {
    let drag = std::mem::replace(&mut app.drag, Drag::None);
    effects.push(Effect::Guides(Vec::new()));
    match drag {
        Drag::None => {}
        Drag::Fence { id, moved, .. } => {
            if moved {
                if let Some(fidx) = app.cfg.fences.iter().position(|f| f.id == id) {
                    let m = fence_metrics(&app.cfg, &app.cfg.fences[fidx]);
                    let f = &app.cfg.fences[fidx];
                    let others: Vec<Rect> = app
                        .cfg
                        .fences
                        .iter()
                        .filter(|o| o.id != id)
                        .map(|o| Rect::new(o.x, o.y, o.width, m.panel_height(o)))
                        .collect();
                    let area = area_for_fence(app, f);
                    let (sx, sy) = layout::snap_move(
                        f.x,
                        f.y,
                        f.width,
                        m.panel_height(f),
                        &others,
                        &area,
                        m.snap_dist,
                    );
                    let f = &mut app.cfg.fences[fidx];
                    f.x = sx;
                    f.y = sy;
                    let outer = m.outer_rect(f);
                    if let Some(v) = app.views.get(&id) {
                        let defview = app.layer.defview_window();
                        // SAFETY: moves our own fence window without changing z-order.
                        let _ = unsafe {
                            let (lx, ly) = win::screen_to_client(defview, outer.x, outer.y);
                            SetWindowPos(
                                v.hwnd,
                                None,
                                lx,
                                ly,
                                outer.w,
                                outer.h,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            )
                        };
                    }
                }
                effects.push(Effect::SaveConfig);
                effects.push(Effect::Redraw(id));
            }
        }
        Drag::Resize { id, changed, .. } => {
            if changed {
                effects.push(Effect::SaveConfig);
            }
            effects.push(Effect::Redraw(id));
        }
        Drag::Icon {
            key,
            from,
            active,
            hover,
            ..
        } => {
            if active {
                let (cx, cy) = app.ghost_cursor;
                let over_fence = app.cfg.fences.iter().any(|f| {
                    let m = fence_metrics(&app.cfg, f);
                    m.panel_rect(f).contains(cx, cy)
                });
                // Dragging any selected icon moves the whole selection; a plain icon moves alone.
                let keys: Vec<String> = if app.selected.contains(&key) && app.selected.len() > 1 {
                    let mut ordered: Vec<String> = Vec::new();
                    if from != DESKTOP_SOURCE
                        && let Some(f) = app.cfg.find(from)
                    {
                        ordered.extend(f.items.iter().cloned());
                    }
                    ordered.extend(app.cfg.desktop_icons.iter().cloned());
                    for f in &app.cfg.fences {
                        ordered.extend(f.items.iter().cloned());
                    }
                    let mut out: Vec<String> = Vec::new();
                    for k in ordered {
                        if app.selected.contains(&k) && !out.contains(&k) {
                            out.push(k);
                        }
                    }
                    if !out.contains(&key) {
                        out.push(key.clone());
                    }
                    out
                } else {
                    vec![key.clone()]
                };
                if let Some((target, slot)) = hover {
                    let mut moved_any = false;
                    let mut insert = slot;
                    for k in &keys {
                        let moved = if app.cfg.desktop_icons.iter().any(|d| d == k) {
                            app.cfg.move_item_from_desktop(k, target, insert)
                        } else {
                            app.cfg.move_item(k, target, insert)
                        };
                        if moved {
                            moved_any = true;
                            insert = insert.saturating_add(1);
                        }
                    }
                    if moved_any {
                        effects.push(Effect::SaveConfig);
                        effects.push(Effect::SyncWindows);
                    }
                } else if !over_fence {
                    let mut moved_any = false;
                    if from == DESKTOP_SOURCE {
                        // Free icons dropped on the desktop keep the place where they landed.
                        for k in &keys {
                            if let Some(pos) = free_drop_cell(app, k, cx, cy)
                                && app.cfg.set_free_position(k, pos)
                            {
                                moved_any = true;
                            }
                        }
                        if moved_any {
                            effects.push(Effect::SaveConfig);
                            effects.push(Effect::RedrawFree);
                        }
                    } else {
                        // Dropped outside every fence: the icons become free desktop icons
                        // where they were dropped.
                        for k in &keys {
                            if app.cfg.move_item_to_desktop(k) {
                                moved_any = true;
                                if let Some(pos) = free_drop_cell(app, k, cx, cy) {
                                    app.cfg.set_free_position(k, pos);
                                }
                            }
                        }
                        if moved_any {
                            effects.push(Effect::SaveConfig);
                            effects.push(Effect::SyncWindows);
                        }
                    }
                }
                effects.push(Effect::HideGhost);
                if from != DESKTOP_SOURCE {
                    effects.push(Effect::Redraw(from));
                }
                if let Some((target, _)) = hover {
                    effects.push(Effect::Redraw(target));
                }
            } else {
                // A plain click without a drag: bring the pressed icon back.
                effects.push(if from == DESKTOP_SOURCE {
                    Effect::RedrawFree
                } else {
                    Effect::Redraw(from)
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Peek, desktop icon visibility, mouse hook, shutdown

pub(crate) fn sync_icons_visibility(app: &mut App) {
    // Quick-hide only hides the fences. Explorer's icons stay hidden as long as the user wants
    // them hidden, so the desktop is either fences or nothing.
    let want_hidden = app.hides_explorer_icons();
    HOOK_EXPLORER_ICONS_HIDDEN.store(want_hidden, Ordering::Relaxed);
    let list = app.layer.list_window();
    if list.0.is_null() {
        // No Explorer icon list: we never hide icons, and the overlay must not take clicks.
        app.icons_hidden = false;
    } else if want_hidden && !app.icons_hidden {
        // Record the marker first so even a hard kill leaves a trace to repair on next start.
        desktop::write_hidden_marker(&app.config_dir);
        desktop::set_icons_visible(list, false);
        app.icons_hidden = true;
    } else if !want_hidden && app.icons_hidden {
        desktop::set_icons_visible(list, true);
        app.icons_hidden = false;
        desktop::clear_hidden_marker(&app.config_dir);
    }
    // The wallpaper overlay only takes clicks while Explorer's own icons are hidden; otherwise
    // Explorer's icon view must receive clicks on the real desktop icons.
    if !app.overlay.0.is_null() {
        // SAFETY: shows or hides our own overlay window.
        let _ = unsafe {
            ShowWindow(
                app.overlay,
                if app.icons_hidden { SW_SHOWNA } else { SW_HIDE },
            )
        };
    }
}

fn restore_icons_if_hidden(app: &mut App) {
    if !app.icons_hidden {
        return;
    }
    let list = app.layer.list_window();
    // SAFETY: IsWindow only reads the window handle; it is safe for any value.
    let valid = !list.0.is_null()
        && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(list)) }.as_bool();
    if valid {
        desktop::set_icons_visible(list, true);
    } else {
        desktop::restore_icons();
    }
    desktop::clear_hidden_marker(&app.config_dir);
    app.icons_hidden = false;
}

fn now_ms() -> u64 {
    // SAFETY: reads the monotonic system tick counter.
    unsafe { GetTickCount64() }
}

/// Ease-out curve for short animations: fast start, soft landing.
fn ease_out(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// Fade opacity 0..=1 for the fence and free-icon windows right now.
fn peek_alpha(app: &App) -> f32 {
    if let Some((from, to, start, _)) = app.peek_fade {
        let t = (now_ms().saturating_sub(start) as f32 / FADE_MS as f32).clamp(0.0, 1.0);
        from + (to - from) * ease_out(t)
    } else if app.peek {
        0.0
    } else {
        1.0
    }
}

fn fade_byte(app: &App) -> u8 {
    (peek_alpha(app) * 255.0).round().clamp(0.0, 255.0) as u8
}

pub(crate) fn apply_peek(app: &mut App, on: bool) -> Vec<Effect> {
    let mut effects = Vec::new();
    if app.peek == on {
        return effects;
    }
    if !matches!(app.drag, Drag::None) {
        finish_drag(app, &mut effects);
    }
    let from = peek_alpha(app);
    app.peek = on;
    if !on {
        // Showing the fences again leaves solo mode; every fence returns.
        app.solo = None;
    }
    // The windows are shown or hidden by an effect after the state borrow is released, so
    // messages Windows delivers synchronously from ShowWindow cannot re-enter borrowed state.
    let handles: Vec<HWND> = app
        .views
        .values()
        .map(|v| v.hwnd)
        .chain(app.free.values().map(|v| v.hwnd))
        .filter(|h| !h.0.is_null())
        .collect();
    if on {
        // Fade out; the windows are hidden when the fade has finished.
        app.peek_fade = Some((from, 0.0, now_ms(), true));
        effects.push(Effect::RedrawAll);
    } else {
        // Show the windows first, then fade them in from the current opacity.
        effects.push(Effect::ShowFences {
            handles,
            show: true,
        });
        app.peek_fade = Some((from, 1.0, now_ms(), false));
        effects.push(Effect::RedrawAll);
    }
    // SAFETY: starts a timer on our own host window.
    unsafe {
        let _ = SetTimer(Some(app.top), TIMER_FADE, ANIM_TICK_MS, None);
    }
    sync_icons_visibility(app);
    effects
}

/// Show one fence alone, hiding every other fence and free icon; `None` shows everything.
fn apply_solo(app: &mut App, target: Option<u64>) -> Vec<Effect> {
    app.solo = target;
    app.peek = false;
    app.peek_fade = None;
    let mut visible: Vec<(HWND, bool)> = app
        .views
        .iter()
        .map(|(id, v)| (v.hwnd, target.is_none() || target == Some(*id)))
        .filter(|(h, _)| !h.0.is_null())
        .collect();
    for v in app.free.values() {
        if !v.hwnd.0.is_null() {
            visible.push((v.hwnd, target.is_none()));
        }
    }
    vec![Effect::SetVisible(visible)]
}

/// Advance the quick-hide fade; returns the effects for this frame (or the final hide).
fn tick_fade(app: &mut App) -> Vec<Effect> {
    let Some((_, _, start, hide)) = app.peek_fade else {
        // SAFETY: stops a timer this process started on its own window.
        unsafe {
            let _ = KillTimer(Some(app.top), TIMER_FADE);
        }
        return Vec::new();
    };
    if now_ms().saturating_sub(start) >= FADE_MS {
        app.peek_fade = None;
        // SAFETY: stops a timer this process started on its own window.
        unsafe {
            let _ = KillTimer(Some(app.top), TIMER_FADE);
        }
        if hide {
            let handles: Vec<HWND> = app
                .views
                .values()
                .map(|v| v.hwnd)
                .chain(app.free.values().map(|v| v.hwnd))
                .filter(|h| !h.0.is_null())
                .collect();
            return vec![Effect::ShowFences {
                handles,
                show: false,
            }];
        }
        return vec![Effect::RedrawAll];
    }
    vec![Effect::RedrawAll]
}

/// Advance the collapse/unfold animations; repaints every fence that is animating.
fn tick_anim(app: &mut App) -> Vec<Effect> {
    let now = now_ms();
    let mut effects = Vec::new();
    let ids: Vec<u64> = app.collapse_anims.keys().copied().collect();
    for id in ids {
        let done = app
            .collapse_anims
            .get(&id)
            .is_none_or(|&(_, _, start)| now.saturating_sub(start) >= COLLAPSE_MS);
        if done {
            app.collapse_anims.remove(&id);
        }
        effects.push(Effect::Redraw(id));
    }
    if app.collapse_anims.is_empty() {
        // SAFETY: stops a timer this process started on its own window.
        unsafe {
            let _ = KillTimer(Some(app.top), TIMER_ANIM);
        }
    }
    effects
}

/// The low-level mouse hook runs on a thread of its own with its own message loop, so a busy
/// UI thread (startup painting, icon loading) can never stall mouse input; the hook procedure
/// only reads shared state and posts a message to the host window.
struct MouseHook {
    thread_id: u32,
    join: std::thread::JoinHandle<()>,
}

/// Host window that receives `WM_HOOK_TOGGLE`.
static HOOK_TARGET: AtomicIsize = AtomicIsize::new(0);
/// True while Explorer's desktop icons are hidden.
static HOOK_EXPLORER_ICONS_HIDDEN: AtomicBool = AtomicBool::new(false);

pub(crate) fn update_mouse_hook(app: &mut App) {
    // The hook is only for the double-click toggle; quick-hide from the hotkey, tray or CLI
    // must keep working when the user has turned double-click off.
    HOOK_TARGET.store(app.top.0 as isize, Ordering::Relaxed);
    if app.cfg.double_click_peek {
        if app.hook.is_none() {
            app.hook = start_mouse_hook();
        }
    } else if let Some(hook) = app.hook.take() {
        stop_mouse_hook(hook);
    }
}

/// Install the low-level mouse hook on a dedicated thread and start its message loop.
fn start_mouse_hook() -> Option<MouseHook> {
    let (tx, rx) = std::sync::mpsc::channel::<(u32, bool)>();
    let join = std::thread::Builder::new()
        .name("rf-mousehook".to_string())
        .spawn(move || {
            // SAFETY: creates this thread's message queue, installs a low-level mouse hook and
            // pumps messages until stop_mouse_hook posts WM_QUIT.
            let (tid, hook) = unsafe {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let tid = GetCurrentThreadId();
                let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0).ok();
                (tid, hook)
            };
            let _ = tx.send((tid, hook.is_some()));
            let Some(hook) = hook else {
                return;
            };
            // SAFETY: standard message loop for the hook thread; the system calls the hook
            // procedure through this loop while it is pumped.
            unsafe {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                let _ = UnhookWindowsHookEx(hook);
            }
        })
        .ok()?;
    // `recv` returns Err when the thread stopped before reporting, and Ok with `false` when
    // the hook could not be installed; both mean no hook thread is left running.
    let (thread_id, ok) = match rx.recv() {
        Ok(reply) => reply,
        Err(_) => {
            let _ = join.join();
            return None;
        }
    };
    if !ok {
        let _ = join.join();
        return None;
    }
    Some(MouseHook { thread_id, join })
}

/// Stop the hook thread: it leaves its message loop, removes the hook and exits.
fn stop_mouse_hook(hook: MouseHook) {
    // SAFETY: posts WM_QUIT to the hook thread's message queue.
    unsafe {
        let _ = PostThreadMessageW(hook.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    let _ = hook.join.join();
}

fn is_desktop_surface(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    matches!(
        win::class_name(hwnd).as_str(),
        "Progman" | "WorkerW" | "SHELLDLL_DefView" | "SysListView32" | "RustFenceOverlay"
    )
}

/// Low-level mouse hook: notices double-clicks on the empty desktop and asks the main window
/// to toggle quick-hide. Double-clicks on Explorer's own icons are left to Explorer when those
/// icons are visible next to the fences.
unsafe extern "system" fn mouse_hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wp.0 as u32 == WM_LBUTTONDOWN {
        // SAFETY: for HC_ACTION with a mouse message, lParam points to an MSLLHOOKSTRUCT.
        let info = &*(lp.0 as *const MSLLHOOKSTRUCT);
        let now = GetTickCount64();
        let pos = (info.pt.x, info.pt.y);
        let is_double = HOOK_LAST.with(|cell| {
            let last = cell.get();
            let dbl = last.0 != 0
                && now.saturating_sub(last.0) <= GetDoubleClickTime() as u64
                && (pos.0 - last.1).abs() <= GetSystemMetrics(SM_CXDOUBLECLK)
                && (pos.1 - last.2).abs() <= GetSystemMetrics(SM_CYDOUBLECLK);
            if dbl {
                cell.set((0, 0, 0));
            } else {
                cell.set((now, pos.0, pos.1));
            }
            dbl
        });
        if is_double {
            let under = WindowFromPoint(info.pt);
            if is_desktop_surface(under) {
                let under_class = win::class_name(under);
                // While Explorer's own icons are visible next to our windows, a double-click
                // on them belongs to Explorer, not to us.
                let explorer_icons_visible = !HOOK_EXPLORER_ICONS_HIDDEN.load(Ordering::Relaxed);
                let skip = explorer_icons_visible
                    && matches!(under_class.as_str(), "SHELLDLL_DefView" | "SysListView32");
                if !skip {
                    let target = HOOK_TARGET.load(Ordering::Relaxed);
                    if target != 0 {
                        let top = HWND(target as *mut c_void);
                        let _ = PostMessageW(Some(top), WM_HOOK_TOGGLE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Stop the tray icon, hotkey, mouse hook and poll timer and restore the desktop. Shared by
/// the normal exit path and the final shutdown safety net.
fn teardown(app: &mut App) {
    let _ = model::save_config(&app.config_path, &app.cfg);
    restore_icons_if_hidden(app);
    if app.tray_added {
        tray::remove(app.top);
        app.tray_added = false;
    }
    if app.hotkey {
        // SAFETY: removes a hotkey this process registered.
        let _ = unsafe { UnregisterHotKey(Some(app.top), HOTKEY_PEEK) };
        app.hotkey = false;
    }
    if let Some(hook) = app.hook.take() {
        stop_mouse_hook(hook);
    }
    app.shell_notify = None;
    // SAFETY: stops the timers this process started on its own window.
    let _ = unsafe { KillTimer(Some(app.top), TIMER_POLL) };
    let _ = unsafe { KillTimer(Some(app.top), TIMER_ANIM) };
    let _ = unsafe { KillTimer(Some(app.top), TIMER_FADE) };
    let _ = unsafe { KillTimer(Some(app.top), TIMER_ICONS) };
    app.icons_scheduled = false;
}

fn do_exit() {
    let plan = with_app(|app| {
        if app.exiting {
            return None;
        }
        app.exiting = true;
        teardown(app);
        app.drag = Drag::None;
        let mut handles: Vec<HWND> = app.views.drain().map(|(_, v)| v.hwnd).collect();
        paint::clear_backdrops();
        handles.extend(app.free.drain().map(|(_, v)| v.hwnd));
        app.z_order.clear();
        handles.extend(app.guides.iter().flatten().copied());
        app.guides = [None, None];
        if let Some(g) = app.ghost.take() {
            handles.push(g);
        }
        let overlay = std::mem::take(&mut app.overlay);
        if !overlay.0.is_null() {
            handles.push(overlay);
        }
        if let Some(settings) = app.settings.take() {
            handles.push(settings);
        }
        Some((app.top, handles))
    });
    if let Some((top, handles)) = plan {
        // SAFETY: destroying our own windows after the state borrow is released; WM_DESTROY on
        // the host window posts WM_QUIT and does not touch app state.
        unsafe {
            for h in handles {
                if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h)).as_bool() {
                    let _ = DestroyWindow(h);
                }
            }
            let _ = DestroyWindow(top);
        }
    }
}

/// Final safety net run after the message loop: save the config and restore the desktop.
pub fn shutdown() {
    let _ = try_with_app(teardown);
}

/// Install the app state and start UI side effects.
pub fn start(app: App) {
    let top = app.top;
    set_app(app);
    with_app(|app| {
        sync_icons_visibility(app);
        update_mouse_hook(app);
    });
    // Sync and paint from the message loop, so the app is already pumping messages while the
    // first frames are drawn.
    // SAFETY: posts a message to this process's own host window.
    unsafe {
        let _ = PostMessageW(Some(top), WM_START, WPARAM(0), LPARAM(0));
    }
}

/// Collect finished icons and repaint only the fences and free icons that use them.
fn paint_ready_icons() {
    let ready = icons::take_ready();
    if ready.is_empty() {
        return;
    }
    let effects = try_with_app(|app| icon_redraw_effects(app, &ready)).unwrap_or_default();
    run_effects(effects);
}

/// Effects to show icons that just became ready: only fences and free icons that use one of
/// the ready keys are repainted.
fn icon_redraw_effects(app: &App, ready: &[(String, i32)]) -> Vec<Effect> {
    let ready_keys: HashSet<(&str, i32)> = ready
        .iter()
        .map(|(key, size)| (key.as_str(), *size))
        .collect();
    let mut effects = Vec::new();
    for f in &app.cfg.fences {
        if !app.views.contains_key(&f.id) {
            continue;
        }
        let size = fence_metrics(&app.cfg, f).icon;
        if f.items
            .iter()
            .any(|key| ready_keys.contains(&(key.as_str(), size)))
        {
            effects.push(Effect::Redraw(f.id));
        }
    }
    if !app.cfg.desktop_icons.is_empty() {
        let area = default_area(app);
        let size = area_metrics(&app.cfg, &area).icon;
        if app
            .cfg
            .desktop_icons
            .iter()
            .any(|key| ready_keys.contains(&(key.as_str(), size)))
        {
            effects.push(Effect::RedrawFree);
        }
    }
    effects
}

/// Queue every icon that is not in memory yet for the background loader, so fences never wait
/// for the shell to extract icons. Icons appear on the next repaint as they arrive.
fn schedule_icon_prefetch() {
    let keys = try_with_app(|app| {
        let area = default_area(app);
        let area_icon = area_metrics(&app.cfg, &area).icon;
        let mut seen: HashMap<(String, i32), ()> = HashMap::new();
        for f in &app.cfg.fences {
            let size = fence_metrics(&app.cfg, f).icon;
            for key in &f.items {
                if icons::peek(key, size).is_none() {
                    seen.insert((key.clone(), size), ());
                }
            }
        }
        for key in &app.cfg.desktop_icons {
            if icons::peek(key, area_icon).is_none() {
                seen.insert((key.clone(), area_icon), ());
            }
        }
        seen.into_keys().collect::<Vec<_>>()
    });
    if let Some(keys) = keys {
        icons::prefetch(&keys);
    }
}

/// Record whether the tray icon was actually added.
pub fn set_tray_added(added: bool) {
    if app_present() {
        with_app(|app| app.tray_added = added);
    }
}

/// Register the configured show/hide hotkey on the host window. If another program owns
/// the shortcut, the hotkey stays off; the tray and desktop menu items still work.
pub fn register_hotkey(_top: HWND) {
    let plan = try_with_app(|app| {
        if app.hotkey {
            // SAFETY: removes a hotkey this process registered.
            let _ = unsafe { UnregisterHotKey(Some(app.top), HOTKEY_PEEK) };
            app.hotkey = false;
        }
        let parsed = hotkey::parse(&app.cfg.hotkey)
            .or_else(|| hotkey::parse(hotkey::DEFAULT))
            .expect("the default hotkey always parses");
        (app.top, parsed)
    });
    let Some((top, parsed)) = plan else {
        return;
    };
    // SAFETY: plain hotkey registration on our own host window.
    let ok = unsafe {
        RegisterHotKey(
            Some(top),
            HOTKEY_PEEK,
            parsed.mods | MOD_NOREPEAT,
            parsed.vk,
        )
        .is_ok()
    };
    let _ = try_with_app(|app| app.hotkey = ok);
}

/// Move fences back onto a live monitor after resolution, monitor or work-area changes.
/// Existing contract: fences whose title bar is still reachable stay where they are.
pub(crate) fn rescue_fences(cfg: &mut Config, areas: &[Rect]) -> bool {
    let look = cfg.look.clone();
    let mut changed = false;
    for f in &mut cfg.fences {
        let dpi = win::dpi_for_point(f.x + f.width / 2, f.y + f.height / 2);
        let m = Metrics::with_look(dpi as f32 / 96.0, &look);
        let ph = m.panel_height(f);
        let (nx, ny) = layout::rescue_position(f.x, f.y, f.width, ph, m.title_h, areas);
        if (nx, ny) != (f.x, f.y) {
            f.x = nx;
            f.y = ny;
            changed = true;
        }
    }
    changed
}

/// React to a display, DPI or work-area change: rescale per-fence geometry with its monitor
/// DPI, move unreachable fences onto a live work area and repaint every window.
fn do_display_changed(queue: &mut VecDeque<Effect>) {
    let areas = win::monitor_work_areas();
    let effects = with_app(|app| {
        app.work_areas = areas.clone();
        let look = app.cfg.look.clone();
        let mut changed = false;
        let count = app.cfg.fences.len();
        for i in 0..count {
            let f = app.cfg.fences[i].clone();
            let id = f.id;
            let x = f.x;
            let y = f.y;
            let mut width = f.width;
            let mut height = f.height;
            let new_dpi = win::dpi_for_point(x + width / 2, y + height / 2);
            if let Some(old_dpi) = app.fence_dpi.get(&id).copied()
                && old_dpi != new_dpi
            {
                // Keep the screen position (it is relative to the monitor, not the origin);
                // scale the size and let rescue_position pull the panel back on screen.
                let ratio = new_dpi as f32 / old_dpi.max(48) as f32;
                width = ((width as f32 * ratio).round() as i32).max(1);
                height = ((height as f32 * ratio).round() as i32).max(1);
            }
            let m = Metrics::with_look(new_dpi as f32 / 96.0, &look);
            let mut panel_h = m.panel_height(&f);
            if f.collapsed {
                panel_h = m.collapsed_h;
            }
            let (nx, ny) = layout::rescue_position(x, y, width, panel_h, m.title_h, &areas);
            let fence = &mut app.cfg.fences[i];
            if (nx, ny, width, height) != (fence.x, fence.y, fence.width, fence.height) {
                fence.x = nx;
                fence.y = ny;
                fence.width = width;
                fence.height = height;
                changed = true;
            }
            app.fence_dpi.insert(id, new_dpi);
        }
        let mut effects = Vec::new();
        if changed {
            effects.push(Effect::SaveConfig);
        }
        paint::clear_backdrops();
        effects.push(Effect::SyncWindows);
        effects.push(Effect::RedrawAll);
        effects
    });
    queue.extend(effects);
}

// ---------------------------------------------------------------------------------------------
// Effects

/// Open the settings window, or bring it to the front when it is already open. Quick-hidden
/// fences come back first so the effect of changes is visible.
fn do_open_settings() {
    if with_app(|app| app.peek) {
        with_effects(|app| apply_peek(app, false));
    }
    let existing = with_app(|app| app.settings).filter(|h| {
        // SAFETY: IsWindow only reads the window handle.
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(*h)) }.as_bool()
    });
    if let Some(hwnd) = existing {
        // SAFETY: plain visibility and focus calls on our own window.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        settings_ui::refresh(hwnd);
    } else {
        settings_ui::open();
    }
}

pub(crate) fn run_effects(effects: Vec<Effect>) {
    let mut queue: VecDeque<Effect> = effects.into();
    while let Some(effect) = queue.pop_front() {
        match effect {
            Effect::Redraw(id) => {
                let job = with_app(|app| paint_job(app, id));
                if let Some((hwnd, fp)) = job {
                    paint::redraw_fence(hwnd, &fp);
                }
            }
            Effect::RedrawAll => {
                let ids: Vec<u64> = with_app(|app| app.cfg.fences.iter().map(|f| f.id).collect());
                for id in ids {
                    let job = with_app(|app| paint_job(app, id));
                    if let Some((hwnd, fp)) = job {
                        paint::redraw_fence(hwnd, &fp);
                    }
                }
                redraw_free_icons();
                schedule_icon_prefetch();
            }
            Effect::RedrawFree => redraw_free_icons(),
            Effect::SyncWindows => do_sync_windows(&mut queue),
            Effect::SaveConfig => {
                let snapshot = with_app(|app| (app.config_path.clone(), app.cfg.clone()));
                let _ = model::save_config(&snapshot.0, &snapshot.1);
            }
            Effect::ShowGhost => {
                do_show_ghost();
            }
            Effect::MoveGhost(x, y) => {
                let job = with_app(|app| {
                    app.ghost_cursor = (x, y);
                    ghost_job(app)
                });
                if let Some((hwnd, gp)) = job {
                    paint::redraw_ghost(hwnd, &gp);
                }
            }
            Effect::Guides(guides) => apply_guides(&guides),
            Effect::HideGhost => {
                let ghost = with_app(|app| app.ghost.take());
                if let Some(h) = ghost {
                    // SAFETY: the ghost window belongs to this process.
                    unsafe {
                        if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h)).as_bool() {
                            let _ = DestroyWindow(h);
                        }
                    }
                }
            }
            Effect::FenceMenu { fence, item } => {
                let (top, pos, built) = with_app(|app| {
                    let selected_multi = item
                        .as_ref()
                        .is_some_and(|k| app.selected.contains(k) && app.selected.len() > 1);
                    let items: Vec<String> = if item.is_some() {
                        if selected_multi {
                            let mut ordered = app.cfg.desktop_icons.clone();
                            for f in &app.cfg.fences {
                                ordered.extend(f.items.iter().cloned());
                            }
                            let mut out: Vec<String> = Vec::new();
                            for k in ordered {
                                if app.selected.contains(&k) && !out.contains(&k) {
                                    out.push(k);
                                }
                            }
                            if let Some(k) = &item
                                && !out.contains(k)
                            {
                                out.push(k.clone());
                            }
                            out
                        } else {
                            item.clone().into_iter().collect()
                        }
                    } else {
                        Vec::new()
                    };
                    let move_targets: Vec<(u64, String)> = app
                        .cfg
                        .fences
                        .iter()
                        .filter(|f| {
                            f.id != fence
                                && !f.locked
                                && !(!items.is_empty() && items.iter().all(|k| f.items.contains(k)))
                        })
                        .map(|f| (f.id, f.title.clone()))
                        .collect();
                    app.menu_ctx = MenuCtx {
                        fence: Some(fence),
                        item: item.clone(),
                        items,
                        move_targets,
                    };
                    (
                        app.top,
                        app.menu_pos,
                        build_fence_menu(app, fence, item.as_deref()),
                    )
                });
                if let Some(menu) = built {
                    let cmd = show_menu(top, menu, pos.0, pos.1);
                    if cmd != 0 {
                        let more = with_app(|app| apply_cmd(app, cmd));
                        queue.extend(more);
                    }
                }
            }
            Effect::DesktopMenu => {
                let (top, pos, built) =
                    with_app(|app| (app.top, app.menu_pos, build_desktop_menu(app)));
                if let Some(menu) = built {
                    let cmd = show_menu(top, menu, pos.0, pos.1);
                    if cmd != 0 {
                        let more = with_app(|app| apply_cmd(app, cmd));
                        queue.extend(more);
                    }
                }
            }
            Effect::TrayMenu => {
                let (top, pos, built) =
                    with_app(|app| (app.top, app.menu_pos, build_tray_menu(app)));
                if let Some(menu) = built {
                    let cmd = show_menu(top, menu, pos.0, pos.1);
                    if cmd != 0 {
                        let more = with_app(|app| apply_cmd(app, cmd));
                        queue.extend(more);
                    }
                }
            }
            Effect::Rename(id) => {
                let info = with_app(|app| {
                    let f = app.cfg.find(id)?;
                    let m = fence_metrics(&app.cfg, f);
                    Some((app.top, f.title.clone(), m.panel_rect(f), m.scale))
                });
                if let Some((top, title, rect, scale)) = info
                    && let Some(new_title) = rename::edit_title(top, &title, rect, scale)
                {
                    let new_title = new_title.trim().to_string();
                    if !new_title.is_empty() && new_title != title {
                        with_app(|app| {
                            if let Some(f) = app.cfg.find_mut(id) {
                                f.title = new_title;
                            }
                        });
                        queue.push_back(Effect::SaveConfig);
                        queue.push_back(Effect::Redraw(id));
                    }
                }
            }
            Effect::OpenPath(path) => {
                shell_open(&path, None);
            }
            Effect::RevealPath(path) => {
                let params = format!("/select,\"{path}\"");
                shell_open("explorer.exe", Some(&params));
            }
            Effect::Poll => do_poll(&mut queue),
            Effect::Capture(hwnd) => win::set_capture(hwnd),
            Effect::ReleaseCapture(hwnd) => win::release_capture(hwnd),
            Effect::ShowFences { handles, show } => {
                // SAFETY: visibility changes on our own fence and free-icon windows.
                unsafe {
                    for h in handles {
                        if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h)).as_bool() {
                            let _ = ShowWindow(h, if show { SW_SHOWNA } else { SW_HIDE });
                        }
                    }
                }
            }
            Effect::SetVisible(items) => {
                // SAFETY: visibility changes on our own fence and free-icon windows.
                unsafe {
                    for (h, show) in items {
                        if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h)).as_bool() {
                            let _ = ShowWindow(h, if show { SW_SHOWNA } else { SW_HIDE });
                        }
                    }
                }
            }
            Effect::OpenSettings => do_open_settings(),
            Effect::ApplyConfig(cfg) => {
                with_app(|app| {
                    app.cfg = *cfg;
                    app.cfg.normalize_loaded();
                    let areas = win::monitor_work_areas();
                    rescue_fences(&mut app.cfg, &areas);
                    for f in &app.cfg.fences {
                        let dpi = win::dpi_for_point(f.x + f.width / 2, f.y + f.height / 2);
                        app.fence_dpi.insert(f.id, dpi);
                    }
                    app.peek = false;
                    app.peek_fade = None;
                    app.solo = None;
                    app.selected.clear();
                    app.selection_anchor = None;
                    app.collapse_anims.clear();
                    for v in app.views.values_mut() {
                        v.scroll = 0;
                        v.hover = Hot::None;
                        v.search.clear();
                    }
                    paint::clear_backdrops();
                    sync_icons_visibility(app);
                    update_mouse_hook(app);
                });
                let visible: Vec<(HWND, bool)> = with_app(|app| {
                    app.views
                        .values()
                        .map(|v| v.hwnd)
                        .chain(app.free.values().map(|v| v.hwnd))
                        .filter(|h| !h.0.is_null())
                        .map(|h| (h, true))
                        .collect()
                });
                if !visible.is_empty() {
                    queue.push_back(Effect::SetVisible(visible));
                }
                queue.push_back(Effect::SaveConfig);
                queue.push_back(Effect::RegisterHotkey);
                queue.push_back(Effect::SyncWindows);
                queue.push_back(Effect::RedrawAll);
            }
            Effect::RegisterHotkey => register_hotkey(with_app(|app| app.top)),
            Effect::DisplayChanged => do_display_changed(&mut queue),
            Effect::Exit => do_exit(),
        }
    }
}

/// Start a fresh background check for a newer GitHub release (used by the settings button).
pub(crate) fn start_update_check() {
    crate::update::set_checking();
    if let Some(top) = try_with_app(|app| app.top) {
        crate::update::check_in_background(top, WM_UPDATE_STATUS);
    }
}

/// Show, move or hide the two snap-guide windows (one vertical, one horizontal).
fn apply_guides(guides: &[layout::Guide]) {
    for (slot, vertical) in [(0usize, true), (1usize, false)] {
        let found = guides.iter().find(|g| g.vertical == vertical).copied();
        match found {
            Some(g) => {
                let existing = with_app(|app| app.guides[slot]);
                let mut created_new = false;
                let hwnd = match existing {
                    Some(h)
                        if !h.0.is_null()
                            && unsafe {
                                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h))
                            }
                            .as_bool() =>
                    {
                        h
                    }
                    _ => {
                        // SAFETY: creates our own click-through topmost layered guide window.
                        let created = unsafe {
                            CreateWindowExW(
                                WS_EX_LAYERED
                                    | WS_EX_TRANSPARENT
                                    | WS_EX_TOOLWINDOW
                                    | WS_EX_NOACTIVATE
                                    | windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST,
                                w!("RustFenceGuide"),
                                w!(""),
                                WS_POPUP,
                                0,
                                0,
                                1,
                                1,
                                None,
                                None,
                                Some(win::hinstance()),
                                None,
                            )
                        };
                        match created {
                            Ok(h) => {
                                with_app(|app| app.guides[slot] = Some(h));
                                created_new = true;
                                h
                            }
                            Err(_) => continue,
                        }
                    }
                };
                let scale = win::dpi_for_point(g.pos, (g.from + g.to) / 2) as f32 / 96.0;
                paint::redraw_guide(hwnd, &g, scale);
                if created_new {
                    // SAFETY: shows our own guide window without activating it.
                    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNA) };
                }
            }
            None => {
                let existing = with_app(|app| app.guides[slot].take());
                if let Some(h) = existing {
                    // SAFETY: destroys our own guide window.
                    unsafe {
                        if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h)).as_bool() {
                            let _ = DestroyWindow(h);
                        }
                    }
                }
            }
        }
    }
}

fn shell_open(target: &str, params: Option<&str>) {
    let op = win::wide("open");
    let file = win::wide(target);
    let par = params.map(win::wide);
    // SAFETY: all strings are NUL-terminated and live for the duration of the call.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(file.as_ptr()),
            par.as_ref().map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn do_show_ghost() {
    let need = with_app(|app| {
        if app.ghost.is_some() {
            return None;
        }
        let m = match &app.drag {
            Drag::Icon { from, .. } => app.cfg.find(*from).map(|f| fence_metrics(&app.cfg, f)),
            _ => None,
        }
        .unwrap_or_else(|| area_metrics(&app.cfg, &default_area(app)));
        Some((m.cell_w + 8, m.ghost_height()))
    });
    if let Some((w, h)) = need {
        let parent = with_app(|app| app.layer.defview_window());
        // SAFETY: creates our layered drag-ghost child window on the desktop.
        let created = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
                w!("RustFenceGhost"),
                w!(""),
                WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE,
                0,
                0,
                w,
                h,
                Some(parent),
                None,
                Some(win::hinstance()),
                None,
            )
        };
        if let Ok(hwnd) = created {
            with_app(|app| app.ghost = Some(hwnd));
            // SAFETY: puts our own ghost window on top of its siblings.
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            };
        }
    }
    let job = with_app(|app| ghost_job(app));
    if let Some((hwnd, gp)) = job {
        paint::redraw_ghost(hwnd, &gp);
    }
}

fn do_sync_windows(queue: &mut VecDeque<Effect>) {
    // Leave solo mode if its fence disappeared, so the other fences never stay hidden.
    let unsolo: Vec<(HWND, bool)> = with_app(|app| {
        if app.solo.is_some_and(|s| app.cfg.find(s).is_none()) {
            app.solo = None;
            app.views
                .values()
                .map(|v| v.hwnd)
                .chain(app.free.values().map(|v| v.hwnd))
                .filter(|h| !h.0.is_null())
                .map(|h| (h, true))
                .collect()
        } else {
            Vec::new()
        }
    });
    if !unsolo.is_empty() {
        queue.push_back(Effect::SetVisible(unsolo));
    }
    // Destroy windows whose fence disappeared.
    let stale: Vec<(u64, HWND)> = with_app(|app| {
        app.views
            .iter()
            .filter(|(id, _)| app.cfg.find(**id).is_none())
            .map(|(id, v)| (*id, v.hwnd))
            .collect()
    });
    for (id, hwnd) in stale {
        // SAFETY: window belongs to this process.
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)).as_bool() {
                let _ = DestroyWindow(hwnd);
            }
        }
        paint::forget_fence(hwnd);
        with_app(|app| {
            app.views.remove(&id);
            app.collapse_anims.remove(&id);
            app.z_order.retain(|x| *x != id);
            app.fence_dpi.remove(&id);
        });
    }
    // Create windows for fences that do not have one yet.
    let missing: Vec<(u64, i32, i32, i32, i32, u32)> = with_app(|app| {
        let defview = app.layer.defview_window();
        app.cfg
            .fences
            .iter()
            .filter(|f| !app.views.contains_key(&f.id))
            .map(|f| {
                let m = fence_metrics(&app.cfg, f);
                let outer = m.outer_rect(f);
                let (lx, ly) = win::screen_to_client(defview, outer.x, outer.y);
                let dpi = win::dpi_for_point(f.x + f.width / 2, f.y + f.height / 2);
                (f.id, lx, ly, outer.w, outer.h, dpi)
            })
            .collect()
    });
    for (id, x, y, w, h, dpi) in missing {
        let (hidden, parent) = with_app(|app| {
            (
                app.peek || app.solo.is_some_and(|s| s != id),
                app.layer.defview_window(),
            )
        });
        // SAFETY: creates our layered fence as a child window of the desktop view.
        let created = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE,
                w!("RustFenceWindow"),
                w!(""),
                WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE,
                x,
                y,
                w,
                h,
                Some(parent),
                None,
                Some(win::hinstance()),
                None,
            )
        };
        if let Ok(hwnd) = created {
            // SAFETY: storing the fence id on our own window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, id as isize);
            }
            with_app(|app| {
                app.views.insert(
                    id,
                    ViewState {
                        hwnd,
                        scroll: 0,
                        hover: Hot::None,
                        tracking: false,
                        search: String::new(),
                    },
                );
                app.fence_dpi.insert(id, dpi);
                app.z_order.retain(|x| *x != id);
                app.z_order.push(id);
            });
            // SAFETY: z-order and visibility of our own newly created window.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                if hidden {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
        }
    }
    let ids: Vec<u64> = with_app(|app| app.cfg.fences.iter().map(|f| f.id).collect());
    for id in ids {
        queue.push_back(Effect::Redraw(id));
    }
    sync_free_windows(queue);
    // Drop selected keys whose items no longer exist in any fence or on the desktop.
    queue.extend(try_with_app(prune_selection).unwrap_or_default());
}

/// Create, destroy and repaint the windows of the free desktop icons.
fn sync_free_windows(queue: &mut VecDeque<Effect>) {
    // Destroy windows whose icon moved into a fence or disappeared from the desktop.
    let stale: Vec<(String, HWND)> = with_app(|app| {
        app.free
            .iter()
            .filter(|(k, _)| !app.cfg.desktop_icons.iter().any(|d| d == *k))
            .map(|(k, v)| (k.clone(), v.hwnd))
            .collect()
    });
    for (key, hwnd) in stale {
        // SAFETY: window belongs to this process.
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)).as_bool() {
                let _ = DestroyWindow(hwnd);
            }
        }
        with_app(|app| {
            app.free.remove(&key);
        });
    }
    // Create windows for free icons that do not have one yet.
    let parent = with_app(|app| app.layer.defview_window());
    let missing: Vec<(String, i32, i32, i32, i32, bool)> = with_app(|app| {
        let area = default_area(app);
        let m = area_metrics(&app.cfg, &area);
        let cells = free_cells(app);
        let hidden = app.peek || app.solo.is_some();
        let defview = app.layer.defview_window();
        app.cfg
            .desktop_icons
            .iter()
            .enumerate()
            .filter(|(_, k)| !app.free.contains_key(*k))
            .filter_map(|(i, k)| {
                let (x, y) = *cells.get(i)?;
                let (lx, ly) = win::screen_to_client(defview, x, y);
                Some((
                    k.clone(),
                    lx,
                    ly,
                    m.free_cell_w,
                    m.free_icon_height(),
                    hidden,
                ))
            })
            .collect()
    });
    for (key, x, y, w, h, hidden) in missing {
        // SAFETY: creates our layered free-icon window as a child of the desktop view.
        let created = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE,
                w!("RustFenceFreeIcon"),
                w!(""),
                WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE,
                x,
                y,
                w,
                h,
                Some(parent),
                None,
                Some(win::hinstance()),
                None,
            )
        };
        if let Ok(hwnd) = created {
            // SAFETY: z-order and visibility of our own newly created window.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                if hidden {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            with_app(|app| {
                app.free.insert(
                    key,
                    FreeView {
                        hwnd,
                        hover: false,
                        tracking: false,
                    },
                );
            });
        }
    }
    queue.push_back(Effect::RedrawFree);
}

fn do_poll(queue: &mut VecDeque<Effect>) {
    // Rebuild the desktop layer if Explorer restarted and took the icon view with it.
    let host_alive = with_app(|app| {
        // SAFETY: IsWindow only reads the window handle; it is safe for any value.
        !app.exiting
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(app.layer.defview_window()))
            }
            .as_bool()
    });
    if !host_alive {
        let exiting = with_app(|app| app.exiting);
        if exiting {
            return;
        }
        if let Some(layer) = desktop::setup() {
            let old: Vec<HWND> = with_app(|app| {
                app.drag = Drag::None;
                app.peek = false;
                app.solo = None;
                app.selected.clear();
                app.selection_anchor = None;
                app.icons_hidden = false;
                app.fence_dpi.clear();
                app.scan_dirty = true;
                app.last_scan_ms = 0;
                app.work_areas = win::monitor_work_areas();
                desktop::clear_hidden_marker(&app.config_dir);
                app.ghost = None;
                let mut handles: Vec<HWND> = app.views.drain().map(|(_, v)| v.hwnd).collect();
                paint::clear_backdrops();
                handles.extend(app.free.drain().map(|(_, v)| v.hwnd));
                // Snap guides are topmost; destroy them too so none stay stuck on screen.
                handles.extend(app.guides.iter().flatten().copied());
                app.guides = [None, None];
                app.z_order.clear();
                handles
            });
            // SAFETY: stale windows belong to this process; invalid handles are skipped.
            unsafe {
                for h in old {
                    if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h)).as_bool() {
                        let _ = DestroyWindow(h);
                    }
                }
            }
            let overlay = create_overlay(layer.defview_window());
            let (top, had_tray) = with_app(|app| {
                app.layer = layer;
                app.overlay = overlay;
                sync_icons_visibility(app);
                update_mouse_hook(app);
                (app.top, app.tray_added)
            });
            if had_tray {
                // The taskbar was recreated with Explorer; put our tray icon back.
                let ok = tray::add_default(top, WM_TRAY);
                with_app(|app| app.tray_added = ok);
            }
            queue.push_back(Effect::SyncWindows);
        }
        return;
    }

    // Catch display, work-area and DPI changes even if a broadcast message was missed.
    let areas = win::monitor_work_areas();
    let dpi_changed = try_with_app(|app| {
        app.cfg.fences.iter().any(|f| {
            app.fence_dpi.get(&f.id).is_some_and(|old| {
                *old != win::dpi_for_point(f.x + f.width / 2, f.y + f.height / 2)
            })
        })
    })
    .unwrap_or(false);
    if dpi_changed || with_app(|app| areas != app.work_areas) {
        queue.push_back(Effect::DisplayChanged);
    }

    // Shell notifications ask for an immediate rescan; the timer is only a safety net.
    let due = with_app(|app| {
        let now = now_ms();
        if app.scan_dirty
            || app.last_scan_ms == 0
            || now.saturating_sub(app.last_scan_ms) >= SCAN_FALLBACK_MS
        {
            app.scan_dirty = false;
            app.last_scan_ms = now;
            true
        } else {
            false
        }
    });
    if !due {
        return;
    }

    // Pick up new or removed desktop items.
    let fresh = with_app(|app| {
        if app.scan_dirs.is_empty() {
            items::scan_items()
        } else {
            items::scan_items_in(&app.scan_dirs)
        }
    });
    // Changed files (for example a retargeted shortcut) get their new icon on next paint.
    icons::sync_cache(&fresh);
    let changed = with_app(|app| {
        if app.exiting || fresh == app.items {
            return false;
        }
        app.items = fresh;
        // Only sync the existing layout: a user who removed every fence keeps free icons.
        app.cfg.sync_items(&app.items);
        true
    });
    if changed {
        let selection = try_with_app(prune_selection).unwrap_or_default();
        queue.extend(selection);
        queue.push_back(Effect::SaveConfig);
        queue.push_back(Effect::SyncWindows);
    }
}

// ---------------------------------------------------------------------------------------------
// Menus

unsafe fn add_menu_item(
    menu: HMENU,
    id: u32,
    text: &str,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
) {
    let wtext = win::wide(text);
    let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(wtext.as_ptr()));
}

unsafe fn add_submenu(menu: HMENU, sub: HMENU, text: &str) {
    let wtext = win::wide(text);
    let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wtext.as_ptr()));
}

unsafe fn add_separator(menu: HMENU) {
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn build_fence_menu(app: &App, fence_id: u64, item: Option<&str>) -> Option<HMENU> {
    // An item menu is also used for free desktop icons, where `fence_id` is 0.
    if let Some(key) = item {
        let name = app
            .items
            .iter()
            .find(|i| i.key == key)
            .map(|i| i.name.clone())
            .unwrap_or_else(|| "Open".to_string());
        return build_item_menu(app, &name);
    }
    let f = app.cfg.find(fence_id)?.clone();
    // SAFETY: menus are created and returned to the caller, which destroys them after tracking.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        add_menu_item(menu, CMD_RENAME, "Rename…", MF_STRING);
        if let Ok(sub) = CreatePopupMenu() {
            for (i, (key, label, _)) in model::COLORS.iter().enumerate() {
                let mut flags = MF_STRING;
                if *key == f.color {
                    flags |= MF_CHECKED;
                }
                add_menu_item(sub, CMD_COLOR_BASE + i as u32, label, flags);
            }
            add_separator(sub);
            let mut glass_flags = MF_STRING;
            if f.color == model::TEAL_GLASS {
                glass_flags |= MF_CHECKED;
            }
            add_menu_item(sub, CMD_COLOR_TEAL, "Teal glass", glass_flags);
            add_submenu(menu, sub, "Color");
        }
        add_menu_item(
            menu,
            CMD_ROLL,
            if f.collapsed { "Unroll" } else { "Roll up" },
            MF_STRING,
        );
        add_menu_item(
            menu,
            CMD_SOLO,
            if app.solo == Some(fence_id) {
                "Show all fences"
            } else {
                "Show only this fence"
            },
            MF_STRING,
        );
        if let Ok(sub) = CreatePopupMenu() {
            let kinds = [
                (model::SortKind::Name, "Name (A–Z)"),
                (model::SortKind::Date, "Date modified"),
                (model::SortKind::Type, "Type"),
                (model::SortKind::Size, "Size"),
            ];
            for (i, &(_, label)) in kinds.iter().enumerate() {
                add_menu_item(sub, CMD_SORT_BASE + i as u32, label, MF_STRING);
            }
            add_separator(sub);
            add_menu_item(sub, CMD_SORT_REV, "Reverse order", MF_STRING);
            add_submenu(menu, sub, "Sort icons");
        }
        add_menu_item(
            menu,
            CMD_LOCK,
            if f.locked {
                "Unlock fence"
            } else {
                "Lock fence"
            },
            MF_STRING,
        );
        add_separator(menu);
        add_menu_item(menu, CMD_LOCK_ALL, "Lock all fences", MF_STRING);
        add_menu_item(menu, CMD_UNLOCK_ALL, "Unlock all fences", MF_STRING);
        add_separator(menu);
        add_menu_item(menu, CMD_REMOVE_FENCE, "Remove fence", MF_STRING);
        add_separator(menu);
        add_menu_item(menu, CMD_NEW_FENCE, "New fence", MF_STRING);
        add_menu_item(
            menu,
            CMD_AUTO_ORGANIZE,
            "Auto-organize all icons",
            MF_STRING,
        );
        add_separator(menu);
        add_menu_item(menu, CMD_SETTINGS, "Settings…", MF_STRING);
        add_menu_item(menu, CMD_EXIT, "Exit RustFence", MF_STRING);
        Some(menu)
    }
}

fn build_item_menu(app: &App, name: &str) -> Option<HMENU> {
    // SAFETY: menu handle is destroyed by the caller after tracking.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        add_menu_item(
            menu,
            CMD_OPEN_ITEM,
            &format!("Open \"{}\"", truncate(name, 28)),
            MF_STRING,
        );
        add_menu_item(menu, CMD_REVEAL_ITEM, "Show in Explorer", MF_STRING);
        add_separator(menu);
        if let Ok(sub) = CreatePopupMenu() {
            if app.menu_ctx.move_targets.is_empty() {
                add_menu_item(
                    sub,
                    0,
                    "(no other fences)",
                    MF_STRING | MF_GRAYED | MF_DISABLED,
                );
            } else {
                for (i, (_, title)) in app.menu_ctx.move_targets.iter().enumerate() {
                    add_menu_item(
                        sub,
                        CMD_ITEM_MOVE_BASE + i as u32,
                        &format!("Move to {}", truncate(title, 32)),
                        MF_STRING,
                    );
                }
            }
            add_submenu(menu, sub, "Move to");
        }
        Some(menu)
    }
}

fn build_desktop_menu(app: &App) -> Option<HMENU> {
    // SAFETY: menu handle is destroyed by the caller after tracking.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        add_menu_item(menu, CMD_NEW_FENCE, "New fence", MF_STRING);
        add_menu_item(menu, CMD_AUTO_ORGANIZE, "Auto-organize icons", MF_STRING);
        add_separator(menu);
        add_menu_item(
            menu,
            CMD_PEEK,
            &if app.peek {
                format!("Show fences ({})", app.cfg.hotkey)
            } else {
                format!("Quick-hide fences ({})", app.cfg.hotkey)
            },
            MF_STRING,
        );
        if app.solo.is_some() {
            add_menu_item(menu, CMD_SOLO, "Show all fences", MF_STRING);
        }
        let mut flags = MF_STRING;
        if app.cfg.hide_desktop_icons {
            flags |= MF_CHECKED;
        }
        add_menu_item(
            menu,
            CMD_TOGGLE_HIDE_ICONS,
            "Hide desktop icons while running",
            flags,
        );
        add_separator(menu);
        add_menu_item(menu, CMD_LOCK_ALL, "Lock all fences", MF_STRING);
        add_menu_item(menu, CMD_UNLOCK_ALL, "Unlock all fences", MF_STRING);
        add_separator(menu);
        add_menu_item(menu, CMD_SETTINGS, "Settings…", MF_STRING);
        add_menu_item(menu, CMD_OPEN_CONFIG, "Open config folder", MF_STRING);
        add_menu_item(menu, CMD_EXIT, "Exit RustFence", MF_STRING);
        Some(menu)
    }
}

fn build_tray_menu(app: &App) -> Option<HMENU> {
    // SAFETY: menu handle is destroyed by the caller after tracking.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        add_menu_item(
            menu,
            CMD_SETTINGS,
            "Settings…\tclick the tray icon",
            MF_STRING,
        );
        add_separator(menu);
        add_menu_item(
            menu,
            CMD_PEEK,
            &if app.peek {
                format!("Show fences ({})", app.cfg.hotkey)
            } else {
                format!("Quick-hide fences ({})", app.cfg.hotkey)
            },
            MF_STRING,
        );
        if app.solo.is_some() {
            add_menu_item(menu, CMD_SOLO, "Show all fences", MF_STRING);
        }
        add_menu_item(menu, CMD_AUTO_ORGANIZE, "Auto-organize icons", MF_STRING);
        add_menu_item(menu, CMD_NEW_FENCE, "New fence", MF_STRING);
        add_menu_item(menu, CMD_LOCK_ALL, "Lock all fences", MF_STRING);
        add_menu_item(menu, CMD_UNLOCK_ALL, "Unlock all fences", MF_STRING);
        add_separator(menu);
        add_menu_item(menu, CMD_OPEN_CONFIG, "Open config folder", MF_STRING);
        add_menu_item(menu, CMD_EXIT, "Exit RustFence", MF_STRING);
        Some(menu)
    }
}

fn show_menu(owner: HWND, menu: HMENU, x: i32, y: i32) -> u32 {
    // SAFETY: `menu` is a live popup menu owned by us; it is destroyed after tracking.
    unsafe {
        let _ = SetForegroundWindow(owner);
        let cmd = TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0 | TPM_NONOTIFY.0,
            x,
            y,
            owner,
            None,
        );
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    }
}

// ---------------------------------------------------------------------------------------------
// Commands

fn move_item_to_fence_end(app: &mut App, key: &str, target: u64) -> bool {
    let Some(from_pos) = app
        .cfg
        .fences
        .iter()
        .position(|f| f.items.iter().any(|k| k == key))
    else {
        return false;
    };
    let Some(to_pos) = app.cfg.fences.iter().position(|f| f.id == target) else {
        return false;
    };
    if from_pos == to_pos {
        return false;
    }
    app.cfg.fences[from_pos].items.retain(|k| k != key);
    app.cfg.fences[to_pos].items.push(key.to_string());
    true
}

fn apply_cmd(app: &mut App, cmd: u32) -> Vec<Effect> {
    let mut effects = Vec::new();
    let ctx = app.menu_ctx.clone();
    match cmd {
        CMD_NEW_FENCE => {
            let (mx, my) = app.menu_pos;
            let m = Metrics::with_look(win::dpi_for_point(mx, my) as f32 / 96.0, &app.cfg.look);
            let area = app
                .area_override
                .unwrap_or_else(|| win::work_area_for_point(mx, my));
            app.cfg.new_fence_at(
                mx - (40.0 * m.scale) as i32,
                my - (18.0 * m.scale) as i32,
                &m,
                &area,
            );
            effects.push(Effect::SaveConfig);
            effects.push(Effect::SyncWindows);
        }
        CMD_AUTO_ORGANIZE => {
            let area = default_area(app);
            let m = area_metrics(&app.cfg, &area);
            // An explicit auto-organize brings back category fences the user removed.
            app.cfg.disabled_categories.clear();
            app.cfg.auto_organize(&app.items, &area, &m);
            effects.extend(prune_selection(app));
            effects.push(Effect::SaveConfig);
            effects.push(Effect::SyncWindows);
        }
        CMD_TOGGLE_HIDE_ICONS => {
            app.cfg.hide_desktop_icons = !app.cfg.hide_desktop_icons;
            sync_icons_visibility(app);
            effects.push(Effect::SaveConfig);
        }
        CMD_PEEK => {
            let want = !app.peek;
            effects.extend(apply_peek(app, want));
        }
        CMD_SOLO => {
            let target = match ctx.fence {
                Some(fid) if app.solo != Some(fid) => Some(fid),
                _ => None,
            };
            effects.extend(apply_solo(app, target));
        }
        CMD_SETTINGS => effects.push(Effect::OpenSettings),
        CMD_OPEN_CONFIG => {
            effects.push(Effect::OpenPath(
                app.config_dir.to_string_lossy().into_owned(),
            ));
        }
        CMD_EXIT => effects.push(Effect::Exit),
        CMD_RENAME => {
            if let Some(fid) = ctx.fence {
                effects.push(Effect::Rename(fid));
            }
        }
        CMD_ROLL => {
            if let Some(fid) = ctx.fence
                && let Some(idx) = app.cfg.fences.iter().position(|f| f.id == fid)
            {
                toggle_collapse(app, idx);
                effects.push(Effect::SaveConfig);
                effects.push(Effect::Redraw(fid));
            }
        }
        c if (CMD_SORT_BASE..CMD_SORT_BASE + 4).contains(&c) => {
            if let Some(fid) = ctx.fence {
                let kind = match c - CMD_SORT_BASE {
                    0 => model::SortKind::Name,
                    1 => model::SortKind::Date,
                    2 => model::SortKind::Type,
                    _ => model::SortKind::Size,
                };
                if app.cfg.sort_fence_by(fid, &app.items, kind, false) {
                    effects.push(Effect::SaveConfig);
                }
                app.reset_view(fid);
                effects.extend(prune_selection(app));
                effects.push(Effect::Redraw(fid));
            }
        }
        CMD_SORT_REV => {
            if let Some(fid) = ctx.fence {
                if let Some(f) = app.cfg.find_mut(fid) {
                    f.items.reverse();
                }
                app.reset_view(fid);
                effects.extend(prune_selection(app));
                effects.push(Effect::SaveConfig);
                effects.push(Effect::Redraw(fid));
            }
        }
        CMD_LOCK => {
            if let Some(fid) = ctx.fence {
                if let Some(f) = app.cfg.find_mut(fid) {
                    f.locked = !f.locked;
                }
                if let Some(v) = app.views.get_mut(&fid) {
                    v.hover = Hot::None;
                }
                effects.push(Effect::SaveConfig);
                effects.push(Effect::Redraw(fid));
            }
        }
        CMD_LOCK_ALL | CMD_UNLOCK_ALL => {
            if app.cfg.set_all_locked(cmd == CMD_LOCK_ALL) {
                for v in app.views.values_mut() {
                    v.hover = Hot::None;
                }
                effects.push(Effect::SaveConfig);
                effects.push(Effect::RedrawAll);
            }
        }
        CMD_REMOVE_FENCE => {
            if let Some(fid) = ctx.fence {
                let area = default_area(app);
                let m = area_metrics(&app.cfg, &area);
                if app.cfg.remove_fence(fid, &app.items, &area, &m) {
                    effects.extend(prune_selection(app));
                    effects.push(Effect::SaveConfig);
                    effects.push(Effect::SyncWindows);
                }
            }
        }
        CMD_OPEN_ITEM => {
            if let Some(key) = ctx.item {
                effects.push(Effect::OpenPath(key));
            }
        }
        CMD_REVEAL_ITEM => {
            if let Some(key) = ctx.item {
                effects.push(Effect::RevealPath(key));
            }
        }
        c if (CMD_COLOR_BASE..CMD_COLOR_BASE + model::COLORS.len() as u32).contains(&c) => {
            if let Some(fid) = ctx.fence {
                let color = model::COLORS[(c - CMD_COLOR_BASE) as usize].0;
                if let Some(f) = app.cfg.find_mut(fid) {
                    f.color = color.to_string();
                }
                effects.push(Effect::SaveConfig);
                effects.push(Effect::Redraw(fid));
            }
        }
        c if c == CMD_COLOR_TEAL => {
            if let Some(fid) = ctx.fence {
                if let Some(f) = app.cfg.find_mut(fid) {
                    f.color = model::TEAL_GLASS.to_string();
                }
                effects.push(Effect::SaveConfig);
                effects.push(Effect::Redraw(fid));
            }
        }
        c if c >= CMD_ITEM_MOVE_BASE => {
            let idx = (c - CMD_ITEM_MOVE_BASE) as usize;
            let keys: Vec<String> = if !ctx.items.is_empty() {
                ctx.items.clone()
            } else {
                ctx.item.clone().into_iter().collect()
            };
            if let Some((target, _)) = ctx.move_targets.get(idx) {
                let target = *target;
                let mut moved_any = false;
                for key in keys {
                    let moved = move_item_to_fence_end(app, &key, target)
                        || app.cfg.move_item_from_desktop(&key, target, usize::MAX);
                    moved_any |= moved;
                }
                if moved_any {
                    app.selection_anchor = ctx.items.first().map(|k| (target, k.clone()));
                    effects.push(Effect::SaveConfig);
                    effects.push(Effect::SyncWindows);
                }
            }
        }
        _ => {}
    }
    effects
}

// ---------------------------------------------------------------------------------------------
// Local IPC for rustfence-cli and the MCP bridge (WM_COPYDATA with a JSON reply file)

/// Parse one IPC request, run it on the app state and write the JSON reply. Effects run after
/// the state borrow is released, before this returns, so the caller sees a settled state.
fn handle_ipc(text: &str) -> bool {
    let Ok(req) = serde_json::from_str::<ipc::IpcRequest>(text) else {
        return false;
    };
    let outcome = try_with_app(|app| commands::execute(app, &req.cmd, &req.args));
    let (reply, effects) = outcome.unwrap_or_else(|| {
        (
            commands::ipc_err("busy", "RustFence is busy; try again"),
            Vec::new(),
        )
    });
    let body = serde_json::to_string(&reply).unwrap_or_else(|_| "{\"ok\":false}".to_string());
    let _ = std::fs::write(&req.reply, body);
    run_effects(effects);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_keeps_short_text_and_cuts_long_text() {
        assert_eq!(truncate("Apps", 8), "Apps");
        assert_eq!(truncate("Very long fence name", 8), "Very lo…");
        assert_eq!(truncate("abcdefgh", 8), "abcdefgh");
    }
}
