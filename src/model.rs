//! Data model, desktop item categories, and all config mutations.
//! Everything here is pure (no Win32), so the behaviour is unit-tested.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::hotkey;
use crate::layout::{Metrics, Rect};
use crate::rules::Rule;

pub const CONFIG_VERSION: u32 = 1;

/// Accent colors: (key, menu label, 0xRRGGBB). The named colors are dark tinted glass: a
/// near-black base with the hue of the name, so white text reads on any wallpaper. "light"
/// is the bright frosted glass variant with dark text.
pub const COLORS: [(&str, &str, u32); 8] = [
    ("slate", "Slate", 0x16212F),
    ("blue", "Blue", 0x102A52),
    ("violet", "Violet", 0x241A52),
    ("emerald", "Emerald", 0x0D342A),
    ("amber", "Amber", 0x3A2A10),
    ("rose", "Rose", 0x3D1A28),
    ("cyan", "Cyan", 0x0E2F3A),
    ("light", "Light glass", 0xF1EDF7),
];

/// Default panel opacity for the named palette colors (0..=255): 84 % glass.
pub const DEFAULT_ALPHA: u8 = 0xD8;

/// Teal glass: deep teal at 43.5 % opacity (alpha 0x6F). The classic panel color.
pub const TEAL_GLASS: &str = "#6F438389";

/// Parse `#RRGGBB` (opaque) or `#AARRGGBB` (with alpha) into 0xAARRGGBB.
pub fn parse_hex_color(key: &str) -> Option<u32> {
    let hex = key.strip_prefix('#')?;
    if (hex.len() != 6 && hex.len() != 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Parse a strict `#RRGGBB` color (exactly six hex digits).
pub fn parse_rgb_hex(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

pub fn color_rgb(key: &str) -> u32 {
    if let Some(v) = parse_hex_color(key) {
        return v & 0x00FF_FFFF;
    }
    COLORS
        .iter()
        .find(|c| c.0 == key)
        .map(|c| c.2)
        .unwrap_or(COLORS[0].2)
}

/// Panel opacity (0..=255) for a color key; `#AARRGGBB` hex colors carry their own alpha.
pub fn color_alpha(key: &str) -> u8 {
    match parse_hex_color(key) {
        Some(v) if key.len() == 9 => ((v >> 24) & 0xFF) as u8,
        _ => DEFAULT_ALPHA,
    }
}

/// True when text on a panel of this color should be dark (the bright "light" glass and any
/// bright custom hex color). Uses the sRGB relative luminance of the panel base color.
pub fn is_light_color(key: &str) -> bool {
    let rgb = color_rgb(key);
    let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb & 0xFF) as f32 / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.6
}

/// Category keys in the order their fences are created.
pub const CATEGORY_ORDER: [&str; 5] = ["shortcuts", "folders", "documents", "media", "other"];

pub fn category_title(key: &str) -> &'static str {
    match key {
        "shortcuts" => "Apps",
        "folders" => "Folders",
        "documents" => "Documents",
        "media" => "Media",
        _ => "Other",
    }
}

pub fn category_color(key: &str) -> &'static str {
    match key {
        "shortcuts" => "blue",
        "folders" => "amber",
        "documents" => "emerald",
        "media" => "rose",
        _ => "violet",
    }
}

/// Which fence category a desktop item belongs to, from its file name and kind.
pub fn classify(file_name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "folders";
    }
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "lnk" | "url" | "appref-ms" | "website" | "exe" | "bat" | "cmd" | "msi" => "shortcuts",
        "txt" | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods"
        | "odp" | "rtf" | "md" | "csv" | "log" | "epub" | "one" | "json" | "xml" => "documents",
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff"
        | "mp3" | "wav" | "flac" | "m4a" | "ogg" | "mp4" | "mkv" | "mov" | "avi" | "webm"
        | "wmv" => "media",
        _ => "other",
    }
}

/// Name shown under the icon: shortcuts hide their `.lnk`/`.url` extension.
pub fn display_name(file_name: &str, is_dir: bool) -> String {
    if is_dir {
        return file_name.to_string();
    }
    let lower = file_name.to_ascii_lowercase();
    for ext in [".lnk", ".url", ".appref-ms", ".website"] {
        if lower.ends_with(ext) && file_name.len() > ext.len() {
            return file_name[..file_name.len() - ext.len()].to_string();
        }
    }
    file_name.to_string()
}

pub fn cmp_item_refs(a: &DesktopItem, b: &DesktopItem) -> std::cmp::Ordering {
    b.is_dir
        .cmp(&a.is_dir)
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

pub fn sort_items(items: &mut [DesktopItem]) {
    items.sort_by(cmp_item_refs);
}

/// One item on the user's desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopItem {
    /// Full path; also the stable key used in the config.
    pub key: String,
    pub name: String,
    pub is_dir: bool,
    pub category: &'static str,
    /// Lower-case file extension without the dot (empty for folders).
    pub ext: String,
    /// Last write time in seconds since the Unix epoch (0 when unknown).
    pub modified: u64,
    /// Size in bytes (0 for folders).
    pub size: u64,
}

/// Sort order for the icons inside a fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKind {
    Name,
    Date,
    Type,
    Size,
}

impl SortKind {
    pub fn parse(text: &str) -> Option<SortKind> {
        match text.to_ascii_lowercase().as_str() {
            "name" => Some(SortKind::Name),
            "date" | "modified" => Some(SortKind::Date),
            "type" | "kind" | "ext" => Some(SortKind::Type),
            "size" => Some(SortKind::Size),
            _ => None,
        }
    }

    /// Sort key for two items of the same kind (folders are always kept first).
    fn cmp_items(self, a: &DesktopItem, b: &DesktopItem) -> std::cmp::Ordering {
        match self {
            SortKind::Name => cmp_item_refs(a, b),
            SortKind::Date => a.modified.cmp(&b.modified).then_with(|| name_cmp(a, b)),
            SortKind::Size => a.size.cmp(&b.size).then_with(|| name_cmp(a, b)),
            SortKind::Type => a.ext.cmp(&b.ext).then_with(|| name_cmp(a, b)),
        }
    }
}

fn name_cmp(a: &DesktopItem, b: &DesktopItem) -> std::cmp::Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.name.cmp(&b.name))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fence {
    pub id: u64,
    pub title: String,
    pub x: i32,
    pub y: i32,
    /// Panel width in physical pixels.
    pub width: i32,
    /// Panel height when expanded (kept while collapsed).
    pub height: i32,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default = "default_color_key")]
    pub color: String,
    /// Panel opacity override for this fence (0..=255); `None` uses the global opacity
    /// setting, which in turn falls back to the color's own alpha.
    #[serde(default)]
    pub opacity: Option<u8>,
    #[serde(default)]
    pub locked: bool,
    /// `Some(category)` for fences that auto-organize keeps filled.
    #[serde(default)]
    pub auto_category: Option<String>,
    /// Item keys (full paths) in display order.
    #[serde(default)]
    pub items: Vec<String>,
}

fn default_color_key() -> String {
    "slate".to_string()
}

fn yes() -> bool {
    true
}

fn default_corner_radius() -> u8 {
    12
}

fn default_icon_size() -> u8 {
    48
}

fn default_text_scale() -> u8 {
    100
}

