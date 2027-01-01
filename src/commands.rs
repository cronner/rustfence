//! IPC command layer for `rustfence-cli` and the MCP bridge.
//!
//! Each command changes the app state and returns a JSON reply plus the effects the caller
//! runs after the state borrow is released.

use serde_json::{Value, json};

use crate::app::{App, Effect, apply_peek, area_metrics, default_area, fence_metrics};
use crate::layout::Metrics;
use crate::model::{self, Config, DesktopItem, Fence};
use crate::win;

pub(crate) fn ipc_err(code: &str, message: &str) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message}})
}

fn ipc_ok(result: Value) -> Value {
    json!({"ok": true, "result": result})
}

fn find_fence_in(cfg: &Config, v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return cfg.find(n).map(|f| f.id);
    }
    let s = v.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<u64>()
        && let Some(f) = cfg.find(n)
    {
        return Some(f.id);
    }
    if let Some(f) = cfg.fences.iter().find(|f| f.title.eq_ignore_ascii_case(s)) {
        return Some(f.id);
    }
    let lower = s.to_lowercase();
    let mut matches = cfg
        .fences
        .iter()
        .filter(|f| f.title.to_lowercase().starts_with(&lower));
    let first = matches.next()?;
    if matches.next().is_none() {
        Some(first.id)
    } else {
        None
    }
}

/// Normalize a Windows path for comparisons: one separator style, no repeated separators,
/// lower-case.
fn norm_path(s: &str) -> String {
    s.split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\\")
        .to_lowercase()
}

/// Find an item by full path (either slash style, any letter case), display name, file name
/// (with extension) or unique name prefix.
fn resolve_item_in(items: &[DesktopItem], query: &str) -> Option<String> {
    let q = query.trim().trim_matches('"');
    if q.is_empty() {
        return None;
    }
    if let Some(i) = items.iter().find(|i| i.key == q) {
        return Some(i.key.clone());
    }
    let lower = q.to_lowercase();
    if let Some(i) = items.iter().find(|i| i.name.to_lowercase() == lower) {
        return Some(i.key.clone());
    }
    let norm = norm_path(q);
    if let Some(i) = items.iter().find(|i| norm_path(&i.key) == norm) {
        return Some(i.key.clone());
    }
    if let Some(i) = items.iter().find(|i| {
        i.key
            .rsplit(['\\', '/'])
            .next()
            .is_some_and(|n| n.to_lowercase() == lower)
    }) {
        return Some(i.key.clone());
    }
    let mut matches = items
        .iter()
        .filter(|i| i.name.to_lowercase().starts_with(&lower));
    let first = matches.next()?;
    if matches.next().is_none() {
        Some(first.key.clone())
    } else {
        None
    }
}

fn item_json(app: &App, item: &DesktopItem) -> Value {
    let fence = app
        .cfg
        .fences
        .iter()
        .find(|f| f.items.iter().any(|k| k == &item.key))
        .map(|f| f.id);
    json!({
        "key": item.key,
        "name": item.name,
        "is_dir": item.is_dir,
        "category": item.category,
        "ext": item.ext,
        "size": item.size,
        "modified": item.modified,
        "fence": fence,
    })
}

fn fence_json(cfg: &Config, f: &Fence) -> Value {
    let m = fence_metrics(cfg, f);
    json!({
        "id": f.id,
        "title": f.title,
        "x": f.x,
        "y": f.y,
        "width": f.width,
        "height": f.height,
        "panel_height": m.panel_height(f),
        "collapsed": f.collapsed,
        "locked": f.locked,
        "color": f.color,
        "opacity": f.opacity,
        "auto_category": f.auto_category,
        "items": f.items,
        "count": f.items.len(),
    })
}

/// Resolve the `fence` argument of an IPC command. A missing argument is a bad request and a
/// value that matches no fence is not found.
fn fence_arg_or_err(app: &App, args: &Value) -> Result<u64, Value> {
    match args.get("fence").filter(|v| !v.is_null()) {
        None => Err(ipc_err("bad_request", "Missing fence (id or title)")),
        Some(v) => {
            find_fence_in(&app.cfg, v).ok_or_else(|| ipc_err("not_found", "Fence not found"))
        }
    }
}

/// Largest panel size the IPC commands accept. A fence is an icon group, not a full-screen
/// panel; the cap keeps one fence from allocating a giant layered surface and stalling paints.
const MAX_FENCE_W: i32 = 2000;
const MAX_FENCE_H: i32 = 1400;

