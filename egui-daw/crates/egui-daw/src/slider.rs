//! Horizontal slider. Drag left or right to change it -- by the distance dragged, so a press alone
//! moves nothing and a double-click is free to type the value -- holding shift for fine. Filled
//! from 0, with a tick there, on a range that runs either side of it, and from its start otherwise.
//! The caller owns the value (immediate mode): `Slider::new(&mut v, range)` then `.show(ui, pal)`
//! returns the `Response`.

use egui::{Color32, CornerRadius, CursorIcon, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::ops::RangeInclusive;

use crate::theme::Palette;
use crate::type_in;
use crate::util::{lerp_col, snap_step, vgrad_rect};

pub struct Slider<'a> {
    value: &'a mut f32,
    range: RangeInclusive<f32>,
    width: f32,
    label: &'a str,
    suffix: &'a str,
    step: Option<f32>,
}

impl<'a> Slider<'a> {
    pub fn new(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self { value, range, width: 160.0, label: "", suffix: "", step: None }
    }

    /// Snap the value to discrete increments; whole-number steps read out without decimals.
    pub fn step(mut self, step: f32) -> Self {
        self.step = Some(step);
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    /// The name its type-in box shows.
    pub fn label(mut self, l: &'a str) -> Self {
        self.label = l;
        self
    }

    /// The unit its type-in box shows after the range.
    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }

    pub fn show(self, ui: &mut Ui, pal: &Palette) -> Response {
        let Slider { value, range, width, label, suffix, step } = self;
        let h = ui.spacing().interact_size.y;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click_and_drag());
        let lo = *range.start();
        let hi = *range.end();
        let span = (hi - lo).max(1e-6);
        let thumb_w = 8.0;
        let (left, right) = (rect.left() + thumb_w * 0.5, rect.right() - thumb_w * 0.5);
        let x_of = |v: f32| left + ((v - lo) / span).clamp(0.0, 1.0) * (right - left);

        if resp.dragged() {
            // the whole range across the rail, a third of it with shift; the value runs on between
            // passes (temp memory) so a stepped one moves smoothly rather than sticking in a step
            let travel = (right - left).max(1.0) * if ui.input(|i| i.modifiers.shift) { 3.0 } else { 1.0 };
            let cid = resp.id.with("slider_cont");
            let mut cont = if resp.drag_started() {
                *value
            } else {
                ui.ctx().data(|d| d.get_temp::<f32>(cid)).unwrap_or(*value)
            };
            cont = (cont + resp.drag_delta().x / travel * span).clamp(lo, hi);
            ui.ctx().data_mut(|d| d.insert_temp(cid, cont));
            *value = match step {
                Some(s) => snap_step(cont, lo, s).clamp(lo, hi),
                None => cont,
            };
        }
        let fmt = type_in::Fmt { lo, hi, step, hex: false, suffix };
        if let Some(v) = type_in::show(ui, &resp, pal, label, &[("", *value)], fmt).and_then(|v| v[0]) {
            *value = v;
        }
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }

        let p = ui.painter();
        let cy = rect.center().y;
        let rail = Rect::from_min_max(Pos2::new(rect.left(), cy - 2.0), Pos2::new(rect.right(), cy + 2.0));
        p.rect_filled(rail, CornerRadius::same(2), pal.well);
        let origin = 0f32.clamp(lo, hi);
        let (a, b) = (x_of(origin), x_of(*value));
        let fill = Rect::from_min_max(Pos2::new(a.min(b), rail.top()), Pos2::new(a.max(b), rail.bottom()));
        p.rect_filled(fill, CornerRadius::same(2), pal.accent);
        if lo < origin && origin < hi {
            p.line_segment([Pos2::new(a, cy - 6.0), Pos2::new(a, cy + 6.0)], Stroke::new(1.0, pal.text_dim));
        }
        let thumb = Rect::from_center_size(Pos2::new(b, cy), Vec2::new(thumb_w, (h - 4.0).max(8.0)));
        vgrad_rect(p, thumb, lerp_col(pal.control, Color32::WHITE, 0.16), lerp_col(pal.control, Color32::BLACK, 0.42));
        p.rect_stroke(thumb, CornerRadius::same(2), Stroke::new(1.0, lerp_col(pal.line, Color32::WHITE, 0.14)), StrokeKind::Inside);
        resp
    }
}
