//! Turn an SVG path into a reusable, tintable icon.
//!
//! `SvgIcon::from_svg("<svg ...>")` (or `from_path(d, vw, vh)`) parses the path
//! once into flattened polygons; `draw`/`draw_padded` fit it into a rect and
//! fill it in a single color via an even-odd scanline mesh -- so holes (a
//! keyhole, a counter) render as holes. Domain-neutral and equally usable in an
//! icon strip cell, a toggle cell, or an icon button.
//!
//! Supported path commands: M L H V C S Q T A Z (absolute + relative). Curves
//! and arcs are flattened to line segments.

use egui::epaint::Mesh;
use egui::{pos2, Color32, Painter, Pos2, Rect, Shape, Stroke};

use std::f32::consts::{PI, TAU};

struct SubPath {
    pts: Vec<Pos2>,
    /// Ended with a Z command -- stroke closes it back to the start.
    closed: bool,
}

pub struct SvgIcon {
    /// Subpaths in view-box units, origin already shifted to (0,0).
    subpaths: Vec<SubPath>,
    vw: f32,
    vh: f32,
}

impl SvgIcon {
    /// Parse a path `d` string with an explicit view-box width/height.
    pub fn from_path(d: &str, vw: f32, vh: f32) -> Self {
        Self { subpaths: parse_path(d), vw: vw.max(1.0), vh: vh.max(1.0) }
    }

    /// Parse a full `<svg>` document: reads the first `viewBox` and every `<path>`'s
    /// `d="..."` (many icons are multi-path -- an outline glyph, a loop of arrows).
    /// Falls back to a 0..24 box if `viewBox` is absent, and to the first `d` if there
    /// are no `<path>` tags.
    pub fn from_svg(svg: &str) -> Self {
        let (mut minx, mut miny, mut vw, mut vh) = (0.0, 0.0, 24.0, 24.0);
        if let Some(vb) = attr(svg, "viewBox") {
            let nums: Vec<f32> = vb.split([' ', ',']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
            if nums.len() == 4 {
                minx = nums[0];
                miny = nums[1];
                vw = nums[2];
                vh = nums[3];
            }
        }
        let mut subpaths = Vec::new();
        for seg in svg.split("<path").skip(1) {
            let tag = &seg[..seg.find('>').unwrap_or(seg.len())]; // this path element's attrs
            if let Some(d) = attr(tag, "d") {
                subpaths.extend(parse_path(d));
            }
        }
        // <rect> primitives (many standard icons use them, e.g. a stop/pause glyph).
        // Corners are squared off -- rx rounding is ignored.
        for seg in svg.split("<rect").skip(1) {
            let tag = &seg[..seg.find('>').unwrap_or(seg.len())];
            let num = |n| attr(tag, n).and_then(|v| v.parse::<f32>().ok());
            if let (Some(x), Some(y), Some(w), Some(hh)) = (num("x"), num("y"), num("width"), num("height")) {
                subpaths.push(SubPath {
                    pts: vec![pos2(x, y), pos2(x + w, y), pos2(x + w, y + hh), pos2(x, y + hh)],
                    closed: true,
                });
            }
        }
        if subpaths.is_empty() {
            subpaths = parse_path(attr(svg, "d").unwrap_or(""));
        }
        let mut icon = Self { subpaths, vw: vw.max(1.0), vh: vh.max(1.0) };
        if minx != 0.0 || miny != 0.0 {
            for sp in &mut icon.subpaths {
                for p in &mut sp.pts {
                    p.x -= minx;
                    p.y -= miny;
                }
            }
        }
        icon
    }

    /// Fit transform (scale, origin x/y) for `rect` inset by `pad`, or `None`.
    fn fit(&self, rect: Rect, pad: f32) -> Option<(f32, f32, f32)> {
        let avail = rect.shrink(pad);
        if avail.width() <= 0.0 || avail.height() <= 0.0 {
            return None;
        }
        let scale = (avail.width() / self.vw).min(avail.height() / self.vh);
        let ox = avail.center().x - self.vw * scale * 0.5;
        let oy = avail.center().y - self.vh * scale * 0.5;
        Some((scale, ox, oy))
    }

    pub fn draw(&self, p: &Painter, rect: Rect, color: Color32) {
        self.draw_padded(p, rect, color, 0.0);
    }

    /// Fit the icon into `rect` (aspect-preserved, centred, inset by `pad`) and
    /// fill it in `color`.
    pub fn draw_padded(&self, p: &Painter, rect: Rect, color: Color32, pad: f32) {
        let Some((scale, ox, oy)) = self.fit(rect, pad) else {
            return;
        };
        let screen: Vec<Vec<Pos2>> = self
            .subpaths
            .iter()
            .map(|sp| sp.pts.iter().map(|q| pos2(ox + q.x * scale, oy + q.y * scale)).collect())
            .collect();
        fill_even_odd(p, &screen, oy, oy + self.vh * scale, color);
    }

    /// Stroke the icon's paths at `width` px instead of filling -- for line
    /// icons (waveforms, glyphs authored with `fill:none; stroke:...`).
    pub fn draw_stroked(&self, p: &Painter, rect: Rect, color: Color32, width: f32) {
        self.draw_stroked_padded(p, rect, color, width, 0.0);
    }

    pub fn draw_stroked_padded(&self, p: &Painter, rect: Rect, color: Color32, width: f32, pad: f32) {
        let Some((scale, ox, oy)) = self.fit(rect, pad) else {
            return;
        };
        for sp in &self.subpaths {
            let mut pts: Vec<Pos2> = sp.pts.iter().map(|q| pos2(ox + q.x * scale, oy + q.y * scale)).collect();
            if sp.closed && pts.len() > 1 {
                pts.push(pts[0]);
            }
            if pts.len() >= 2 {
                p.add(Shape::line(pts, Stroke::new(width, color)));
            }
        }
    }
}

/// Extract the value of `name="..."` (first occurrence).
fn attr<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{}=\"", name);
    let start = s.find(&key)? + key.len();
    let end = s[start..].find('"')? + start;
    Some(&s[start..end])
}