/// Appearance settings shared by all fences (the "Appearance" group in the settings window).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    /// Corner radius in logical pixels (0..=28); 0 gives square corners.
    #[serde(default = "default_corner_radius")]
    pub corner_radius: u8,
    /// Draw the soft drop shadow behind each fence.
    #[serde(default = "yes")]
    pub shadow: bool,
    /// Draw the glass sheen highlight from the top edge of each fence.
    #[serde(default = "yes")]
    pub sheen: bool,
    /// Icon edge length in logical pixels (24..=96); the default is 48.
    #[serde(default = "default_icon_size")]
    pub icon_size: u8,
    /// Title text size in percent of the default (70..=160).
    #[serde(default = "default_text_scale")]
    pub title_scale: u8,
    /// Icon label text size in percent of the default (70..=160).
    #[serde(default = "default_text_scale")]
    pub label_scale: u8,
    /// Center the title in the title bar; false aligns it to the left.
    #[serde(default = "yes")]
    pub center_title: bool,
    /// Show the icon labels under the icons.
    #[serde(default = "yes")]
    pub show_labels: bool,
    /// Title text color as `#RRGGBB`; empty follows the automatic ink for the panel.
    #[serde(default)]
    pub title_color: String,
    /// Border color as `#RRGGBB`; empty uses the default glass hairline.
    #[serde(default)]
    pub border_color: String,
    /// Drop shadow strength in percent (0..=100); the default is 52.
    #[serde(default = "default_shadow_strength")]
    pub shadow_strength: u8,
    /// Glass sheen strength in percent (0..=100); the default is 100.
    #[serde(default = "default_sheen_strength")]
    pub sheen_strength: u8,
}

fn default_shadow_strength() -> u8 {
    52
}

fn default_sheen_strength() -> u8 {
    100
}

impl Default for Look {
    fn default() -> Self {
        Look {
            corner_radius: 12,
            shadow: true,
            sheen: true,
            icon_size: 48,
            title_scale: 100,
            label_scale: 100,
            center_title: true,
            show_labels: true,
            title_color: String::new(),
            border_color: String::new(),
            shadow_strength: default_shadow_strength(),
            sheen_strength: default_sheen_strength(),
        }
    }
}

impl Look {
    /// Strict `#RRGGBB` title color; `None` keeps the automatic ink.
    pub fn title_rgb(&self) -> Option<u32> {
        parse_rgb_hex(&self.title_color)
    }

    /// Strict `#RRGGBB` border color; `None` keeps the default glass hairline.
    pub fn border_rgb(&self) -> Option<u32> {
        parse_rgb_hex(&self.border_color)
    }

    /// Drop shadow strength clamped to 0..=100 percent.
    pub fn shadow_pct(&self) -> u8 {
        self.shadow_strength.min(100)
    }

    /// Glass sheen strength clamped to 0..=100 percent.
    pub fn sheen_pct(&self) -> u8 {
        self.sheen_strength.min(100)
    }

    /// A named look preset: "default", "soft" or "bold".
    pub fn preset(name: &str) -> Option<Look> {
        match name {
            "default" => Some(Look::default()),
            "soft" => Some(Look {
                corner_radius: 20,
                shadow_strength: 36,
                sheen_strength: 80,
                ..Look::default()
            }),
            "bold" => Some(Look {
                corner_radius: 6,
                icon_size: 64,
                title_scale: 115,
                label_scale: 110,
                center_title: false,
                shadow_strength: 80,
                sheen_strength: 70,
                ..Look::default()
            }),
            _ => None,
        }
    }
    /// Corner radius clamped to 0..=28 logical pixels.
    pub fn radius(&self) -> u8 {
        self.corner_radius.min(28)
    }

    /// Icon edge length clamped to 24..=96 logical pixels.
    pub fn icon_px(&self) -> u8 {
        self.icon_size.clamp(24, 96)
    }

    /// Title text scale factor, clamped to 0.70..=1.60.
    pub fn title_factor(&self) -> f32 {
        self.title_scale.clamp(70, 160) as f32 / 100.0
    }

    /// Label text scale factor, clamped to 0.70..=1.60.
    pub fn label_factor(&self) -> f32 {
        self.label_scale.clamp(70, 160) as f32 / 100.0
    }
}

impl Fence {
    pub fn new_empty(
        id: u64,
        title: &str,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        color: &str,
    ) -> Self {
        Fence {
            id,
            title: title.to_string(),
            x,
            y,
            width,
            height,
            collapsed: false,
            color: color.to_string(),
            opacity: None,
            locked: false,
            auto_category: None,
            items: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub fences: Vec<Fence>,
    /// Hide Explorer's own desktop icons while RustFence runs.
    #[serde(default = "yes")]
    pub hide_desktop_icons: bool,
    /// Double-click on the empty desktop toggles quick-hide.
    #[serde(default = "yes")]
    pub double_click_peek: bool,
    /// Paint the panel backdrop and shadow on the GPU. Off by default.
    #[serde(default)]
    pub use_gpu: bool,
    /// Restrict the process to this logical processor; `None` uses every CPU.
    #[serde(default)]
    pub cpu_affinity: Option<u32>,
    /// Items that are shown as free icons on the desktop (not inside a fence).
    #[serde(default)]
    pub desktop_icons: Vec<String>,
    /// Screen cell positions for free desktop icons (set by the user).
    /// Icons without an entry are placed on the first free grid cell.
    #[serde(default)]
    pub free_positions: BTreeMap<String, (i32, i32)>,
    /// Auto categories the user removed; auto-organize does not recreate them.
    #[serde(default)]
    pub disabled_categories: Vec<String>,
    /// Panel opacity override (0..=255) for every fence; `None` uses each color's own alpha.
    #[serde(default)]
    pub opacity: Option<u8>,
    /// Appearance of all fences: corner radius, shadow, sheen, icon and text sizes.
    #[serde(default)]
    pub look: Look,
    #[serde(default)]
    pub next_id: u64,
    /// Global show/hide hotkey as text, for example `Ctrl+Alt+Space`.
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// User rules that send matching desktop items into named fences.
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default = "default_next_rule_id")]
    pub next_rule_id: u64,
}

fn default_hotkey() -> String {
    hotkey::DEFAULT.to_string()
}

fn default_next_rule_id() -> u64 {
    1
}

impl Default for Config {
    fn default() -> Self {
        Config {
            version: CONFIG_VERSION,
            fences: Vec::new(),
            hide_desktop_icons: true,
            double_click_peek: true,
            use_gpu: false,
            cpu_affinity: None,
            desktop_icons: Vec::new(),
            free_positions: BTreeMap::new(),
            disabled_categories: Vec::new(),
            opacity: None,
            look: Look::default(),
            next_id: 1,
            hotkey: default_hotkey(),
            rules: Vec::new(),
            next_rule_id: 1,
        }
    }
}

pub fn load_config(path: &Path) -> Config {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::default();
    };
    match parse_config(&text) {
        Ok(cfg) => cfg,
        Err(_) => {
            // Keep the unreadable file for the user instead of overwriting it silently.
            let backup = path.with_extension("json.bak");
            let _ = std::fs::rename(path, backup);
            Config::default()
        }
    }
}

/// Read the config without side effects: an unreadable file is neither renamed nor
/// overwritten. Used by read-only diagnostics.
pub fn load_config_readonly(path: &Path) -> Config {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::default();
    };
    parse_config(&text).unwrap_or_default()
}

/// Text editors such as Notepad can save JSON with a UTF-8 byte-order mark. Ignore it.
fn strip_bom(text: &str) -> &str {
    text.trim_start_matches('\u{feff}')
}

/// Parse config text, normalise old or hand-edited values and return a ready config.
pub fn parse_config(text: &str) -> Result<Config, String> {
    let mut cfg: Config =
        serde_json::from_str(strip_bom(text)).map_err(|e| format!("invalid config: {e}"))?;
    cfg.normalize_loaded();
    Ok(cfg)
}

/// Read an exported layout/config file for import.
pub fn import_config(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse_config(&text)
}

/// Folder with rolling automatic backups of the config file.
pub fn backups_dir(path: &Path) -> std::path::PathBuf {
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
}

const BACKUP_KEEP: usize = 5;
const BACKUP_INTERVAL_SECS: u64 = 3600;

/// Copy the existing config to the backups folder at most once per hour, keeping 5 copies.
fn maybe_backup_config(path: &Path) {
    if !path.is_file() {
        return;
    }
    let dir = backups_dir(path);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut backups: Vec<(u64, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.starts_with("config-") || p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let stamp = name
            .trim_start_matches("config-")
            .trim_end_matches(".json")
            .parse::<u64>()
            .unwrap_or(0);
        backups.push((stamp, p));
    }
    backups.sort_by_key(|(stamp, _)| *stamp);
    if let Some((newest, _)) = backups.last()
        && now.saturating_sub(*newest) < BACKUP_INTERVAL_SECS
    {
        return;
    }
    let target = dir.join(format!("config-{now}.json"));
    if std::fs::copy(path, &target).is_err() {
        return;
    }
    backups.push((now, target));
    backups.sort_by_key(|(stamp, _)| *stamp);
    while backups.len() > BACKUP_KEEP {
        let (_, old) = backups.remove(0);
        let _ = std::fs::remove_file(old);
    }
}

