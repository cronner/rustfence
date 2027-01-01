//! Pure geometry for fences: metrics, grid layout, hit testing, drop slots and snapping.
//! Nothing here touches Win32, so it is all unit-testable.

use crate::model::{Fence, Look};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.right() && py < self.bottom()
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    pub fn intersection(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        if x1 > x0 && y1 > y0 {
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        } else {
            None
        }
    }
}

/// What sits under the pointer inside a fence (panel coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hot {
    None,
    Title,
    Body,
    Icon(usize),
    Collapse,
    Resize,
}

/// Pixel sizes at a given DPI scale. All values are rounded to whole pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub scale: f32,
    pub title_h: i32,
    pub pad_x: i32,
    pub pad_top: i32,
    pub pad_bottom: i32,
    pub cell_w: i32,
    pub cell_h: i32,
    /// Free desktop icons use the standard Windows desktop grid pitch (121x100 px at 100 %).
    pub free_cell_w: i32,
    pub free_cell_h: i32,
    pub icon: i32,
    pub radius: i32,
    pub shadow: i32,
    pub min_w: i32,
    pub min_h: i32,
    pub collapsed_h: i32,
    pub btn: i32,
    pub gap: i32,
    pub margin: i32,
    pub snap_dist: i32,
    pub grip: i32,
    /// Title and label text scale factors from the look settings (1.0 = default).
    pub title_scale: f32,
    pub label_scale: f32,
    /// Draw the icon labels under the icons.
    pub show_labels: bool,
    /// Center the title in the title bar; false aligns it to the left.
    pub center_title: bool,
    /// Drop shadow and glass sheen strength in percent (0..=100).
    pub shadow_strength: u8,
    pub sheen_strength: u8,
    /// Custom title text and border colors (`0xRRGGBB`); `None` keeps the automatic colors.
    pub title_color: Option<u32>,
    pub border_color: Option<u32>,
}

impl Metrics {
    pub fn new(scale: f32) -> Self {
        let s = if scale.is_finite() {
            scale.clamp(1.0, 4.0)
        } else {
            1.0
        };
        let r = |v: f32| (v * s).round() as i32;
        Metrics {
            scale: s,
            title_h: r(36.0),
            pad_x: r(10.0),
            pad_top: r(6.0),
            pad_bottom: r(8.0),
            // Compact grid: a 92 px column pitch and 88 px row pitch for 48 px icons, so
            // five icons sit in a ~480 px wide panel.
            cell_w: r(92.0),
            cell_h: r(88.0),
            free_cell_w: r(121.0),
            free_cell_h: r(100.0),
            icon: r(48.0),
            radius: r(12.0),
            shadow: r(16.0),
            min_w: r(200.0),
            min_h: r(140.0),
            collapsed_h: r(36.0),
            btn: r(26.0),
            gap: r(16.0),
            margin: r(24.0),
            snap_dist: r(12.0),
            grip: r(22.0),
            title_scale: 1.0,
            label_scale: 1.0,
            show_labels: true,
            center_title: true,
            shadow_strength: 52,
            sheen_strength: 100,
            title_color: None,
            border_color: None,
        }
    }

    /// Metrics for the user's look settings: icon size, label size, corner radius and shadow
    /// change the cell grid and the window margin along with the drawing.
    pub fn with_look(scale: f32, look: &Look) -> Metrics {
        let mut m = Metrics::new(scale);
        let s = m.scale;
        let r = |v: f32| (v * s).round() as i32;
        m.radius = r(look.radius() as f32);
        if !look.shadow {
            // No shadow, no transparent margin around the panel.
            m.shadow = 0;
        }
        m.icon = r(look.icon_px() as f32);
        m.title_scale = look.title_factor();
        m.label_scale = look.label_factor();
        m.show_labels = look.show_labels;
        m.center_title = look.center_title;
        m.shadow_strength = look.shadow_pct();
        m.sheen_strength = look.sheen_pct();
        m.title_color = look.title_rgb();
        m.border_color = look.border_rgb();
        // A wider icon needs a wider column; small icons keep the classic column width so
        // the label still has room.
        m.cell_w = (m.icon + r(44.0)).max(r(92.0));
        // Icon at the top of the cell, then room for a two-line label under it.
        let label_room = if m.show_labels {
            2 * r(15.0 * m.label_scale) + r(2.0)
        } else {
            0
        };
        m.cell_h = m.icon + r(8.0) + label_room;
        // Free desktop icons use one grid pitch, so a large icon or big labels also grow the
        // free-icon cell; the next row then never overlaps the label.
        m.free_cell_h = m.free_cell_h.max(m.icon + r(6.0) + label_room);
        m
    }

    pub fn title_font(&self) -> f32 {
        14.0 * self.scale * self.title_scale
    }

    pub fn label_font(&self) -> f32 {
        11.5 * self.scale * self.label_scale
    }

