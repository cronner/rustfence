//! rustfence-cli: a small console client for a running RustFence, plus a stdio MCP server.
//!
//! Every command becomes one JSON request sent to rustfence.exe over WM_COPYDATA. The CLI
//! links only the Win32 message call, so the binary stays tiny and starts instantly.

#[path = "../ipc.rs"]
mod ipc;

use std::collections::HashMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use windows::Win32::Foundation::{
    ERROR_INVALID_WINDOW_HANDLE, ERROR_SUCCESS, ERROR_TIMEOUT, GetLastError, HWND, LPARAM,
    SetLastError, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA,
};
use windows::core::w;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_NOT_RUNNING: i32 = 3;
const EXIT_TIMEOUT: i32 = 4;
const DEFAULT_TIMEOUT_MS: u32 = 15_000;

/// CLI usage line and short help for every command: the single source for `--help`,
/// `describe` and the command list in `skill`.
const COMMANDS: [(&str, &str); 18] = [
    ("status", ""),
    ("fence list", ""),
    ("fence get <fence>", ""),
    (
        "fence create [--title T] [--x N] [--y N] [--width N] [--height N] [--rect X,Y,W,H] [--color C]",
        "",
    ),
    (
        "fence update <fence> [--title T] [--color C] [--opacity N|default] [--x N] [--y N] [--width N] [--height N] [--rect X,Y,W,H] [--locked|--unlocked] [--collapsed|--expanded]",
        "",
    ),
    ("fence delete <fence>", ""),
    ("fence sort <fence> [--by name|date|type|size] [--desc]", ""),
    ("fence lock-all", ""),
    ("fence unlock-all", ""),
    ("look get", ""),
    (
        "look set [--preset default|soft|bold] [--corner N] [--icon N] [--title-size N] [--label-size N] [--title-color C] [--border-color C] [--shadow-strength N] [--sheen-strength N]",
        "",
    ),
    ("item list [--fence F]", ""),
    ("item move <item> --to <fence|desktop> [--slot N]", ""),
    ("organize", ""),
    ("view hide|show", ""),
    ("describe", "command list and MCP tool catalog as JSON"),
    ("skill", "agent guide (Markdown)"),
    ("mcp", "run an MCP server over stdin/stdout (JSON-RPC 2.0)"),
];

fn help_text() -> String {
    let mut out = String::from(
        r#"rustfence-cli - control a running RustFence

USAGE:
    rustfence-cli [--pretty|--compact] [--timeout MS] <command> [options]

COMMANDS:
"#,
    );
    for (usage, note) in COMMANDS {
        if note.is_empty() {
            out.push_str("    ");
            out.push_str(usage);
            out.push('\n');
        } else {
            out.push_str(&format!("    {usage:<25}{note}\n"));
        }
    }
    out.push_str(
        r#"
A <fence> is an id, an exact title, or a unique title prefix. An <item> is a full path
(either slash style, any letter case), display name, file name with extension, or a unique
prefix. Use "desktop" as --to to move an item out of its fence.

EXIT CODES:
    0 ok, 1 app error, 2 usage error, 3 RustFence is not running, 4 timeout
"#,
    );
    out
}

enum Action {
    Call(String, Value),
    Help,
    Skill,
    Describe,
    Mcp,
}

#[derive(Default)]
struct Opts {
    vals: HashMap<String, String>,
    flags: Vec<String>,
    pos: Vec<String>,
}

impl Opts {
    fn val(&self, key: &str) -> Option<&str> {
        self.vals.get(key).map(String::as_str)
    }

    fn flag(&self, key: &str) -> bool {
        self.flags.iter().any(|f| f == key)
    }

    fn num(&self, key: &str) -> Result<Option<i64>, String> {
        match self.val(key) {
            None => Ok(None),
            Some(v) => v
                .parse::<i64>()
                .map(Some)
                .map_err(|_| format!("--{key} needs an integer, got \"{v}\"")),
        }
    }
}

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut pretty: Option<bool> = None;
    let mut timeout = DEFAULT_TIMEOUT_MS;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "--pretty" => pretty = Some(true),
            "--compact" => pretty = Some(false),
            "--timeout" => {
                i += 1;
                match argv.get(i).and_then(|v| v.parse::<u32>().ok()) {
                    Some(t) if t > 0 => timeout = t,
                    _ => return usage("--timeout needs milliseconds"),
                }
            }
            "--help" | "-h" => {
                print!("{}", help_text());
                return EXIT_OK;
            }
            "--version" | "-V" => {
                println!("rustfence-cli {VERSION}");
                return EXIT_OK;
            }
            _ if a.starts_with("--timeout=") => match a["--timeout=".len()..].parse::<u32>() {
                Ok(t) if t > 0 => timeout = t,
                _ => return usage("--timeout needs milliseconds"),
            },
            _ => rest.push(a.to_string()),
        }
        i += 1;
    }
    if rest.is_empty() {
        print!("{}", help_text());
        return EXIT_USAGE;
    }
    let pretty = pretty.unwrap_or_else(|| std::io::stdout().is_terminal());
    match build_action(&rest) {
        Ok(Action::Call(cmd, args)) => call(&cmd, &args, pretty, timeout),
        Ok(Action::Help) => {
            print!("{}", help_text());
            EXIT_OK
        }
        Ok(Action::Skill) => {
            print!("{}", skill_text());
            EXIT_OK
        }
        Ok(Action::Describe) => {
            let body = json!({"ok": true, "result": describe()});
            print_json(&body["result"], pretty);
            EXIT_OK
        }
        Ok(Action::Mcp) => mcp_loop(timeout),
        Err(msg) => usage(&msg),
    }
}