/// Write config JSON to any path atomically, without creating automatic backups.
pub fn write_config_file(path: &Path, cfg: &Config) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = serde_json::to_string_pretty(cfg).map_err(std::io::Error::other)?;
    text.push('\n');
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Save the live config. The old file is copied to the backups folder first (at most hourly).
pub fn save_config(path: &Path, cfg: &Config) -> std::io::Result<()> {
    maybe_backup_config(path);
    write_config_file(path, cfg)
}

/// Width and height that fit `n` icons comfortably, capped to the work area.
pub fn fit_size_for_count(n: usize, m: &Metrics, area: &Rect) -> (i32, i32) {
    let max_cols_area = (((area.w - 2 * m.margin - 2 * m.pad_x) / m.cell_w).max(2)) as usize;
    let max_rows = (((area.h - 2 * m.margin - m.title_h - m.pad_top - m.pad_bottom) / m.cell_h)
        .max(1)) as usize;
    let wanted = if n == 0 {
        2
    } else {
        (n as f32).sqrt().ceil() as usize
    };
    let cols = wanted.clamp(2, 5).min(max_cols_area);
    let rows = if n == 0 {
        1
    } else {
        n.div_ceil(cols).clamp(1, max_rows)
    };
    (
        cols as i32 * m.cell_w + 2 * m.pad_x,
        m.title_h + m.pad_top + rows as i32 * m.cell_h + m.pad_bottom,
    )
}

/// Find a free spot for a new fence inside the work area.
pub fn place_new_fence(fences: &[Fence], area: &Rect, w: i32, h: i32, m: &Metrics) -> (i32, i32) {
    let left = area.x + m.margin;
    let top = area.y + m.margin;
    let right = area.x + area.w - m.margin - w;
    let bottom = area.y + area.h - m.margin - h;
    let mut x = left;
    let mut y = top;
    if right < left || bottom < top {
        // Fence is larger than the free area: just park it inside the work area.
        return (
            (area.x + area.w - w).max(area.x),
            (area.y + area.h - h).max(area.y),
        );
    }
    for _ in 0..256 {
        let candidate = Rect::new(x, y, w, h);
        let hit = fences.iter().find(|f| {
            let ph = if f.collapsed {
                m.collapsed_h
            } else {
                f.height.max(m.min_h)
            };
            Rect::new(f.x, f.y, f.width, ph).intersects(&candidate)
        });
        match hit {
            None => return (x, y),
            Some(f) => {
                let nx = f.x + f.width + m.gap;
                if nx <= right {
                    x = nx;
                } else {
                    x = left;
                    let next_y = f.y + f.height.max(m.min_h) + m.gap;
                    y = if next_y > bottom { bottom } else { next_y };
                }
            }
        }
    }
    (x.clamp(left, right), y.clamp(top, bottom))
}

fn default_fences(
    items: &[DesktopItem],
    area: &Rect,
    m: &Metrics,
    next_seq: &mut u64,
) -> Vec<Fence> {
    let mut out: Vec<Fence> = Vec::new();
    for cat in CATEGORY_ORDER {
        let mut members: Vec<&DesktopItem> = items.iter().filter(|i| i.category == cat).collect();
        if members.is_empty() {
            continue;
        }
        members.sort_by(|a, b| cmp_item_refs(a, b));
        let (w, h) = fit_size_for_count(members.len(), m, area);
        let (x, y) = place_new_fence(&out, area, w, h, m);
        let id = *next_seq;
        *next_seq += 1;
        let mut f = Fence::new_empty(id, category_title(cat), x, y, w, h, category_color(cat));
        f.auto_category = Some(cat.to_string());
        f.items = members.iter().map(|i| i.key.clone()).collect();
        out.push(f);
    }
    out
}

impl Config {
    pub fn allocate_id(&mut self) -> u64 {
        let max_existing = self.fences.iter().map(|f| f.id).max().unwrap_or(0);
        let id = self.next_id.max(max_existing + 1).max(1);
        self.next_id = id + 1;
        id
    }

    pub fn allocate_rule_id(&mut self) -> u64 {
        let max_existing = self.rules.iter().map(|r| r.id).max().unwrap_or(0);
        let id = self.next_rule_id.max(max_existing + 1).max(1);
        self.next_rule_id = id + 1;
        id
    }

    /// Repair values from old or hand-edited configs: valid hotkey, normalised rules and IDs.
    pub fn normalize_loaded(&mut self) {
        if self.version == 0 {
            self.version = CONFIG_VERSION;
        }
        self.hotkey =
            hotkey::canonical(&self.hotkey).unwrap_or_else(|| hotkey::DEFAULT.to_string());
        let mut used: HashSet<u64> = HashSet::new();
        let mut next = self.next_rule_id.max(1);
        let mut max = 0u64;
        for r in &mut self.rules {
            r.normalize();
            if r.id == 0 || !used.insert(r.id) {
                let id = next.max(max + 1).max(1);
                r.id = id;
                next = id + 1;
                used.insert(id);
            }
            max = max.max(r.id);
        }
        self.next_rule_id = next.max(max + 1);
        let max_fence = self.fences.iter().map(|f| f.id).max().unwrap_or(0);
        if self.next_id <= max_fence {
            self.next_id = max_fence + 1;
        }
    }

    /// Panel opacity for a fence color: the user's override, clamped so a fence never becomes
    /// invisible, or the color's own alpha.
    pub fn panel_opacity(&self, color: &str) -> u8 {
        match self.opacity {
            Some(a) => a.clamp(32, 255),
            None => color_alpha(color),
        }
    }

    /// Panel opacity for a fence: its own override, else the global override, else the
    /// color's own alpha. The result is clamped so a fence never becomes invisible.
    pub fn fence_opacity(&self, f: &Fence) -> u8 {
        match f.opacity {
            Some(a) => a.clamp(32, 255),
            None => self.panel_opacity(&f.color),
        }
    }

    pub fn find(&self, id: u64) -> Option<&Fence> {
        self.fences.iter().find(|f| f.id == id)
    }

    pub fn find_mut(&mut self, id: u64) -> Option<&mut Fence> {
        self.fences.iter_mut().find(|f| f.id == id)
    }

    /// Set the lock on every fence at once. Returns true if any fence changed.
    pub fn set_all_locked(&mut self, locked: bool) -> bool {
        let mut changed = false;
        for f in &mut self.fences {
            changed |= f.locked != locked;
            f.locked = locked;
        }
        changed
    }

    /// First run (or no fences left): create the category fences for the current desktop.
    pub fn ensure_initialized(&mut self, items: &[DesktopItem], area: &Rect, m: &Metrics) -> bool {
        if !self.fences.is_empty() {
            return false;
        }
        let mut seq = 1u64;
        self.fences = default_fences(items, area, m, &mut seq);
        self.next_id = self.next_id.max(seq);
        let disabled = self.disabled_categories.clone();
        self.fences
            .retain(|f| !matches!(&f.auto_category, Some(c) if disabled.contains(c)));
        self.sync_items(items);
        true
    }