/// Even-odd scanline fill of closed polygons into a tinted mesh. Half-open edge
/// test avoids double-counting shared vertices; 0.5px bands keep edges smooth.
fn fill_even_odd(p: &Painter, subpaths: &[Vec<Pos2>], top: f32, bottom: f32, color: Color32) {
    let dy = 0.5;
    let mut mesh = Mesh::default();
    let mut xs: Vec<f32> = Vec::new();
    let mut y = top;
    while y < bottom {
        let yc = y + dy * 0.5;
        xs.clear();
        for sp in subpaths {
            let m = sp.len();
            for i in 0..m {
                let a = sp[i];
                let b = sp[(i + 1) % m];
                let (lo, hi) = (a.y.min(b.y), a.y.max(b.y));
                if yc >= lo && yc < hi {
                    xs.push(a.x + (yc - a.y) / (b.y - a.y) * (b.x - a.x));
                }
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut i = 0;
        while i + 1 < xs.len() {
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(pos2(xs[i], y), color);
            mesh.colored_vertex(pos2(xs[i + 1], y), color);
            mesh.colored_vertex(pos2(xs[i + 1], y + dy), color);
            mesh.colored_vertex(pos2(xs[i], y + dy), color);
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
            i += 2;
        }
        y += dy;
    }
    if !mesh.is_empty() {
        p.add(mesh);
    }
}

// --- path parsing -----------------------------------------------------------

struct Scan<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scan<'a> {
    fn skip_sep(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b',' | b'\n' | b'\t' | b'\r') {
            self.i += 1;
        }
    }
    /// True if the next non-separator byte is a command letter (or end).
    fn at_command(&mut self) -> bool {
        self.skip_sep();
        self.i >= self.b.len() || self.b[self.i].is_ascii_alphabetic()
    }
    fn command(&mut self) -> Option<u8> {
        self.skip_sep();
        if self.i < self.b.len() && self.b[self.i].is_ascii_alphabetic() {
            let c = self.b[self.i];
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }
    fn num(&mut self) -> f32 {
        self.skip_sep();
        let start = self.i;
        let mut seen_dot = false;
        let mut seen_digit = false;
        if self.i < self.b.len() && matches!(self.b[self.i], b'+' | b'-') {
            self.i += 1;
        }
        while self.i < self.b.len() {
            match self.b[self.i] {
                c if c.is_ascii_digit() => {
                    seen_digit = true;
                    self.i += 1;
                }
                b'.' if !seen_dot => {
                    seen_dot = true;
                    self.i += 1;
                }
                b'e' | b'E' if seen_digit => {
                    self.i += 1;
                    if self.i < self.b.len() && matches!(self.b[self.i], b'+' | b'-') {
                        self.i += 1;
                    }
                    while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                        self.i += 1;
                    }
                    break;
                }
                _ => break,
            }
        }
        if !seen_digit {
            return 0.0;
        }
        std::str::from_utf8(&self.b[start..self.i]).ok().and_then(|s| s.parse().ok()).unwrap_or(0.0)
    }
    fn flag(&mut self) -> bool {
        // SVG arc flags are a single '0' or '1', possibly unseparated.
        self.skip_sep();
        if self.i < self.b.len() && (self.b[self.i] == b'0' || self.b[self.i] == b'1') {
            let v = self.b[self.i] == b'1';
            self.i += 1;
            v
        } else {
            self.num() != 0.0
        }
    }
}