fn usage(msg: &str) -> i32 {
    eprintln!("rustfence-cli: {msg}");
    eprintln!("Run `rustfence-cli --help` for usage.");
    EXIT_USAGE
}

/// Convert a fence reference given on the command line to a JSON number or title string.
fn fence_ref(s: &str) -> Value {
    match s.parse::<u64>() {
        Ok(n) => json!(n),
        Err(_) => json!(s),
    }
}

/// Read --title, --color, --opacity, --x, --y, --width, --height, --rect and the
/// --locked/--collapsed flags.
fn fence_fields(opts: &Opts, args: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(t) = opts.val("title") {
        args.insert("title".into(), json!(t));
    }
    if let Some(c) = opts.val("color") {
        args.insert("color".into(), json!(c));
    }
    if let Some(o) = opts.val("opacity") {
        if o.eq_ignore_ascii_case("default") || o.eq_ignore_ascii_case("none") {
            args.insert("opacity".into(), Value::Null);
        } else {
            let n: u8 = o
                .parse()
                .map_err(|_| "--opacity needs a number 0-255 or \"default\"".to_string())?;
            args.insert("opacity".into(), json!(n));
        }
    }
    let (mut x, mut y, mut w, mut h) = (
        opts.num("x")?,
        opts.num("y")?,
        opts.num("width")?,
        opts.num("height")?,
    );
    if let Some(rect) = opts.val("rect") {
        let parts: Vec<&str> = rect.split(',').collect();
        if parts.len() != 4 {
            return Err("--rect needs x,y,width,height".to_string());
        }
        let mut nums = [0i64; 4];
        for (i, p) in parts.iter().enumerate() {
            nums[i] = p
                .trim()
                .parse::<i64>()
                .map_err(|_| "--rect needs x,y,width,height as integers".to_string())?;
        }
        x = Some(nums[0]);
        y = Some(nums[1]);
        w = Some(nums[2]);
        h = Some(nums[3]);
    }
    for (key, v) in [("x", x), ("y", y), ("width", w), ("height", h)] {
        if let Some(v) = v {
            args.insert(key.into(), json!(v));
        }
    }
    for (on, off, key) in [
        ("locked", "unlocked", "locked"),
        ("collapsed", "expanded", "collapsed"),
    ] {
        if opts.flag(on) {
            args.insert(key.into(), json!(true));
        } else if opts.flag(off) {
            args.insert(key.into(), json!(false));
        }
    }
    Ok(())
}