    /// Drop items that no longer exist and place new desktop items in a matching fence.
    /// When no category fences exist (custom layouts), new items appear as
    /// free icons on the desktop instead.
    pub fn sync_items(&mut self, items: &[DesktopItem]) -> bool {
        let known: HashSet<&str> = items.iter().map(|i| i.key.as_str()).collect();
        let mut seen: HashSet<String> = HashSet::new();
        let mut changed = false;
        for f in &mut self.fences {
            let before = f.items.len();
            f.items
                .retain(|k| known.contains(k.as_str()) && seen.insert(k.clone()));
            if f.items.len() != before {
                changed = true;
            }
        }
        let before = self.desktop_icons.len();
        self.desktop_icons
            .retain(|k| known.contains(k.as_str()) && seen.insert(k.clone()));
        if self.desktop_icons.len() != before {
            changed = true;
        }
        let free_now: HashSet<String> = self.desktop_icons.iter().cloned().collect();
        let before = self.free_positions.len();
        self.free_positions.retain(|k, _| free_now.contains(k));
        if self.free_positions.len() != before {
            changed = true;
        }
        for item in items {
            if seen.contains(&item.key) {
                continue;
            }
            let mut target = None;
            for rule in &self.rules {
                if !rule.matches(item) {
                    continue;
                }
                let marker = format!("rule:{}", rule.id);
                if let Some(idx) = self
                    .fences
                    .iter()
                    .position(|f| f.auto_category.as_deref() == Some(marker.as_str()))
                    .or_else(|| {
                        self.fences
                            .iter()
                            .position(|f| f.title.eq_ignore_ascii_case(rule.fence.trim()))
                    })
                {
                    target = Some(idx);
                    break;
                }
            }
            let target = target
                .or_else(|| {
                    self.fences
                        .iter()
                        .position(|f| f.auto_category.as_deref() == Some(item.category))
                })
                .or_else(|| {
                    self.fences
                        .iter()
                        .position(|f| f.auto_category.as_deref() == Some("other"))
                })
                .or_else(|| self.fences.iter().position(|f| f.auto_category.is_some()));
            match target {
                Some(idx) => self.fences[idx].items.push(item.key.clone()),
                None => self.desktop_icons.push(item.key.clone()),
            }
            seen.insert(item.key.clone());
            changed = true;
        }
        changed
    }

    /// Redistribute items into rule fences and category fences and refit their sizes.
    /// Rules win over categories. Items in custom fences stay where the user put them unless
    /// a rule claims them; a custom fence named by a rule receives the matching items.
    pub fn auto_organize(&mut self, items: &[DesktopItem], area: &Rect, m: &Metrics) -> bool {
        let known: HashSet<&str> = items.iter().map(|i| i.key.as_str()).collect();
        let mut changed = false;
        let mut seen: HashSet<String> = HashSet::new();
        for f in &mut self.fences {
            let before = f.items.len();
            f.items
                .retain(|k| known.contains(k.as_str()) && seen.insert(k.clone()));
            if f.items.len() != before {
                changed = true;
            }
        }
        if !self.desktop_icons.is_empty() || !self.free_positions.is_empty() {
            // Auto-organize takes the free desktop icons into the fences.
            self.desktop_icons.clear();
            self.free_positions.clear();
            changed = true;
        }

        // First assign items to rules, in rule order. A missing target fence is created.
        let rules = self.rules.clone();
        let mut rule_assigned: HashSet<String> = HashSet::new();
        let mut rule_fence_keys: HashMap<u64, Vec<String>> = HashMap::new();
        for rule in &rules {
            let title = rule.fence.trim();
            if title.is_empty() {
                continue;
            }
            let marker = format!("rule:{}", rule.id);
            let target_idx = self
                .fences
                .iter()
                .position(|f| f.auto_category.as_deref() == Some(marker.as_str()))
                .or_else(|| {
                    self.fences
                        .iter()
                        .position(|f| f.title.eq_ignore_ascii_case(title))
                });
            let idx = match target_idx {
                Some(idx) => idx,
                None => {
                    let (w, h) = fit_size_for_count(0, m, area);
                    let (x, y) = place_new_fence(&self.fences, area, w, h, m);
                    let id = self.allocate_id();
                    let mut f = Fence::new_empty(id, title, x, y, w, h, category_color("other"));
                    f.auto_category = Some(marker);
                    self.fences.push(f);
                    changed = true;
                    self.fences.len() - 1
                }
            };
            let target_id = self.fences[idx].id;
            let entry = rule_fence_keys.entry(target_id).or_default();
            for item in items {
                if rule.matches(item)
                    && !rule_assigned.contains(&item.key)
                    && !entry.contains(&item.key)
                {
                    rule_assigned.insert(item.key.clone());
                    entry.push(item.key.clone());
                }
            }
        }

        // Rule matches win over old fence membership; custom items not claimed stay put.
        if !rule_assigned.is_empty() {
            for f in &mut self.fences {
                let before = f.items.len();
                f.items.retain(|k| !rule_assigned.contains(k));
                if f.items.len() != before {
                    changed = true;
                }
            }
        }
        let custom_keys: HashSet<String> = self
            .fences
            .iter()
            .filter(|f| f.auto_category.is_none())
            .flat_map(|f| f.items.iter().cloned())
            .collect();

        for cat in CATEGORY_ORDER {
            if self.disabled_categories.iter().any(|c| c == cat) {
                continue;
            }
            let mut members: Vec<&DesktopItem> = items
                .iter()
                .filter(|i| {
                    (i.category == cat
                        || (cat == "other"
                            && self
                                .disabled_categories
                                .iter()
                                .any(|c| c.as_str() == i.category)))
                        && !custom_keys.contains(&i.key)
                        && !rule_assigned.contains(&i.key)
                })
                .collect();
            members.sort_by(|a, b| cmp_item_refs(a, b));
            let keys: Vec<String> = members.iter().map(|i| i.key.clone()).collect();
            let exists_idx = self
                .fences
                .iter()
                .position(|f| f.auto_category.as_deref() == Some(cat));
            if keys.is_empty() && exists_idx.is_none() {
                continue;
            }
            if let Some(idx) = exists_idx {
                let fid = self.fences[idx].id;
                let rule_keys = rule_fence_keys.remove(&fid).unwrap_or_default();
                let mut combined = rule_keys;
                for k in keys {
                    if !combined.contains(&k) {
                        combined.push(k);
                    }
                }
                let (w, h) = fit_size_for_count(combined.len(), m, area);
                let f = &mut self.fences[idx];
                if f.items != combined {
                    f.items = combined;
                    changed = true;
                }
                if f.width != w || f.height != h {
                    f.width = w;
                    f.height = h;
                    changed = true;
                }
            } else {
                let (w, h) = fit_size_for_count(keys.len(), m, area);
                let (x, y) = place_new_fence(&self.fences, area, w, h, m);
                let id = self.allocate_id();
                let mut f =
                    Fence::new_empty(id, category_title(cat), x, y, w, h, category_color(cat));
                f.auto_category = Some(cat.to_string());
                f.items = keys;
                self.fences.push(f);
                changed = true;
            }
        }

        // Rule-created fences (and custom fences named by a rule) get their rule items.
        let remaining: Vec<(u64, Vec<String>)> = rule_fence_keys.into_iter().collect();
        for (fid, keys) in remaining {
            let Some(idx) = self.fences.iter().position(|f| f.id == fid) else {
                continue;
            };
            if self.fences[idx].auto_category.is_none() {
                let mut next_items = self.fences[idx].items.clone();
                for k in keys {
                    if !next_items.contains(&k) {
                        next_items.push(k);
                    }
                }
                if self.fences[idx].items != next_items {
                    self.fences[idx].items = next_items;
                    changed = true;
                }
            } else {
                let len = keys.len();
                let f = &mut self.fences[idx];
                if f.items != keys {
                    f.items = keys;
                    changed = true;
                }
                let (w, h) = fit_size_for_count(len, m, area);
                if f.width != w || f.height != h {
                    f.width = w;
                    f.height = h;
                    changed = true;
                }
            }
        }
        // Pick up items that were released by removed or disabled category fences.
        changed |= self.sync_items(items);
        changed
    }

