//! Rotary knob. Drag up/down to change (hold shift for fine), double-click to
//! type the value. The caller owns the value (immediate mode): `Knob::new(&mut v, range)`
//! then `.show(ui, pal)` returns the `Response`.
//!
//! Sleek style: a thin outer ring (dark track + accent value fill), a
//! gradient-shaded body (a vertical-gradient triangle fan), a rim, a soft top
//! highlight, and a pointer. Everything scales with `diameter`.

use egui::epaint::Mesh;
use egui::{Align2, Color32, FontId, Painter, Pos2, Response, Sense, Stroke, Ui, Vec2};
use std::ops::RangeInclusive;

use crate::theme::Palette;
use crate::type_in;
use crate::util::{fmt_control, label_cell_w, lerp_col, snap_step};

// Sweep runs from lower-left to lower-right with a gap at the bottom; 0deg = up.
const START_DEG: f32 = -135.0;
const END_DEG: f32 = 135.0;

fn dir(deg: f32) -> Vec2 {
    let r = deg.to_radians();
    Vec2::new(r.sin(), -r.cos())
}

pub struct Knob<'a> {
    value: &'a mut f32,
    range: RangeInclusive<f32>,
    diameter: f32,
    label: &'a str,
    suffix: &'a str,
    max_text: &'a str,
    step: Option<f32>,
    hex: bool,
    big_hex: bool,
    min_width: f32,
}

impl<'a> Knob<'a> {
    pub fn new(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self { value, range, diameter: 42.0, label: "", suffix: "", max_text: "", step: None, hex: false, big_hex: false, min_width: 0.0 }
    }

    /// The width [`Knob::show`] lays a knob named `label` out in: the knob's own, or its name's
    /// where the text scale makes the name the wider.
    pub fn cell_width(ui: &Ui, label: &str, diameter: f32) -> f32 {
        if label.is_empty() { diameter } else { label_cell_w(ui, label, label_px(diameter), diameter) }
    }

    /// Snap the value to discrete increments (e.g. `.step(1.0)` over a 0..=15
    /// range gives 16 stops). Whole-number steps read out without decimals.
    pub fn step(mut self, step: f32) -> Self {
        self.step = Some(step);
        self
    }

    /// Show the value as zero-padded hex (00..FF) for SID 0-F parity.
    pub fn hex(mut self, yes: bool) -> Self {
        self.hex = yes;
        self
    }

    /// Print the value across the cap in bold hex, as many digits as the range's top needs (9 and
    /// D on 0..=15, 09 on 0..=255), in the palette's `number` colour -- the pointer's while the
    /// knob is hovered or turned -- with the pointer shortened to a tick at the rim.
    pub fn big_hex(mut self, yes: bool) -> Self {
        self.big_hex = yes;
        self
    }