fn build_action(rest: &[String]) -> Result<Action, String> {
    let head = rest[0].as_str();
    if head == "mcp" || head == "skill" || head == "describe" {
        if rest.len() > 1 {
            return Err(format!("`{head}` takes no arguments"));
        }
        return Ok(match head {
            "mcp" => Action::Mcp,
            "skill" => Action::Skill,
            _ => Action::Describe,
        });
    }
    if head == "help" {
        return Ok(Action::Help);
    }
    let opts = parse_opts(&rest[1..])?;
    let mut args = Map::new();
    let only_positional = |tail: &[String], usage: &str| -> Result<(), String> {
        if tail.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "unexpected argument \"{}\"; usage: {usage}",
                tail[0]
            ))
        }
    };
    let cmd = match head {
        "status" => {
            check_opts(&opts, &[], &[])?;
            only_positional(&opts.pos, "rustfence-cli status")?;
            "status".to_string()
        }
        "organize" => {
            check_opts(&opts, &[], &[])?;
            only_positional(&opts.pos, "rustfence-cli organize")?;
            "organize".to_string()
        }
        "view" => {
            check_opts(&opts, &[], &[])?;
            if opts.pos.len() != 1 {
                return Err("usage: rustfence-cli view hide|show".to_string());
            }
            let state = &opts.pos[0];
            match state.as_str() {
                "hide" | "show" => {
                    args.insert("state".into(), json!(state));
                }
                other => return Err(format!("unknown view state \"{other}\"")),
            }
            "view.set".to_string()
        }
        "fence" => {
            let sub = opts.pos.first().ok_or_else(|| {
                "usage: rustfence-cli fence list|get|create|update|delete|sort ...".to_string()
            })?;
            let tail = &opts.pos[1..];
            let one_fence = || -> Result<String, String> {
                if tail.len() == 1 {
                    Ok(tail[0].clone())
                } else {
                    Err(format!(
                        "usage: rustfence-cli fence {sub} <fence>  (one fence id or title)"
                    ))
                }
            };
            match sub.as_str() {
                "list" => {
                    check_opts(&opts, &[], &[])?;
                    only_positional(tail, "rustfence-cli fence list")?;
                    "fences.list".to_string()
                }
                "get" => {
                    check_opts(&opts, &[], &[])?;
                    args.insert("fence".into(), fence_ref(&one_fence()?));
                    "fence.get".to_string()
                }
                "create" => {
                    check_opts(
                        &opts,
                        &["title", "color", "x", "y", "width", "height", "rect"],
                        &[],
                    )?;
                    only_positional(tail, "rustfence-cli fence create [options]")?;
                    fence_fields(&opts, &mut args)?;
                    "fence.create".to_string()
                }
                "update" => {
                    check_opts(
                        &opts,
                        &[
                            "title", "color", "opacity", "x", "y", "width", "height", "rect",
                        ],
                        &["locked", "unlocked", "collapsed", "expanded"],
                    )?;
                    if opts.flag("locked") && opts.flag("unlocked") {
                        return Err("use only one of --locked and --unlocked".to_string());
                    }
                    if opts.flag("collapsed") && opts.flag("expanded") {
                        return Err("use only one of --collapsed and --expanded".to_string());
                    }
                    args.insert("fence".into(), fence_ref(&one_fence()?));
                    fence_fields(&opts, &mut args)?;
                    "fence.update".to_string()
                }
                "delete" => {
                    check_opts(&opts, &[], &[])?;
                    args.insert("fence".into(), fence_ref(&one_fence()?));
                    "fence.delete".to_string()
                }
                "lock-all" | "unlock-all" => {
                    check_opts(&opts, &[], &[])?;
                    only_positional(tail, &format!("rustfence-cli fence {sub}"))?;
                    args.insert("locked".into(), json!(sub == "lock-all"));
                    "fence.lock_all".to_string()
                }
                "sort" => {
                    check_opts(&opts, &["by"], &["desc"])?;
                    args.insert("fence".into(), fence_ref(&one_fence()?));
                    if let Some(by) = opts.val("by") {
                        match by {
                            "name" | "date" | "type" | "size" => {
                                args.insert("by".into(), json!(by));
                            }
                            other => {
                                return Err(format!(
                                    "unknown sort key \"{other}\" (use name, date, type or size)"
                                ));
                            }
                        }
                    }
                    if opts.flag("desc") {
                        args.insert("desc".into(), json!(true));
                    }
                    "fence.sort".to_string()
                }
                other => return Err(format!("unknown fence command \"{other}\" ")),
            }
        }
        "look" => {
            let sub = opts
                .pos
                .first()
                .ok_or_else(|| "usage: rustfence-cli look get|set ...".to_string())?;
            let tail = &opts.pos[1..];
            match sub.as_str() {
                "get" => {
                    check_opts(&opts, &[], &[])?;
                    only_positional(tail, "rustfence-cli look get")?;
                    "look.get".to_string()
                }
                "set" => {
                    check_opts(
                        &opts,
                        &[
                            "preset",
                            "corner",
                            "icon",
                            "title-size",
                            "label-size",
                            "title-color",
                            "border-color",
                            "shadow-strength",
                            "sheen-strength",
                        ],
                        &[],
                    )?;
                    only_positional(tail, "rustfence-cli look set [options]")?;
                    if let Some(p) = opts.val("preset") {
                        args.insert("preset".into(), json!(p));
                    }
                    for (opt, key) in [
                        ("corner", "corner_radius"),
                        ("icon", "icon_size"),
                        ("title-size", "title_scale"),
                        ("label-size", "label_scale"),
                        ("shadow-strength", "shadow_strength"),
                        ("sheen-strength", "sheen_strength"),
                    ] {
                        if let Some(n) = opts.num(opt)? {
                            args.insert(key.into(), json!(n));
                        }
                    }
                    for (opt, key) in [
                        ("title-color", "title_color"),
                        ("border-color", "border_color"),
                    ] {
                        if let Some(c) = opts.val(opt) {
                            args.insert(key.into(), json!(c));
                        }
                    }
                    "look.set".to_string()
                }
                other => return Err(format!("unknown look command \"{other}\" ")),
            }
        }
        "item" => {
            let sub = opts
                .pos
                .first()
                .ok_or_else(|| "usage: rustfence-cli item list|move ...".to_string())?;
            let tail = &opts.pos[1..];
            match sub.as_str() {
                "list" => {
                    check_opts(&opts, &["fence"], &[])?;
                    only_positional(tail, "rustfence-cli item list [--fence F]")?;
                    if let Some(f) = opts.val("fence") {
                        args.insert("fence".into(), fence_ref(f));
                    }
                    "item.list".to_string()
                }
                "move" => {
                    check_opts(&opts, &["to", "slot"], &[])?;
                    if tail.is_empty() || tail.len() > 2 {
                        return Err(
                            "usage: rustfence-cli item move <item> --to <fence|desktop> [--slot N]"
                                .to_string(),
                        );
                    }
                    if opts.val("to").is_some() && tail.len() != 1 {
                        return Err(format!("unexpected argument \"{}\"", tail[1]));
                    }
                    let to = opts
                        .val("to")
                        .or_else(|| tail.get(1).map(String::as_str))
                        .ok_or_else(|| "missing --to <fence|desktop>".to_string())?;
                    args.insert("item".into(), json!(tail[0]));
                    args.insert(
                        "to".into(),
                        if to.eq_ignore_ascii_case("desktop") {
                            json!("desktop")
                        } else {
                            fence_ref(to)
                        },
                    );
                    if let Some(slot) = opts.num("slot")? {
                        if slot < 0 {
                            return Err("--slot must be 0 or more".to_string());
                        }
                        args.insert("slot".into(), json!(slot));
                    }
                    "item.move".to_string()
                }
                other => return Err(format!("unknown item command \"{other}\" ")),
            }
        }
        other => return Err(format!("unknown command \"{other}\" ")),
    };
    Ok(Action::Call(cmd, Value::Object(args)))
}