fn parse_path(d: &str) -> Vec<SubPath> {
    let mut sc = Scan { b: d.as_bytes(), i: 0 };
    let mut subpaths: Vec<SubPath> = Vec::new();
    let mut cur: Vec<Pos2> = Vec::new();
    let mut pos = Pos2::ZERO;
    let mut start = Pos2::ZERO;
    let mut prev_cubic: Option<Pos2> = None; // last cubic ctrl2 (abs) for S
    let mut prev_quad: Option<Pos2> = None; // last quad ctrl (abs) for T

    let flush = |cur: &mut Vec<Pos2>, subpaths: &mut Vec<SubPath>, closed: bool| {
        if cur.len() >= 2 {
            subpaths.push(SubPath { pts: std::mem::take(cur), closed });
        } else {
            cur.clear();
        }
    };

    while let Some(cmd0) = sc.command() {
        let mut cmd = cmd0;
        loop {
            let rel = cmd.is_ascii_lowercase();
            let up = cmd.to_ascii_uppercase();
            if up != b'Z' && sc.at_command() {
                break; // no more coordinate sets for this command
            }
            match up {
                b'M' => {
                    let (x, y) = (sc.num(), sc.num());
                    pos = if rel { pos + egui::vec2(x, y) } else { pos2(x, y) };
                    flush(&mut cur, &mut subpaths, false);
                    cur.push(pos);
                    start = pos;
                    cmd = if rel { b'l' } else { b'L' }; // subsequent pairs are implicit lineto
                }
                b'L' => {
                    let (x, y) = (sc.num(), sc.num());
                    pos = if rel { pos + egui::vec2(x, y) } else { pos2(x, y) };
                    cur.push(pos);
                }
                b'H' => {
                    let x = sc.num();
                    pos.x = if rel { pos.x + x } else { x };
                    cur.push(pos);
                }
                b'V' => {
                    let y = sc.num();
                    pos.y = if rel { pos.y + y } else { y };
                    cur.push(pos);
                }
                b'C' => {
                    let c1 = read_pt(&mut sc, pos, rel);
                    let c2 = read_pt(&mut sc, pos, rel);
                    let end = read_pt(&mut sc, pos, rel);
                    cubic(pos, c1, c2, end, &mut cur);
                    prev_cubic = Some(c2);
                    prev_quad = None;
                    pos = end;
                }
                b'S' => {
                    let c1 = prev_cubic.map_or(pos, |c2| pos + (pos - c2));
                    let c2 = read_pt(&mut sc, pos, rel);
                    let end = read_pt(&mut sc, pos, rel);
                    cubic(pos, c1, c2, end, &mut cur);
                    prev_cubic = Some(c2);
                    prev_quad = None;
                    pos = end;
                }
                b'Q' => {
                    let c = read_pt(&mut sc, pos, rel);
                    let end = read_pt(&mut sc, pos, rel);
                    quad(pos, c, end, &mut cur);
                    prev_quad = Some(c);
                    prev_cubic = None;
                    pos = end;
                }
                b'T' => {
                    let c = prev_quad.map_or(pos, |q| pos + (pos - q));
                    let end = read_pt(&mut sc, pos, rel);
                    quad(pos, c, end, &mut cur);
                    prev_quad = Some(c);
                    prev_cubic = None;
                    pos = end;
                }
                b'A' => {
                    let (rx, ry) = (sc.num(), sc.num());
                    let phi = sc.num();
                    let large = sc.flag();
                    let sweep = sc.flag();
                    let end = read_pt(&mut sc, pos, rel);
                    arc(pos, rx, ry, phi, large, sweep, end, &mut cur);
                    prev_cubic = None;
                    prev_quad = None;
                    pos = end;
                }
                b'Z' => {
                    flush(&mut cur, &mut subpaths, true);
                    pos = start;
                    break;
                }
                _ => break,
            }
            if up != b'C' && up != b'S' {
                prev_cubic = None;
            }
            if up != b'Q' && up != b'T' {
                prev_quad = None;
            }
        }
    }
    flush(&mut cur, &mut subpaths, false);
    subpaths
}