    /// Delete a fence and rehome its items.
    pub fn remove_fence(
        &mut self,
        id: u64,
        items: &[DesktopItem],
        area: &Rect,
        m: &Metrics,
    ) -> bool {
        let Some(pos) = self.fences.iter().position(|f| f.id == id) else {
            return false;
        };
        let removed = self.fences.remove(pos);
        if let Some(cat) = removed.auto_category {
            if let Some(rid) = cat
                .strip_prefix("rule:")
                .and_then(|s| s.parse::<u64>().ok())
            {
                self.rules.retain(|r| r.id != rid);
                self.sync_items(items);
            } else {
                if !self.disabled_categories.contains(&cat) {
                    self.disabled_categories.push(cat);
                }
                self.auto_organize(items, area, m);
            }
        } else {
            // A custom fence releases its icons back to the desktop.
            for key in removed.items {
                self.free_positions.remove(&key);
                if !self.desktop_icons.contains(&key) {
                    self.desktop_icons.push(key);
                }
            }
        }
        true
    }

    /// Sort one fence's items by `kind`. Folders stay first; `desc` reverses the order
    /// within the folders and within the files, with names ascending as the tie-breaker.
    pub fn sort_fence_by(
        &mut self,
        id: u64,
        items: &[DesktopItem],
        kind: SortKind,
        desc: bool,
    ) -> bool {
        let map: HashMap<&str, &DesktopItem> = items.iter().map(|i| (i.key.as_str(), i)).collect();
        let Some(f) = self.find_mut(id) else {
            return false;
        };
        let before = f.items.clone();
        f.items
            .sort_by(|a, b| match (map.get(a.as_str()), map.get(b.as_str())) {
                (Some(ia), Some(ib)) => {
                    let key = kind.cmp_items(ia, ib);
                    let key = if desc { key.reverse() } else { key };
                    ib.is_dir
                        .cmp(&ia.is_dir)
                        .then(key)
                        .then_with(|| name_cmp(ia, ib))
                }
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.cmp(b),
            });
        f.items != before
    }

    /// Move an item to `to_fence` at insertion `slot` (counted before removal when the
    /// item stays in the same fence). Returns true when the order changed.
    pub fn move_item(&mut self, key: &str, to_fence: u64, slot: usize) -> bool {
        let Some(from_pos) = self
            .fences
            .iter()
            .position(|f| f.items.iter().any(|k| k == key))
        else {
            return false;
        };
        let Some(to_pos) = self.fences.iter().position(|f| f.id == to_fence) else {
            return false;
        };
        let from_id = self.fences[from_pos].id;
        let from_index = self.fences[from_pos]
            .items
            .iter()
            .position(|k| k == key)
            .unwrap_or(0);
        if from_id == to_fence {
            let f = &mut self.fences[from_pos];
            f.items.remove(from_index);
            let insert = if slot > from_index { slot - 1 } else { slot };
            let insert = insert.min(f.items.len());
            f.items.insert(insert, key.to_string());
            insert != from_index
        } else {
            self.fences[from_pos].items.remove(from_index);
            let f = &mut self.fences[to_pos];
            let insert = slot.min(f.items.len());
            f.items.insert(insert, key.to_string());
            true
        }
    }

    /// Move a free desktop icon into `to_fence` at insertion `slot`.
    pub fn move_item_from_desktop(&mut self, key: &str, to_fence: u64, slot: usize) -> bool {
        let Some(pos) = self.desktop_icons.iter().position(|k| k == key) else {
            return false;
        };
        let Some(to_pos) = self.fences.iter().position(|f| f.id == to_fence) else {
            return false;
        };
        self.desktop_icons.remove(pos);
        self.free_positions.remove(key);
        let f = &mut self.fences[to_pos];
        let insert = slot.min(f.items.len());
        f.items.insert(insert, key.to_string());
        true
    }

    /// Move an icon out of its fence and onto the free desktop. It gets the first free grid
    /// cell because any stored position is dropped.
    pub fn move_item_to_desktop(&mut self, key: &str) -> bool {
        let Some(fidx) = self
            .fences
            .iter()
            .position(|f| f.items.iter().any(|k| k == key))
        else {
            return false;
        };
        self.fences[fidx].items.retain(|k| k != key);
        if !self.desktop_icons.iter().any(|k| k == key) {
            self.desktop_icons.push(key.to_string());
        }
        self.free_positions.remove(key);
        true
    }

    /// Remember the cell where the user put the free desktop icon `key`. Returns true when
    /// the icon is on the free desktop and its stored position changed.
    pub fn set_free_position(&mut self, key: &str, pos: (i32, i32)) -> bool {
        if !self.desktop_icons.iter().any(|k| k == key) {
            return false;
        }
        if self.free_positions.get(key) == Some(&pos) {
            return false;
        }
        self.free_positions.insert(key.to_string(), pos);
        true
    }

    /// Add an empty custom fence. Optional `width`/`height` replace the default panel size;
    /// the final rectangle is clamped inside `area` so the whole fence stays visible.
    pub fn new_fence_in(
        &mut self,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
        m: &Metrics,
        area: &Rect,
    ) -> u64 {
        let w = width.unwrap_or(3 * m.cell_w + 2 * m.pad_x).max(m.min_w);
        let h = height
            .unwrap_or(m.title_h + m.pad_top + 2 * m.cell_h + m.pad_bottom)
            .max(m.min_h);
        let x = x.clamp(area.x, (area.x + area.w - w).max(area.x));
        let y = y.clamp(area.y, (area.y + area.h - h).max(area.y));
        let palette = ["violet", "emerald", "amber", "rose", "cyan", "blue"];
        let color = palette[(self.fences.len()) % palette.len()];
        let id = self.allocate_id();
        self.fences
            .push(Fence::new_empty(id, "New fence", x, y, w, h, color));
        id
    }