const VALUE_FLAGS: [&str; 21] = [
    "title",
    "color",
    "opacity",
    "x",
    "y",
    "width",
    "height",
    "rect",
    "by",
    "to",
    "slot",
    "fence",
    "preset",
    "corner",
    "icon",
    "title-size",
    "label-size",
    "title-color",
    "border-color",
    "shadow-strength",
    "sheen-strength",
];
const FLAG_FLAGS: [&str; 5] = ["desc", "locked", "unlocked", "collapsed", "expanded"];

/// Reject options that do not belong to the command, so a typo never silently does something
/// else.
fn check_opts(opts: &Opts, vals: &[&str], flags: &[&str]) -> Result<(), String> {
    for k in opts.vals.keys() {
        if !vals.contains(&k.as_str()) {
            return Err(format!("option --{k} is not valid for this command"));
        }
    }
    for f in &opts.flags {
        if !flags.contains(&f.as_str()) {
            return Err(format!("option --{f} is not valid for this command"));
        }
    }
    Ok(())
}

fn parse_opts(tokens: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i].as_str();
        if let Some(name) = t.strip_prefix("--") {
            if let Some((k, v)) = name.split_once('=') {
                if !VALUE_FLAGS.contains(&k) {
                    return Err(format!("unknown option --{k}"));
                }
                o.vals.insert(k.to_string(), v.to_string());
            } else if VALUE_FLAGS.contains(&name) {
                let Some(v) = tokens.get(i + 1) else {
                    return Err(format!("--{name} needs a value"));
                };
                o.vals.insert(name.to_string(), v.clone());
                i += 1;
            } else if FLAG_FLAGS.contains(&name) {
                o.flags.push(name.to_string());
            } else {
                return Err(format!("unknown option --{name}"));
            }
        } else {
            o.pos.push(t.to_string());
        }
        i += 1;
    }
    Ok(o)
}

#[derive(Debug)]
enum IpcError {
    /// The app window does not exist (RustFence is not running).
    NotRunning,
    /// The app did not answer within the timeout.
    Timeout,
    Failed(String),
}

/// Find the hidden host window of the running RustFence instance.
fn find_host() -> Result<HWND, IpcError> {
    // SAFETY: FindWindowW only reads the class name and window title strings.
    match unsafe { FindWindowW(w!("RustFenceHost"), w!("RustFence Host")) } {
        Ok(h) if !h.0.is_null() => Ok(h),
        _ => Err(IpcError::NotRunning),
    }
}

/// Send one command to the running app and return its JSON reply.
fn send(cmd: &str, args: &Value, reply_path: &Path, timeout_ms: u32) -> Result<Value, IpcError> {
    let _ = std::fs::remove_file(reply_path);
    let hwnd = find_host()?;
    let req = ipc::IpcRequest {
        cmd: cmd.to_string(),
        args: args.clone(),
        reply: reply_path.to_string_lossy().into_owned(),
    };
    let mut payload = serde_json::to_vec(&req).map_err(|e| IpcError::Failed(e.to_string()))?;
    let cds = COPYDATASTRUCT {
        dwData: ipc::IPC_MAGIC,
        cbData: payload.len() as u32,
        lpData: payload.as_mut_ptr() as *mut core::ffi::c_void,
    };
    let mut result: usize = 0;
    // SAFETY: the COPYDATASTRUCT and its buffer stay alive for the synchronous call; Windows
    // copies the bytes into the receiver before returning. LastError is cleared first so a
    // refused request (return value 0) is not mistaken for a stale error code.
    let sent = unsafe {
        SetLastError(ERROR_SUCCESS);
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            timeout_ms,
            Some(&mut result),
        )
    };
    if sent.0 == 0 {
        // SAFETY: GetLastError reads the calling thread's last error code.
        let err = unsafe { GetLastError() };
        return Err(if err == ERROR_TIMEOUT {
            IpcError::Timeout
        } else if err == ERROR_INVALID_WINDOW_HANDLE {
            IpcError::NotRunning
        } else if err == ERROR_SUCCESS {
            IpcError::Failed(
                "RustFence did not accept the request (busy or incompatible version)".to_string(),
            )
        } else {
            IpcError::Failed(format!("RustFence did not answer (Win32 error {})", err.0))
        });
    }
    if result == 0 {
        return Err(IpcError::Failed(
            "RustFence rejected the request (too large, busy or incompatible version)".to_string(),
        ));
    }
    let text = std::fs::read_to_string(reply_path)
        .map_err(|e| IpcError::Failed(format!("No reply from RustFence: {e}")))?;
    let _ = std::fs::remove_file(reply_path);
    serde_json::from_str(&text).map_err(|e| IpcError::Failed(format!("Bad reply: {e}")))
}

