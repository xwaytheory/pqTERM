//! Pure grid geometry — faithful port of `src/shared/grid.ts` and `src/shared/order.ts`.
//!
//! Areas are normalized rectangles in unit space 0..1. `MIN_PANE_W`/`MIN_PANE_H` here are the
//! unit-space minimums used by TS `resizePanes` (0.08); the pixel constants (`term-geometry.ts`)
//! stay in the renderer.

use std::collections::HashSet;

use crate::store::{Area, PaneState};

pub const GRID_GAP: f64 = 6.0;
pub const FULL: Area = Area {
    x: 0.0,
    y: 0.0,
    w: 1.0,
    h: 1.0,
};

/// Unit-space minimum pane size for drag-resize (TS `resizePanes` defaults).
pub const MIN_PANE_W: f64 = 0.08;
pub const MIN_PANE_H: f64 = 0.08;

const ALIGN_EPS: f64 = 1e-5;

pub fn area(r: &Area) -> f64 {
    r.w * r.h
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Orient {
    V,
    H,
}

pub fn orient_for(r: &Area) -> Orient {
    if r.w >= r.h {
        Orient::V
    } else {
        Orient::H
    }
}

pub fn split_rect(r: &Area, orient: Orient) -> [Area; 2] {
    match orient {
        Orient::V => {
            let w = r.w / 2.0;
            [
                Area { x: r.x, y: r.y, w, h: r.h },
                Area { x: r.x + w, y: r.y, w: r.w - w, h: r.h },
            ]
        }
        Orient::H => {
            let h = r.h / 2.0;
            [
                Area { x: r.x, y: r.y, w: r.w, h },
                Area { x: r.x, y: r.y + h, w: r.w, h: r.h - h },
            ]
        }
    }
}

fn largest_cell_index(cells: &[Area]) -> usize {
    let mut bi = 0;
    let mut ba = -1.0;
    for (i, c) in cells.iter().enumerate() {
        let a = area(c);
        if a > ba {
            ba = a;
            bi = i;
        }
    }
    bi
}

/// Repeatedly halve the largest cell until we reach `count` rects.
pub fn split_from_cells(count: usize, seeds: &[Area]) -> Vec<Area> {
    let mut cells: Vec<Area> = if seeds.is_empty() {
        vec![FULL]
    } else {
        seeds.to_vec()
    };
    let mut safety = 0;
    while cells.len() < count && safety < 4096 {
        safety += 1;
        let bi = largest_cell_index(&cells);
        let cell = cells[bi];
        let parts = split_rect(&cell, orient_for(&cell));
        cells.splice(bi..=bi, parts);
    }
    cells
}

fn uniform_grid(cols: usize, rows: usize) -> Vec<Area> {
    let mut out = Vec::with_capacity(cols * rows);
    for y in 0..rows {
        for x in 0..cols {
            out.push(Area {
                x: (x as f64 / cols as f64) * FULL.w,
                y: (y as f64 / rows as f64) * FULL.h,
                w: FULL.w / cols as f64,
                h: FULL.h / rows as f64,
            });
        }
    }
    out
}

fn rows_layout(counts: &[usize]) -> Vec<Area> {
    let rows = counts.len();
    let h = 1.0 / rows as f64;
    let mut out = Vec::new();
    for (r, &count) in counts.iter().enumerate() {
        for i in 0..count {
            out.push(Area {
                x: i as f64 / count as f64,
                y: r as f64 * h,
                w: 1.0 / count as f64,
                h,
            });
        }
    }
    out
}

fn uniform_template(n: usize) -> Option<(usize, usize)> {
    match n {
        1 => Some((1, 1)),
        2 => Some((2, 1)),
        3 => Some((3, 1)),
        4 => Some((2, 2)),
        6 => Some((3, 2)),
        8 => Some((4, 2)),
        9 => Some((3, 3)),
        _ => None,
    }
}

fn tile_template(n: usize) -> Option<&'static [usize]> {
    match n {
        10 => Some(&[5, 5]),
        11 => Some(&[4, 4, 3]),
        12 => Some(&[4, 4, 4]),
        13 => Some(&[5, 4, 4]),
        14 => Some(&[5, 5, 4]),
        15 => Some(&[5, 5, 5]),
        16 => Some(&[4, 4, 4, 4]),
        17 => Some(&[5, 4, 4, 4]),
        18 => Some(&[5, 5, 4, 4]),
        19 => Some(&[5, 5, 5, 4]),
        20 => Some(&[5, 5, 5, 5]),
        _ => None,
    }
}