    /// Line height of one label line.
    pub fn label_line_h(&self) -> f32 {
        15.0 * self.scale * self.label_scale
    }

    /// Height of a free desktop icon window; the same as the free-icon grid cell, so rows never
    /// overlap even with a large icon or large labels.
    pub fn free_icon_height(&self) -> i32 {
        self.free_cell_h
    }

    /// Height of the drag ghost card: an icon cell, with room for a two-line label even when
    /// labels are hidden on the desktop.
    pub fn ghost_height(&self) -> i32 {
        let s = self.scale;
        let label = self.icon
            + (6.0 * s).round() as i32
            + 2 * (15.0 * s * self.label_scale).round() as i32
            + (2.0 * s).round() as i32;
        (self.cell_h + 4).max(label)
    }

    pub fn hint_font(&self) -> f32 {
        11.0 * self.scale
    }

    pub fn empty_font(&self) -> f32 {
        13.0 * self.scale
    }

    /// Height of the visible panel (without the shadow margin around the window).
    pub fn panel_width(&self, f: &Fence) -> i32 {
        f.width.max(self.min_w)
    }

    /// Height of the visible panel (without the shadow margin).
    pub fn panel_height(&self, f: &Fence) -> i32 {
        if f.collapsed {
            self.collapsed_h
        } else {
            f.height.max(self.min_h)
        }
    }

    /// Outer window rectangle in parent (screen) coordinates, shadow margin included.
    pub fn outer_rect(&self, f: &Fence) -> Rect {
        Rect::new(
            f.x - self.shadow,
            f.y - self.shadow,
            self.panel_width(f) + 2 * self.shadow,
            self.panel_height(f) + 2 * self.shadow,
        )
    }

    /// Panel rectangle in screen coordinates.
    pub fn panel_rect(&self, f: &Fence) -> Rect {
        Rect::new(f.x, f.y, self.panel_width(f), self.panel_height(f))
    }
}

pub fn cols(f: &Fence, m: &Metrics) -> usize {
    let usable = f.width - 2 * m.pad_x;
    (usable / m.cell_w).max(1) as usize
}

pub fn row_count(n: usize, cols: usize) -> usize {
    if n == 0 { 0 } else { n.div_ceil(cols) }
}

/// Height of the icon grid for `n` items, including top and bottom padding.
pub fn content_height(n: usize, cols: usize, m: &Metrics) -> i32 {
    m.pad_top + row_count(n, cols) as i32 * m.cell_h + m.pad_bottom
}

/// Height of the icon viewport below the title bar.
pub fn body_height(f: &Fence, m: &Metrics) -> i32 {
    (m.panel_height(f) - m.title_h).max(0)
}

pub fn max_scroll(f: &Fence, n: usize, m: &Metrics) -> i32 {
    (content_height(n, cols(f, m), m) - body_height(f, m)).max(0)
}

pub fn clamp_scroll(scroll: i32, f: &Fence, n: usize, m: &Metrics) -> i32 {
    scroll.clamp(0, max_scroll(f, n, m))
}

/// Rectangle of an icon cell in panel coordinates, with scrolling applied.
pub fn cell_rect(index: usize, scroll: i32, cols: usize, m: &Metrics) -> Rect {
    let col = (index % cols) as i32;
    let row = (index / cols) as i32;
    Rect::new(
        m.pad_x + col * m.cell_w,
        m.title_h + m.pad_top + row * m.cell_h - scroll,
        m.cell_w,
        m.cell_h,
    )
}

pub fn collapse_btn_rect(f: &Fence, m: &Metrics) -> Rect {
    let margin = (10.0 * m.scale).round() as i32;
    Rect::new(
        m.panel_width(f) - margin - m.btn,
        (m.title_h - m.btn) / 2,
        m.btn,
        m.btn,
    )
}

/// Hit test in panel coordinates.
pub fn hit_test(f: &Fence, n: usize, scroll: i32, m: &Metrics, px: i32, py: i32) -> Hot {
    let w = m.panel_width(f);
    let ph = m.panel_height(f);
    if px < 0 || py < 0 || px >= w || py >= ph {
        return Hot::None;
    }
    if collapse_btn_rect(f, m).contains(px, py) {
        return Hot::Collapse;
    }
    if py < m.title_h {
        return Hot::Title;
    }
    if f.collapsed {
        return Hot::Title;
    }
    if !f.locked && px >= w - m.grip && py >= ph - m.grip {
        return Hot::Resize;
    }
    if px >= m.pad_x {
        let c = cols(f, m);
        let col = (px - m.pad_x) / m.cell_w;
        if (col as usize) < c {
            let cy = py - m.title_h - m.pad_top + scroll;
            if cy >= 0 {
                let row = cy / m.cell_h;
                let idx = row as usize * c + col as usize;
                if idx < n {
                    return Hot::Icon(idx);
                }
            }
        }
    }
    Hot::Body
}

