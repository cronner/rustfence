//! RustFence setup: installer and uninstaller for Windows, written in plain Rust.
//!
//! The setup exe carries `rustfence.exe`, `rustfence-cli.exe`, README.md and LICENSE as an
//! embedded payload. It installs for the current user only, so no administrator rights are
//! needed: files go to `%LOCALAPPDATA%\Programs\RustFence`, with Start Menu shortcuts, the
//! install folder on the user PATH (so `rustfence-cli` works in a terminal) and an entry in
//! "Apps & features" (`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\RustFence`).
//! `uninstall.exe` in the install folder is a copy of this program. While it runs it renames
//! itself to `uninstall.exe.old`; a hidden command deletes that file and the empty folder
//! right after the uninstaller exits.

#![windows_subsystem = "windows"]

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::Win32::System::Registry::{KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

mod paths;
mod platform;

use paths::{
    default_install_dir_in, path_with_dir, path_without_dir, same_path, validate_install_dir,
};
use platform::{
    ask_yes_no, broadcast_environment_change, clear_readonly, close_windows_host, create_shortcut,
    decode_utf16, error_box, host_window, info_box, install_date, is_locked, reg_create,
    reg_delete_tree, reg_open, window_process_path,
};

mod payload {
    include!(concat!(env!("OUT_DIR"), "/payload.rs"));
}

const APP_NAME: &str = "RustFence";
const PUBLISHER: &str = "Cronner";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const HOME_URL: &str = "https://github.com/cronner/rustfence";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RustFence";
const ENV_KEY: &str = "Environment";
const APP_EXE: &str = "rustfence.exe";
const CLI_EXE: &str = "rustfence-cli.exe";
const UNINSTALL_EXE: &str = "uninstall.exe";
const UNINSTALL_EXE_OLD: &str = "uninstall.exe.old";

#[derive(Debug, Default, PartialEq)]
struct Args {
    silent: bool,
    dir: Option<PathBuf>,
    launch: Option<bool>,
    uninstall: bool,
    help: bool,
    version: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(iter: I) -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = iter.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "/S" | "/s" | "--silent" | "-s" => args.silent = true,
            "--dir" => {
                let value = it.next().ok_or("--dir needs a path")?;
                if value.trim().is_empty() {
                    return Err("--dir needs a path".to_string());
                }
                args.dir = Some(PathBuf::from(value));
            }
            "--launch" => args.launch = Some(true),
            "--no-launch" => args.launch = Some(false),
            "--uninstall" => args.uninstall = true,
            "--help" | "-h" | "/?" => args.help = true,
            "--version" | "-V" => args.version = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(args)
}

fn help_text() -> String {
    format!(
        "RustFence setup {VERSION} - installs the desktop icon organizer for the current user\n\n\
         Usage: {} [options]\n\n\
         Options:\n  \
           /S, --silent       Install without questions and do not start {APP_NAME}\n  \
           --dir <path>       Install folder (default: %LOCALAPPDATA%\\Programs\\{APP_NAME})\n  \
           --launch           Start {APP_NAME} after the install\n  \
           --no-launch        Do not start {APP_NAME} after the install\n  \
           --uninstall        Remove {APP_NAME} (the same as uninstall.exe)\n  \
           --version          Print the version and exit\n  \
           --help             Print this help and exit\n\n\
         Uninstall options:\n  \
           /S, --silent       Remove without questions\n  \
           --dir <path>       Install folder to remove (default: the folder of the program)\n",
        exe_name()
    )
}

fn main() {
    std::process::exit(real_main());
}

fn real_main() -> i32 {
    platform::init();
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            // Argument errors come from a terminal, so print them without a dialog.
            eprintln!("{e}\n\nRun {} --help for usage.", exe_name());
            return 2;
        }
    };
    if args.help {
        print!("{}", help_text());
        return 0;
    }
    if args.version {
        println!("{} {VERSION}", stem_or_default());
        return 0;
    }
    if args.uninstall || is_uninstaller_name() {
        run_uninstall(&args)
    } else {
        run_install(&args)
    }
}

