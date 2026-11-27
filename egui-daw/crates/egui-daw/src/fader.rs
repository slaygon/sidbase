//! Vertical fader. Drag anywhere in the track to set (absolute), shift for
//! fine, double-click to reset. Caller owns the value (immediate mode).
//! The name below is replaced by a brighter live value while adjusting.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::ops::RangeInclusive;

use crate::theme::Palette;
use crate::util::{fmt_control, label_cell_w, lerp_col, snap_step, vgrad_rect};

pub struct Fader<'a> {
    value: &'a mut f32,
    range: RangeInclusive<f32>,
    height: f32,
    width: f32,
    label: &'a str,
    suffix: &'a str,
    step: Option<f32>,
    hex: bool,
    default: Option<f32>,
}

impl<'a> Fader<'a> {
    pub fn new(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self { value, range, height: 120.0, width: 30.0, label: "", suffix: "", step: None, hex: false, default: None }
    }

    /// Snap the value to discrete increments (whole steps read out as integers).
    pub fn step(mut self, step: f32) -> Self {
        self.step = Some(step);
        self
    }

    /// Show the value as zero-padded hex (00..FF).
    pub fn hex(mut self, yes: bool) -> Self {
        self.hex = yes;
        self
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    pub fn label(mut self, l: &'a str) -> Self {
        self.label = l;
        self
    }

    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }

    pub fn default(mut self, v: f32) -> Self {
        self.default = Some(v);
        self
    }

    pub fn show(self, ui: &mut Ui, pal: &Palette) -> Response {
        let Fader { value, range, height, width, label, suffix, step, hex, default } = self;
        let has_label = !label.is_empty();
        let font = crate::ts(11.0);
        let label_h = if has_label { font + 5.0 } else { 0.0 };
        let cell_w = if has_label { label_cell_w(ui, label, 11.0, width) } else { width };
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(cell_w, height + label_h), Sense::click_and_drag());

        let lo = *range.start();
        let hi = *range.end();
        let span = (hi - lo).max(1e-6);

        let thumb_h = 12.0;
        let cx = rect.center().x;
        let top = rect.top() + thumb_h * 0.5;
        let bot = rect.top() + height - thumb_h * 0.5;
        let y_of = |t: f32| bot - t * (bot - top);

        if resp.dragged() {
            if let Some(pt) = resp.interact_pointer_pos() {
                let t = ((bot - pt.y) / (bot - top)).clamp(0.0, 1.0);
                let target = lo + t * span;
                *value = if let Some(s) = step {
                    snap_step(target, lo, s).clamp(lo, hi)
                } else if ui.input(|i| i.modifiers.shift) {
                    *value + (target - *value) * 0.15 // ease = fine control
                } else {
                    target
                };
            }
        }
        if resp.double_clicked() {
            *value = default.unwrap_or(lo + span * 0.5);
        }
        let t = ((*value - lo) / span).clamp(0.0, 1.0);
        let thumb_y = y_of(t);

        let p = ui.painter();
        let track_w = 6.0;
        let track = Rect::from_min_max(
            Pos2::new(cx - track_w * 0.5, rect.top()),
            Pos2::new(cx + track_w * 0.5, rect.top() + height),
        );
        p.rect_filled(track, CornerRadius::same(3), pal.well);
        // Filled portion below the thumb.
        let fill = Rect::from_min_max(Pos2::new(track.left(), thumb_y), Pos2::new(track.right(), track.bottom()));
        p.rect_filled(fill, CornerRadius::same(3), pal.accent);

        // Thumb: vertical-gradient cap with a rim and a center grip line.
        let thumb = Rect::from_center_size(Pos2::new(cx, thumb_y), Vec2::new(width - 4.0, thumb_h));
        vgrad_rect(p, thumb, lerp_col(pal.control, Color32::WHITE, 0.16), lerp_col(pal.control, Color32::BLACK, 0.42));
        p.rect_stroke(thumb, CornerRadius::same(2), Stroke::new(1.0, lerp_col(pal.line, Color32::WHITE, 0.14)), StrokeKind::Inside);
        p.line_segment(
            [Pos2::new(thumb.left() + 3.0, thumb_y), Pos2::new(thumb.right() - 3.0, thumb_y)],
            Stroke::new(1.0, lerp_col(pal.line, Color32::WHITE, 0.10)),
        );

        if has_label {
            let (text, col) = if resp.dragged() || resp.hovered() {
                (fmt_control(*value, span, suffix, step, hex), lerp_col(pal.text, Color32::WHITE, 0.35))
            } else {
                (label.to_string(), pal.text_dim)
            };
            p.text(
                Pos2::new(cx, rect.bottom() - label_h * 0.5),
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