fn read_pt(sc: &mut Scan, pos: Pos2, rel: bool) -> Pos2 {
    let (x, y) = (sc.num(), sc.num());
    if rel {
        pos + egui::vec2(x, y)
    } else {
        pos2(x, y)
    }
}

const CURVE_STEPS: usize = 16;

fn cubic(p0: Pos2, c1: Pos2, c2: Pos2, p1: Pos2, out: &mut Vec<Pos2>) {
    for i in 1..=CURVE_STEPS {
        let t = i as f32 / CURVE_STEPS as f32;
        let u = 1.0 - t;
        let x = u * u * u * p0.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * p1.x;
        let y = u * u * u * p0.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * p1.y;
        out.push(pos2(x, y));
    }
}

fn quad(p0: Pos2, c: Pos2, p1: Pos2, out: &mut Vec<Pos2>) {
    for i in 1..=CURVE_STEPS {
        let t = i as f32 / CURVE_STEPS as f32;
        let u = 1.0 - t;
        let x = u * u * p0.x + 2.0 * u * t * c.x + t * t * p1.x;
        let y = u * u * p0.y + 2.0 * u * t * c.y + t * t * p1.y;
        out.push(pos2(x, y));
    }
}

#[allow(clippy::too_many_arguments)]
fn arc(pos: Pos2, mut rx: f32, mut ry: f32, phi_deg: f32, large: bool, sweep: bool, end: Pos2, out: &mut Vec<Pos2>) {
    if rx == 0.0 || ry == 0.0 || (pos - end).length() < 1e-6 {
        out.push(end);
        return;
    }
    rx = rx.abs();
    ry = ry.abs();
    let phi = phi_deg.to_radians();
    let (cp, sp) = (phi.cos(), phi.sin());
    let dx = (pos.x - end.x) * 0.5;
    let dy = (pos.y - end.y) * 0.5;
    let x1 = cp * dx + sp * dy;
    let y1 = -sp * dx + cp * dy;
    let lam = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }
    let sign = if large != sweep { 1.0 } else { -1.0 };
    let num = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let co = sign * (num / den).sqrt();
    let cxp = co * rx * y1 / ry;
    let cyp = -co * ry * x1 / rx;
    let cx = cp * cxp - sp * cyp + (pos.x + end.x) * 0.5;
    let cy = sp * cxp + cp * cyp + (pos.y + end.y) * 0.5;
    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let dot = ux * vx + uy * vy;
        let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt();
        let mut a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let ux = (x1 - cxp) / rx;
    let uy = (y1 - cyp) / ry;
    let theta1 = ang(1.0, 0.0, ux, uy);
    let mut dtheta = ang(ux, uy, (-x1 - cxp) / rx, (-y1 - cyp) / ry);
    if !sweep && dtheta > 0.0 {
        dtheta -= TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += TAU;
    }
    let steps = (dtheta.abs() / (PI / 16.0)).ceil().max(2.0) as usize;
    for i in 1..=steps {
        let t = theta1 + dtheta * (i as f32 / steps as f32);
        let x = cp * rx * t.cos() - sp * ry * t.sin() + cx;
        let y = sp * rx * t.cos() + cp * ry * t.sin() + cy;
        out.push(pos2(x, y));
    }
}