    /// Add an empty custom fence with the default panel size (clamped inside `area`).
    pub fn new_fence_at(&mut self, x: i32, y: i32, m: &Metrics, area: &Rect) -> u64 {
        self.new_fence_in(x, y, None, None, m, area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::RuleKind;

    fn item(path: &str, name: &str, is_dir: bool) -> DesktopItem {
        DesktopItem {
            key: path.to_string(),
            name: name.to_string(),
            is_dir,
            category: classify(name, is_dir),
            ext: String::new(),
            modified: 0,
            size: 0,
        }
    }

    fn ext_item(key: &str, file_name: &str, is_dir: bool) -> DesktopItem {
        DesktopItem {
            key: key.to_string(),
            name: display_name(file_name, is_dir),
            is_dir,
            category: classify(file_name, is_dir),
            ext: String::new(),
            modified: 0,
            size: 0,
        }
    }

    #[test]
    fn set_all_locked_locks_and_unlocks_every_fence() {
        let fence = |id: u64, locked: bool| Fence {
            id,
            title: format!("Fence {id}"),
            x: 0,
            y: 0,
            width: 200,
            height: 200,
            collapsed: false,
            color: "slate".to_string(),
            opacity: None,
            locked,
            auto_category: None,
            items: Vec::new(),
        };
        let mut cfg = Config {
            fences: vec![fence(1, true), fence(2, false), fence(3, false)],
            ..Config::default()
        };
        assert!(cfg.set_all_locked(true));
        assert!(cfg.fences.iter().all(|f| f.locked));
        assert!(!cfg.set_all_locked(true));
        assert!(cfg.set_all_locked(false));
        assert!(cfg.fences.iter().all(|f| !f.locked));
    }

    #[test]
    fn sorting_by_date_size_and_type_keeps_folders_first() {
        let mut items = item_set();
        // Give the files distinct dates, sizes and extensions.
        for it in &mut items {
            it.ext = it
                .name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
        }
        let mut cfg = Config::default();
        cfg.fences
            .push(Fence::new_empty(1, "F", 0, 0, 300, 200, "slate"));
        cfg.fences[0].items = items.iter().map(|i| i.key.clone()).collect();
        let set = |items: &mut Vec<DesktopItem>, key: &str, modified: u64, size: u64| {
            if let Some(i) = items.iter_mut().find(|i| i.key == key) {
                i.modified = modified;
                i.size = size;
            }
        };
        set(&mut items, "/d/Browser.lnk", 30, 10);
        set(&mut items, "/d/Editor.lnk", 10, 50);
        set(&mut items, "/d/notes.txt", 20, 30);
        set(&mut items, "/d/photo.png", 40, 20);
        set(&mut items, "/d/archive.zip", 5, 40);
        assert!(cfg.sort_fence_by(1, &items, SortKind::Date, false));
        let names = |cfg: &Config| -> Vec<String> {
            cfg.fences[0]
                .items
                .iter()
                .map(|k| items.iter().find(|i| &i.key == k).unwrap().name.clone())
                .collect()
        };
        assert_eq!(
            names(&cfg),
            vec![
                "Projects",
                "archive.zip",
                "Editor",
                "notes.txt",
                "Browser",
                "photo.png"
            ]
        );
        cfg.sort_fence_by(1, &items, SortKind::Date, true);
        assert_eq!(names(&cfg)[0], "Projects");
        assert_eq!(names(&cfg)[1], "photo.png");
        cfg.sort_fence_by(1, &items, SortKind::Size, false);
        assert_eq!(
            &names(&cfg)[1..],
            &["Browser", "photo.png", "notes.txt", "archive.zip", "Editor"]
        );
        cfg.sort_fence_by(1, &items, SortKind::Type, false);
        let exts: Vec<String> = cfg.fences[0]
            .items
            .iter()
            .map(|k| items.iter().find(|i| &i.key == k).unwrap().ext.clone())
            .collect();
        assert_eq!(exts[0], "");
        assert!(exts[1..].windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(SortKind::parse("Date"), Some(SortKind::Date));
        assert_eq!(SortKind::parse("nope"), None);
    }

    fn area() -> Rect {
        Rect::new(0, 0, 1920, 1040)
    }

    fn item_set() -> Vec<DesktopItem> {
        vec![
            ext_item("/d/Browser.lnk", "Browser.lnk", false),
            ext_item("/d/Editor.lnk", "Editor.lnk", false),
            ext_item("/d/notes.txt", "notes.txt", false),
            ext_item("/d/photo.png", "photo.png", false),
            ext_item("/d/Projects", "Projects", true),
            ext_item("/d/archive.zip", "archive.zip", false),
        ]
    }

    #[test]
    fn classification_by_extension_and_kind() {
        assert_eq!(classify("Discord.lnk", false), "shortcuts");
        assert_eq!(classify("Fortnite.url", false), "shortcuts");
        assert_eq!(classify("Game.exe", false), "shortcuts");
        assert_eq!(classify("Projects", true), "folders");
        assert_eq!(classify("report.PDF", false), "documents");
        assert_eq!(classify("clip.mp4", false), "media");
        assert_eq!(classify("archive.zip", false), "other");
        assert_eq!(classify("noext", false), "other");
    }

    #[test]
    fn display_names_hide_shortcut_extensions() {
        assert_eq!(display_name("Discord.lnk", false), "Discord");
        assert_eq!(display_name("Site.URL", false), "Site");
        assert_eq!(display_name("photo.png", false), "photo.png");
        assert_eq!(display_name("Folder.lnk", true), "Folder.lnk");
        assert_eq!(display_name(".lnk", false), ".lnk");
    }

    #[test]
    fn sort_kind_names_parse() {
        assert_eq!(SortKind::parse("size"), Some(SortKind::Size));
        assert_eq!(SortKind::parse("TYPE"), Some(SortKind::Type));
        assert_eq!(SortKind::parse("nope"), None);
    }

    #[test]
    fn sorting_puts_folders_first_then_names() {
        let mut items = item_set();
        sort_items(&mut items);
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Projects",
                "archive.zip",
                "Browser",
                "Editor",
                "notes.txt",
                "photo.png"
            ]
        );
    }

    #[test]
    fn first_run_creates_non_overlapping_fences_for_every_item() {
        let m = Metrics::new(1.0);
        let items = item_set();
        let mut cfg = Config::default();
        assert!(cfg.ensure_initialized(&items, &area(), &m));
        let titles: Vec<&str> = cfg.fences.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["Apps", "Folders", "Documents", "Media", "Other"]
        );
        let mut all: Vec<&str> = cfg
            .fences
            .iter()
            .flat_map(|f| f.items.iter().map(|s| s.as_str()))
            .collect();
        all.sort();
        let mut expected: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        expected.sort();
        assert_eq!(all, expected);
        for f in &cfg.fences {
            assert!(
                f.x >= area().x + m.margin && f.y >= area().y + m.margin,
                "{f:?}"
            );
            assert!(
                f.x + f.width <= area().right() - m.margin || f.width > area().w,
                "{f:?}"
            );
            assert!(f.height <= area().h);
        }
        for (i, a) in cfg.fences.iter().enumerate() {
            for b in cfg.fences.iter().skip(i + 1) {
                assert!(
                    !Rect::new(a.x, a.y, a.width, a.height)
                        .intersects(&Rect::new(b.x, b.y, b.width, b.height))
                );
            }
        }
        // Second call is a no-op.
        assert!(!cfg.ensure_initialized(&items, &area(), &m));
    }

    #[test]
    fn fit_size_caps_rows_to_the_work_area() {
        let m = Metrics::new(1.0);
        let (w, h) = fit_size_for_count(60, &m, &area());
        assert!(h <= area().h - 2 * m.margin, "h={h}");
        assert_eq!(w, 5 * m.cell_w + 2 * m.pad_x);
        let (w, h) = fit_size_for_count(0, &m, &area());
        assert_eq!(
            (w, h),
            (
                2 * m.cell_w + 2 * m.pad_x,
                m.title_h + m.pad_top + m.cell_h + m.pad_bottom
            )
        );
    }

    #[test]
    fn sync_adds_new_items_and_prunes_removed_ones() {
        let m = Metrics::new(1.0);
        let mut cfg = Config::default();
        let mut items = item_set();
        cfg.ensure_initialized(&items, &area(), &m);
        // Remove the photo, add a new video.
        items.retain(|i| !i.key.ends_with("photo.png"));
        items.push(ext_item("/d/movie.mp4", "movie.mp4", false));
        assert!(cfg.sync_items(&items));
        assert!(
            cfg.fences
                .iter()
                .all(|f| !f.items.iter().any(|k| k == "/d/photo.png"))
        );
        let media = cfg
            .fences
            .iter()
            .find(|f| f.auto_category.as_deref() == Some("media"))
            .unwrap();
        assert_eq!(media.items, vec!["/d/movie.mp4".to_string()]);
        // No further changes.
        assert!(!cfg.sync_items(&items));
    }

    #[test]
    fn auto_organize_keeps_custom_fences_but_restores_auto_fences() {
        let m = Metrics::new(1.0);
        let mut cfg = Config::default();
        let items = item_set();
        cfg.ensure_initialized(&items, &area(), &m);
        // User creates a custom fence and moves Browser into it.
        let custom_id = cfg.new_fence_at(600, 400, &m, &area());
        let apps = cfg
            .fences
            .iter()
            .find(|f| f.auto_category.as_deref() == Some("shortcuts"))
            .unwrap()
            .id;
        assert!(cfg.move_item("/d/Browser.lnk", custom_id, 0));
        // Scramble the auto fence and run auto-organize.
        cfg.find_mut(apps).unwrap().items.reverse();
        cfg.find_mut(apps).unwrap().width = 999;
        assert!(cfg.auto_organize(&items, &area(), &m));
        let custom = cfg.find(custom_id).unwrap();
        assert_eq!(custom.items, vec!["/d/Browser.lnk".to_string()]);
        let apps = cfg.find(apps).unwrap();
        assert_eq!(apps.items, vec!["/d/Editor.lnk".to_string()]);
        assert_ne!(apps.width, 999);
        // Folder item still in the Folders auto fence; custom keeps its single item.
        let folders = cfg
            .fences
            .iter()
            .find(|f| f.auto_category.as_deref() == Some("folders"))
            .unwrap();
        assert_eq!(folders.items, vec!["/d/Projects".to_string()]);
    }