fn exe_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "rustfence-setup.exe".to_string())
}

/// The program's own name without `.exe`, for the `--version` line.
fn stem_or_default() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "rustfence-setup".to_string())
}

fn own_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

fn is_uninstaller_name() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.file_stem()
                .map(|s| s.to_string_lossy().eq_ignore_ascii_case("uninstall"))
        })
        .unwrap_or(false)
}

fn run_install(args: &Args) -> i32 {
    let dir = match &args.dir {
        Some(d) => d.clone(),
        None => existing_install_dir()
            .filter(|d| validate_install_dir(d).is_ok())
            .unwrap_or_else(default_install_dir),
    };
    let dir = match validate_install_dir(&dir) {
        Ok(d) => d,
        Err(e) => {
            report_error(
                &format!("{APP_NAME} was not installed:\n\n{e}"),
                args.silent,
            );
            return 1;
        }
    };
    if !args.silent {
        let question = format!(
            "Install {APP_NAME} {VERSION}?\n\nFolder: {}\n\nThis installs {APP_NAME} for the current user only. Administrator rights are not needed.",
            dir.display()
        );
        if !ask_yes_no(&question) {
            return 0;
        }
    }
    let report = match install(&dir) {
        Ok(r) => r,
        Err(e) => {
            report_error(
                &format!("{APP_NAME} was not installed:\n\n{e}"),
                args.silent,
            );
            return 1;
        }
    };
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    let text = with_warnings(
        &format!(
            "{APP_NAME} {VERSION} is installed.\n\nFolder: {}",
            dir.display()
        ),
        &report.warnings,
    );
    if args.silent {
        println!("{APP_NAME} {VERSION} installed to {}", dir.display());
        if args.launch == Some(true)
            && let Err(e) = launch_app(&dir)
        {
            eprintln!("error: could not start {APP_NAME}: {e}");
            return 1;
        }
        return 0;
    }
    let launch = match args.launch {
        Some(v) => {
            info_box(&text);
            v
        }
        None => ask_yes_no(&format!("{text}\n\nStart {APP_NAME} now?")),
    };
    if launch && let Err(e) = launch_app(&dir) {
        report_error(&format!("Could not start {APP_NAME}: {e}"), false);
        return 1;
    }
    0
}

fn run_uninstall(args: &Args) -> i32 {
    let dir = match &args.dir {
        Some(d) => d.clone(),
        None if is_uninstaller_name() => own_exe_dir().unwrap_or_else(default_install_dir),
        None => existing_install_dir().unwrap_or_else(default_install_dir),
    };
    let dir = match validate_install_dir(&dir) {
        Ok(d) => d,
        Err(e) => {
            report_error(&format!("{APP_NAME} was not removed:\n\n{e}"), args.silent);
            return 1;
        }
    };
    if !args.silent {
        let question = format!(
            "Remove {APP_NAME} {VERSION}?\n\nFolder: {}\n\nSettings in %APPDATA%\\{APP_NAME} are kept.",
            dir.display()
        );
        if !ask_yes_no(&question) {
            return 0;
        }
    }
    let mut report = match remove_installation(&dir) {
        Ok(r) => r,
        Err(e) => {
            report_error(&format!("{APP_NAME} was not removed:\n\n{e}"), args.silent);
            return 1;
        }
    };
    // The uninstaller itself: renamed while it runs, or deleted at once when the setup
    // program runs the uninstall from another folder (`rustfence-setup.exe --uninstall`).
    let uninstaller = dir.join(UNINSTALL_EXE);
    let running_from_dir = std::env::current_exe()
        .ok()
        .is_some_and(|m| same_path(&m, &uninstaller));
    let cleanup = if running_from_dir {
        let old = dir.join(UNINSTALL_EXE_OLD);
        let _ = std::fs::remove_file(&old);
        let renamed = std::env::current_exe()
            .ok()
            .is_some_and(|m| std::fs::rename(&m, &old).is_ok());
        Some(if renamed { old } else { uninstaller })
    } else {
        if let Err(e) = remove_file_retry(&uninstaller, Duration::from_secs(1)) {
            report
                .warnings
                .push(format!("could not remove {UNINSTALL_EXE}: {e}"));
        }
        remove_dir_report(&dir, &mut report.warnings);
        None
    };
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    let text = with_warnings(
        &format!("{APP_NAME} is removed. Settings in %APPDATA%\\{APP_NAME} are kept."),
        &report.warnings,
    );
    if args.silent {
        println!("{APP_NAME} removed from {}", dir.display());
    } else {
        info_box(&text);
    }
    if let Some(file) = cleanup {
        spawn_dir_cleanup(&file, &dir);
    }
    0
}

