//! RustFence: a desktop icon organizer for Windows, written in Rust.

#![windows_subsystem = "windows"]

mod app;
mod commands;
mod desktop;
mod file_dialog;
mod gpu;
mod hotkey;
mod icons;
mod ipc;
mod items;
mod layout;
mod model;
mod notify;
mod paint;
mod rename;
mod rules;
mod rules_ui;
mod settings_ui;
mod tray;
mod update;
mod win;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, FindWindowW, GetMessageW, IsChild, IsDialogMessageW,
    LoadIconW, MB_ICONERROR, MB_OK, MSG, MessageBoxW, PostMessageW, SetTimer, TranslateMessage,
    WM_CLOSE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::layout::{Hot, Metrics, Rect};
use crate::model::DesktopItem;
use crate::paint::FencePaint;

#[derive(Default)]
struct Args {
    config: Option<PathBuf>,
    area: Option<Rect>,
    no_hide_icons: bool,
    quit: bool,
    restore_icons: bool,
    info: bool,
    preview: Option<PathBuf>,
    scan_dirs: Vec<PathBuf>,
    probe_icon: Option<(PathBuf, i32)>,
    settings: bool,
    help: bool,
    version: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(iter: I) -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = iter.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => {
                let value = it.next().ok_or("--config needs a path")?;
                args.config = Some(PathBuf::from(value));
            }
            "--area" => {
                let value = it.next().ok_or("--area needs x,y,w,h")?;
                let nums: Vec<i32> = value
                    .split(',')
                    .map(|p| {
                        p.trim()
                            .parse::<i32>()
                            .map_err(|_| format!("bad --area value: {value}"))
                    })
                    .collect::<Result<_, _>>()?;
                if nums.len() != 4 {
                    return Err("--area needs x,y,w,h".to_string());
                }
                args.area = Some(Rect::new(
                    nums[0],
                    nums[1],
                    nums[2].max(320),
                    nums[3].max(240),
                ));
            }
            "--no-hide-icons" => args.no_hide_icons = true,
            "--settings" => args.settings = true,
            "--quit" => args.quit = true,
            "--restore-icons" => args.restore_icons = true,
            "--info" => args.info = true,
            "--preview" => {
                let value = it.next().ok_or("--preview needs a directory")?;
                args.preview = Some(PathBuf::from(value));
            }
            "--scan-dir" => {
                let value = it.next().ok_or("--scan-dir needs a directory")?;
                args.scan_dirs.push(PathBuf::from(value));
            }
            "--probe-icon" => {
                let path = it.next().ok_or("--probe-icon needs a path")?;
                let size = match it.next() {
                    Some(v) => v
                        .parse::<i32>()
                        .map_err(|_| format!("bad --probe-icon size: {v}"))?,
                    None => 128,
                };
                args.probe_icon = Some((PathBuf::from(path), size.clamp(16, 512)));
            }
            "--help" | "-h" => args.help = true,
            "--version" | "-V" => args.version = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(args)
}

fn print_help() {
    println!(
        "RustFence {} — desktop icon organizer\n\n\
         Usage: rustfence [options]\n\n\
         Options:\n  \
           --config <path>     Use this JSON config file (default: %APPDATA%\\RustFence\\config.json)\n  \
           --area x,y,w,h      Lay out new fences inside this rectangle (default: primary monitor work area)\n  \
           --no-hide-icons     Leave Explorer's desktop icons visible while RustFence runs\n  \
           --settings          Open the settings window (also on a running RustFence)\n  \
           --quit              Ask the running RustFence to exit\n  \
           --restore-icons     Show Explorer's desktop icons again and exit\n  \
           --info              Print desktop layer details and exit\n  \
           --preview <dir>     Render each fence to a BMP file in <dir> and exit (diagnostics)\n  \
           --scan-dir <dir>    Read items from <dir> instead of the desktop (diagnostics; repeatable)\n  \
           --probe-icon <path> [<px>]  Write the shell icon for <path> to <preview dir>\\icon-probe.bmp\n  \
           --version           Print the version and exit\n  \
           --help              Print this help and exit\n\n\
         While running: a click on the tray icon opens the settings; right-click shows the menu.\n\
         The show/hide hotkey (default Ctrl+Alt+Space) shows or hides the fences; change it in\n\
         Settings. Double-click the empty desktop does the same.\n\n\
         AI and automation: rustfence-cli --help (status, fence and item commands, MCP server).\n  \
         Register an MCP client with: rustfence-cli mcp",
        env!("CARGO_PKG_VERSION")
    );
}