/// True when enough of the fence title bar is inside one of the work areas to grab it.
pub fn title_bar_visible(x: i32, y: i32, w: i32, title_h: i32, areas: &[Rect]) -> bool {
    if areas.is_empty() {
        return true;
    }
    let th = title_h.max(1);
    let bar = Rect::new(x, y, w, th);
    areas.iter().any(|a| {
        bar.intersection(a)
            .is_some_and(|i| i.w >= w.min(120) && i.h >= th)
    })
}

/// Keep a fence reachable after a monitor, resolution or work-area change. A fence whose
/// title bar is still inside a work area stays put; any other fence moves to the nearest work
/// area with its title bar and as much of the panel as fits inside it.
pub fn rescue_position(
    x: i32,
    y: i32,
    w: i32,
    panel_h: i32,
    title_h: i32,
    areas: &[Rect],
) -> (i32, i32) {
    if title_bar_visible(x, y, w, title_h, areas) || areas.is_empty() {
        return (x, y);
    }
    let cx = x + w / 2;
    let cy = y + panel_h / 2;
    let dist2 = |a: &Rect| -> i64 {
        let dx = (cx - (a.x + a.w / 2)) as i64;
        let dy = (cy - (a.y + a.h / 2)) as i64;
        dx * dx + dy * dy
    };
    let Some(area) = areas.iter().min_by_key(|a| dist2(a)) else {
        return (x, y);
    };
    let max_x = (area.x + area.w - w).max(area.x);
    let max_y = (area.y + area.h - panel_h).max(area.y);
    (x.clamp(area.x, max_x), y.clamp(area.y, max_y))
}

#[cfg(test)]
mod rescue_tests {
    use super::*;

    #[test]
    fn rescue_moves_only_unreachable_fences_into_the_nearest_work_area() {
        let areas = [Rect::new(0, 0, 1000, 800)];
        // Title bar on screen: stay exactly where it is.
        assert_eq!(rescue_position(100, 100, 300, 200, 30, &areas), (100, 100));
        // Off the right edge: clamp inside the work area.
        assert_eq!(rescue_position(2000, 100, 300, 200, 30, &areas), (700, 100));
        // Above the screen: move down so the whole panel fits.
        assert_eq!(rescue_position(100, -300, 300, 200, 30, &areas), (100, 0));
        // No monitors reported: leave the fence alone.
        assert_eq!(rescue_position(2000, 100, 300, 200, 30, &[]), (2000, 100));
    }
}

/// Insertion slot (0..=n) for a drop at panel coordinates.
pub fn slot_at(f: &Fence, n: usize, scroll: i32, m: &Metrics, px: i32, py: i32) -> usize {
    if n == 0 {
        return 0;
    }
    let c = cols(f, m);
    let col = ((px - m.pad_x).max(0) / m.cell_w) as usize;
    let col = col.min(c - 1);
    let cy = (py - m.title_h - m.pad_top + scroll).max(0);
    let row = (cy / m.cell_h) as usize;
    (row * c + col).min(n)
}

/// A visible alignment guide shown while a fence snaps to an edge or centre line.
/// `pos` is the screen x (vertical guide) or screen y (horizontal guide) of the line;
/// `from`/`to` is the extent along the other axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guide {
    pub vertical: bool,
    pub pos: i32,
    pub from: i32,
    pub to: i32,
}

/// Snap a moved fence to work-area edges, work-area center lines and other fences.
pub fn snap_move(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    others: &[Rect],
    bounds: &Rect,
    threshold: i32,
) -> (i32, i32) {
    let (sx, sy, _) = snap_move_guides(x, y, w, h, others, bounds, threshold);
    (sx, sy)
}

