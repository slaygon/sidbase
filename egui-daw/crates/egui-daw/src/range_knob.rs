//! Range knob: a rotary knob whose center pointer is a START value and whose outer
//! ring carries a draggable MIN..MAX band. Drag the body to move START; drag near
//! the ring to pull the closer of the two band ends (max down / min up); double-click
//! to type all three. Xfer Serum's value + modulation-range ring, adapted for a
//! stepped 0..N parameter. The caller owns all three values (immediate mode): the
//! widget mutates them and returns the `Response`.

use egui::epaint::Mesh;
use egui::{Align2, Color32, FontId, Painter, Pos2, Response, Sense, Stroke, Ui, Vec2};
use std::ops::RangeInclusive;

use crate::theme::Palette;
use crate::type_in;
use crate::util::{fmt_control, label_cell_w, lerp_col, snap_step};

const START_DEG: f32 = -135.0;
const END_DEG: f32 = 135.0;

fn dir(deg: f32) -> Vec2 {
    let r = deg.to_radians();
    Vec2::new(r.sin(), -r.cos())
}

pub struct RangeKnob<'a> {
    start: &'a mut f32,
    min: &'a mut f32,
    max: &'a mut f32,
    range: RangeInclusive<f32>,
    diameter: f32,
    label: &'a str,
    step: Option<f32>,
    hex: bool,
}

impl<'a> RangeKnob<'a> {
    pub fn new(start: &'a mut f32, min: &'a mut f32, max: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self { start, min, max, range, diameter: 46.0, label: "", step: None, hex: false }
    }

    /// Snap all three values to discrete increments (e.g. `.step(1.0)`).
    pub fn step(mut self, s: f32) -> Self {
        self.step = Some(s);
        self
    }