/// Last-resort handler for access violations and similar faults: show the desktop icons again.
unsafe extern "system" fn crash_filter(_info: *const EXCEPTION_POINTERS) -> i32 {
    desktop::restore_hidden_icons_now();
    0 // EXCEPTION_CONTINUE_SEARCH
}

fn resolve_config_path(args: &Args) -> PathBuf {
    args.config
        .clone()
        .unwrap_or_else(|| items::default_config_dir().join("config.json"))
}

/// Console output from this GUI-subsystem exe only appears when stdout is redirected, for
/// example in a pipe. Diagnostics flags attach to the parent console (cmd or PowerShell) so
/// `rustfence --version` and friends print there too.
fn attach_parent_console() {
    // SAFETY: attaches to the parent process console when there is one; harmless otherwise.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn print_info(args: &Args) {
    println!("RustFence {} — diagnostics", env!("CARGO_PKG_VERSION"));
    let layer = desktop::inspect();
    match &layer {
        Some(l) => println!(
            "desktop layer: progman=0x{:X} defview=0x{:X} list=0x{:X}",
            l.progman, l.defview, l.list
        ),
        None => println!("desktop layer: not found"),
    }
    let vs = win::virtual_screen_rect();
    let primary = win::primary_work_area();
    println!("virtual screen: {:?}", vs);
    println!("primary work area: {:?}", primary);
    let area = args.area.unwrap_or(primary);
    println!(
        "layout area: {:?} (dpi {})",
        area,
        win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2)
    );
    let scan_dirs = scan_dirs(args);
    for dir in &scan_dirs {
        println!("scan dir: {}", dir.display());
    }
    let desktop_items = items::scan_items_in(&scan_dirs);
    println!("desktop items: {}", desktop_items.len());
    let config_path = resolve_config_path(args);
    // Diagnostics are read-only: an unreadable config file is not renamed or changed.
    let cfg = model::load_config_readonly(&config_path);
    println!(
        "config: {} ({} fences)",
        config_path.display(),
        cfg.fences.len()
    );
    println!(
        "options: use_gpu={} cpu_affinity={:?}",
        cfg.use_gpu, cfg.cpu_affinity
    );
    println!(
        "gpu (Direct3D 11): {}",
        if gpu::probe() {
            "available"
        } else {
            "unavailable"
        }
    );
    // SAFETY: loads our own embedded icon resource; a missing icon only yields an error.
    let icon = unsafe { LoadIconW(Some(win::hinstance()), win::int_resource(1)) };
    println!("app icon loaded: {}", icon.is_ok());
    println!(
        "free desktop icons: {} ({} with stored positions)",
        cfg.desktop_icons.len(),
        cfg.free_positions.len()
    );
    for f in &cfg.fences {
        println!(
            "  fence {} '{}' at {},{} {}x{} collapsed={} locked={} auto={:?} items={}",
            f.id,
            f.title,
            f.x,
            f.y,
            f.width,
            f.height,
            f.collapsed,
            f.locked,
            f.auto_category,
            f.items.len()
        );
    }
}

/// Folders whose items make up the desktop: the real desktop folders, or the `--scan-dir`
/// folders when the user gave any (diagnostics on a sample folder).
fn scan_dirs(args: &Args) -> Vec<PathBuf> {
    if args.scan_dirs.is_empty() {
        items::desktop_dirs()
    } else {
        args.scan_dirs.clone()
    }
}