/// Like [`snap_move`], and also returns the guide lines for the snapped axes.
#[allow(clippy::too_many_arguments)]
pub fn snap_move_guides(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    others: &[Rect],
    bounds: &Rect,
    threshold: i32,
) -> (i32, i32, Vec<Guide>) {
    // Each X candidate: (target x for the fence, guide line pos, other rect for the span).
    let mut cand_x: Vec<(i32, i32, Option<Rect>)> = vec![
        (bounds.x, bounds.x, None),
        (bounds.right() - w, bounds.right(), None),
        (bounds.x + (bounds.w - w) / 2, bounds.x + bounds.w / 2, None),
    ];
    let mut cand_y: Vec<(i32, i32, Option<Rect>)> = vec![
        (bounds.y, bounds.y, None),
        (bounds.bottom() - h, bounds.bottom(), None),
        (bounds.y + (bounds.h - h) / 2, bounds.y + bounds.h / 2, None),
    ];
    for &o in others {
        cand_x.extend_from_slice(&[
            (o.x, o.x, Some(o)),
            (o.right(), o.right(), Some(o)),
            (o.right() - w, o.right(), Some(o)),
            (o.x - w, o.x, Some(o)),
        ]);
        cand_y.extend_from_slice(&[
            (o.y, o.y, Some(o)),
            (o.bottom(), o.bottom(), Some(o)),
            (o.bottom() - h, o.bottom(), Some(o)),
            (o.y - h, o.y, Some(o)),
        ]);
    }
    let mut vguide: Option<Guide> = None;
    let mut bx = x;
    let mut best = threshold + 1;
    for (t, line, o) in cand_x {
        let d = (x - t).abs();
        if d < best {
            best = d;
            bx = t;
            let (from, to) = match o {
                Some(o) => (o.y.min(y), o.bottom().max(y + h)),
                None => (bounds.y, bounds.bottom()),
            };
            vguide = Some(Guide {
                vertical: true,
                pos: line,
                from,
                to,
            });
        }
    }
    let mut hguide: Option<Guide> = None;
    let mut by = y;
    best = threshold + 1;
    for (t, line, o) in cand_y {
        let d = (y - t).abs();
        if d < best {
            best = d;
            by = t;
            let (from, to) = match o {
                Some(o) => (o.x.min(x), o.right().max(x + w)),
                None => (bounds.x, bounds.right()),
            };
            hguide = Some(Guide {
                vertical: false,
                pos: line,
                from,
                to,
            });
        }
    }
    let guides: Vec<Guide> = vguide.into_iter().chain(hguide).collect();
    (bx, by, guides)
}

/// Snap the right and bottom edges of a fence while resizing. Returns the snapped size
/// (never below `min_w`/`min_h`) and guides for the snapped edges.
#[allow(clippy::too_many_arguments)]
pub fn snap_resize_guides(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    min_w: i32,
    min_h: i32,
    others: &[Rect],
    bounds: &Rect,
    threshold: i32,
) -> (i32, i32, Vec<Guide>) {
    let mut guides = Vec::new();
    let mut nw = w;
    let mut best = threshold + 1;
    let right = x + w;
    for (line, span) in std::iter::once((bounds.right(), (bounds.y, bounds.bottom()))).chain(
        others.iter().flat_map(|o| {
            let span = (o.y.min(y), o.bottom().max(y + h));
            [(o.x, span), (o.right(), span)]
        }),
    ) {
        let d = (right - line).abs();
        if d < best && line - x >= min_w {
            best = d;
            nw = line - x;
            guides.retain(|g: &Guide| !g.vertical);
            guides.push(Guide {
                vertical: true,
                pos: line,
                from: span.0,
                to: span.1,
            });
        }
    }
    let mut nh = h;
    let mut best = threshold + 1;
    let bottom = y + h;
    for (line, span) in std::iter::once((bounds.bottom(), (bounds.x, bounds.right()))).chain(
        others
            .iter()
            .map(|o| (o.bottom(), (o.x.min(x), o.right().max(x + w)))),
    ) {
        let d = (bottom - line).abs();
        if d < best && line - y >= min_h {
            best = d;
            nh = line - y;
            guides.push(Guide {
                vertical: false,
                pos: line,
                from: span.0,
                to: span.1,
            });
        }
    }
    (nw, nh, guides)
}

/// True when the centre of a cell is on at least one live monitor.
fn on_any_monitor(monitors: &[Rect], x: i32, y: i32, cell_w: i32, cell_h: i32) -> bool {
    let (cx, cy) = (x + cell_w / 2, y + cell_h / 2);
    monitors.iter().any(|mon| mon.contains(cx, cy))
}