    /// Show the readout as zero-padded hex (SID 0-F parity).
    pub fn hex(mut self, y: bool) -> Self {
        self.hex = y;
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

    pub fn show(self, ui: &mut Ui, pal: &Palette) -> Response {
        let RangeKnob { start, min, max, range, diameter, label, step, hex } = self;
        let has_label = !label.is_empty();
        let base_font = (diameter * 0.26).clamp(10.0, 15.0);
        let font = crate::ts(base_font);
        let label_h = if has_label { font + 5.0 } else { 0.0 };
        // At a large text scale the name outgrows the knob; widen the cell so it cannot run
        // into the neighbour's.
        let cell_w = if has_label { label_cell_w(ui, label, base_font, diameter) } else { diameter };
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(cell_w, diameter + label_h),
            Sense::click_and_drag(),
        );

        let lo = *range.start();
        let hi = *range.end();
        let span = (hi - lo).max(1e-6);
        let center = Pos2::new(rect.center().x, rect.top() + diameter * 0.5);
        let r = diameter * 0.5;
        let arc_w = (diameter / 22.0).clamp(1.5, 4.0);
        let r_ring = r - arc_w * 0.5;
        let r_body = (r_ring - arc_w * 0.5 - 3.0).max(2.0);
        let deg_of = |v: f32| START_DEG + (END_DEG - START_DEG) * ((v - lo) / span).clamp(0.0, 1.0);

        // Pick the drag target once, at press: inside the body pulls START; out near the
        // ring pulls whichever band end (MIN or MAX) is angularly closer to the press.
        // 0 = start, 1 = min, 2 = max. Held in temp memory for the drag's duration, with a
        // continuous accumulator (so a stepped knob advances smoothly across frames).
        let tid = resp.id.with("rk_target");
        let cid = resp.id.with("rk_cont");
        if resp.drag_started() {
            let target = ui
                .input(|i| i.pointer.press_origin())
                .map(|po| {
                    let off = po - center;
                    if off.length() <= r_body + 2.0 {
                        0u8
                    } else {
                        // When min==max the two ticks coincide; a fixed tie-break would trap the band
                        // at a bound (both at 0 -> can't open). Defer (target 3) and let the first drag
                        // direction pick: up opens MAX, down opens MIN.
                        if *min == *max {
                            3u8
                        } else {
                            let pdeg = off.x.atan2(-off.y).to_degrees();
                            if (pdeg - deg_of(*min)).abs() <= (pdeg - deg_of(*max)).abs() { 1 } else { 2 }
                        }
                    }
                })
                .unwrap_or(0);
            let seed = match target { 1 => *min, 2 => *max, _ => *start };
            ui.ctx().data_mut(|d| {
                d.insert_temp(tid, target);
                d.insert_temp(cid, seed);
            });
        }
        let active = if resp.dragged() {
            let mut target = ui.ctx().data(|d| d.get_temp::<u8>(tid)).unwrap_or(0);
            let fine = ui.input(|i| i.modifiers.shift);
            let travel = if fine { 600.0 } else { 200.0 }; // px for full range
            let mut cont = ui.ctx().data(|d| d.get_temp::<f32>(cid)).unwrap_or(0.0);
            cont = (cont - resp.drag_delta().y / travel * span).clamp(lo, hi);
            ui.ctx().data_mut(|d| d.insert_temp(cid, cont));
            let v = match step {
                Some(s) => snap_step(cont, lo, s).clamp(lo, hi),
                None => cont,
            };
            // Coincident band (target 3): the first move up/down commits to MAX/MIN.
            if target == 3 {
                if v > *min {
                    target = 2;
                } else if v < *min {
                    target = 1;
                }
                if target != 3 {
                    ui.ctx().data_mut(|d| d.insert_temp(tid, target));
                }
            }
            match target {
                1 => *min = v.min(*max),   // min cannot cross above max
                2 => *max = v.max(*min),   // max cannot cross below min
                3 => {}                    // undecided until the drag has a direction
                _ => *start = v,           // start is free within [lo, hi]
            }
            Some(target)
        } else {
            None
        };
        let fmt = type_in::Fmt { lo, hi, step, hex, suffix: "" };
        if let Some(v) = type_in::show(ui, &resp, pal, label, &[("Start", *start), ("Min", *min), ("Max", *max)], fmt) {
            *start = v[0].unwrap_or(*start);
            let (mut mn, mut mx) = (v[1].unwrap_or(*min), v[2].unwrap_or(*max));
            // an end typed past the other takes it along; both typed, they are the band's two ends
            if mn > mx {
                match (v[1], v[2]) {
                    (Some(_), None) => mx = mn,
                    (None, Some(_)) => mn = mx,
                    (Some(_), Some(_)) => std::mem::swap(&mut mn, &mut mx),
                    (None, None) => {}
                }
            }
            (*min, *max) = (mn, mx);
        }

        let p = ui.painter();

        // Body: fixed top-lit vertical gradient (matches Knob).
        let top = lerp_col(pal.control, Color32::WHITE, 0.14);
        let bot = lerp_col(pal.control, Color32::BLACK, 0.42);
        let mut mesh = Mesh::default();
        mesh.colored_vertex(center, lerp_col(top, bot, 0.5));
        let n = 48;
        for i in 0..=n {
            let a = std::f32::consts::TAU * i as f32 / n as f32;
            let off = Vec2::new(a.cos(), a.sin());
            mesh.colored_vertex(center + off * r_body, lerp_col(top, bot, (off.y + 1.0) * 0.5));
        }
        for i in 1..=n as u32 {
            mesh.add_triangle(0, i, i + 1);
        }
        p.add(mesh);
        p.circle_stroke(center, r_body, Stroke::new(1.0, lerp_col(top, Color32::WHITE, 0.16)));

        // Ring: dark track over the whole sweep, an accent band spanning MIN..MAX with a
        // tick at each end (the draggable handles).
        arc(p, center, r_ring, START_DEG, END_DEG, Stroke::new(arc_w, lerp_col(pal.line, Color32::WHITE, 0.05)));
        if *max > *min {
            arc(p, center, r_ring, deg_of(*min), deg_of(*max), Stroke::new(arc_w, lerp_col(pal.accent, Color32::BLACK, 0.30)));
        }
        for (v, act) in [(*min, active == Some(1)), (*max, active == Some(2))] {
            let d = dir(deg_of(v));
            let col = if act { lerp_col(pal.accent, Color32::WHITE, 0.4) } else { pal.accent };
            p.line_segment([center + d * (r_ring - arc_w), center + d * (r_ring + arc_w)], Stroke::new(1.5, col));
        }

        // Pointer at START.
        let d = dir(deg_of(*start));
        p.line_segment(
            [center + d * (r_body * 0.42), center + d * (r_body * 0.92)],
            Stroke::new(arc_w.max(1.5), lerp_col(pal.text, Color32::WHITE, 0.15)),
        );

        // Label, replaced by the active (or hovered START) value while interacting.
        if has_label {
            let (text, col) = if let Some(t) = active {
                let v = match t { 1 => *min, 2 => *max, _ => *start };
                (fmt_control(v, span, "", step, hex), lerp_col(pal.text, Color32::WHITE, 0.35))
            } else if resp.hovered() {
                (fmt_control(*start, span, "", step, hex), lerp_col(pal.text, Color32::WHITE, 0.35))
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