    #[test]
    fn rules_create_their_fence_win_over_categories_and_remove_with_it() {
        let m = Metrics::new(1.0);
        let mut cfg = Config::default();
        let items = item_set();
        cfg.ensure_initialized(&items, &area(), &m);
        let rule_id = cfg.allocate_rule_id();
        cfg.rules.push(Rule {
            id: rule_id,
            fence: "Browsers".to_string(),
            extensions: Vec::new(),
            name_contains: "Browser".to_string(),
            path_contains: String::new(),
            kind: RuleKind::Any,
        });
        cfg.normalize_loaded();
        assert!(cfg.auto_organize(&items, &area(), &m));
        let browsers = cfg.fences.iter().find(|f| f.title == "Browsers").unwrap();
        let fid = browsers.id;
        assert_eq!(browsers.auto_category, Some(format!("rule:{rule_id}")));
        assert_eq!(browsers.items, vec!["/d/Browser.lnk".to_string()]);
        let shortcuts = cfg
            .fences
            .iter()
            .find(|f| f.auto_category.as_deref() == Some("shortcuts"))
            .unwrap();
        assert_eq!(shortcuts.items, vec!["/d/Editor.lnk".to_string()]);
        // A new matching item goes into the existing rule fence at once.
        let mut more = items.clone();
        more.push(item("/d/Browser 2.lnk", "Browser 2", false));
        assert!(cfg.sync_items(&more));
        assert!(
            cfg.find(fid)
                .unwrap()
                .items
                .contains(&"/d/Browser 2.lnk".to_string())
        );
        // Removing the rule-owned fence removes the rule as well.
        assert!(cfg.remove_fence(fid, &more, &area(), &m));
        assert!(cfg.rules.is_empty());
    }

    #[test]
    fn removed_auto_fence_stays_removed_until_explicit_auto_organize() {
        let m = Metrics::new(1.0);
        let mut cfg = Config::default();
        let items = item_set();
        cfg.ensure_initialized(&items, &area(), &m);
        let media = cfg
            .fences
            .iter()
            .find(|f| f.auto_category.as_deref() == Some("media"))
            .unwrap()
            .id;
        assert!(cfg.remove_fence(media, &items, &area(), &m));
        // The removed category is remembered and not recreated by background work.
        assert!(cfg.disabled_categories.contains(&"media".to_string()));
        assert!(
            cfg.fences
                .iter()
                .all(|f| f.auto_category.as_deref() != Some("media"))
        );
        // Its item is rehomed into the catch-all fence.
        let other = cfg
            .fences
            .iter()
            .find(|f| f.auto_category.as_deref() == Some("other"))
            .unwrap();
        assert_eq!(
            other.items,
            vec!["/d/archive.zip".to_string(), "/d/photo.png".to_string()]
        );
        cfg.sync_items(&items);
        assert!(!cfg.auto_organize(&items, &area(), &m));
        assert!(
            cfg.fences
                .iter()
                .all(|f| f.auto_category.as_deref() != Some("media"))
        );
        // Clearing the opt-out ("Auto-organize all icons") brings the fence back.
        cfg.disabled_categories.clear();
        assert!(cfg.auto_organize(&items, &area(), &m));
        let media = cfg
            .fences
            .iter()
            .find(|f| f.auto_category.as_deref() == Some("media"))
            .unwrap();
        assert_eq!(media.items, vec!["/d/photo.png".to_string()]);
    }

    #[test]
    fn move_item_within_a_fence_accounts_for_the_removed_slot() {
        let mut cfg = Config::default();
        cfg.fences
            .push(Fence::new_empty(1, "A", 0, 0, 400, 400, "blue"));
        let f = &mut cfg.fences[0];
        f.items = vec!["a", "b", "c", "d"]
            .into_iter()
            .map(String::from)
            .collect();
        // drag b (index 1) to slot 3 (before d)
        assert!(cfg.move_item("b", 1, 3));
        assert_eq!(cfg.fences[0].items, vec!["a", "c", "b", "d"]);
        // dropping b on its own position is a no-op
        assert!(!cfg.move_item("b", 1, 3));
        // drag a to the end (slot 4)
        assert!(cfg.move_item("a", 1, 4));
        assert_eq!(cfg.fences[0].items, vec!["c", "b", "d", "a"]);
        // drag a (last) to the front
        assert!(cfg.move_item("a", 1, 0));
        assert_eq!(cfg.fences[0].items, vec!["a", "c", "b", "d"]);
    }

    #[test]
    fn move_item_between_fences_appends_or_inserts() {
        let mut cfg = Config::default();
        cfg.fences
            .push(Fence::new_empty(1, "A", 0, 0, 400, 400, "blue"));
        cfg.fences
            .push(Fence::new_empty(2, "B", 0, 0, 400, 400, "rose"));
        cfg.fences[0].items = vec!["a".into(), "b".into(), "c".into()];
        cfg.fences[1].items = vec!["x".into(), "y".into()];
        assert!(cfg.move_item("b", 2, 1));
        assert_eq!(cfg.fences[0].items, vec!["a", "c"]);
        assert_eq!(cfg.fences[1].items, vec!["x", "b", "y"]);
        // unknown key or target does nothing
        assert!(!cfg.move_item("nope", 2, 0));
        assert!(!cfg.move_item("a", 99, 0));
    }

    #[test]
    fn sort_fence_orders_by_item_name() {
        let cfg_items = item_set();
        let mut cfg = Config::default();
        cfg.fences
            .push(Fence::new_empty(7, "Custom", 0, 0, 400, 400, "blue"));
        cfg.fences[0].items = vec![
            "/d/notes.txt".into(),
            "/d/Projects".into(),
            "/d/Editor.lnk".into(),
        ];
        assert!(cfg.sort_fence_by(7, &cfg_items, SortKind::Name, false));
        assert_eq!(
            cfg.fences[0].items,
            vec!["/d/Projects", "/d/Editor.lnk", "/d/notes.txt"]
        );
        assert!(!cfg.sort_fence_by(7, &cfg_items, SortKind::Name, false));
    }

    #[test]
    fn new_fence_is_clamped_into_the_area_and_gets_unique_ids() {
        let m = Metrics::new(1.0);
        let mut cfg = Config::default();
        let a = cfg.new_fence_at(99999, -50, &m, &area());
        let b = cfg.new_fence_at(10, 10, &m, &area());
        assert_ne!(a, b);
        let fa = cfg.find(a).unwrap();
        assert!(fa.x + fa.width <= area().right());
        assert_eq!(fa.y, area().y);
        assert_eq!(fa.title, "New fence");
        assert!(fa.auto_category.is_none());
    }

    #[test]
    fn sized_new_fence_keeps_the_requested_rect_inside_the_area() {
        let m = Metrics::new(1.0);
        let a = area();
        let mut cfg = Config::default();
        let id = cfg.new_fence_in(a.x + a.w - 50, a.y + a.h - 40, Some(300), Some(200), &m, &a);
        let f = cfg.find(id).unwrap();
        assert_eq!((f.width, f.height), (300, 200));
        assert_eq!(f.x, a.x + a.w - 300);
        assert_eq!(f.y, a.y + a.h - 200);
        // A size below the minimum is raised to the minimum panel size.
        let id = cfg.new_fence_in(0, 0, Some(5), Some(5), &m, &a);
        let f = cfg.find(id).unwrap();
        assert_eq!((f.width, f.height), (m.min_w, m.min_h));
    }