/// Keep a fence reachable: clamp its size to a sane maximum and keep the title bar inside
/// the virtual screen.
fn clamp_fence_geometry(f: &mut Fence, m: &Metrics) {
    f.width = f.width.clamp(m.min_w, MAX_FENCE_W.max(m.min_w));
    f.height = f.height.clamp(m.min_h, MAX_FENCE_H.max(m.min_h));
    let vs = win::virtual_screen_rect();
    let keep_x = (80.0 * m.scale) as i32;
    let keep_y = m.title_h.max(24) + 4;
    let min_x = vs.x - f.width + keep_x;
    let max_x = (vs.x + vs.w - keep_x).max(min_x);
    let max_y = (vs.y + vs.h - keep_y).max(vs.y);
    f.x = f.x.clamp(min_x, max_x);
    f.y = f.y.clamp(vs.y, max_y);
}

fn valid_color(s: &str) -> bool {
    model::COLORS.iter().any(|c| c.0 == s)
        || s == model::TEAL_GLASS
        || model::parse_hex_color(s).is_some()
}

fn look_json(l: &model::Look) -> Value {
    json!({
        "corner_radius": l.corner_radius,
        "shadow": l.shadow,
        "shadow_strength": l.shadow_strength,
        "sheen": l.sheen,
        "sheen_strength": l.sheen_strength,
        "icon_size": l.icon_size,
        "title_scale": l.title_scale,
        "label_scale": l.label_scale,
        "center_title": l.center_title,
        "show_labels": l.show_labels,
        "title_color": l.title_color,
        "border_color": l.border_color,
    })
}

/// Optional integer argument in a closed range.
fn arg_u8_range(args: &Value, key: &str, min: u8, max: u8) -> Result<Option<u8>, Value> {
    match args.get(key) {
        None => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) if n >= min as u64 && n <= max as u64 => Ok(Some(n as u8)),
            _ => Err(ipc_err("invalid", &format!("{key} must be {min}-{max}"))),
        },
    }
}

/// Optional boolean argument.
fn arg_bool(args: &Value, key: &str) -> Result<Option<bool>, Value> {
    match args.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_bool()
            .map(Some)
            .ok_or_else(|| ipc_err("invalid", &format!("{key} must be true or false"))),
    }
}

/// Optional `#RRGGBB` argument; empty or "auto" clears it back to the automatic color.
fn arg_rgb(args: &Value, key: &str) -> Result<Option<String>, Value> {
    let bad = || ipc_err("invalid", &format!("{key} must be #RRGGBB or auto"));
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() || t.eq_ignore_ascii_case("auto") {
                Ok(Some(String::new()))
            } else if model::parse_rgb_hex(t).is_some() {
                Ok(Some(t.to_string()))
            } else {
                Err(bad())
            }
        }
        Some(_) => Err(bad()),
    }
}