fn ping_existing() -> bool {
    // SAFETY: plain window lookup and post to the found window.
    unsafe {
        if let Ok(h) = FindWindowW(w!("RustFenceHost"), w!("RustFence Host"))
            && !h.0.is_null()
        {
            let _ = PostMessageW(Some(h), app::WM_PING, WPARAM(0), LPARAM(0));
            return true;
        }
    }
    false
}

/// Ask a running RustFence to open its settings window.
fn post_settings() -> bool {
    // SAFETY: plain window lookup and post to the found window.
    unsafe {
        if let Ok(h) = FindWindowW(w!("RustFenceHost"), w!("RustFence Host"))
            && !h.0.is_null()
        {
            let _ = PostMessageW(Some(h), app::WM_SETTINGS, WPARAM(0), LPARAM(0));
            return true;
        }
    }
    false
}

fn send_quit() -> i32 {
    // SAFETY: plain window lookup and post.
    unsafe {
        match FindWindowW(w!("RustFenceHost"), w!("RustFence Host")) {
            Ok(h) if !h.0.is_null() => {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                0
            }
            _ => {
                println!("RustFence is not running.");
                1
            }
        }
    }
}

/// Wait for the main process to end, then show Explorer's icon list again. Runs as a small
/// separate process so it still works when RustFence is killed hard.
fn run_guard(pid: u32) {
    // SAFETY: opens a handle to wait on; harmless when the process is already gone.
    unsafe {
        if pid != 0
            && let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid)
        {
            let _ = WaitForSingleObject(p, INFINITE);
            let _ = CloseHandle(p);
        }
    }
    for _ in 0..20 {
        // A new RustFence instance keeps the icons hidden: do nothing then.
        // SAFETY: plain window lookup.
        let running = unsafe { FindWindowW(w!("RustFenceHost"), w!("RustFence Host")) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        if running || desktop::restore_icons() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// Start the guard process that shows Explorer's icons again if this process is killed.
fn spawn_guard() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .arg("--guard")
            .arg(std::process::id().to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

fn error_box(message: &str) {
    let text = win::wide(message);
    let title = win::wide("RustFence");
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().map(String::as_str) == Some("--guard") {
        let pid = raw.get(1).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
        run_guard(pid);
        std::process::exit(0);
    }
    std::process::exit(real_main());
}

fn real_main() -> i32 {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            error_box(&format!("{e}\n\nRun rustfence --help for usage."));
            return 2;
        }
    };
    if args.help
        || args.version
        || args.restore_icons
        || args.quit
        || args.info
        || args.settings
        || args.probe_icon.is_some()
        || args.preview.is_some()
    {
        attach_parent_console();
    }
    if args.help {
        print_help();
        return 0;
    }
    if args.version {
        println!("rustfence {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    if args.restore_icons {
        let ok = desktop::restore_icons();
        let dir = args
            .config
            .as_ref()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(items::default_config_dir);
        desktop::clear_hidden_marker(&dir);
        println!("desktop icons shown: {ok}");
        return 0;
    }
    if args.quit {
        return send_quit();
    }
    if args.info {
        print_info(&args);
        return 0;
    }
    if let Some((path, size)) = &args.probe_icon {
        let out_dir = args.preview.clone().unwrap_or_else(std::env::temp_dir);
        let _ = std::fs::create_dir_all(&out_dir);
        let out = out_dir.join("icon-probe.bmp");
        match icons::probe_pixels(&path.to_string_lossy(), *size) {
            Some((w, h, pixels)) => match write_bmp(&out, w, h, &pixels) {
                Ok(()) => println!(
                    "icon {} at {} px -> {}",
                    path.display(),
                    size,
                    out.display()
                ),
                Err(e) => println!("icon probe write failed: {e}"),
            },
            None => println!("icon probe: the shell has no icon for {}", path.display()),
        }
        return 0;
    }
    if let Some(dir) = args.preview.clone() {
        return run_preview_only(&args, &dir);
    }

    // One instance per session. The mutex handle stays alive until the process exits.
    // SAFETY: plain named-mutex creation.
    let _instance_guard =
        unsafe { CreateMutexW(None, true, w!("Local\\RustFence.SingleInstance")) };
    // SAFETY: `GetLastError` reads the status of the `CreateMutexW` call right above.
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_running {
        // Another instance owns the mutex. Give it a moment to create its host window, then
        // ask it to show its fences (`--settings`: open the settings window) and exit: a
        // second full instance must never start.
        for _ in 0..20 {
            let sent = if args.settings {
                post_settings()
            } else {
                ping_existing()
            };
            if sent {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        return 0;
    }
    spawn_guard();

    // SAFETY: process-wide setup calls made before any window exists.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let mut gdip_token = 0usize;
    // SAFETY: GDI+ is started once for the process with a zeroed output struct.
    let gdip_status = unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        GdiplusStartup(&mut gdip_token, &input, std::ptr::null_mut())
    };
    if gdip_status.0 != 0 {
        error_box("Could not initialize GDI+.");
        return 1;
    }

    // If RustFence dies from a panic or an unhandled exception, put Explorer's icons back.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        desktop::restore_hidden_icons_now();
        previous_hook(info);
    }));
    // SAFETY: installs a process-wide filter that only calls ShowWindow on a stored handle.
    unsafe {
        SetUnhandledExceptionFilter(Some(crash_filter));
    }

    app::register_classes();
    rename::register_class();

    let config_path = resolve_config_path(&args);
    let first_run = !config_path.exists();
    let config_dir = config_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));

    // Repair a desktop left without icons by a previous hard kill (crash, End task, power loss).
    if desktop::hidden_marker_exists(&config_dir) {
        desktop::restore_icons();
        desktop::clear_hidden_marker(&config_dir);
    }

    let mut cfg = model::load_config(&config_path);
    // Limit the whole process to the chosen CPU before any worker threads start; the
    // default (`None`) uses every logical processor.
    let cpu_ok = win::set_cpu_affinity(cfg.cpu_affinity);
    let desktop_items = items::scan_items_in(&scan_dirs(&args));
    let area = args.area.unwrap_or_else(win::primary_work_area);
    let m = Metrics::with_look(
        win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2) as f32 / 96.0,
        &cfg.look,
    );
    let mut changed = cfg.ensure_initialized(&desktop_items, &area, &m);
    changed |= cfg.sync_items(&desktop_items);
    // Bring back fences that were left on a monitor which is no longer connected.
    changed |= app::rescue_fences(&mut cfg, &win::monitor_work_areas());
    // A GPU option saved on another PC stays off when Direct3D 11 is not available.
    if cfg.use_gpu && !gpu::probe() {
        cfg.use_gpu = false;
        changed = true;
    }
    // An entry for a CPU that does not exist falls back to all CPUs.
    if !cpu_ok && cfg.cpu_affinity.is_some() {
        cfg.cpu_affinity = None;
        let _ = win::set_cpu_affinity(None);
        changed = true;
    }
    if changed {
        let _ = model::save_config(&config_path, &cfg);
    }
    if cfg.fences.is_empty() {
        let _ = cfg.new_fence_at(area.x + m.margin, area.y + m.margin, &m, &area);
        let _ = model::save_config(&config_path, &cfg);
    }

    let hinst = win::hinstance();
    // SAFETY: hidden top-level owner window for the tray icon and popup menus.
    let top = match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("RustFenceHost"),
            w!("RustFence Host"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )
    } {
        Ok(h) if !h.0.is_null() => h,
        _ => {
            error_box("Could not create the RustFence host window.");
            return 1;
        }
    };

    let Some(layer) = desktop::setup() else {
        error_box("Could not find the Windows desktop window.");
        return 1;
    };
    let overlay = app::create_overlay(layer.defview_window());

    crate::icons::set_cache_dir(config_dir.join("icon-cache"));
    crate::icons::set_notify(top.0 as isize, app::WM_ICONS_READY);
    let state = app::App::new(
        cfg,
        desktop_items,
        top,
        layer,
        overlay,
        config_path,
        config_dir,
        args.no_hide_icons,
        args.area,
        scan_dirs(&args),
    );
    app::start(state);

    let tray_ok = tray::add_default(top, app::WM_TRAY);
    if tray_ok {
        // SAFETY: periodic desktop poll on the host window.
        unsafe {
            SetTimer(Some(top), app::TIMER_POLL, app::POLL_MS, None);
        }
    }
    app::set_tray_added(tray_ok);
    app::register_hotkey(top);
    if args.settings || first_run {
        // SAFETY: posts a message to our own window; the loop below handles it.
        unsafe {
            let _ = PostMessageW(Some(top), app::WM_SETTINGS, WPARAM(0), LPARAM(0));
        }
    }

    let mut msg = MSG::default();
    // SAFETY: standard Win32 message loop for this thread's windows.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            // Settings and the rules dialog behave as dialogs: Tab, arrows, Enter and Esc.
            // Each open dialog gets a chance, because the rules dialog is owned by settings.
            let settings = app::try_with_app(|a| a.settings)
                .and_then(|s| s)
                .filter(|h| !h.0.is_null());
            let mut handled = false;
            for dialog in [rules_ui::window(), settings].into_iter().flatten() {
                if (msg.hwnd == dialog || IsChild(dialog, msg.hwnd).as_bool())
                    && IsDialogMessageW(dialog, &msg).as_bool()
                {
                    handled = true;
                    break;
                }
            }
            if handled {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    app::shutdown();
    // SAFETY: GDI+ is shut down once, after every window is gone.
    unsafe {
        GdiplusShutdown(gdip_token);
    }
    0
}