/// Screen cells for the free desktop icons, one entry per icon in `fixed` order.
///
/// Icons with a stored position (`Some((x, y))`) keep it when the cell is on a live monitor
/// and not covered by a fence. Other icons fill free cells column by column from the
/// top-left of `area`, then on the monitors next to and around `area`, skipping cells that
/// are blocked by fences, lie outside every monitor, or are already taken. A grid cell is
/// never placed where no monitor shows it.
pub fn free_cells(
    area: &Rect,
    monitors: &[Rect],
    blocked: &[Rect],
    fixed: &[Option<(i32, i32)>],
    m: &Metrics,
) -> Vec<(i32, i32)> {
    let cell_w = m.free_cell_w.max(1);
    let cell_h = m.free_cell_h.max(1);
    let mut out = vec![(area.x + 4, area.y + 4); fixed.len()];
    let mut taken: Vec<Rect> = blocked.to_vec();
    let mut need: Vec<usize> = Vec::new();
    for (i, pos) in fixed.iter().enumerate() {
        let Some((x, y)) = pos else {
            need.push(i);
            continue;
        };
        let cell = Rect::new(*x, *y, cell_w, cell_h);
        if on_any_monitor(monitors, *x, *y, cell_w, cell_h)
            && !taken.iter().any(|b| b.intersects(&cell))
        {
            out[i] = (*x, *y);
            taken.push(cell);
        } else {
            // Off-screen or now behind a fence: fall back to the free grid.
            need.push(i);
        }
    }
    if need.is_empty() {
        return out;
    }
    // Candidate columns: the area itself first, then columns on the monitors left and right
    // of the area (nearest first), and finally every column on the desktop.
    let mut cols: Vec<i32> = Vec::new();
    let cols_in_area = ((area.w - 8) / cell_w).max(1);
    for c in 0..cols_in_area {
        cols.push(area.x + 4 + c * cell_w);
    }
    let (mut min_x, mut max_x) = (area.x, area.right());
    for mon in monitors {
        min_x = min_x.min(mon.x);
        max_x = max_x.max(mon.right());
    }
    let mut lx = area.x - 4 - cell_w;
    while lx + cell_w > min_x && cols.len() < 512 {
        cols.push(lx);
        lx -= cell_w;
    }
    let mut rx = area.x + 4 + cols_in_area * cell_w;
    while rx < max_x && cols.len() < 512 {
        cols.push(rx);
        rx += cell_w;
    }
    let mut ax = min_x;
    while ax < max_x && cols.len() < 1024 {
        cols.push(ax);
        ax += cell_w;
    }
    let top = area.y + 4;
    let bottom = area.bottom() - 4;
    let rows = ((bottom - top) / cell_h).max(1);
    let mut idx = 0usize;
    'outer: for x in cols {
        let mut y = top;
        for _ in 0..rows {
            let cell = Rect::new(x, y, cell_w, cell_h);
            if on_any_monitor(monitors, x, y, cell_w, cell_h)
                && !taken.iter().any(|b| b.intersects(&cell))
            {
                out[need[idx]] = (x, y);
                taken.push(cell);
                idx += 1;
                if idx >= need.len() {
                    break 'outer;
                }
            }
            y += cell_h;
        }
    }
    out
}

