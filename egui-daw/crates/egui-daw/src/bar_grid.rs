//! Stepped bar-grid editor: a row of columns, each an integer value in a
//! (possibly bipolar) range, drawn as bars from a center line. Drag to paint
//! values (snapped to whole steps), with a live value chip. Optional playback
//! head with a trail and a loop-region marker.
//!
//! Domain-neutral: the caller decides what a column/value means (a pitch offset,
//! a fixed note, a pulse width...) and owns the data. Immediate mode -- `show`
//! draws `values` and returns the edits made this frame.

use egui::epaint::Mesh;
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::text::rotated_text;
use crate::theme::Palette;
use crate::util::{lerp_col, vgrad_rect};

/// Styling for the vertical column labels -- entirely caller-controlled.
#[derive(Clone)]
pub struct LabelStyle {
    /// Font family + size.
    pub font: FontId,
    /// Colour, including alpha for transparency.
    pub color: Color32,
    /// Rotation in radians, clockwise (+PI/2 reads top-to-bottom).
    pub angle: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum BarGridEdit {
    /// A column's value changed.
    Value { col: usize, value: i32 },
    /// The loop region was dragged (start / repeat / end column indices, inclusive). The bar spans
    /// start..=end; steps start..repeat are the one-shot lead-in, repeat..=end is the loop.
    Loop { start: usize, repeat: usize, end: usize },
    /// The right-drag line ended. Every `Value` since it began is one gesture, so a caller that
    /// batches (one undo step, one push to its backend) does it here.
    LineDone,
    /// Ctrl+Shift+wheel over the grid, or a middle-button drag on it, where the caller passes a
    /// `view`: the values it asks to be drawn, zoomed at the pointer or moved with it, inside
    /// min..max.
    View { lo: f32, hi: f32 },
}

/// The fewest values a zoomed view spans.
pub const VIEW_MIN_SPAN: f32 = 8.0;

/// Per-column overlay: a dark shade and/or a vertical label. Domain-neutral --
/// the caller decides which columns to shade and what the label reads (e.g. a
/// FIXED-NOTE column's note name).
#[derive(Clone, Copy, Default)]
pub struct ColDecor<'a> {
    pub shade: bool,
    pub label: &'a str,
    /// Skip the numeric value readout for this column (e.g. a column shown as a note name instead).
    pub hide_value: bool,
}

#[derive(Clone, Copy)]
pub struct BarGridCfg<'a> {
    pub min: i32,
    pub max: i32,
    /// Value a column resets to on double-click.
    pub default: i32,
    /// Live playback heads: each is a position in step units (0..cols) plus the colour to draw
    /// it. One entry per head (e.g. a per-voice cursor); empty hides them. Each draws a coloured
    /// vertical line with a fading trail behind it.
    pub playheads: &'a [(f32, Color32)],
    /// Loop region as (start, repeat, end) column indices, inclusive; `None` hides it. The bar
    /// spans start..=end with a marker at repeat (the loop-back point); start..repeat is lead-in.
    pub loop_region: Option<(usize, usize, usize)>,
    /// Format values as hex (`$7f`) rather than decimal -- for byte-oriented domains; a grid whose
    /// `min` is under 0 signed, as `-02` and `+0C`.
    pub hex: bool,
    /// The values drawn, low to high, where the grid zooms: a part of min..max, and the gestures
    /// that change it reported as `View`. A value outside it is drawn to the edge it passes, and a
    /// drag past an edge goes on into the values beyond it. None draws min..max and does not zoom.
    pub view: Option<(f32, f32)>,
}

/// An in-flight right-drag line: the anchor column and its value, the values as they were when
/// the drag began (pulling the span back in restores what it overwrote), and the widest span
/// painted so far.
struct LineDrag {
    col: usize,
    value: i32,
    before: Vec<i32>,
    painted: (usize, usize),
}

pub struct BarGrid {
    pub height: f32,
    paint: bool,
    drag_col: Option<usize>,
    /// A loop handle is being dragged: 0 = start, 1 = repeat, 2 = end -- and how far right of
    /// its boundary the press took it, which every move keeps (`loop_knob_at`).
    loop_drag: Option<(u8, f32)>,
    line: Option<LineDrag>,
    // the values drawn up the side last pass, low to high
    drawn: (f32, f32),
}