/// Render every fence to BMP files in `dir` and exit. Runs before the single-instance check
/// and reads the config without changing it, so diagnostics work while RustFence is running.
fn run_preview_only(args: &Args, dir: &Path) -> i32 {
    // SAFETY: process-wide setup calls made before any window exists.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let mut gdip_token = 0usize;
    // SAFETY: GDI+ is started once for the process with a zeroed output struct.
    let gdip_status = unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        GdiplusStartup(&mut gdip_token, &input, std::ptr::null_mut())
    };
    if gdip_status.0 != 0 {
        println!("could not initialize GDI+");
        return 1;
    }
    let cfg_path = resolve_config_path(args);
    let mut cfg = model::load_config_readonly(&cfg_path);
    let desktop_items = items::scan_items_in(&scan_dirs(args));
    let area = args.area.unwrap_or_else(win::primary_work_area);
    let m = Metrics::with_look(
        win::dpi_for_point(area.x + area.w / 2, area.y + area.h / 2) as f32 / 96.0,
        &cfg.look,
    );
    let _ = cfg.ensure_initialized(&desktop_items, &area, &m);
    let _ = cfg.sync_items(&desktop_items);
    run_preview(dir, &cfg, &desktop_items, &m);
    // SAFETY: GDI+ is shut down once, after every window is gone.
    unsafe {
        GdiplusShutdown(gdip_token);
    }
    0
}