fn temp_reply_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("rustfence-ipc-{}-{nanos}.json", std::process::id()))
}

fn print_json(v: &Value, pretty: bool) {
    let text = if pretty {
        serde_json::to_string_pretty(v)
    } else {
        serde_json::to_string(v)
    };
    println!("{}", text.unwrap_or_else(|_| "{}".to_string()));
}

/// Send one command and print its result. Returns the process exit code.
fn call(cmd: &str, args: &Value, pretty: bool, timeout: u32) -> i32 {
    match send(cmd, args, &temp_reply_path(), timeout) {
        Ok(reply) => {
            let ok = reply.get("ok").and_then(Value::as_bool).unwrap_or(false);
            if ok {
                let result = reply.get("result").cloned().unwrap_or(Value::Null);
                print_json(&result, pretty);
                EXIT_OK
            } else {
                print_json(&reply, pretty);
                EXIT_ERROR
            }
        }
        Err(IpcError::NotRunning) => {
            eprintln!(
                "{}",
                json!({"ok": false, "error": {"code": "not_running", "message": "RustFence is not running"}})
            );
            EXIT_NOT_RUNNING
        }
        Err(IpcError::Timeout) => {
            eprintln!(
                "{}",
                json!({"ok": false, "error": {"code": "timeout", "message": format!("RustFence did not answer within {timeout} ms")}})
            );
            EXIT_TIMEOUT
        }
        Err(IpcError::Failed(msg)) => {
            eprintln!(
                "{}",
                json!({"ok": false, "error": {"code": "ipc_failed", "message": msg}})
            );
            EXIT_ERROR
        }
    }
}

fn tool_text(v: &Value, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(v).unwrap_or_default()}],
        "isError": is_error,
    })
}

fn error_reply(code: &str, message: &str) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message}})
}

fn mcp_call(params: &Value, timeout: u32) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let Some(cmd) = tool_command(name) else {
        return tool_text(
            &error_reply("unknown_tool", &format!("Unknown tool: {name}")),
            true,
        );
    };
    if cmd == "describe" {
        return tool_text(&json!({"ok": true, "result": describe()}), false);
    }
    match send(cmd, &args, &temp_reply_path(), timeout) {
        Ok(reply) => {
            let ok = reply.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let body = if ok {
                reply.get("result").cloned().unwrap_or(Value::Null)
            } else {
                reply
            };
            tool_text(&body, !ok)
        }
        Err(IpcError::NotRunning) => tool_text(
            &error_reply(
                "not_running",
                "RustFence is not running. Start rustfence.exe first.",
            ),
            true,
        ),
        Err(IpcError::Timeout) => tool_text(
            &error_reply("timeout", "RustFence did not answer in time"),
            true,
        ),
        Err(IpcError::Failed(msg)) => tool_text(&error_reply("ipc_failed", &msg), true),
    }
}

/// MCP protocol revision this server speaks. It is announced as-is instead of echoing
/// whatever revision the client asked for.
const MCP_PROTOCOL: &str = "2025-06-18";

/// MCP tool name -> IPC command. One source for `tools/call` validation and dispatch.
const TOOLS: [(&str, &str); 15] = [
    ("status", "status"),
    ("list_fences", "fences.list"),
    ("get_fence", "fence.get"),
    ("create_fence", "fence.create"),
    ("update_fence", "fence.update"),
    ("delete_fence", "fence.delete"),
    ("sort_fence", "fence.sort"),
    ("lock_fences", "fence.lock_all"),
    ("get_look", "look.get"),
    ("set_look", "look.set"),
    ("list_items", "item.list"),
    ("move_item", "item.move"),
    ("organize", "organize"),
    ("set_view", "view.set"),
    ("describe", "describe"),
];

fn tool_command(name: &str) -> Option<&'static str> {
    TOOLS
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(_, cmd)| *cmd)
}