/// Default areas for `count` panes (TS `defaultAreas`).
pub fn default_areas(count: usize) -> Vec<Area> {
    let n = count.max(1);
    if n == 5 {
        return rows_layout(&[3, 2]);
    }
    if n == 7 {
        return rows_layout(&[4, 3]);
    }
    if let Some((cols, rows)) = uniform_template(n) {
        return uniform_grid(cols, rows);
    }
    if let Some(tile) = tile_template(n) {
        return rows_layout(tile);
    }
    let cols = 5;
    let rows = n.div_ceil(cols);
    let mut counts = Vec::with_capacity(rows);
    let mut left = n;
    for _ in 0..rows {
        let take = cols.min(left);
        counts.push(take);
        left -= take;
    }
    rows_layout(&counts)
}

/// Unit-space rectangle for a snap zone (TS `zoneRect`); unknown zone → `None`.
pub fn zone_rect(zone: &str) -> Option<Area> {
    let r = match zone {
        "full" => Area { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
        "left" => Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 },
        "right" => Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 },
        "top" => Area { x: 0.0, y: 0.0, w: 1.0, h: 0.5 },
        "bottom" => Area { x: 0.0, y: 0.5, w: 1.0, h: 0.5 },
        "tl" => Area { x: 0.0, y: 0.0, w: 0.5, h: 0.5 },
        "tr" => Area { x: 0.5, y: 0.0, w: 0.5, h: 0.5 },
        "bl" => Area { x: 0.0, y: 0.5, w: 0.5, h: 0.5 },
        "br" => Area { x: 0.5, y: 0.5, w: 0.5, h: 0.5 },
        _ => return None,
    };
    Some(r)
}

/// The leftover (L-shaped) cells after a corner is taken (TS `CORNER_SEEDS`).
fn corner_seeds(zone: &str) -> Option<[Area; 2]> {
    let right_half = Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 };
    let left_half = Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 };
    let top_left = Area { x: 0.0, y: 0.0, w: 0.5, h: 0.5 };
    let top_right = Area { x: 0.5, y: 0.0, w: 0.5, h: 0.5 };
    let bottom_left = Area { x: 0.0, y: 0.5, w: 0.5, h: 0.5 };
    let bottom_right = Area { x: 0.5, y: 0.5, w: 0.5, h: 0.5 };
    match zone {
        "tl" => Some([right_half, bottom_left]),
        "bl" => Some([right_half, top_left]),
        "tr" => Some([left_half, bottom_right]),
        "br" => Some([left_half, top_right]),
        _ => None,
    }
}

fn complement_cells(zone: &str) -> Option<Vec<Area>> {
    match zone {
        "left" | "right" => {
            let x = if zone == "left" { 0.5 } else { 0.0 };
            Some(vec![Area { x, y: 0.0, w: 0.5, h: 1.0 }])
        }
        "top" | "bottom" => {
            let y = if zone == "top" { 0.5 } else { 0.0 };
            Some(vec![Area { x: 0.0, y, w: 1.0, h: 0.5 }])
        }
        "tl" | "tr" | "bl" | "br" => corner_seeds(zone).map(|s| s.to_vec()),
        _ => None,
    }
}

