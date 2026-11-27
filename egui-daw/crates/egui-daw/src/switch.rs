//! A pill switch: a rounded track with a knob that slides to the on side.
//!
//! Distinct from a toggle button on purpose. A framed icon button that stays lit reads as "this
//! is pressed right now"; a switch reads as a mode that stays on until it is turned off, which is
//! what a thing like a help overlay is.

use egui::{Color32, CornerRadius, Sense, Stroke, Ui, vec2};

use crate::theme::Palette;

pub struct Switch {
    width: f32,
    height: f32,
}

impl Default for Switch {
    fn default() -> Self {
        Self::new()
    }
}

impl Switch {
    pub fn new() -> Self {
        Self { width: 34.0, height: 18.0 }
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Draws the switch in its current state and returns its response; the caller flips its own
    /// bool on `clicked()`, as every widget in this kit leaves the state with its owner.
    pub fn show(self, ui: &mut Ui, pal: &Palette, on: bool) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(self.width, self.height), Sense::click());
        let p = ui.painter();
        let r = CornerRadius::same((self.height * 0.5) as u8);
        let track = if on {
            pal.accent
        } else if resp.hovered() {
            pal.control_hover
        } else {
            pal.control
        };
        p.rect_filled(rect, r, track);
        p.rect_stroke(rect, r, Stroke::new(1.0, pal.line), egui::StrokeKind::Inside);
        let knob_r = self.height * 0.5 - 2.0;
        let cx = if on { rect.right() - knob_r - 2.0 } else { rect.left() + knob_r + 2.0 };
        p.circle_filled(egui::pos2(cx, rect.center().y), knob_r, if on { pal.on_accent } else { Color32::from_gray(150) });
        resp
    }

    /// The rect a switch of this size will take, for a caller placing one by hand.
    pub fn size_of(&self) -> egui::Vec2 {
        vec2(self.width, self.height)
    }
}