/// Render every fence and free desktop icon to a BMP file (diagnostic for checking the
/// painting code off-screen).
fn run_preview(dir: &Path, cfg: &model::Config, items: &[DesktopItem], area_m: &Metrics) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        println!("cannot create {}: {e}", dir.display());
        return;
    }
    let map: HashMap<&str, &DesktopItem> = items.iter().map(|i| (i.key.as_str(), i)).collect();
    if cfg.use_gpu {
        gpu::reset_used();
    }
    for f in &cfg.fences {
        let dpi = win::dpi_for_point(f.x + f.width / 2, f.y + 16);
        let m = Metrics::with_look(dpi as f32 / 96.0, &cfg.look);
        let fitems: Vec<DesktopItem> = f
            .items
            .iter()
            .filter_map(|k| map.get(k.as_str()).map(|i| (*i).clone()))
            .collect();
        let p = FencePaint {
            fence: f.clone(),
            items: fitems,
            hover: Hot::None,
            selected: Default::default(),
            search: String::new(),
            drag_source: None,
            drop_slot: None,
            scroll: 0,
            m,
            accent: model::color_rgb(&f.color),
            alpha: cfg.fence_opacity(f),
            sheen: cfg.look.sheen,
            use_gpu: cfg.use_gpu,
            anim_height: None,
            fade: 255,
        };
        let Some((w, h, pixels)) = paint::render_fence_preview(&p, 0x2B2F52) else {
            println!("fence {}: render failed", f.id);
            continue;
        };
        let slug: String = f
            .title
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let path = dir.join(format!("fence-{}-{}.bmp", f.id, slug));
        match write_bmp(&path, w, h, &pixels) {
            Ok(()) => println!(
                "fence {} '{}': {}x{} -> {}",
                f.id,
                f.title,
                w,
                h,
                path.display()
            ),
            Err(e) => println!("fence {}: write failed: {e}", f.id),
        }
    }
    if cfg.use_gpu {
        println!(
            "gpu backdrop: {}",
            if gpu::was_used() {
                "used"
            } else {
                "unavailable (CPU fallback)"
            }
        );
    }
    for (i, key) in cfg.desktop_icons.iter().enumerate() {
        let Some(item) = map.get(key.as_str()) else {
            continue;
        };
        let p = paint::FreeIconPaint {
            name: item.name.clone(),
            m: *area_m,
            hover: false,
            selected: false,
            fade: 255,
        };
        let Some((w, h, pixels)) = paint::render_free_icon_preview(&p, key, 0x2B2F52) else {
            println!("free icon {i}: render failed");
            continue;
        };
        let slug: String = item
            .name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let path = dir.join(format!("free-{i:02}-{slug}.bmp"));
        match write_bmp(&path, w, h, &pixels) {
            Ok(()) => println!(
                "free icon {i} '{}': {}x{} -> {}",
                item.name,
                w,
                h,
                path.display()
            ),
            Err(e) => println!("free icon {i}: write failed: {e}"),
        }
    }
}