/// Minimal MCP server over stdio: one JSON-RPC 2.0 message per line.
fn mcp_loop(timeout: u32) -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(
                    stdout,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {e}")}})
                );
                let _ = stdout.flush();
                continue;
            }
        };
        let Some(id) = msg.get("id").cloned() else {
            // Notification (for example notifications/initialized): no reply.
            continue;
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let out = match method {
            "initialize" => {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": MCP_PROTOCOL,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "rustfence", "version": VERSION},
                        "instructions": "RustFence organizes Windows desktop icons into fences. Use the tools to inspect fences and desktop items, sort or move items, create or update fences, and control visibility. Call describe for the full catalog."
                    }
                })
            }
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => {
                json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tool_defs()}})
            }
            "resources/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"resources": []}}),
            "prompts/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"prompts": []}}),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                if tool_command(name).is_none() {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": -32602, "message": format!("Unknown tool: {name}")}
                    })
                } else {
                    let result = mcp_call(&params, timeout);
                    json!({"jsonrpc": "2.0", "id": id, "result": result})
                }
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("Method not found: {other}")}
            }),
        };
        let _ = writeln!(
            stdout,
            "{}",
            serde_json::to_string(&out).unwrap_or_default()
        );
        let _ = stdout.flush();
    }
    EXIT_OK
}

/// MCP tool definitions plus the local `describe` tool. Each name maps to one IPC command in
/// the CLI's MCP bridge.
fn tool_defs() -> Value {
    json!([
        {
            "name": "status",
            "description": "Show RustFence status: version, config path, counts and the quick-hide flag.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "list_fences",
            "description": "List all fences with id, title, position, size, color and item keys.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "get_fence",
            "description": "Get one fence by id or title.",
            "inputSchema": {
                "type": "object",
                "properties": {"fence": {"type": ["integer", "string"], "description": "Fence id or title"}},
                "required": ["fence"],
                "additionalProperties": false
            }
        },
        {
            "name": "create_fence",
            "description": "Create a new empty fence on the desktop. Position and size are optional.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "x": {"type": "integer"},
                    "y": {"type": "integer"},
                    "width": {"type": "integer"},
                    "height": {"type": "integer"},
                    "color": {"type": "string", "description": "slate, blue, violet, emerald, amber, rose, cyan, light, teal glass (#6F438389), #RRGGBB or #AARRGGBB"}
                },
                "additionalProperties": false
            }
        },
        {
            "name": "update_fence",
            "description": "Change a fence: title, color, opacity, position, size, locked or collapsed. Set opacity to null to follow the global opacity setting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "fence": {"type": ["integer", "string"]},
                    "title": {"type": "string"},
                    "color": {"type": "string"},
                    "opacity": {"type": ["integer", "null"], "minimum": 0, "maximum": 255},
                    "x": {"type": "integer"},
                    "y": {"type": "integer"},
                    "width": {"type": "integer"},
                    "height": {"type": "integer"},
                    "locked": {"type": "boolean"},
                    "collapsed": {"type": "boolean"}
                },
                "required": ["fence"],
                "additionalProperties": false
            }
        },
        {
            "name": "delete_fence",
            "description": "Delete a fence. Its icons return to the desktop (folders made by auto-organize are not recreated).",
            "inputSchema": {
                "type": "object",
                "properties": {"fence": {"type": ["integer", "string"]}},
                "required": ["fence"],
                "additionalProperties": false
            }
        },
        {
            "name": "sort_fence",
            "description": "Sort the icons in a fence by name, date modified, type or size. Folders stay first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "fence": {"type": ["integer", "string"]},
                    "by": {"type": "string", "enum": ["name", "date", "type", "size"]},
                    "desc": {"type": "boolean"}
                },
                "required": ["fence"],
                "additionalProperties": false
            }
        },
        {
            "name": "lock_fences",
            "description": "Lock or unlock every fence at once (locked fences cannot be moved or resized).",
            "inputSchema": {
                "type": "object",
                "properties": {"locked": {"type": "boolean", "description": "true locks every fence, false unlocks every fence (default true)"}},
                "additionalProperties": false
            }
        },
        {
            "name": "get_look",
            "description": "Read the shared appearance settings: corners, icon and text sizes, shadow and sheen strength, title and border colors, centering and labels.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "set_look",
            "description": "Change the shared appearance settings. Start from a preset (default, soft, bold) and/or set single fields. Colors are #RRGGBB or auto.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preset": {"type": "string", "enum": ["default", "soft", "bold"]},
                    "corner_radius": {"type": "integer", "minimum": 0, "maximum": 28},
                    "icon_size": {"type": "integer", "minimum": 24, "maximum": 96},
                    "title_scale": {"type": "integer", "minimum": 70, "maximum": 160},
                    "label_scale": {"type": "integer", "minimum": 70, "maximum": 160},
                    "shadow": {"type": "boolean"},
                    "shadow_strength": {"type": "integer", "minimum": 0, "maximum": 100},
                    "sheen": {"type": "boolean"},
                    "sheen_strength": {"type": "integer", "minimum": 0, "maximum": 100},
                    "center_title": {"type": "boolean"},
                    "show_labels": {"type": "boolean"},
                    "title_color": {"type": "string", "description": "#RRGGBB or auto"},
                    "border_color": {"type": "string", "description": "#RRGGBB or auto"}
                },
                "additionalProperties": false
            }
        },
        {
            "name": "list_items",
            "description": "List desktop items with name, path, fence, type, size and modified time. Optional fence filter.",
            "inputSchema": {
                "type": "object",
                "properties": {"fence": {"type": ["integer", "string"]}},
                "additionalProperties": false
            }
        },
        {
            "name": "move_item",
            "description": "Move a desktop item to a fence (id or title) or to \"desktop\". Match the item by full path (either slash style, any letter case), name or unique prefix.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item": {"type": "string"},
                    "to": {"type": ["integer", "string"], "description": "Fence id/title, or \"desktop\""},
                    "slot": {"type": "integer", "minimum": 0}
                },
                "required": ["item", "to"],
                "additionalProperties": false
            }
        },
        {
            "name": "organize",
            "description": "Auto-organize all desktop icons into category fences (Apps, Folders, Documents, Media, Other).",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "set_view",
            "description": "Control visibility: hide or show the fences (quick-hide).",
            "inputSchema": {
                "type": "object",
                "properties": {"state": {"type": "string", "enum": ["hide", "show"]}},
                "required": ["state"],
                "additionalProperties": false
            }
        },
        {
            "name": "describe",
            "description": "Show the full RustFence CLI command list and MCP tool catalog.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }
    ])
}