/// New areas when `snapped_index` takes `zone`.
/// `None` for `full` (caller zooms), bad index, or unknown zone (TS `snapAreas`).
pub fn snap_areas(count: usize, snapped_index: usize, zone: &str) -> Option<Vec<Area>> {
    let n = count.max(1);
    if zone == "full" {
        return None;
    }
    if snapped_index >= n {
        return None;
    }
    let target = zone_rect(zone)?;
    let comp = complement_cells(zone)?;
    let rest = split_from_cells(n - 1, &comp);
    if rest.len() != n - 1 {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if i == snapped_index {
            out.push(target);
        } else {
            out.push(rest[if i < snapped_index { i } else { i - 1 }]);
        }
    }
    Some(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
}

pub const RESIZE_EDGES: [ResizeEdge; 8] = [
    ResizeEdge::N,
    ResizeEdge::S,
    ResizeEdge::E,
    ResizeEdge::W,
    ResizeEdge::Ne,
    ResizeEdge::Nw,
    ResizeEdge::Se,
    ResizeEdge::Sw,
];

impl ResizeEdge {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "n" => Some(Self::N),
            "s" => Some(Self::S),
            "e" => Some(Self::E),
            "w" => Some(Self::W),
            "ne" => Some(Self::Ne),
            "nw" => Some(Self::Nw),
            "se" => Some(Self::Se),
            "sw" => Some(Self::Sw),
            _ => None,
        }
    }

    fn has_e(self) -> bool {
        matches!(self, Self::E | Self::Ne | Self::Se)
    }

    fn has_w(self) -> bool {
        matches!(self, Self::W | Self::Nw | Self::Sw)
    }

    fn has_n(self) -> bool {
        matches!(self, Self::N | Self::Ne | Self::Nw)
    }

    fn has_s(self) -> bool {
        matches!(self, Self::S | Self::Se | Self::Sw)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Start,
    End,
}

#[derive(Clone, Copy, Debug)]
struct Seg {
    from: f64,
    to: f64,
    pane: usize,
    side: Side,
}

fn spans_at(areas: &[Area], vertical: bool, line: f64, axis: Side) -> Vec<Seg> {
    let mut segs = Vec::new();
    for (i, r) in areas.iter().enumerate() {
        let (lo, hi) = if vertical { (r.x, r.x + r.w) } else { (r.y, r.y + r.h) };
        let (cross_lo, cross_hi) = if vertical { (r.y, r.y + r.h) } else { (r.x, r.x + r.w) };
        let edge = if axis == Side::End { hi } else { lo };
        if (edge - line).abs() > ALIGN_EPS {
            continue;
        }
        if cross_hi - cross_lo <= ALIGN_EPS {
            continue;
        }
        segs.push(Seg { from: cross_lo, to: cross_hi, pane: i, side: axis });
    }
    segs
}

fn components_of(segs: &[Seg]) -> Vec<Vec<Seg>> {
    let mut sorted: Vec<Seg> = segs.to_vec();
    sorted.sort_by(|a, b| {
        a.from
            .total_cmp(&b.from)
            .then(a.to.total_cmp(&b.to))
    });
    let mut comps: Vec<Vec<Seg>> = Vec::new();
    let mut cur: Vec<Seg> = Vec::new();
    let mut reach = f64::NEG_INFINITY;
    for s in sorted {
        if !cur.is_empty() && s.from > reach + ALIGN_EPS {
            comps.push(cur);
            cur = Vec::new();
        }
        cur.push(s);
        reach = reach.max(s.to);
    }
    if !cur.is_empty() {
        comps.push(cur);
    }
    comps
}

fn complete_coverage(comp: &[Seg]) -> bool {
    let mut sorted: Vec<Seg> = comp.to_vec();
    sorted.sort_by(|a, b| {
        a.from
            .total_cmp(&b.from)
            .then(a.to.total_cmp(&b.to))
    });
    for seg in &sorted {
        let mut cover = seg.from;
        for other in &sorted {
            if other.side == seg.side || other.to <= cover {
                continue;
            }
            if other.from > cover + ALIGN_EPS {
                break;
            }
            cover = cover.max(other.to);
            if cover >= seg.to - ALIGN_EPS {
                break;
            }
        }
        if cover < seg.to - ALIGN_EPS {
            return false;
        }
    }
    true
}