fn write_bmp(path: &Path, w: i32, h: i32, bgra: &[u8]) -> std::io::Result<()> {
    let size = 54 + bgra.len();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(-h).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(bgra.len() as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(bgra);
    std::fs::write(path, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_arguments() {
        let a = parse_args(
            [
                "--config",
                "C:/tmp/x.json",
                "--area",
                "-1920,163,1920,1080",
                "--no-hide-icons",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(a.config.unwrap(), PathBuf::from("C:/tmp/x.json"));
        assert_eq!(a.area, Some(Rect::new(-1920, 163, 1920, 1080)));
        assert!(a.no_hide_icons);
        assert!(!a.quit);
        assert!(parse_args(["--bogus".to_string()]).is_err());
        assert!(parse_args(["--area".to_string(), "1,2,3".to_string()]).is_err());
        assert!(parse_args(["--config".to_string()]).is_err());
        let empty: Vec<String> = Vec::new();
        assert!(parse_args(empty).is_ok());
        let c = parse_args(
            ["--scan-dir", "C:/a", "--scan-dir", "C:/b"]
                .iter()
                .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(
            c.scan_dirs,
            vec![PathBuf::from("C:/a"), PathBuf::from("C:/b")]
        );
        assert!(parse_args(["--scan-dir".to_string()]).is_err());
    }

    #[test]
    fn version_uses_calendar_versioning() {
        let version = env!("CARGO_PKG_VERSION");
        let parts: Vec<&str> = version.split('.').collect();
        assert_eq!(
            parts.len(),
            3,
            "version must be YYYY.MONTH.PATCH: {version}"
        );
        let year: u32 = parts[0].parse().unwrap();
        let month: u32 = parts[1].parse().unwrap();
        assert!(year >= 2026, "year too old: {version}");
        assert!((1..=12).contains(&month), "month out of range: {version}");
        assert!(
            !parts[1].starts_with('0'),
            "month has a leading zero: {version}"
        );
        assert!(
            parts[2].parse::<u32>().is_ok(),
            "patch is not a number: {version}"
        );
    }
}