fn arg_i32(args: &Value, key: &str) -> Option<i32> {
    args.get(key)
        .and_then(Value::as_i64)
        .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

pub(crate) fn execute(app: &mut App, cmd: &str, args: &Value) -> (Value, Vec<Effect>) {
    let mut effects: Vec<Effect> = Vec::new();
    match cmd {
        "status" => {
            let area = default_area(app);
            (
                ipc_ok(json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "pid": std::process::id(),
                    "config": app.config_path.display().to_string(),
                    "fences": app.cfg.fences.len(),
                    "items": app.items.len(),
                    "free_icons": app.cfg.desktop_icons.len(),
                    "peek": app.peek,
                    "hotkey": app.hotkey,
                    "icons_hidden": app.icons_hidden,
                    "hide_desktop_icons": app.cfg.hide_desktop_icons,
                    "use_gpu": app.cfg.use_gpu,
                    "cpu_affinity": app.cfg.cpu_affinity,
                    "area": {"x": area.x, "y": area.y, "width": area.w, "height": area.h},
                })),
                effects,
            )
        }
        "fences.list" => {
            let list: Vec<Value> = app
                .cfg
                .fences
                .iter()
                .map(|f| fence_json(&app.cfg, f))
                .collect();
            (
                ipc_ok(json!({"count": list.len(), "fences": list})),
                effects,
            )
        }
        "fence.get" => {
            let id = match fence_arg_or_err(app, args) {
                Ok(id) => id,
                Err(e) => return (e, effects),
            };
            let f = app.cfg.find(id).cloned();
            match f {
                Some(f) => (ipc_ok(json!({"fence": fence_json(&app.cfg, &f)})), effects),
                None => (ipc_err("not_found", "Fence not found"), effects),
            }
        }
        "fence.create" => {
            let color = args.get("color").and_then(Value::as_str);
            if let Some(c) = color
                && !valid_color(c)
            {
                return (ipc_err("invalid", "Unknown color"), effects);
            }
            let area = default_area(app);
            let m = area_metrics(&app.cfg, &area);
            let x = arg_i32(args, "x").unwrap_or(area.x + area.w / 3);
            let y = arg_i32(args, "y").unwrap_or(area.y + area.h / 3);
            let width = arg_i32(args, "width");
            let height = arg_i32(args, "height");
            // Apply the requested size before placement, so the position is clamped against
            // the fence's real size and not the default panel size.
            let id = app.cfg.new_fence_in(x, y, width, height, &m, &area);
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty());
            if let Some(f) = app.cfg.find_mut(id) {
                if let Some(t) = title {
                    f.title = t.to_string();
                }
                if let Some(c) = color {
                    f.color = c.to_string();
                }
                clamp_fence_geometry(f, &m);
            }
            let f = app.cfg.find(id).cloned();
            effects.push(Effect::SaveConfig);
            effects.push(Effect::SyncWindows);
            match f {
                Some(f) => (ipc_ok(json!({"fence": fence_json(&app.cfg, &f)})), effects),
                None => (ipc_err("internal", "Fence was not created"), effects),
            }
        }
        "fence.update" => {
            let id = match fence_arg_or_err(app, args) {
                Ok(id) => id,
                Err(e) => return (e, effects),
            };
            let color = args.get("color").and_then(Value::as_str);
            if let Some(c) = color
                && !valid_color(c)
            {
                return (ipc_err("invalid", "Unknown color"), effects);
            }
            let opacity = match args.get("opacity") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::Number(n)) => match n.as_u64() {
                    Some(a) if a <= 255 => Some(Some(a as u8)),
                    _ => return (ipc_err("invalid", "opacity must be 0-255 or null"), effects),
                },
                Some(_) => return (ipc_err("invalid", "opacity must be 0-255 or null"), effects),
            };
            let m = area_metrics(&app.cfg, &default_area(app));
            let mut changed = false;
            if let Some(f) = app.cfg.find_mut(id) {
                if let Some(t) = args.get("title").and_then(Value::as_str) {
                    let t = t.trim();
                    if !t.is_empty() {
                        changed |= f.title != t;
                        f.title = t.to_string();
                    }
                }
                if let Some(c) = color {
                    changed |= f.color != c;
                    f.color = c.to_string();
                }
                if let Some(next) = opacity {
                    // A number sets this fence's own opacity; null clears it again.
                    changed |= f.opacity != next;
                    f.opacity = next;
                }
                if let Some(b) = args.get("locked").and_then(Value::as_bool) {
                    changed |= f.locked != b;
                    f.locked = b;
                }
                if let Some(b) = args.get("collapsed").and_then(Value::as_bool) {
                    changed |= f.collapsed != b;
                    f.collapsed = b;
                }
                let before = (f.x, f.y, f.width, f.height);
                if let Some(v) = arg_i32(args, "x") {
                    f.x = v;
                }
                if let Some(v) = arg_i32(args, "y") {
                    f.y = v;
                }
                if let Some(v) = arg_i32(args, "width") {
                    f.width = v;
                }
                if let Some(v) = arg_i32(args, "height") {
                    f.height = v;
                }
                clamp_fence_geometry(f, &m);
                changed |= before != (f.x, f.y, f.width, f.height);
            }
            if changed {
                effects.push(Effect::SaveConfig);
            }
            effects.push(Effect::Redraw(id));
            let f = app.cfg.find(id).cloned();
            match f {
                Some(f) => (
                    ipc_ok(json!({"fence": fence_json(&app.cfg, &f), "changed": changed})),
                    effects,
                ),
                None => (ipc_err("not_found", "Fence not found"), effects),
            }
        }
        "fence.delete" => {
            let id = match fence_arg_or_err(app, args) {
                Ok(id) => id,
                Err(e) => return (e, effects),
            };
            let area = default_area(app);
            let m = area_metrics(&app.cfg, &area);
            if !app.cfg.remove_fence(id, &app.items, &area, &m) {
                return (ipc_err("not_found", "Fence not found"), effects);
            }
            effects.push(Effect::SaveConfig);
            effects.push(Effect::SyncWindows);
            (ipc_ok(json!({"deleted": id})), effects)
        }
        "fence.sort" => {
            let id = match fence_arg_or_err(app, args) {
                Ok(id) => id,
                Err(e) => return (e, effects),
            };
            let by = args.get("by").and_then(Value::as_str).unwrap_or("name");
            let Some(kind) = model::SortKind::parse(by) else {
                return (
                    ipc_err("invalid", "Unknown sort key (use name, date, type or size)"),
                    effects,
                );
            };
            let desc = args.get("desc").and_then(Value::as_bool).unwrap_or(false);
            let changed = app.cfg.sort_fence_by(id, &app.items, kind, desc);
            app.reset_view(id);
            if changed {
                effects.push(Effect::SaveConfig);
            }
            effects.push(Effect::Redraw(id));
            let f = app.cfg.find(id).cloned();
            match f {
                Some(f) => (
                    ipc_ok(json!({"fence": fence_json(&app.cfg, &f), "changed": changed})),
                    effects,
                ),
                None => (ipc_err("not_found", "Fence not found"), effects),
            }
        }
        "item.list" => {
            if args.get("fence").is_some_and(|v| !v.is_null()) {
                let id = match fence_arg_or_err(app, args) {
                    Ok(id) => id,
                    Err(e) => return (e, effects),
                };
                let Some(f) = app.cfg.find(id) else {
                    return (ipc_err("not_found", "Fence not found"), effects);
                };
                let items: Vec<Value> = f
                    .items
                    .iter()
                    .filter_map(|k| app.items.iter().find(|i| &i.key == k))
                    .map(|i| item_json(app, i))
                    .collect();
                return (
                    ipc_ok(json!({"fence": id, "count": items.len(), "items": items})),
                    effects,
                );
            }
            let items: Vec<Value> = app.items.iter().map(|i| item_json(app, i)).collect();
            let free: Vec<Value> = app
                .cfg
                .desktop_icons
                .iter()
                .filter_map(|k| app.items.iter().find(|i| &i.key == k))
                .map(|i| item_json(app, i))
                .collect();
            (
                ipc_ok(json!({
                    "count": items.len(),
                    "items": items,
                    "free_icons": free,
                })),
                effects,
            )
        }
        "item.move" => {
            let Some(query) = args.get("item").and_then(Value::as_str) else {
                return (ipc_err("bad_request", "Missing item"), effects);
            };
            let Some(key) = resolve_item_in(&app.items, query) else {
                return (ipc_err("not_found", "Item not found"), effects);
            };
            // `to` is a fence id (number), a fence title, or the word "desktop".
            let to_val = args.get("to").filter(|v| !v.is_null()).cloned();
            let to_str = to_val
                .as_ref()
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if to_val.is_none()
                || (to_val.as_ref().is_some_and(Value::is_string) && to_str.is_empty())
            {
                return (
                    ipc_err(
                        "bad_request",
                        "Missing destination: a fence id/title or \"desktop\"",
                    ),
                    effects,
                );
            }
            let slot = args.get("slot").and_then(Value::as_u64).map(|v| v as usize);
            let from = app
                .cfg
                .fences
                .iter()
                .find(|f| f.items.iter().any(|k| k == &key))
                .map(|f| f.id);
            let is_free = app.cfg.desktop_icons.iter().any(|k| k == &key);
            let moved;
            if to_str.eq_ignore_ascii_case("desktop") {
                moved = from.is_some() && app.cfg.move_item_to_desktop(&key);
            } else {
                let target = to_val.as_ref().and_then(|v| find_fence_in(&app.cfg, v));
                let Some(target) = target else {
                    return (ipc_err("not_found", "Destination fence not found"), effects);
                };
                if from == Some(target) && slot.is_none() {
                    moved = false;
                } else if is_free {
                    moved =
                        app.cfg
                            .move_item_from_desktop(&key, target, slot.unwrap_or(usize::MAX));
                } else {
                    let end = app.cfg.find(target).map(|f| f.items.len()).unwrap_or(0);
                    moved = app.cfg.move_item(&key, target, slot.unwrap_or(end));
                }
            }
            if moved {
                effects.push(Effect::SaveConfig);
                effects.push(Effect::SyncWindows);
            }
            (
                ipc_ok(json!({"item": key, "moved": moved, "to": to_val})),
                effects,
            )
        }
        "organize" => {
            let area = default_area(app);
            let m = area_metrics(&app.cfg, &area);
            app.cfg.disabled_categories.clear();
            app.cfg.auto_organize(&app.items, &area, &m);
            effects.push(Effect::SaveConfig);
            effects.push(Effect::SyncWindows);
            let organized: usize = app.cfg.fences.iter().map(|f| f.items.len()).sum();
            (
                ipc_ok(json!({"fences": app.cfg.fences.len(), "organized": organized})),
                effects,
            )
        }
        "fence.lock_all" => {
            let locked = match args.get("locked") {
                None => true,
                Some(v) => match v.as_bool() {
                    Some(b) => b,
                    None => {
                        return (ipc_err("invalid", "locked must be true or false"), effects);
                    }
                },
            };
            let changed = app.cfg.set_all_locked(locked);
            if changed {
                effects.push(Effect::SaveConfig);
                effects.push(Effect::RedrawAll);
            }
            (
                ipc_ok(json!({
                    "locked": locked,
                    "changed": changed,
                    "count": app.cfg.fences.len(),
                })),
                effects,
            )
        }
        "look.get" => (ipc_ok(json!({"look": look_json(&app.cfg.look)})), effects),
        "look.set" => {
            // Apply a preset first, then individual fields, so one call can do both. Nothing
            // changes unless every argument is valid.
            let mut next = app.cfg.look.clone();
            if let Some(p) = args.get("preset") {
                let Some(name) = p.as_str() else {
                    return (ipc_err("invalid", "preset must be a string"), effects);
                };
                match model::Look::preset(name) {
                    Some(look) => next = look,
                    None => {
                        return (
                            ipc_err("invalid", "Unknown preset (use default, soft or bold)"),
                            effects,
                        );
                    }
                }
            }
            let parsed = (|| -> Result<(), Value> {
                if let Some(v) = arg_u8_range(args, "corner_radius", 0, 28)? {
                    next.corner_radius = v;
                }
                if let Some(v) = arg_u8_range(args, "icon_size", 24, 96)? {
                    next.icon_size = v;
                }
                if let Some(v) = arg_u8_range(args, "title_scale", 70, 160)? {
                    next.title_scale = v;
                }
                if let Some(v) = arg_u8_range(args, "label_scale", 70, 160)? {
                    next.label_scale = v;
                }
                if let Some(v) = arg_u8_range(args, "shadow_strength", 0, 100)? {
                    next.shadow_strength = v;
                }
                if let Some(v) = arg_u8_range(args, "sheen_strength", 0, 100)? {
                    next.sheen_strength = v;
                }
                if let Some(v) = arg_bool(args, "shadow")? {
                    next.shadow = v;
                }
                if let Some(v) = arg_bool(args, "sheen")? {
                    next.sheen = v;
                }
                if let Some(v) = arg_bool(args, "center_title")? {
                    next.center_title = v;
                }
                if let Some(v) = arg_bool(args, "show_labels")? {
                    next.show_labels = v;
                }
                if let Some(v) = arg_rgb(args, "title_color")? {
                    next.title_color = v;
                }
                if let Some(v) = arg_rgb(args, "border_color")? {
                    next.border_color = v;
                }
                Ok(())
            })();
            if let Err(e) = parsed {
                return (e, effects);
            }
            let changed = next != app.cfg.look;
            if changed {
                app.cfg.look = next;
                effects.push(Effect::SaveConfig);
                effects.push(Effect::RedrawAll);
            }
            (
                ipc_ok(json!({"look": look_json(&app.cfg.look), "changed": changed})),
                effects,
            )
        }
        "view.set" => {
            let state = args.get("state").and_then(Value::as_str).unwrap_or("");
            match state {
                "hide" => effects.extend(apply_peek(app, true)),
                "show" => effects.extend(apply_peek(app, false)),
                _ => {
                    return (ipc_err("invalid", "state must be hide or show"), effects);
                }
            }
            (ipc_ok(json!({"peek": app.peek})), effects)
        }
        _ => (
            ipc_err("unknown_command", &format!("Unknown command: {cmd}")),
            effects,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_arguments_are_validated_strictly() {
        let ok = json!({"corner_radius": 18, "shadow_strength": 100, "shadow": true});
        assert_eq!(arg_u8_range(&ok, "corner_radius", 0, 28), Ok(Some(18)));
        assert_eq!(arg_u8_range(&ok, "shadow_strength", 0, 100), Ok(Some(100)));
        assert!(arg_u8_range(&json!({"corner_radius": 29}), "corner_radius", 0, 28).is_err());
        assert!(arg_u8_range(&json!({"icon_size": 48.5}), "icon_size", 24, 96).is_err());
        assert_eq!(arg_bool(&ok, "shadow"), Ok(Some(true)));
        assert!(arg_bool(&json!({"shadow": 1}), "shadow").is_err());
        assert_eq!(
            arg_rgb(&json!({"title_color": "#FFD166"}), "title_color"),
            Ok(Some("#FFD166".to_string()))
        );
        assert_eq!(
            arg_rgb(&json!({"title_color": "auto"}), "title_color"),
            Ok(Some(String::new()))
        );
        assert!(arg_rgb(&json!({"border_color": "#12345"}), "border_color").is_err());
        assert!(arg_rgb(&json!({"border_color": 123}), "border_color").is_err());
        let look = model::Look::preset("soft").unwrap();
        let v = look_json(&look);
        assert_eq!(v["corner_radius"], 20);
        assert_eq!(v["shadow_strength"], 36);
    }

    #[test]
    fn item_and_fence_queries_resolve_by_name_and_title() {
        let items = vec![
            DesktopItem {
                key: r"C:\Users\me\Desktop\Browser.lnk".to_string(),
                name: "Browser".to_string(),
                is_dir: false,
                category: "shortcuts",
                ext: "lnk".to_string(),
                modified: 0,
                size: 10,
            },
            DesktopItem {
                key: r"C:\Users\me\Desktop\photo.png".to_string(),
                name: "photo.png".to_string(),
                is_dir: false,
                category: "media",
                ext: "png".to_string(),
                modified: 0,
                size: 20,
            },
        ];
        assert_eq!(
            resolve_item_in(&items, "browser").as_deref(),
            Some(items[0].key.as_str())
        );
        assert_eq!(
            resolve_item_in(&items, "photo.png").as_deref(),
            Some(items[1].key.as_str())
        );
        assert_eq!(
            resolve_item_in(&items, "pho").as_deref(),
            Some(items[1].key.as_str())
        );
        assert_eq!(resolve_item_in(&items, "zzz"), None);
        let mut cfg = Config::default();
        cfg.fences
            .push(Fence::new_empty(1, "Apps", 0, 0, 300, 200, "blue"));
        cfg.fences
            .push(Fence::new_empty(2, "Apps old", 0, 0, 300, 200, "blue"));
        cfg.fences
            .push(Fence::new_empty(3, "Work", 0, 0, 300, 200, "blue"));
        assert_eq!(find_fence_in(&cfg, &json!(3)), Some(3));
        assert_eq!(find_fence_in(&cfg, &json!("work")), Some(3));
        assert_eq!(find_fence_in(&cfg, &json!("Apps")), Some(1));
        // Ambiguous prefix resolves to nothing.
        assert_eq!(find_fence_in(&cfg, &json!("App")), None);
        assert_eq!(find_fence_in(&cfg, &json!("nope")), None);
    }

    #[test]
    fn item_paths_match_any_slash_style_and_letter_case() {
        let items = vec![DesktopItem {
            key: r"C:\Users\me\Desktop\photo.png".to_string(),
            name: "photo.png".to_string(),
            is_dir: false,
            category: "media",
            ext: "png".to_string(),
            modified: 0,
            size: 20,
        }];
        for query in [
            r"c:\users\ME\desktop\PHOTO.PNG",
            "C:/Users/me/Desktop/photo.png",
            "C:/Users//me/Desktop/photo.png",
            "\"C:/Users/me/Desktop/photo.png\"",
        ] {
            assert_eq!(
                resolve_item_in(&items, query).as_deref(),
                Some(items[0].key.as_str()),
                "query: {query}"
            );
        }
        assert_eq!(
            resolve_item_in(&items, "C:/Users/me/Desktop/other.png"),
            None
        );
    }

    #[test]
    fn geometry_clamp_caps_size_and_keeps_title_on_screen() {
        let m = Metrics::new(1.0);
        let mut f = Fence::new_empty(1, "T", 999_999, 999_999, 9000, 9000, "slate");
        clamp_fence_geometry(&mut f, &m);
        assert_eq!((f.width, f.height), (MAX_FENCE_W, MAX_FENCE_H));
        let vs = win::virtual_screen_rect();
        assert!(f.x < vs.x + vs.w);
        assert!(f.y < vs.y + vs.h);
        let mut tiny = Fence::new_empty(2, "T", -99_999, -99_999, 5, 5, "slate");
        clamp_fence_geometry(&mut tiny, &m);
        assert_eq!((tiny.width, tiny.height), (m.min_w, m.min_h));
        assert!(tiny.x + tiny.width >= vs.x);
        assert!(tiny.y >= vs.y);
    }
}