// Height of the loop strip below the grid, and the grab radius for its handles.
const LOOP_H: f32 = 14.0;
const LOOP_GRAB: f32 = 8.0;

/// The radius of a loop handle's disc: its diameter fits the loop strip's height.
pub const LOOP_KNOB_R: f32 = 5.5;

/// Where a loop strip draws its three handles -- start, repeat, end -- for the column boundaries
/// `xs`, `xr` and `xe` on a strip running from `lo` to `hi`: each on its boundary, pulled inside
/// the strip at its two ends, and the repeat handle at least a disc and a gap right of the start's,
/// so the two still read as two handles where their boundaries meet. The handles are aimed at
/// where they are drawn, so a strip that takes presses hit-tests against these (`loop_knob_at`).
pub fn loop_knobs(xs: f32, xr: f32, xe: f32, lo: f32, hi: f32) -> [f32; 3] {
    let inside = |x: f32| x.clamp(lo + LOOP_KNOB_R, (hi - LOOP_KNOB_R).max(lo + LOOP_KNOB_R));
    let ks = inside(xs);
    [ks, inside(xr).max(ks + 2.0 * LOOP_KNOB_R + 2.0), inside(xe)]
}

/// The handle a press at `x` takes on a strip whose handles stand at `knobs` (`loop_knobs`): the
/// nearest within reach, the repeat handle first where two are as near. 0 = start, 1 = repeat,
/// 2 = end.
pub fn loop_knob_at(x: f32, knobs: [f32; 3]) -> Option<u8> {
    [(1u8, knobs[1]), (2, knobs[2]), (0, knobs[0])]
        .into_iter()
        .map(|(code, k)| (code, (x - k).abs()))
        .filter(|&(_, d)| d <= LOOP_GRAB)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(code, _)| code)
}

/// A loop strip's bar on its centre line `ly`: the lead-in from `xs` to `xr`, played once, in
/// grey, and the loop from `xr` to `xe` in `pal.ok` -- two colours, so where the loop begins reads
/// without the handles.
pub fn paint_loop_bar(p: &egui::Painter, pal: &Palette, ly: f32, xs: f32, xr: f32, xe: f32) {
    if xr > xs {
        p.line_segment([pos2(xs, ly), pos2(xr, ly)], Stroke::new(3.0, pal.text_dim));
    }
    p.line_segment([pos2(xr, ly), pos2(xe, ly)], Stroke::new(3.0, pal.ok));
}

/// A loop handle at `c`: a flat disc with a dot in the colour of the part it bounds, ringed in the
/// accent while `hot` (under the pointer, or held).
pub fn paint_loop_knob(p: &egui::Painter, c: egui::Pos2, dot: Color32, pal: &Palette, hot: bool) {
    p.circle(c, LOOP_KNOB_R, pal.text, Stroke::new(1.0, pal.well));
    if hot {
        p.circle_stroke(c, LOOP_KNOB_R + 1.0, Stroke::new(1.5, pal.accent_lit));
    }
    p.circle_filled(c, 2.5, dot);
}

// A "nice" horizontal-gridline interval (1/2/5 x 10^k) so a value range shows ~6 labelled
// divisions instead of one line per unit -- a byte range would otherwise be a 256-line wall.
// Small ranges keep a line per unit (countable already).
fn grid_step(span: i32) -> i32 {
    if span <= 16 {
        return 1;
    }
    let raw = (span as f32 / 6.0).max(1.0);
    let mag = 10f32.powf(raw.log10().floor());
    let n = raw / mag;
    let nice = if n < 1.5 { 1.0 } else if n < 3.5 { 2.0 } else if n < 7.5 { 5.0 } else { 10.0 };
    ((nice * mag) as i32).max(1)
}

impl BarGrid {
    pub fn new(height: f32) -> Self {
        Self { height, paint: false, drag_col: None, loop_drag: None, line: None, drawn: (0.0, 0.0) }
    }

    /// The values the grid drew up its side last pass, low to high: its `view`, or min..max.
    pub fn view_drawn(&self) -> (f32, f32) {
        self.drawn
    }