    #[test]
    fn config_round_trips_through_json() {
        let m = Metrics::new(1.0);
        let items = item_set();
        let mut cfg = Config::default();
        cfg.ensure_initialized(&items, &area(), &m);
        let text = serde_json::to_string_pretty(&cfg).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn empty_desktop_produces_no_fences_and_new_items_become_free_desktop_icons() {
        let m = Metrics::new(1.0);
        let mut cfg = Config::default();
        assert!(cfg.ensure_initialized(&[], &area(), &m));
        assert!(cfg.fences.is_empty());
        let items = item_set();
        assert!(cfg.sync_items(&items));
        assert!(cfg.fences.is_empty());
        assert_eq!(cfg.desktop_icons.len(), items.len());
        assert!(!cfg.sync_items(&items));
    }

    #[test]
    fn items_not_in_auto_fences_become_free_desktop_icons() {
        let mut cfg = Config::default();
        cfg.fences
            .push(Fence::new_empty(5, "Mine", 0, 0, 300, 300, "blue"));
        let items = vec![item("/d/a.txt", "a.txt", false)];
        assert!(cfg.sync_items(&items));
        assert!(cfg.fences[0].items.is_empty());
        assert_eq!(cfg.desktop_icons, vec!["/d/a.txt"]);
        // Moving the free icon into the custom fence works like dropping it there.
        assert!(cfg.move_item_from_desktop("/d/a.txt", 5, 0));
        assert_eq!(cfg.fences[0].items, vec!["/d/a.txt"]);
        assert!(cfg.desktop_icons.is_empty());
        assert!(cfg.move_item_to_desktop("/d/a.txt"));
        assert!(cfg.fences[0].items.is_empty());
        assert_eq!(cfg.desktop_icons, vec!["/d/a.txt"]);
        // A free icon dropped on the desktop keeps the cell it was dropped on.
        assert!(cfg.set_free_position("/d/a.txt", (246, 104)));
        assert_eq!(cfg.free_positions.get("/d/a.txt"), Some(&(246, 104)));
        assert!(!cfg.set_free_position("/d/a.txt", (246, 104)));
        assert!(!cfg.set_free_position("/not-on-desktop", (1, 1)));
        // Moving the icon into a fence forgets its free position again.
        assert!(cfg.move_item_from_desktop("/d/a.txt", 5, 0));
        assert!(cfg.free_positions.is_empty());
    }

    #[test]
    fn removing_a_custom_fence_releases_its_icons_to_the_desktop() {
        let items = item_set();
        let mut cfg = Config::default();
        let mut f = Fence::new_empty(9, "Custom", 0, 0, 400, 300, TEAL_GLASS);
        f.items = vec!["/d/photo.png".to_string(), "/d/browser.lnk".to_string()];
        cfg.fences.push(f);
        assert!(cfg.remove_fence(9, &items, &area(), &Metrics::new(1.0)));
        assert!(cfg.fences.is_empty());
        assert_eq!(
            cfg.desktop_icons,
            vec!["/d/photo.png".to_string(), "/d/browser.lnk".to_string()]
        );
        // Removing the last auto fence in a normal layout also frees the remaining items.
        let mut cfg = Config::default();
        cfg.ensure_initialized(&items, &area(), &Metrics::new(1.0));
        while let Some(f) = cfg.fences.first() {
            let id = f.id;
            assert!(cfg.remove_fence(id, &items, &area(), &Metrics::new(1.0)));
        }
        assert!(!cfg.desktop_icons.is_empty());
        assert_eq!(cfg.desktop_icons.len(), items.len());
    }

    #[test]
    fn hex_colors_carry_rgb_and_alpha() {
        assert_eq!(color_rgb("#6F438389"), 0x438389);
        assert_eq!(color_alpha("#6F438389"), 0x6F);
        assert_eq!(color_rgb("#438389"), 0x438389);
        assert_eq!(color_alpha("#438389"), DEFAULT_ALPHA);
        assert_eq!(parse_hex_color("#438389"), Some(0x0043_8389));
        assert_eq!(parse_hex_color("#6F438389"), Some(0x6F43_8389));
        assert!(parse_hex_color("#12345").is_none());
        assert!(parse_hex_color("#GGGGGG").is_none());
        assert!(parse_hex_color("teal").is_none());
        // Named palette colors still work.
        assert_eq!(color_rgb("teal"), COLORS[0].2);
    }

    #[test]
    fn light_color_selects_dark_text_and_dark_glass_selects_light_text() {
        assert!(is_light_color("light"));
        assert!(is_light_color("#F1EDF7"));
        for key in [
            "slate", "blue", "violet", "emerald", "amber", "rose", "cyan",
        ] {
            assert!(!is_light_color(key), "{key} should be dark glass");
        }
        assert!(!is_light_color(TEAL_GLASS));
        assert_eq!(color_alpha("blue"), DEFAULT_ALPHA);
        assert_eq!(color_alpha("light"), DEFAULT_ALPHA);
    }

    #[test]
    fn config_with_utf8_bom_still_loads_and_reads_readonly() {
        let path = std::env::temp_dir().join("rustfence-bom-test.json");
        let mut cfg = Config::default();
        cfg.fences
            .push(Fence::new_empty(1, "Bom", 10, 20, 300, 200, "blue"));
        // Loading normalises next_id so the next fence never reuses id 1.
        cfg.next_id = 2;
        let text = format!("\u{feff}{}\n", serde_json::to_string(&cfg).unwrap());
        std::fs::write(&path, text).unwrap();
        assert_eq!(load_config(&path), cfg);
        assert_eq!(load_config_readonly(&path), cfg);
        assert!(path.exists(), "a readable BOM file must not be renamed");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn panel_opacity_uses_the_color_alpha_or_the_clamped_override() {
        let mut cfg = Config::default();
        assert_eq!(cfg.panel_opacity("blue"), DEFAULT_ALPHA);
        assert_eq!(cfg.panel_opacity(TEAL_GLASS), 0x6F);
        cfg.opacity = Some(160);
        assert_eq!(cfg.panel_opacity("blue"), 160);
        cfg.opacity = Some(0);
        assert_eq!(cfg.panel_opacity("blue"), 32);
    }

    #[test]
    fn fence_opacity_prefers_the_fence_override_over_the_global_one() {
        let mut cfg = Config::default();
        let mut f = Fence::new_empty(1, "T", 0, 0, 300, 200, "blue");
        assert_eq!(cfg.fence_opacity(&f), DEFAULT_ALPHA);
        cfg.opacity = Some(160);
        assert_eq!(cfg.fence_opacity(&f), 160);
        f.opacity = Some(200);
        assert_eq!(cfg.fence_opacity(&f), 200);
        f.opacity = Some(0);
        assert_eq!(cfg.fence_opacity(&f), 32);
    }

    #[test]
    fn old_configs_get_the_default_look() {
        let cfg: Config =
            serde_json::from_str(r#"{"version":1,"fences":[],"opacity":128}"#).unwrap();
        assert_eq!(cfg.look, Look::default());
        // Performance options stay off on older configs: CPU painting and all CPUs.
        assert!(!cfg.use_gpu);
        assert_eq!(cfg.cpu_affinity, None);
        assert_eq!(
            (
                cfg.look.corner_radius,
                cfg.look.icon_size,
                cfg.look.title_scale,
                cfg.look.label_scale
            ),
            (12, 48, 100, 100)
        );
        assert!(cfg.look.shadow && cfg.look.sheen && cfg.look.center_title && cfg.look.show_labels);
        // Out-of-range values are clamped by the accessors used by the renderer.
        let wild = Look {
            corner_radius: 99,
            shadow: false,
            sheen: false,
            icon_size: 4,
            title_scale: 200,
            label_scale: 10,
            center_title: false,
            show_labels: false,
            shadow_strength: 200,
            sheen_strength: 255,
            ..Look::default()
        };
        assert_eq!(wild.radius(), 28);
        assert_eq!(wild.icon_px(), 24);
        assert_eq!(wild.title_factor(), 1.6);
        assert_eq!(wild.label_factor(), 0.7);
        assert_eq!(wild.shadow_pct(), 100);
        assert_eq!(wild.sheen_pct(), 100);
        let big_icon = Look {
            icon_size: 150,
            ..Look::default()
        };
        assert_eq!(big_icon.icon_px(), 96);
        // Presets and strict color parsing.
        assert!(Look::preset("soft").is_some_and(|l| l.corner_radius == 20));
        assert!(Look::preset("bold").is_some_and(|l| l.icon_size == 64 && !l.center_title));
        assert!(Look::preset("nope").is_none());
        let custom = Look {
            title_color: "#FFD166".to_string(),
            border_color: "#12zz34".to_string(),
            ..Look::default()
        };
        assert_eq!(custom.title_rgb(), Some(0xFFD166));
        assert_eq!(custom.border_rgb(), None);
        assert_eq!(parse_rgb_hex("#AABBCC"), Some(0xAABBCC));
        assert_eq!(parse_rgb_hex("#AABBCCDD"), None);
        assert_eq!(parse_rgb_hex("AABBCC"), None);
    }
}