struct Report {
    warnings: Vec<String>,
}

fn install(dir: &Path) -> Result<Report, String> {
    let dir = validate_install_dir(dir)?;
    let mut warnings = Vec::new();

    // Close a running RustFence from this folder so its files can be replaced.
    close_running_app(&dir)?;

    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let files: [(&str, &[u8]); 4] = [
        (APP_EXE, payload::APP_BYTES),
        (CLI_EXE, payload::CLI_BYTES),
        ("README.md", payload::README_BYTES),
        ("LICENSE", payload::LICENSE_BYTES),
    ];
    let mut total: u64 = 0;
    for (name, bytes) in files {
        let path = dir.join(name);
        write_file(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        total += bytes.len() as u64;
    }
    let me = std::env::current_exe().map_err(|e| format!("cannot find the setup program: {e}"))?;
    let me_bytes = std::fs::read(&me).map_err(|e| format!("cannot read the setup program: {e}"))?;
    let uninstaller = dir.join(UNINSTALL_EXE);
    write_file(&uninstaller, &me_bytes)
        .map_err(|e| format!("cannot write {}: {e}", uninstaller.display()))?;
    total += me_bytes.len() as u64;

    if let Err(e) = create_shortcuts(&dir) {
        warnings.push(e);
    }
    if let Err(e) = add_to_path(&dir) {
        warnings.push(e);
    }
    if let Err(e) = write_uninstall_entry(&dir, total) {
        warnings.push(e);
    }
    Ok(Report { warnings })
}

/// Remove everything except the uninstaller itself: the running app, shortcuts, PATH entry,
/// registry entry and the installed files.
fn remove_installation(dir: &Path) -> Result<Report, String> {
    let dir = validate_install_dir(dir)?;
    let mut warnings = Vec::new();
    close_running_app(&dir)?;
    if let Err(e) = remove_shortcuts() {
        warnings.push(e);
    }
    if let Err(e) = remove_from_path(&dir) {
        warnings.push(e);
    }
    if let Err(e) = remove_uninstall_entry(&dir) {
        warnings.push(e);
    }
    for name in [APP_EXE, CLI_EXE, "README.md", "LICENSE"] {
        let path = dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warnings.push(format!("could not remove {}: {e}", path.display())),
        }
    }
    Ok(Report { warnings })
}

fn remove_dir_report(dir: &Path, warnings: &mut Vec<String>) {
    if !dir.is_dir() {
        return;
    }
    let not_empty = std::fs::read_dir(dir)
        .map(|mut d| d.next().is_some())
        .unwrap_or(false);
    match std::fs::remove_dir(dir) {
        Ok(()) => {}
        Err(_) if not_empty => {
            warnings.push(format!("{} is not empty and was kept", dir.display()));
        }
        Err(e) => warnings.push(format!("could not remove {}: {e}", dir.display())),
    }
}

/// Delete `file` (the renamed uninstaller) and the empty install folder once this process has
/// exited. `ping` is the portable one-second delay in cmd.
fn spawn_dir_cleanup(file: &Path, dir: &Path) {
    let mut cmd = Command::new("cmd.exe");
    cmd.creation_flags(CREATE_NO_WINDOW.0);
    cmd.raw_arg(format!(
        "/C ping -n 2 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        file.display(),
        dir.display()
    ));
    let _ = cmd.spawn();
}

fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    clear_readonly(path);
    std::fs::write(path, bytes)
}

fn remove_file_retry(path: &Path, timeout: Duration) -> std::io::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn launch_app(dir: &Path) -> Result<(), String> {
    Command::new(dir.join(APP_EXE))
        .current_dir(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn default_install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    default_install_dir_in(&base)
}

fn existing_install_dir() -> Option<PathBuf> {
    let key = reg_open(UNINSTALL_KEY, KEY_READ)?;
    let loc = key.get_string("InstallLocation")?;
    let loc = loc.trim().to_string();
    if loc.is_empty() {
        None
    } else {
        Some(PathBuf::from(loc))
    }
}

fn add_to_path(dir: &Path) -> Result<(), String> {
    let key = reg_open(ENV_KEY, KEY_READ | KEY_WRITE)
        .ok_or_else(|| "cannot open the user environment registry key".to_string())?;
    let (current, ty) = match key.get_raw("Path") {
        Some((buf, t)) if t == REG_SZ || t == REG_EXPAND_SZ => (decode_utf16(&buf), t),
        _ => (String::new(), REG_EXPAND_SZ),
    };
    let Some(updated) = path_with_dir(&current, &dir.to_string_lossy()) else {
        return Ok(());
    };
    key.set_string("Path", &updated, ty)?;
    broadcast_environment_change();
    Ok(())
}

fn remove_from_path(dir: &Path) -> Result<(), String> {
    let Some(key) = reg_open(ENV_KEY, KEY_READ | KEY_WRITE) else {
        return Ok(());
    };
    let Some((buf, ty)) = key.get_raw("Path") else {
        return Ok(());
    };
    if ty != REG_SZ && ty != REG_EXPAND_SZ {
        return Ok(());
    }
    let current = decode_utf16(&buf);
    let Some(updated) = path_without_dir(&current, &dir.to_string_lossy()) else {
        return Ok(());
    };
    if updated.is_empty() {
        key.delete_value("Path")?;
    } else {
        key.set_string("Path", &updated, ty)?;
    }
    broadcast_environment_change();
    Ok(())
}

fn write_uninstall_entry(dir: &Path, bytes: u64) -> Result<(), String> {
    let key = reg_create(UNINSTALL_KEY)?;
    let exe = dir.join(APP_EXE);
    let uninstaller = dir.join(UNINSTALL_EXE);
    key.set_string("DisplayName", APP_NAME, REG_SZ)?;
    key.set_string("DisplayVersion", VERSION, REG_SZ)?;
    key.set_string("Publisher", PUBLISHER, REG_SZ)?;
    key.set_string("InstallLocation", &dir.to_string_lossy(), REG_SZ)?;
    key.set_string("DisplayIcon", &format!("\"{}\",0", exe.display()), REG_SZ)?;
    key.set_string(
        "UninstallString",
        &format!("\"{}\"", uninstaller.display()),
        REG_SZ,
    )?;
    key.set_string(
        "QuietUninstallString",
        &format!("\"{}\" /S", uninstaller.display()),
        REG_SZ,
    )?;
    key.set_string("URLInfoAbout", HOME_URL, REG_SZ)?;
    key.set_string("InstallDate", &install_date(), REG_SZ)?;
    key.set_dword("EstimatedSize", (bytes / 1024).max(1) as u32)?;
    key.set_dword("NoModify", 1)?;
    key.set_dword("NoRepair", 1)?;
    Ok(())
}

fn remove_uninstall_entry(dir: &Path) -> Result<(), String> {
    // Remove only the entry that points at this install folder.
    if let Some(key) = reg_open(UNINSTALL_KEY, KEY_READ)
        && let Some(loc) = key.get_string("InstallLocation")
        && !same_path(Path::new(loc.trim()), dir)
    {
        return Ok(());
    }
    reg_delete_tree(UNINSTALL_KEY)
}

fn start_menu_dir() -> Result<PathBuf, String> {
    let appdata = std::env::var_os("APPDATA").ok_or("APPDATA is not set")?;
    Ok(PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs"))
}

fn create_shortcuts(dir: &Path) -> Result<(), String> {
    let folder = start_menu_dir()?.join(APP_NAME);
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("cannot create Start Menu folder {}: {e}", folder.display()))?;
    let app = dir.join(APP_EXE);
    let uninstaller = dir.join(UNINSTALL_EXE);
    create_shortcut(
        &folder.join(format!("{APP_NAME}.lnk")),
        &app,
        dir,
        "RustFence desktop icon organizer",
        &app,
    )?;
    create_shortcut(
        &folder.join(format!("Uninstall {APP_NAME}.lnk")),
        &uninstaller,
        dir,
        &format!("Remove {APP_NAME}"),
        &app,
    )?;
    Ok(())
}

fn remove_shortcuts() -> Result<(), String> {
    let folder = start_menu_dir()?.join(APP_NAME);
    for name in [
        format!("{APP_NAME}.lnk"),
        format!("Uninstall {APP_NAME}.lnk"),
    ] {
        match std::fs::remove_file(folder.join(&name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "could not remove the Start Menu shortcut {name}: {e}"
                ));
            }
        }
    }
    match std::fs::remove_dir(&folder) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Ok(()), // other files in the folder: keep it
    }
}