    /// Let a drag paint values across columns (each column the pointer passes
    /// over is set). Default: a drag is locked to the column it began on, so
    /// straying sideways never touches a neighbour.
    pub fn paint(mut self, yes: bool) -> Self {
        self.paint = yes;
        self
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        cfg: BarGridCfg<'_>,
        values: &[i32],
        decor: &[ColDecor],
        label: &LabelStyle,
    ) -> Vec<BarGridEdit> {
        let mut edits = Vec::new();
        let n = values.len();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), self.height + LOOP_H), Sense::click_and_drag());
        if n == 0 {
            return edits;
        }

        let (min, max) = (cfg.min, cfg.max);
        let (vlo, vhi) = cfg.view.map_or((min as f32, max as f32), |(a, b)| (a.max(min as f32), b.min(max as f32).max(a + 1.0)));
        let span = (vhi - vlo).max(1.0);
        self.drawn = (vlo, vhi);
        let zoomed = vlo > min as f32 || vhi < max as f32;
        let bipolar = min < 0;
        let fmt = |v: i32| -> String {
            if cfg.hex && bipolar {
                if v == 0 { "0".into() } else { format!("{}{:02X}", if v < 0 { '-' } else { '+' }, v.unsigned_abs()) }
            } else if cfg.hex {
                format!("${:02x}", v & 0xff)
            } else if bipolar && v > 0 {
                format!("+{v}")
            } else {
                format!("{v}")
            }
        };
        let pad = 4.0;
        let gbot = rect.top() + self.height; // grid area bottom; loop strip is below
        let top = rect.top() + pad;
        let bot = gbot - pad;
        let col_w = rect.width() / n as f32;
        let col_x = |c: f32| rect.left() + c * col_w;
        let y_of = |v: f32| bot - ((v - vlo) / span) * (bot - top);
        // past the view's edges into the values beyond it, as far as min..max
        let val_at = |y: f32| {
            let t = (bot - y) / (bot - top);
            ((vlo + t * span).round() as i32).clamp(min, max)
        };
        let col_at = |x: f32| (((x - rect.left()) / col_w).floor() as i32).clamp(0, n as i32 - 1) as usize;
        // Column boundary (0..=n) nearest an x -- for the loop handles.
        let boundary_at = |x: f32| (((x - rect.left()) / col_w).round() as i32).clamp(0, n as i32) as usize;
        // bars run from 0 where the view shows it, else from the edge 0 lies past
        let base_y = if bipolar { y_of(0.0).clamp(rect.top(), gbot) } else { y_of(min as f32).clamp(rect.top(), gbot) };
        let ly = gbot + LOOP_H * 0.5; // loop bar centre line

        // --- interaction ---
        let mut active: Option<(usize, i32)> = None; // live (col, value) for chip + bar
        let mut loop_region = cfg.loop_region;
        let pointer = resp.interact_pointer_pos().or_else(|| resp.hover_pos());
        // the loop's three boundaries as drawn, and its handles where they stand (`loop_knobs`)
        let loop_xs = |(s, r, e): (usize, usize, usize)| {
            let e = e.min(n - 1);
            [col_x(s as f32), col_x(r.clamp(s, e) as f32), col_x(e as f32 + 1.0)]
        };
        let knobs_of = |region| {
            let [xs, xr, xe] = loop_xs(region);
            loop_knobs(xs, xr, xe, rect.left(), rect.right())
        };

        // The view: ctrl+shift+wheel zooms it at the value under the pointer, which stays put, and a
        // middle-button drag moves it with the pointer -- slid back inside min..max, so a zoom out
        // near an end keeps the span it asked for.
        if cfg.view.is_some() {
            let (zoom_d, shift) = ui.input(|i| (i.zoom_delta(), i.modifiers.shift));
            let full = (max - min) as f32;
            let inside = |lo: f32, span: f32| {
                let lo = lo.clamp(min as f32, max as f32 - span);
                (lo, lo + span)
            };
            if let (true, true, Some(hp)) = (zoom_d != 1.0, shift, resp.hover_pos().filter(|p| p.y < gbot)) {
                let t = ((bot - hp.y) / (bot - top)).clamp(0.0, 1.0);
                let anchor = vlo + t * span;
                let ns = (span / zoom_d).clamp(VIEW_MIN_SPAN.min(full), full);
                let (lo, hi) = inside(anchor - t * ns, ns);
                edits.push(BarGridEdit::View { lo, hi });
            } else if resp.dragged_by(egui::PointerButton::Middle) {
                let dv = resp.drag_delta().y / (bot - top) * span;
                let (lo, hi) = inside(vlo + dv, span);
                edits.push(BarGridEdit::View { lo, hi });
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            let pp = ui.input(|i| i.pointer.press_origin()).or(pointer);
            // A press on a loop handle (start / repeat / end) starts a loop drag; else a value drag.
            // Taken by where the handle is drawn, and moved by the pointer's travel from there, so a
            // handle drawn beside its boundary does not jump onto the pointer's column.
            let handle = pp.filter(|p| p.y >= gbot).and_then(|p| {
                let region = loop_region?;
                let code = loop_knob_at(p.x, knobs_of(region))?;
                Some((code, p.x - loop_xs(region)[code as usize]))
            });
            if let Some(h) = handle {
                self.loop_drag = Some(h);
            } else if let Some(p) = pp.filter(|p| p.y < gbot) {
                self.drag_col = Some(col_at(p.x));
            }
        }
        let stopped = resp.drag_stopped_by(egui::PointerButton::Primary);
        if stopped {
            self.drag_col = None;
        }

        if let Some((code, grab)) = self.loop_drag {
            if let (Some(pt), Some((s, r, e))) = (pointer, loop_region) {
                let b = boundary_at(pt.x - grab);
                let (ns, nr, ne) = match code {
                    0 => (b.min(r), r, e),                                   // start: [0, repeat]
                    2 => (s, r, (b.max(1) - 1).clamp(r, n - 1)),             // end: [repeat, n-1]
                    // repeat: free in [0, end]; if it crosses below start, pull start down with it so
                    // start<=repeat holds and repeat stays independently draggable back out (no lead-in
                    // gets stuck at 0). Dragging repeat right leaves start put, opening a lead-in.
                    _ => { let nr = b.min(e); (s.min(nr), nr, e) }
                };
                loop_region = Some((ns, nr, ne));
                edits.push(BarGridEdit::Loop { start: ns, repeat: nr, end: ne });
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if resp.double_clicked() {
            if let Some(pt) = pointer.filter(|p| p.y < gbot) {
                let c = col_at(pt.x);
                edits.push(BarGridEdit::Value { col: c, value: cfg.default });
                active = Some((c, cfg.default));
            }
        } else if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(pt) = pointer {
                let c = if self.paint { col_at(pt.x) } else { self.drag_col.unwrap_or_else(|| col_at(pt.x)) };
                edits.push(BarGridEdit::Value { col: c, value: val_at(pt.y) });
                active = Some((c, val_at(pt.y)));
            }
        } else if resp.clicked() {
            if let Some(pt) = pointer.filter(|p| p.y < gbot) {
                let c = col_at(pt.x);
                edits.push(BarGridEdit::Value { col: c, value: val_at(pt.y) });
                active = Some((c, val_at(pt.y)));
            }
        }
        // A held drag emits no event on a still frame; keep the chip + hot bar alive from the
        // grabbed column so the value pill does not flash out between moves.
        if active.is_none() {
            if let Some(c) = self.drag_col {
                active = Some((c, values.get(c).copied().unwrap_or(0)));
            }
        }

        // --- right-drag line tool ---
        // The readout chip follows the pointer from the moment the button goes down (egui's drag
        // threshold would swallow the first pixels, so this reads the button state directly).
        // Moving within the anchor column retunes just that step; crossing into a neighbour ramps
        // every step between anchor and pointer and writes the real values as you go, so the
        // feedback is the data itself rather than a preview line.
        let (rmb, press) = ui.input(|i| (i.pointer.button_down(egui::PointerButton::Secondary), i.pointer.press_origin()));
        let mut line_vals: Option<Vec<i32>> = None;
        if rmb {
            if self.line.is_none() {
                if let Some(pt) = press.filter(|p| rect.contains(*p) && p.y < gbot) {
                    let c = col_at(pt.x);
                    self.line = Some(LineDrag { col: c, value: val_at(pt.y), before: values.to_vec(), painted: (c, c) });
                }
            }
            if self.line.as_ref().is_some_and(|l| l.before.len() != n) {
                self.line = None; // the caller resized the lane mid-drag; the snapshot no longer maps
            }
            if let (Some(l), Some(pt)) = (self.line.as_mut(), pointer) {
                let (c1, v1) = (col_at(pt.x), val_at(pt.y));
                if c1 == l.col {
                    l.value = v1; // still on the anchor step: the press value follows the pointer
                }
                let (lo, hi) = (l.col.min(c1), l.col.max(c1));
                let mut vals = l.before.clone(); // steps the drag has left behind snap back
                for c in lo..=hi {
                    vals[c] = if c1 == l.col {
                        l.value
                    } else {
                        let t = (c as f32 - l.col as f32) / (c1 as f32 - l.col as f32);
                        (l.value as f32 + t * (v1 - l.value) as f32).round() as i32
                    };
                }
                l.painted = (l.painted.0.min(lo), l.painted.1.max(hi));
                for c in l.painted.0..=l.painted.1 {
                    if vals[c] != values[c] {
                        edits.push(BarGridEdit::Value { col: c, value: vals[c] });
                    }
                }
                active = Some((c1, v1));
                line_vals = Some(vals);
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        } else if self.line.take().is_some() {
            edits.push(BarGridEdit::LineDone);
        }
        // Values already written this gesture; draw from them so the bars never lag a frame.
        let values: &[i32] = line_vals.as_deref().unwrap_or(values);

        // Cursor hints while hovering (not dragging), and the loop handle a press would take, lit.
        let mut loop_hot = self.loop_drag.map(|(code, _)| code);
        if self.drag_col.is_none() && self.loop_drag.is_none() && self.line.is_none() {
            if let Some(pt) = resp.hover_pos() {
                loop_hot = loop_region.filter(|_| pt.y >= gbot).and_then(|region| loop_knob_at(pt.x, knobs_of(region)));
                if loop_hot.is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                } else if pt.y < gbot && (pt.y - y_of(values[col_at(pt.x)] as f32)).abs() <= 6.0 {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
            }
        }
        // Only now: the release frame still draws, and reports, the loop where it was let go -- the
        // caller takes a loop edit into its data after this frame has drawn, so a loop dropped
        // earlier would draw the old one for a frame.
        if stopped {
            self.loop_drag = None;
        }

        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, CornerRadius::same(3), pal.well);

        // --- grid ---
        // Below ~4px a column, per-column lines are a solid wall that hides the bars themselves --
        // a zoomed-out several-hundred-step table needs the bars, not the divisions.
        if col_w >= 4.0 {
            for c in 0..=n {
                let x = col_x(c as f32);
                p.line_segment([pos2(x, rect.top()), pos2(x, gbot)], Stroke::new(1.0, pal.line));
            }
        }
        let mut vstep = grid_step((vhi - vlo).ceil() as i32);
        if cfg.hex {
            // Snap to the nearest power of two so hex ticks read round ($20, $40, $80).
            let mut s = 1;
            while s * 2 <= vstep.max(1) {
                s <<= 1;
            }
            vstep = if (vstep - s).abs() <= (s * 2 - vstep).abs() { s } else { s * 2 };
        }
        // Zoomed, a line is labelled even a step apart -- the numbers are what a zoom is for -- every
        // so many of them where they would crowd.
        let line_px = vstep as f32 / span * (bot - top);
        let every = if zoomed { (crate::ts(12.0) / line_px.max(1.0)).ceil().max(1.0) as i32 } else { 1 };
        let (glo, ghi) = (vlo.ceil() as i32, vhi.floor() as i32);
        let mut gv = glo - glo.rem_euclid(vstep); // align to a multiple of the step
        while gv <= ghi {
            if gv >= glo {
                let y = y_of(gv as f32);
                let is_center = bipolar && gv == 0;
                p.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, if is_center { pal.grid } else { pal.line }));
                if (vstep > 1 || zoomed) && (gv / vstep).rem_euclid(every) == 0 {
                    p.text(pos2(rect.left() + 2.0, y - 1.0), Align2::LEFT_BOTTOM, fmt(gv), crate::mono(9.0), pal.text_dim);
                }
            }
            gv += vstep;
        }

        // --- bars ---
        for c in 0..n {
            let v = match active {
                Some((ac, av)) if ac == c => av,
                _ => values[c],
            };
            // The gap between bars scales down with the column, so a narrow (zoomed-out) column
            // still leaves a drawable bar instead of an inverted rect.
            let gap = (col_w * 0.15).min(1.5);
            let x0 = col_x(c as f32) + gap;
            let x1 = col_x(c as f32 + 1.0) - gap;
            let vy = y_of(v as f32).clamp(rect.top(), gbot);
            let (y0, y1) = if vy <= base_y { (vy, base_y) } else { (base_y, vy) };
            if (y1 - y0).abs() < 0.5 {
                continue; // zero-height bar (value at baseline), or one the view does not show
            }
            let bar = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
            let hot = active.map_or(false, |(ac, _)| ac == c);
            let col = if hot { pal.ok } else { pal.accent };
            p.rect_filled(bar, CornerRadius::same(2), col.linear_multiply(0.22));
            p.rect_stroke(bar, CornerRadius::same(2), Stroke::new(1.5, col), StrokeKind::Inside);
        }

        // --- per-column value readout (when columns are wide enough to fit a number) ---
        // Always-visible values are the frame of reference for precise editing: you can read a
        // step's value and drag it back to a known number.
        if col_w >= 22.0 {
            for c in 0..n {
                if decor.get(c).map_or(false, |d| d.hide_value) {
                    continue;
                }
                let v = match active {
                    Some((ac, av)) if ac == c => av,
                    _ => values[c],
                };
                let cx = col_x(c as f32 + 0.5);
                let vy = y_of(v as f32);
                let ty = if vy <= base_y { vy - 8.0 } else { vy + 8.0 };
                let ty = ty.clamp(rect.top() + 7.0, gbot - 7.0);
                let hot = active.map_or(false, |(ac, _)| ac == c);
                p.text(pos2(cx, ty), Align2::CENTER_CENTER, fmt(v), crate::mono(9.0), if hot { pal.ok } else { pal.text });
            }
        }

        // --- column decoration: dark shade + vertical label ---
        for (c, d) in decor.iter().take(n).enumerate() {
            if !d.shade && d.label.is_empty() {
                continue;
            }
            let cr = Rect::from_min_max(
                pos2(col_x(c as f32), rect.top()),
                pos2(col_x(c as f32 + 1.0), gbot),
            );
            if d.shade {
                vgrad_rect(&p, cr, Color32::from_black_alpha(155), Color32::from_black_alpha(45));
            }
            if !d.label.is_empty() {
                rotated_text(&p, cr.center(), d.label, label.font.clone(), label.color, label.angle);
            }
        }

        // --- loop bar (strip below the grid): spans start..=end, the one-shot lead-in
        // (start..repeat) grey and the loop (repeat..=end) green, with start / repeat / end handles.
        if let Some(region) = loop_region {
            let [xs, xr, xe] = loop_xs(region);
            paint_loop_bar(&p, pal, ly, xs, xr, xe);
            let k = knobs_of(region);
            // the repeat handle last, over the others where narrow columns put them together
            for (code, dot) in [(0u8, pal.text_dim), (2, pal.ok), (1, pal.ok)] {
                paint_loop_knob(&p, pos2(k[code as usize], ly), dot, pal, loop_hot == Some(code));
            }
        }

        // --- playheads + trails ---
        for &(ph, col) in cfg.playheads {
            let x = col_x(ph);
            let trail_w = col_w.max(24.0);
            let mut m = Mesh::default();
            let clear = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 0);
            let lit = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 46);
            m.colored_vertex(pos2(x - trail_w, rect.top()), clear);
            m.colored_vertex(pos2(x, rect.top()), lit);
            m.colored_vertex(pos2(x, gbot), lit);
            m.colored_vertex(pos2(x - trail_w, gbot), clear);
            m.add_triangle(0, 1, 2);
            m.add_triangle(0, 2, 3);
            p.add(m);
            p.line_segment([pos2(x, rect.top()), pos2(x, gbot)], Stroke::new(2.0, col));
        }

        // --- value chip while dragging ---
        // A line drag hangs it off the pointer itself (that is the readout being aimed), a value
        // drag off the grabbed column.
        if self.drag_col.is_some() || self.line.is_some() {
            if let (Some((c, v)), Some(pt)) = (active, pointer) {
                let s = fmt(v);
                let cx = if self.line.is_some() { pt.x } else { col_x(c as f32 + 0.5) };
                let chip = Rect::from_center_size(pos2(cx, pt.y - 16.0), vec2(34.0, 18.0));
                ui.painter().rect_filled(chip, CornerRadius::same(4), pal.warn);
                ui.painter().text(chip.center(), Align2::CENTER_CENTER, s, crate::mono(12.0), lerp_col(pal.warn, Color32::WHITE, 0.9));
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }

        edits
    }
}

