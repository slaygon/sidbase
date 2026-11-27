//! Vertical level meter (display only). `level` and `peak` are normalised 0..1
//! -- the caller maps dB (or whatever) into that range. Draws a track, a
//! gradient fill up to `level`, and a peak-hold marker.

use egui::{Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

use crate::theme::Palette;
use crate::util::{lerp_col, vgrad_rect};

pub struct Meter {
    level: f32,
    peak: Option<f32>,
    height: f32,
    width: f32,
}

impl Meter {
    pub fn new(level: f32) -> Self {
        Self { level: level.clamp(0.0, 1.0), peak: None, height: 120.0, width: 10.0 }
    }

    /// Peak-hold marker position, normalised 0..1.
    pub fn peak(mut self, peak: f32) -> Self {
        self.peak = Some(peak.clamp(0.0, 1.0));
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

    pub fn show(self, ui: &mut Ui, pal: &Palette) -> Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(self.width, self.height), Sense::hover());
        paint_meter(ui.painter(), rect, pal, self.level, self.peak);
        resp
    }
}

/// Paint a level meter into `rect` with the given painter. Shared by `Meter::show`
/// and any widget that wants an inline meter without allocating its own layout
/// (e.g. the timeline track headers). `level`/`peak` are normalised 0..1.
pub fn paint_meter(p: &egui::Painter, rect: Rect, pal: &Palette, level: f32, peak: Option<f32>) {
    p.rect_filled(rect, CornerRadius::same(3), pal.well);

    let y_of = |lv: f32| rect.bottom() - lv.clamp(0.0, 1.0) * rect.height();
    if level > 0.001 {
        let fill = Rect::from_min_max(Pos2::new(rect.left(), y_of(level)), rect.max);
        vgrad_rect(
            p,
            fill,
            lerp_col(pal.accent, Color32::WHITE, 0.22),
            lerp_col(pal.accent, Color32::BLACK, 0.32),
        );
    }
    if let Some(peak) = peak {
        let y = y_of(peak);
        p.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.5, lerp_col(pal.text, Color32::WHITE, 0.4)),
        );
    }
    p.rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.0, pal.line), egui::StrokeKind::Inside);
}