/// Ask a running RustFence from `dir` to exit, and wait until its files are free again.
fn close_running_app(dir: &Path) -> Result<(), String> {
    let exe = dir.join(APP_EXE);
    if !is_locked(&exe) {
        return Ok(());
    }
    if let Some(host) = host_window()
        && let Some(image) = window_process_path(host)
        && same_path(&image, &exe)
    {
        close_windows_host(host);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if !is_locked(&exe) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        return Err(format!(
            "{APP_NAME} is running from {} and did not close. Close it and try again.",
            dir.display()
        ));
    }
    Err(format!(
        "{} is in use by another program. Close it and try again.",
        exe.display()
    ))
}

fn report_error(text: &str, silent: bool) {
    eprintln!("{text}");
    if !silent {
        error_box(text);
    }
}

fn with_warnings(base: &str, warnings: &[String]) -> String {
    let mut text = base.to_string();
    if !warnings.is_empty() {
        text.push_str("\n\nNotes:");
        for warning in warnings {
            text.push_str(&format!("\n- {warning}"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_flags() {
        let a = parse_args(strings(&["/S", "--dir", r"D:\Apps\RustFence", "--launch"])).unwrap();
        assert!(a.silent);
        assert_eq!(a.dir, Some(PathBuf::from(r"D:\Apps\RustFence")));
        assert_eq!(a.launch, Some(true));
        assert!(!a.uninstall);

        let b = parse_args(strings(&["--silent", "--no-launch", "--uninstall"])).unwrap();
        assert!(b.silent);
        assert_eq!(b.launch, Some(false));
        assert!(b.uninstall);

        let c = parse_args(strings(&["--help"])).unwrap();
        assert!(c.help);
        assert!(parse_args(strings(&["--version"])).unwrap().version);
        assert_eq!(parse_args(Vec::<String>::new()).unwrap(), Args::default());
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse_args(strings(&["--bogus"])).is_err());
        assert!(parse_args(strings(&["--dir"])).is_err());
        assert!(parse_args(strings(&["--dir", "  "])).is_err());
    }

    #[test]
    fn help_text_lists_every_option() {
        let help = help_text();
        assert!(help.contains(VERSION));
        assert!(help.contains(&exe_name()));
        for option in [
            "--silent",
            "--dir",
            "--launch",
            "--no-launch",
            "--uninstall",
        ] {
            assert!(help.contains(option), "help is missing {option}");
        }
    }
}