/// Snap a drop point to the free grid cell nearest to it that is on a monitor and does not
/// overlap `taken`. Used when a free desktop icon is dropped at a new place.
pub fn nearest_free_cell(
    sx: i32,
    sy: i32,
    area: &Rect,
    monitors: &[Rect],
    taken: &[Rect],
    m: &Metrics,
) -> Option<(i32, i32)> {
    let cell_w = m.free_cell_w.max(1);
    let cell_h = m.free_cell_h.max(1);
    let x0 = area.x + 4;
    let y0 = area.y + 4;
    let cols = ((area.w - 8).max(1)) / cell_w;
    let rows = ((area.h - 8).max(1)) / cell_h;
    if cols < 1 || rows < 1 {
        return None;
    }
    let target_x = sx - cell_w / 2;
    let target_y = sy - cell_h / 2;
    let mut cells: Vec<(i64, i32, i32)> = Vec::with_capacity((cols * rows) as usize);
    for r in 0..rows {
        for c in 0..cols {
            let x = x0 + c * cell_w;
            let y = y0 + r * cell_h;
            let dx = (x - target_x) as i64;
            let dy = (y - target_y) as i64;
            cells.push((dx * dx + dy * dy, x, y));
        }
    }
    cells.sort_by_key(|c| c.0);
    for (_, x, y) in cells {
        let cell = Rect::new(x, y, cell_w, cell_h);
        if on_any_monitor(monitors, x, y, cell_w, cell_h)
            && !taken.iter().any(|b| b.intersects(&cell))
        {
            return Some((x, y));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fence(x: i32, y: i32, w: i32, h: i32) -> Fence {
        let mut f = Fence::new_empty(1, "Test", x, y, w, h, "slate");
        f.height = h;
        f
    }

    #[test]
    fn grid_metrics() {
        let m = Metrics::new(1.0);
        assert_eq!(m.title_h, 36);
        assert_eq!(m.cell_w, 92);
        assert_eq!(m.cell_h, 88);
        assert_eq!(m.icon, 48);
        // Five columns fit in a 480 px wide panel.
        let wide = fence(0, 0, 5 * 92 + 2 * 10, 400);
        assert_eq!(cols(&wide, &m), 5);
        let f = fence(0, 0, 92 * 4 + 20, 400);
        assert_eq!(cols(&f, &m), 4);
        assert_eq!(row_count(9, 4), 3);
        assert_eq!(content_height(9, 4, &m), 6 + 3 * 88 + 8);
        let r = cell_rect(5, 0, 4, &m);
        assert_eq!((r.x, r.y), (10 + 92, 36 + 6 + 88));
        let r = cell_rect(5, 50, 4, &m);
        assert_eq!((r.x, r.y), (10 + 92, 36 + 6 + 88 - 50));
    }

    #[test]
    fn scroll_is_clamped_to_content() {
        let m = Metrics::new(1.0);
        let f = fence(0, 0, 2 * 92 + 20, 36 + 6 + 2 * 88 + 8);
        // 2 columns, 5 items => 3 rows, one row hidden
        assert_eq!(max_scroll(&f, 5, &m), 88);
        assert_eq!(clamp_scroll(500, &f, 5, &m), 88);
        assert_eq!(clamp_scroll(-10, &f, 5, &m), 0);
        // fits: no scroll
        assert_eq!(max_scroll(&f, 4, &m), 0);
    }

    #[test]
    fn hit_testing_title_icons_and_controls() {
        let m = Metrics::new(1.0);
        let f = fence(100, 100, 2 * 92 + 20, 36 + 6 + 2 * 88 + 8);
        // title bar
        assert_eq!(hit_test(&f, 4, 0, &m, 50, 10), Hot::Title);
        // collapse button
        let b = collapse_btn_rect(&f, &m);
        assert_eq!(hit_test(&f, 4, 0, &m, b.x + 5, b.y + 5), Hot::Collapse);
        // first icon cell
        assert_eq!(hit_test(&f, 4, 0, &m, 10 + 10, 36 + 6 + 10), Hot::Icon(0));
        assert_eq!(
            hit_test(&f, 4, 0, &m, 10 + 92 + 10, 36 + 6 + 88 + 10),
            Hot::Icon(3)
        );
        // beyond the last item is body
        assert_eq!(
            hit_test(&f, 3, 0, &m, 10 + 92 + 10, 36 + 6 + 88 + 10),
            Hot::Body
        );
        // left padding is body
        assert_eq!(hit_test(&f, 4, 0, &m, 5, 60), Hot::Body);
        // resize grip bottom-right
        let ph = m.panel_height(&f);
        assert_eq!(hit_test(&f, 4, 0, &m, f.width - 4, ph - 4), Hot::Resize);
        // outside the panel
        assert_eq!(hit_test(&f, 4, 0, &m, -1, 10), Hot::None);
        // locked fences have no resize grip
        let mut locked = f.clone();
        locked.locked = true;
        assert_eq!(hit_test(&locked, 4, 0, &m, f.width - 4, ph - 4), Hot::Body);
    }

    #[test]
    fn slots_follow_the_grid() {
        let m = Metrics::new(1.0);
        let f = fence(0, 0, 2 * 92 + 20, 500);
        // 2 columns; 5 items
        let at = |col: i32, row: i32| (10 + col * 92 + 20, 42 + row * 88 + 20);
        assert_eq!(slot_at(&f, 5, 0, &m, at(0, 0).0, at(0, 0).1), 0);
        assert_eq!(slot_at(&f, 5, 0, &m, at(1, 0).0, at(1, 0).1), 1);
        assert_eq!(slot_at(&f, 5, 0, &m, at(0, 1).0, at(0, 1).1), 2);
        assert_eq!(slot_at(&f, 5, 0, &m, at(1, 2).0, at(1, 2).1), 5);
        // far below clamps to n
        assert_eq!(slot_at(&f, 5, 0, &m, 900, 900), 5);
        // above the grid clamps to the first row
        assert_eq!(slot_at(&f, 5, 0, &m, 20, 42), 0);
        // empty fence
        assert_eq!(slot_at(&f, 0, 0, &m, 40, 80), 0);
    }

    #[test]
    fn collapsed_height_and_outer_rect() {
        let m = Metrics::new(1.0);
        let mut f = fence(200, 300, 400, 500);
        assert_eq!(m.panel_height(&f), 500);
        f.collapsed = true;
        assert_eq!(m.panel_height(&f), m.collapsed_h);
        assert_eq!(m.outer_rect(&f), Rect::new(184, 284, 432, 68));
        // collapsed: everything below the title bar counts as title (drag area)
        assert_eq!(hit_test(&f, 0, 0, &m, 100, 30), Hot::Title);
    }

    #[test]
    fn free_cells_fill_columns_and_avoid_blocked_rects() {
        let m = Metrics::new(1.0);
        assert_eq!((m.free_cell_w, m.free_cell_h), (121, 100));
        let area = Rect::new(0, 0, 1000, 500);
        let only = [Rect::new(0, 0, 1000, 500)];
        // 4 rows per column (121x100 cells inside 500 px), then the next column.
        let cells = free_cells(&area, &only, &[], &[None, None, None, None, None, None], &m);
        assert_eq!(cells.len(), 6);
        assert_eq!(cells[0], (4, 4));
        assert_eq!(cells[1], (4, 104));
        assert_eq!(cells[3], (4, 304));
        assert_eq!(cells[4], (125, 4));
        assert_eq!(cells[5], (125, 104));
        // A blocked region in the middle is skipped cell by cell.
        let blocked = [Rect::new(0, 4, 121, 100)];
        let cells = free_cells(&area, &only, &blocked, &[None, None], &m);
        assert_eq!(cells[0], (4, 104));
        assert_eq!(cells[1], (4, 204));
        // Fixed positions are kept and their cells are not reused.
        let fixed = [Some((4, 4)), None];
        let cells = free_cells(&area, &only, &[], &fixed, &m);
        assert_eq!(cells[0], (4, 4));
        assert_eq!(cells[1], (4, 104));
        // When the area is full, free cells continue on the monitor to the left, never at an
        // x position off the desktop (the old band right of the primary screen).
        let two = [Rect::new(0, 0, 1000, 500), Rect::new(-800, 0, 800, 500)];
        let full = [Rect::new(0, 0, 1000, 500)];
        let cells = free_cells(&area, &two, &full, &[None, None], &m);
        assert_eq!(cells[0], (-125, 4));
        assert_eq!(cells[1], (-125, 104));
        // With only one monitor and no free cell, nothing is placed off-screen.
        let cells = free_cells(&area, &only, &full, &[None], &m);
        assert_eq!(cells[0], (4, 4));
        // Stored positions (121x102 desktop pitch) tile without overlap.
        let wide = [Rect::new(0, 0, 4000, 1500)];
        let fixed = [Some((36, 1328)), Some((157, 1328))];
        assert_eq!(
            free_cells(&area, &wide, &[], &fixed, &m),
            vec![(36, 1328), (157, 1328)]
        );
        // A stored position off the live monitors falls back to a free grid cell.
        let fixed = [Some((36, 1328))];
        assert_eq!(free_cells(&area, &only, &[], &fixed, &m), vec![(4, 4)]);
        // A stored position now covered by a fence also falls back.
        let blocked = [Rect::new(30, 1300, 400, 200)];
        assert_eq!(free_cells(&area, &wide, &blocked, &fixed, &m), vec![(4, 4)]);
    }

    #[test]
    fn nearest_free_cell_snaps_to_the_closest_open_cell() {
        let m = Metrics::new(1.0);
        let area = Rect::new(0, 0, 1000, 500);
        let only = [Rect::new(0, 0, 1000, 500)];
        // Drop point at the centre of the cell at column 2, row 1 (121x100 cells, 4 px margin).
        let p = nearest_free_cell(4 + 2 * 121 + 60, 4 + 100 + 50, &area, &only, &[], &m);
        assert_eq!(p, Some((246, 104)));
        // A point below/right of the grid clamps to the last column and row.
        let p = nearest_free_cell(5000, 5000, &area, &only, &[], &m);
        assert_eq!(p, Some((4 + 7 * 121, 4 + 3 * 100)));
        // An occupied nearest cell moves to the next closest one.
        let taken = [Rect::new(246, 104, 121, 100)];
        let p =
            nearest_free_cell(4 + 2 * 121 + 60, 4 + 100 + 50, &area, &only, &taken, &m).unwrap();
        assert_ne!(p, (246, 104));
        assert!(p.0 < 1000 && p.1 < 500);
    }

    #[test]
    fn snapping_edges_and_alignment() {
        let bounds = Rect::new(0, 0, 1920, 1040);
        let others = [Rect::new(100, 100, 300, 200)];
        // near the left edge and the other fence's top
        let (x, y) = snap_move(5, 103, 200, 150, &others, &bounds, 12);
        assert_eq!((x, y), (0, 100));
        // adjacent to the right side of the other fence
        let (x, y) = snap_move(406, 500, 200, 150, &others, &bounds, 12);
        assert_eq!(x, 400);
        assert_eq!(y, 500);
        // far away: unchanged
        let (x, y) = snap_move(700, 600, 200, 150, &others, &bounds, 12);
        assert_eq!((x, y), (700, 600));
    }

    #[test]
    fn snapping_reports_guides() {
        let bounds = Rect::new(0, 0, 1920, 1040);
        let others = [Rect::new(100, 100, 300, 200)];
        // Left edge snaps to the other fence's left edge: vertical guide at x=100.
        let (x, y, guides) = snap_move_guides(104, 500, 200, 150, &others, &bounds, 12);
        assert_eq!((x, y), (100, 500));
        assert_eq!(guides.len(), 1);
        assert!(guides[0].vertical);
        assert_eq!(guides[0].pos, 100);
        // The guide spans from the other fence down past the moving fence.
        assert_eq!((guides[0].from, guides[0].to), (100, 650));
        // Top edge near the work-area top snaps with a full-width horizontal guide.
        let (_, y, guides) = snap_move_guides(500, 4, 200, 150, &others, &bounds, 12);
        assert_eq!(y, 0);
        assert!(!guides[0].vertical);
        assert_eq!((guides[0].from, guides[0].to), (0, 1920));
        // No snap: no guides.
        let (x, y, guides) = snap_move_guides(700, 600, 200, 150, &others, &bounds, 12);
        assert_eq!((x, y), (700, 600));
        assert!(guides.is_empty());
    }

    #[test]
    fn resize_snaps_right_and_bottom_edges() {
        let bounds = Rect::new(0, 0, 1920, 1040);
        let others = [Rect::new(100, 100, 300, 200)];
        let (w, h, guides) = snap_resize_guides(100, 500, 296, 150, 120, 80, &others, &bounds, 12);
        assert_eq!((w, h), (300, 150));
        assert_eq!(guides.len(), 1);
        assert!(guides[0].vertical);
        assert_eq!(guides[0].pos, 400);
        // The right edge also snaps to the left edge of a neighbour on the right.
        let right = [Rect::new(500, 100, 200, 200)];
        let (w, _, guides) = snap_resize_guides(100, 500, 396, 150, 120, 80, &right, &bounds, 12);
        assert_eq!(w, 400);
        assert_eq!(guides[0].pos, 500);
        // A snap that would go below the minimum size is ignored.
        let (w, _, _) = snap_resize_guides(100, 500, 125, 150, 120, 80, &others, &bounds, 12);
        assert_eq!(w, 125);
    }

    #[test]
    fn rect_helpers() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(50, 50, 100, 100);
        assert!(a.intersects(&b));
        assert_eq!(a.intersection(&b), Some(Rect::new(50, 50, 50, 50)));
        assert_eq!(a.intersection(&Rect::new(200, 0, 10, 10)), None);
        assert!(a.contains(99, 99));
        assert!(!a.contains(100, 50));
    }

    #[test]
    fn dpi_scaling_rounds_metrics() {
        let m = Metrics::new(1.5);
        assert_eq!(m.title_h, 54);
        assert_eq!(m.cell_w, 138);
        assert_eq!(m.cell_h, 132);
        assert_eq!(m.icon, 72);
        assert_eq!(m.shadow, 24);
        assert_eq!(m.radius, 18);
    }

    #[test]
    fn look_settings_shape_the_grid_and_fonts() {
        // Default look is the classic geometry.
        let d = Metrics::with_look(1.0, &Look::default());
        let n = Metrics::new(1.0);
        assert_eq!((d.icon, d.cell_w, d.cell_h), (n.icon, n.cell_w, n.cell_h));
        assert_eq!((d.radius, d.shadow), (12, 16));
        assert_eq!(
            (d.title_font(), d.label_font(), d.label_line_h()),
            (14.0, 11.5, 15.0)
        );
        assert_eq!(d.free_icon_height(), 100);

        // Large icons widen and heighten the cells and leave the panel margin alone.
        let big = Metrics::with_look(
            1.0,
            &Look {
                icon_size: 64,
                ..Look::default()
            },
        );
        assert_eq!(big.icon, 64);
        assert_eq!(big.cell_w, 108);
        assert_eq!(big.cell_h, 64 + 8 + 32);
        assert_eq!(big.shadow, 16);

        // No labels: only the icon and its padding remain in the cell.
        let bare = Metrics::with_look(
            1.0,
            &Look {
                show_labels: false,
                ..Look::default()
            },
        );
        assert_eq!(bare.cell_h, 56);
        assert!(!bare.show_labels);
        let f = fence(0, 0, 2 * 92 + 20, 300);
        // A cell is taller than the icon, so the icon sits in the first cell only.
        assert_eq!(
            hit_test(&f, 4, 0, &bare, 10 + 10, 36 + 6 + 10),
            Hot::Icon(0)
        );
        assert_eq!(
            hit_test(&f, 4, 0, &bare, 10 + 10, 36 + 6 + 56 + 10),
            Hot::Icon(2)
        );

        // Bigger text scales the fonts, the line height and the label room.
        let loud = Metrics::with_look(
            1.0,
            &Look {
                label_scale: 130,
                title_scale: 115,
                corner_radius: 0,
                shadow: false,
                ..Look::default()
            },
        );
        assert_eq!(loud.radius, 0);
        assert_eq!(loud.shadow, 0);
        assert_eq!(loud.label_font(), 11.5 * 1.3);
        assert_eq!(loud.label_line_h(), 15.0 * 1.3);
        assert_eq!(loud.title_font(), 14.0 * 1.15);
        assert_eq!(loud.cell_h, 48 + 8 + 2 * 20 + 2);
        // Without labels a free icon keeps its cell; large icons/labels grow the window.
        assert_eq!(bare.free_icon_height(), 100);
        let big_labels = Metrics::with_look(
            1.0,
            &Look {
                icon_size: 64,
                label_scale: 130,
                ..Look::default()
            },
        );
        assert_eq!(big_labels.free_icon_height(), 64 + 6 + 2 * 20 + 2);
    }
}
