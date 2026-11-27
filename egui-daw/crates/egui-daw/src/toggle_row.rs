//! A row of per-column boolean toggle cells (one bool per column), click to
//! flip. Domain-neutral: the caller owns the states and supplies a glyph painter
//! `draw(painter, rect, on, color)` -- a lock, mute, solo, whatever. Sized to
//! align under a [`crate::BarGrid`] / [`crate::IconStrip`] of the same column
//! count.

use egui::{pos2, vec2, Color32, CornerRadius, Painter, Rect, Sense, Stroke, StrokeKind, Ui};

use crate::theme::Palette;

#[derive(Clone, Copy, Debug)]
pub struct ToggleRowEdit {
    pub col: usize,
    pub on: bool,
}

pub struct ToggleRow {
    cell_h: f32,
    padding: f32,
}

impl ToggleRow {
    pub fn new(cell_h: f32) -> Self {
        Self { cell_h, padding: 4.0 }
    }

    /// Inset between a cell edge and its glyph.
    pub fn padding(mut self, pad: f32) -> Self {
        self.padding = pad;
        self
    }

    pub fn show(
        self,
        ui: &mut Ui,
        pal: &Palette,
        states: &[bool],
        draw: impl Fn(&Painter, Rect, bool, Color32),
    ) -> Vec<ToggleRowEdit> {
        let mut edits = Vec::new();
        let n = states.len();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), self.cell_h), Sense::hover());
        if n == 0 {
            return edits;
        }
        let cell_w = rect.width() / n as f32;

        for c in 0..n {
            let on = states[c];
            let cell = Rect::from_min_size(pos2(rect.left() + c as f32 * cell_w, rect.top()), vec2(cell_w, self.cell_h)).shrink(2.0);
            let resp = ui.interact(cell, ui.scope_id().with(("togglecell", c)), Sense::click());
            let hovered = resp.hovered();
            let (bg, border, glyph) = if on {
                (pal.accent.linear_multiply(0.30), pal.accent, pal.on_accent)
            } else if hovered {
                (pal.control_hover, pal.grid, pal.text)
            } else {
                (pal.control, pal.line, pal.text_dim)
            };
            let p = ui.painter();
            p.rect_filled(cell, CornerRadius::same(3), bg);
            p.rect_stroke(cell, CornerRadius::same(3), Stroke::new(1.0, border), StrokeKind::Inside);
            let s = (cell.width().min(cell.height()) - 2.0 * self.padding).max(4.0);
            draw(p, Rect::from_center_size(cell.center(), vec2(s, s)), on, glyph);

            if resp.clicked() {
                edits.push(ToggleRowEdit { col: c, on: !on });
            }
            if hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }

        edits
    }
}