    /// Lay the knob out in a cell at least `w` wide, centred in it: a row of knobs each given the
    /// widest one's [`Knob::cell_width`] sits evenly spaced whatever their names.
    pub fn min_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }

    pub fn diameter(mut self, d: f32) -> Self {
        self.diameter = d;
        self
    }

    pub fn label(mut self, l: &'a str) -> Self {
        self.label = l;
        self
    }

    /// Unit shown next to the live value readout (e.g. "dB", "ms").
    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }

    /// What the live value readout shows at the top of the range in place of the number, for a
    /// knob whose last stop is not just the next value (e.g. "max").
    pub fn max_text(mut self, t: &'a str) -> Self {
        self.max_text = t;
        self
    }

    pub fn show(self, ui: &mut Ui, pal: &Palette) -> Response {
        let Knob { value, range, diameter, label, suffix, max_text, step, hex, big_hex, min_width } = self;
        let has_label = !label.is_empty();
        let font = crate::ts(label_px(diameter));
        let label_h = if has_label { font + 5.0 } else { 0.0 };
        // At a large text scale the name outgrows the knob; widen the cell so it cannot run
        // into the neighbour's.
        let cell_w = Self::cell_width(ui, label, diameter).max(min_width);
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(cell_w, diameter + label_h),
            Sense::click_and_drag(),
        );

        let lo = *range.start();
        let hi = *range.end();
        let span = (hi - lo).max(1e-6);

        if resp.dragged() {
            let fine = ui.input(|i| i.modifiers.shift);
            let travel = if fine { 600.0 } else { 200.0 }; // px for full range
            // Accumulate a continuous value across frames (temp memory) so a
            // stepped knob advances smoothly instead of sticking within a step.
            let cid = resp.id.with("knob_cont");
            let mut cont = if resp.drag_started() {
                *value
            } else {
                ui.ctx().data(|d| d.get_temp::<f32>(cid)).unwrap_or(*value)
            };
            cont = (cont - resp.drag_delta().y / travel * span).clamp(lo, hi);
            ui.ctx().data_mut(|d| d.insert_temp(cid, cont));
            *value = match step {
                Some(s) => snap_step(cont, lo, s).clamp(lo, hi),
                None => cont,
            };
        }
        let fmt = type_in::Fmt { lo, hi, step, hex: hex || big_hex, suffix };
        if let Some(v) = type_in::show(ui, &resp, pal, label, &[("", *value)], fmt).and_then(|v| v[0]) {
            *value = v;
        }
        let t = ((*value - lo) / span).clamp(0.0, 1.0);
        let val_deg = START_DEG + (END_DEG - START_DEG) * t;

        let center = Pos2::new(rect.center().x, rect.top() + diameter * 0.5);
        let r = diameter * 0.5;
        let arc_w = (diameter / 22.0).clamp(1.5, 4.0);
        let r_ring = r - arc_w * 0.5;
        let r_body = (r_ring - arc_w * 0.5 - 3.0).max(2.0);
        let p = ui.painter();

        // Body: fixed top-lit vertical gradient (does not rotate with the value
        // -- a rotating gradient reads unnatural). `light` points straight up.
        let top = lerp_col(pal.control, Color32::WHITE, 0.14);
        let bot = lerp_col(pal.control, Color32::BLACK, 0.42);
        let mut mesh = Mesh::default();
        mesh.colored_vertex(center, lerp_col(top, bot, 0.5));
        let n = 48;
        for i in 0..=n {
            let a = std::f32::consts::TAU * i as f32 / n as f32;
            let off = Vec2::new(a.cos(), a.sin());
            let pos = center + off * r_body;
            let ty = (off.y + 1.0) * 0.5; // 0 at top, 1 at bottom
            mesh.colored_vertex(pos, lerp_col(top, bot, ty));
        }
        for i in 1..=n as u32 {
            mesh.add_triangle(0, i, i + 1);
        }
        p.add(mesh);

        // Thin lighter edge around the cap (FabFilter-style rim), a touch
        // brighter at the top where it catches the light.
        p.circle_stroke(center, r_body, Stroke::new(1.0, lerp_col(top, Color32::WHITE, 0.16)));
        arc(p, center, r_body - 0.5, -80.0, 80.0, Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 26)));

        // Ring: dark track + accent value fill.
        arc(p, center, r_ring, START_DEG, END_DEG, Stroke::new(arc_w, lerp_col(pal.line, Color32::WHITE, 0.05)));
        if t > 0.001 {
            arc(p, center, r_ring, START_DEG, val_deg, Stroke::new(arc_w, pal.accent));
        }

        // The big number is part of the drawing, sized from the knob rather than by the text scale
        // (the label below is the value to read): the design's 24 px at 1.32 px a point on a
        // 46-point knob.
        let big = if big_hex {
            crate::text::bold(ui.ctx(), diameter * (24.0 / 1.32) / 46.0).map(|font| {
                let cap = crate::text::BOLD_CAP * font.size;
                let g = p.layout_no_wrap(big_hex_text(*value, hi), font, Color32::WHITE);
                // Centred on the figures, which stand on the baseline at cap height.
                let base = g.rows.first().map_or(0.0, |r| r.pos.y + r.row.glyphs.first().map_or(0.0, |gl| gl.pos.y));
                let pos = center - Vec2::new(g.size().x * 0.5, base - cap * 0.5);
                (g, pos)
            })
        } else {
            None
        };

        // Pointer, under the number. Beside one it is a tick at the rim, clear of the digits.
        let d = dir(val_deg);
        let ptr = lerp_col(pal.text, Color32::WHITE, 0.15);
        let (from, to) = if big_hex { (0.88, 0.97) } else { (0.42, 0.92) };
        p.line_segment(
            [center + d * (r_body * from), center + d * (r_body * to)],
            Stroke::new(arc_w.max(1.5), ptr),
        );
        if let Some((g, pos)) = big {
            // egui keeps a dragged widget hovered, wherever the pointer goes.
            p.galley_with_override_text_color(pos, g, if resp.hovered() { ptr } else { pal.number });
        }

        // Below the knob: the name, replaced by a brighter live value while
        // turning/hovering. Drop the unit if it would overflow the knob width.
        if has_label {
            // in hex on a knob whose cap is, as its type-in is
            let hex = hex || big_hex;
            let (text, col) = if resp.dragged() || resp.hovered() {
                let vcol = lerp_col(pal.text, Color32::WHITE, 0.35);
                let full = fmt_control(*value, span, suffix, step, hex);
                let w = p.layout_no_wrap(full.clone(), FontId::proportional(font), vcol).rect.width();
                let text = if !max_text.is_empty() && *value >= hi {
                    max_text.to_string()
                } else if suffix.is_empty() || w <= rect.width() * 0.98 {
                    full
                } else {
                    fmt_control(*value, span, "", step, hex)
                };
                (text, vcol)
            } else {
                (label.to_string(), pal.text_dim)
            };
            p.text(
                Pos2::new(rect.center().x, rect.bottom() - label_h * 0.5),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(font),
                col,
            );
        }

        if resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        resp
    }
}

fn arc(p: &Painter, c: Pos2, r: f32, from: f32, to: f32, stroke: Stroke) {
    let steps = ((to - from).abs() / 7.0).ceil().max(2.0) as usize;
    let mut prev = c + dir(from) * r;
    for i in 1..=steps {
        let deg = from + (to - from) * (i as f32 / steps as f32);
        let cur = c + dir(deg) * r;
        p.line_segment([prev, cur], stroke);
        prev = cur;
    }
}

/// The label's size, before the text scale, on a knob `diameter` across.
fn label_px(diameter: f32) -> f32 {
    (diameter * 0.26).clamp(10.0, 15.0)
}

/// `v` in hex, with as many digits as the range's top `hi` needs.
fn big_hex_text(v: f32, hi: f32) -> String {
    let w = format!("{:X}", hi.round() as i64).len();
    format!("{:0w$X}", v.round() as i64)
}