fn apply_shift(
    areas: &[Area],
    comp: &[Seg],
    vertical: bool,
    delta: f64,
    min_size: f64,
    line: f64,
) -> Option<Vec<Area>> {
    if comp.is_empty() || !complete_coverage(comp) {
        return None;
    }
    let mut lower = -line;
    let mut upper = 1.0 - line;
    for seg in comp {
        let r = areas[seg.pane];
        let room = ((if vertical { r.w } else { r.h }) - min_size).max(0.0);
        if seg.side == Side::End {
            lower = lower.max(-room);
        } else {
            upper = upper.min(room);
        }
    }
    let applied = lower.max(upper.min(delta));
    if applied == 0.0 {
        return None;
    }
    let mut out = areas.to_vec();
    for seg in comp {
        let r = areas[seg.pane];
        let start = seg.side == Side::Start;
        out[seg.pane] = if vertical {
            Area {
                x: r.x + if start { applied } else { 0.0 },
                w: r.w + if start { -applied } else { applied },
                y: r.y,
                h: r.h,
            }
        } else {
            Area {
                x: r.x,
                w: r.w,
                y: r.y + if start { applied } else { 0.0 },
                h: r.h + if start { -applied } else { applied },
            }
        };
    }
    Some(out)
}

fn shift_edge(
    areas: &[Area],
    panes: &[PaneState],
    pane_id: &str,
    vertical: bool,
    side: Side,
    delta: f64,
    min_size: f64,
) -> Vec<Area> {
    if delta == 0.0 {
        return areas.to_vec();
    }
    let Some(index) = panes.iter().position(|p| p.id == pane_id) else {
        return areas.to_vec();
    };
    let self_a = areas[index];
    let lo = if vertical { self_a.x } else { self_a.y };
    let size = if vertical { self_a.w } else { self_a.h };
    let line = if side == Side::End { lo + size } else { lo };
    if line <= ALIGN_EPS || line >= 1.0 - ALIGN_EPS {
        return areas.to_vec();
    }
    let mut all = spans_at(areas, vertical, line, Side::Start);
    all.extend(spans_at(areas, vertical, line, Side::End));
    let cross_lo = if vertical { self_a.y } else { self_a.x };
    let cross_hi = if vertical { self_a.y + self_a.h } else { self_a.x + self_a.w };
    let local: Vec<Seg> = all
        .iter()
        .copied()
        .filter(|s| s.from < cross_hi - ALIGN_EPS && s.to > cross_lo + ALIGN_EPS)
        .collect();
    if let Some(moved) = apply_shift(areas, &local, vertical, delta, min_size, line) {
        return moved;
    }
    let full = components_of(&all)
        .into_iter()
        .find(|c| c.iter().any(|s| s.pane == index && s.side == side));
    if let Some(comp) = full {
        if let Some(moved) = apply_shift(areas, &comp, vertical, delta, min_size, line) {
            return moved;
        }
    }
    areas.to_vec()
}

/// Drag-resize pane `pane_id` by `edge` with deltas `dx`/`dy` in unit space
/// (TS `resizePanes`). `areas` and `panes` are parallel; `None` when the move
/// is impossible or changes nothing (outer frame edges never move; nothing
/// shrinks below `MIN_PANE_W`/`MIN_PANE_H`).
pub fn resize_panes(
    areas: &[Area],
    panes: &[PaneState],
    pane_id: &str,
    edge: ResizeEdge,
    dx: f64,
    dy: f64,
) -> Option<Vec<Area>> {
    if areas.len() != panes.len() || !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let mut out = areas.to_vec();
    if edge.has_e() || edge.has_w() {
        let side = if edge.has_e() { Side::End } else { Side::Start };
        out = shift_edge(&out, panes, pane_id, true, side, dx, MIN_PANE_W);
    }
    if edge.has_n() || edge.has_s() {
        let side = if edge.has_s() { Side::End } else { Side::Start };
        out = shift_edge(&out, panes, pane_id, false, side, dy, MIN_PANE_H);
    }
    if out == areas {
        None
    } else {
        Some(out)
    }
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    hi.min(lo.max(v))
}

fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

fn normalize_area(r: &Area) -> Area {
    let w = clamp(r.w, 0.0, 1.0);
    let h = clamp(r.h, 0.0, 1.0);
    Area {
        x: round6(clamp(r.x, 0.0, 1.0 - w)),
        y: round6(clamp(r.y, 0.0, 1.0 - h)),
        w: round6(0.000001_f64.max(w)),
        h: round6(0.000001_f64.max(h)),
    }
}

/// Areas for every pane, parallel to `panes` (TS `resolveAreas`): explicit areas
/// are normalized/clamped, missing ones fall back to `default_areas`.
pub fn resolve_areas(panes: &[PaneState]) -> Vec<Area> {
    let def = default_areas(panes.len());
    panes
        .iter()
        .enumerate()
        .map(|(i, p)| match &p.area {
            Some(a) => normalize_area(a),
            None => def[i],
        })
        .collect()
}

/// Write `areas` onto `panes` positionally (parallel slices; extra items ignored).
pub fn apply_areas_to_panes(panes: &mut [PaneState], areas: &[Area]) {
    for (p, a) in panes.iter_mut().zip(areas.iter()) {
        p.area = Some(*a);
    }
}

/// Reorder `items` to follow `ids` (TS `reorderByIds`): duplicate and unknown
/// ids are ignored, items not named are appended. `None` when the order does
/// not change (empty `ids` or identity), so callers can skip the persist.
pub fn reorder_by_ids<T>(items: Vec<T>, ids: &[String], get_id: impl Fn(&T) -> &str) -> Option<Vec<T>> {
    let mut order: Vec<usize> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for id in ids {
        if !seen.insert(id.as_str()) {
            continue;
        }
        if let Some(idx) = items.iter().position(|it| get_id(it) == id.as_str()) {
            order.push(idx);
        }
    }
    if order.is_empty() {
        return None;
    }
    for idx in 0..items.len() {
        if !order.contains(&idx) {
            order.push(idx);
        }
    }
    if order.iter().enumerate().all(|(i, &idx)| i == idx) {
        return None;
    }
    let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
    Some(
        order
            .iter()
            .map(|&i| slots[i].take().expect("order is a permutation"))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{AgentMode, BrowserAccess};

    const EPS: f64 = 1e-9;

    fn pane(id: &str, area: Option<Area>) -> PaneState {
        PaneState {
            id: id.to_string(),
            engine: None,
            title: String::new(),
            title_locked: None,
            model: None,
            session_handle: None,
            session_id: None,
            parent_session_id: None,
            area,
            mode: AgentMode::Build,
            browser_access: BrowserAccess::Off,
            orchestrator: false,
            orchestrator_max_rounds: crate::brain::BRAIN_DEFAULT_MAX_ROUNDS,
        }
    }

    fn overlaps(a: &Area, b: &Area) -> bool {
        let ox = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
        let oy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
        ox > EPS && oy > EPS
    }

    fn covers_unit(cells: &[Area]) -> bool {
        let sum: f64 = cells.iter().map(area).sum();
        if (sum - 1.0).abs() > 1e-6 {
            return false;
        }
        for c in cells {
            if c.x < -EPS || c.y < -EPS || c.x + c.w > 1.0 + EPS || c.y + c.h > 1.0 + EPS {
                return false;
            }
            if c.w <= 0.0 || c.h <= 0.0 {
                return false;
            }
        }
        for i in 0..cells.len() {
            for j in (i + 1)..cells.len() {
                if overlaps(&cells[i], &cells[j]) {
                    return false;
                }
            }
        }
        true
    }

    fn approx(a: &Area, b: &Area) -> bool {
        (a.x - b.x).abs() < 1e-9
            && (a.y - b.y).abs() < 1e-9
            && (a.w - b.w).abs() < 1e-9
            && (a.h - b.h).abs() < 1e-9
    }

    #[test]
    fn default_areas_small_and_large_cover_unit() {
        for n in 1..=9 {
            let cells = default_areas(n);
            assert_eq!(cells.len(), n, "count {n}");
            assert!(covers_unit(&cells), "count {n}");
        }
        for n in [10, 11, 13, 20, 21, 26] {
            let cells = default_areas(n);
            assert_eq!(cells.len(), n, "count {n}");
            assert!(covers_unit(&cells), "count {n}");
            for c in &cells {
                assert!(c.w > 0.0 && c.h > 0.0);
            }
        }
        // 5 = 3+2 rows, 11 tiles 4+4+3
        let five = default_areas(5);
        assert!(approx(&five[0], &Area { x: 0.0, y: 0.0, w: 1.0 / 3.0, h: 0.5 }));
        assert!(approx(&five[3], &Area { x: 0.0, y: 0.5, w: 0.5, h: 0.5 }));
        let eleven = default_areas(11);
        assert!(approx(&eleven[8], &Area { x: 0.0, y: 2.0 / 3.0, w: 1.0 / 3.0, h: 1.0 / 3.0 }));
        assert_eq!(default_areas(0).len(), 1);
    }

    #[test]
    fn snap_areas_halves_corners_and_unknown_zone() {
        // right half on 6 panes: slot 0 stable, rest fills left half, unit covered
        let cells = snap_areas(6, 0, "right").expect("right");
        assert!(approx(&cells[0], &Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }));
        assert!(covers_unit(&cells));
        for c in &cells[1..] {
            assert!(c.x >= -EPS && c.x + c.w <= 0.5 + EPS);
        }
        // left keeps the target index
        let left = snap_areas(4, 2, "left").expect("left");
        assert!(approx(&left[2], &Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }));
        // top / bottom
        let top = snap_areas(2, 1, "top").expect("top");
        assert!(approx(&top[1], &Area { x: 0.0, y: 0.0, w: 1.0, h: 0.5 }));
        assert!(covers_unit(&top));
        let bottom = snap_areas(3, 0, "bottom").expect("bottom");
        assert!(approx(&bottom[0], &Area { x: 0.0, y: 0.5, w: 1.0, h: 0.5 }));
        assert!(covers_unit(&bottom));
        // corners on 6 panes
        for zone in ["tl", "tr", "bl", "br"] {
            let cells = snap_areas(6, 1, zone).expect(zone);
            let target = zone_rect(zone).unwrap();
            assert!(approx(&cells[1], &target), "{zone}");
            assert!(covers_unit(&cells), "{zone}");
        }
        // full → None (caller zooms), unknown zone → None, bad index → None, single pane → None
        assert!(snap_areas(4, 0, "full").is_none());
        assert!(snap_areas(4, 0, "middle").is_none());
        assert!(snap_areas(4, 4, "left").is_none());
        assert!(snap_areas(1, 0, "left").is_none());
    }

    #[test]
    fn resolve_and_apply_areas() {
        let panes = vec![pane("a", None), pane("b", None), pane("c", None)];
        let areas = resolve_areas(&panes);
        assert_eq!(areas.len(), 3);
        assert!((areas.iter().map(area).sum::<f64>() - 1.0).abs() < 1e-6);

        let bad = resolve_areas(&[pane("x", Some(Area { x: -1.0, y: 0.0, w: 3.0, h: 0.0 }))]);
        assert!(bad[0].w > 0.0 && bad[0].h > 0.0 && bad[0].x >= 0.0);
        let clamped = resolve_areas(&[pane("x", Some(Area { x: 2.0, y: 0.0, w: 0.5, h: 1.0 }))]);
        assert!(clamped[0].x <= 0.5);

        let mut panes = vec![pane("a", None), pane("b", None)];
        let areas = vec![Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }, Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }];
        apply_areas_to_panes(&mut panes, &areas);
        assert_eq!(panes[0].area, Some(areas[0]));
        assert_eq!(panes[1].area, Some(areas[1]));
    }

    #[test]
    fn resize_panes_clamps_to_minimum_and_ignores_outer_edges() {
        let panes = vec![
            pane("a", None),
            pane("b", None),
        ];
        let areas = vec![
            Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 },
            Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 },
        ];
        // drag far right: a stops at 1 - MIN_PANE_W, b keeps MIN_PANE_W
        let out = resize_panes(&areas, &panes, "a", ResizeEdge::E, 1.0, 0.0).expect("resize");
        assert!((out[0].w - (1.0 - MIN_PANE_W)).abs() < 1e-9);
        assert!((out[1].w - MIN_PANE_W).abs() < 1e-9);
        assert!((out[1].x - (1.0 - MIN_PANE_W)).abs() < 1e-9);
        assert!(covers_unit(&out));

        // normal move: both sides move together
        let mid = resize_panes(&areas, &panes, "a", ResizeEdge::E, 0.125, 0.0).expect("mid");
        assert!((mid[0].w - 0.625).abs() < 1e-9);
        assert!((mid[1].w - 0.375).abs() < 1e-9);
        // opposite edge (b/w) gives the mirrored result
        let mirrored = resize_panes(&areas, &panes, "b", ResizeEdge::W, 0.125, 0.0).expect("mirror");
        assert!(approx(&mirrored[0], &mid[0]) && approx(&mirrored[1], &mid[1]));

        // zero delta, unknown id, outer frame edge → None (no change)
        assert!(resize_panes(&areas, &panes, "a", ResizeEdge::E, 0.0, 0.0).is_none());
        assert!(resize_panes(&areas, &panes, "zz", ResizeEdge::E, 0.1, 0.0).is_none());
        assert!(resize_panes(&areas, &panes, "a", ResizeEdge::W, 0.1, 0.0).is_none());
        // single full pane: no shared edge anywhere
        let one = vec![pane("solo", None)];
        let full = vec![FULL];
        for e in RESIZE_EDGES {
            assert!(resize_panes(&full, &one, "solo", e, 0.25, -0.25).is_none());
        }
        // non-finite delta → None
        assert!(resize_panes(&areas, &panes, "a", ResizeEdge::E, f64::NAN, 0.0).is_none());
    }

    #[test]
    fn reorder_by_ids_reorders_with_duplicates_and_bad_lengths() {
        let items = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // full permutation
        let out = reorder_by_ids(items.clone(), &ids(&["c", "a", "b"]), |s| s.as_str()).unwrap();
        assert_eq!(out, vec!["c", "a", "b"]);
        // duplicates collapse, leftovers appended
        let out = reorder_by_ids(items.clone(), &ids(&["x", "c", "c"]), |s| s.as_str()).unwrap();
        assert_eq!(out, vec!["c", "a", "b"]);
        // shorter list keeps the remaining items in order
        let out = reorder_by_ids(items.clone(), &ids(&["b"]), |s| s.as_str()).unwrap();
        assert_eq!(out, vec!["b", "a", "c"]);
        // wrong length: extra unknown ids are ignored, order still valid
        let out = reorder_by_ids(items.clone(), &ids(&["b", "a", "c", "zz"]), |s| s.as_str()).unwrap();
        assert_eq!(out, vec!["b", "a", "c"]);
        // identity and empty ids → no change (None)
        assert!(reorder_by_ids(items.clone(), &ids(&["a", "b", "c"]), |s| s.as_str()).is_none());
        assert!(reorder_by_ids(items.clone(), &ids(&[]), |s| s.as_str()).is_none());
        assert!(reorder_by_ids(items.clone(), &ids(&["zz"]), |s| s.as_str()).is_none());
    }
}