fn skill_text() -> String {
    let mut out = String::from(
        r#"# RustFence CLI and MCP

RustFence is a fast, light desktop icon organizer for Windows. It groups desktop icons into
glass fences. `rustfence-cli` controls the running app (rustfence.exe must be running).

## Commands

"#,
    );
    for (usage, _) in COMMANDS {
        out.push_str("    rustfence-cli ");
        out.push_str(usage);
        out.push('\n');
    }
    out.push_str(
        r#"
`<fence>` is an id, an exact title, or a unique title prefix. `<item>` is a full path
(either slash style, any letter case), the display name, the file name with extension, or a
unique prefix. Colors: slate, blue, violet, emerald, amber, rose, cyan, light, teal glass
(#6F438389), or any #RRGGBB / #AARRGGBB.

Global flags: `--pretty`, `--compact`, `--timeout <ms>` (default 15000).

## Exit codes

0 ok, 1 app error, 2 usage error, 3 RustFence is not running, 4 timeout.

## MCP server

`rustfence-cli mcp` speaks JSON-RPC 2.0 over stdin/stdout (one JSON message per line) with
tools: "#,
    );
    let tools: Vec<&str> = TOOLS.iter().map(|(tool, _)| *tool).collect();
    out.push_str(&tools.join(", "));
    out.push_str(
        r#".

Register it in an MCP client, for example (use the full path to rustfence-cli.exe if the
folder is not on PATH):

    claude mcp add rustfence -- rustfence-cli mcp
    claude mcp add rustfence -- "C:\\Tools\\RustFence\\rustfence-cli.exe" mcp
    codex mcp add rustfence -- rustfence-cli mcp

## Notes for agents

- Call `list_fences` and `list_items` before changing the layout.
- Prefer concrete fence ids or titles over prefixes.
- Ask the user before deleting a fence or moving many items, unless they asked for it.
- All commands return JSON. Errors are `{"ok": false, "error": {"code": ..., "message": ...}}`.
"#,
    );
    out
}

fn describe() -> Value {
    let commands: Vec<&str> = COMMANDS.iter().map(|(usage, _)| *usage).collect();
    json!({
        "name": "rustfence-cli",
        "version": env!("CARGO_PKG_VERSION"),
        "global_flags": ["--pretty", "--compact", "--timeout <ms>"],
        "exit_codes": {"0": "ok", "1": "app error", "2": "usage error", "3": "RustFence is not running", "4": "timeout"},
        "commands": commands,
        "mcp_transport": "stdio, JSON-RPC 2.0, one JSON message per line",
        "tools": tool_defs(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(args: &[&str]) -> Result<Action, String> {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        build_action(&owned)
    }

    fn call(args: &[&str]) -> (String, Value) {
        match act(args) {
            Ok(Action::Call(cmd, val)) => (cmd, val),
            other => panic!(
                "expected a command, got {}",
                match other {
                    Ok(_) => "another action",
                    Err(_) => "an error",
                }
            ),
        }
    }

    #[test]
    fn builds_commands_and_arguments() {
        let (cmd, args) = call(&[
            "fence",
            "create",
            "--title",
            "Work",
            "--rect",
            "10,20,300,200",
            "--color",
            "light",
        ]);
        assert_eq!(cmd, "fence.create");
        assert_eq!(args["title"], "Work");
        assert_eq!(
            (args["x"].as_i64(), args["y"].as_i64()),
            (Some(10), Some(20))
        );
        assert_eq!(
            (args["width"].as_i64(), args["height"].as_i64()),
            (Some(300), Some(200))
        );
        assert_eq!(args["color"], "light");
        let (cmd, args) = call(&["item", "move", "photo.png", "--to", "6", "--slot", "0"]);
        assert_eq!(cmd, "item.move");
        assert_eq!(args["to"], json!(6));
        assert_eq!(args["slot"], json!(0));
        let (_, args) = call(&["item", "move", "photo.png", "--to", "desktop"]);
        assert_eq!(args["to"], "desktop");
        let (cmd, args) = call(&["item", "move", "photo.png", "2"]);
        assert_eq!(cmd, "item.move");
        assert_eq!(args["to"], json!(2));
        let (cmd, args) = call(&["fence", "sort", "Apps", "--by", "date", "--desc"]);
        assert_eq!(cmd, "fence.sort");
        assert_eq!(args["fence"], "Apps");
        assert_eq!(args["by"], "date");
        assert_eq!(args["desc"], json!(true));
        let (cmd, args) = call(&["fence", "update", "3", "--locked", "--expanded"]);
        assert_eq!(cmd, "fence.update");
        assert_eq!(args["fence"], json!(3));
        assert_eq!(args["locked"], json!(true));
        assert_eq!(args["collapsed"], json!(false));
        let (cmd, args) = call(&["fence", "update", "3", "--opacity", "200"]);
        assert_eq!(cmd, "fence.update");
        assert_eq!(args["opacity"], json!(200));
        let (_, args) = call(&["fence", "update", "3", "--opacity", "default"]);
        assert!(args["opacity"].is_null());
        let (_, args) = call(&["fence", "update", "3", "--locked"]);
        assert!(args.get("opacity").is_none());
        let (cmd, args) = call(&["fence", "lock-all"]);
        assert_eq!(cmd, "fence.lock_all");
        assert_eq!(args["locked"], json!(true));
        let (cmd, args) = call(&["fence", "unlock-all"]);
        assert_eq!(cmd, "fence.lock_all");
        assert_eq!(args["locked"], json!(false));
        let (cmd, _) = call(&["look", "get"]);
        assert_eq!(cmd, "look.get");
        let (cmd, args) = call(&[
            "look",
            "set",
            "--preset",
            "soft",
            "--corner",
            "18",
            "--title-color",
            "#FFD166",
            "--border-color",
            "auto",
            "--shadow-strength",
            "70",
        ]);
        assert_eq!(cmd, "look.set");
        assert_eq!(args["preset"], "soft");
        assert_eq!(args["corner_radius"], json!(18));
        assert_eq!(args["title_color"], "#FFD166");
        assert_eq!(args["border_color"], "auto");
        assert_eq!(args["shadow_strength"], json!(70));
        assert!(act(&["look", "set", "--corner", "x"]).is_err());
        assert!(act(&["fence", "lock-all", "extra"]).is_err());
    }

    #[test]
    fn rejects_typos_unknown_options_and_extra_arguments() {
        assert!(act(&["fence", "sort", "T", "--byy", "size"]).is_err());
        assert!(act(&["fence", "sort", "T", "--descc"]).is_err());
        assert!(act(&["fence", "sort", "T", "--by", "nope"]).is_err());
        assert!(act(&["fence", "create", "--title", "U", "extra"]).is_err());
        assert!(act(&["fence", "list", "--title", "x"]).is_err());
        assert!(act(&["fence", "get"]).is_err());
        assert!(act(&["fence", "get", "a", "b"]).is_err());
        assert!(act(&["status", "now"]).is_err());
        assert!(act(&["view", "hide", "extra"]).is_err());
        assert!(act(&["view", "blink"]).is_err());
        assert!(act(&["fence", "update", "1", "--locked", "--unlocked"]).is_err());
        assert!(act(&["fence", "update", "1", "--opacity", "nope"]).is_err());
        assert!(act(&["item", "move", "a", "--to", "1", "2"]).is_err());
        assert!(act(&["item", "move", "a"]).is_err());
        assert!(act(&["nope"]).is_err());
    }

    #[test]
    fn non_command_actions_and_global_help() {
        assert!(matches!(act(&["mcp"]), Ok(Action::Mcp)));
        assert!(matches!(act(&["skill"]), Ok(Action::Skill)));
        assert!(matches!(act(&["describe"]), Ok(Action::Describe)));
        assert!(matches!(act(&["help"]), Ok(Action::Help)));
        assert!(act(&["mcp", "extra"]).is_err());
    }

    #[test]
    fn help_describe_and_skill_share_one_command_list() {
        let help = help_text();
        let listed = describe();
        let skill = skill_text();
        let commands = listed["commands"].as_array().unwrap();
        assert_eq!(commands.len(), COMMANDS.len());
        for (usage, _) in COMMANDS {
            assert!(help.contains(usage), "help is missing {usage}");
            assert!(skill.contains(usage), "skill is missing {usage}");
            assert!(
                commands.iter().any(|c| c.as_str() == Some(usage)),
                "describe is missing {usage}"
            );
        }
        for (tool, _) in TOOLS {
            assert!(skill.contains(tool), "skill is missing tool {tool}");
        }
    }

    #[test]
    fn mcp_catalog_matches_known_tools() {
        let defs = tool_defs();
        let names: Vec<String> = defs
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for (name, _) in TOOLS {
            assert!(
                names.iter().any(|n| n == name),
                "missing tool def for {name}"
            );
        }
        assert_eq!(names.len(), TOOLS.len());
    }
}
