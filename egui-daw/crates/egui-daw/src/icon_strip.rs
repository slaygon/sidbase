//! A per-column icon selector with two modes:
//!
//! - **Collapsed** -- one cell per column showing that column's current option;
//!   clicking cycles to the next option.
//! - **Expanded** -- a matrix: every option stacked under each column, click one
//!   to set it directly. A chevron handle toggles the two.
//!
//! Domain-neutral: the caller owns the per-column selected indices and supplies
//! an icon painter `draw(painter, rect, option, color)`, so the widget never
//! knows what the options represent (waveforms, blend modes, ...).

use egui::{pos2, vec2, Color32, CornerRadius, Painter, Rect, Sense, Stroke, StrokeKind, Ui};

use crate::theme::Palette;

#[derive(Clone, Copy, Debug)]
pub struct IconStripEdit {
    pub col: usize,
    pub option: usize,
}

pub struct IconStrip<'a> {
    options: usize,
    open: &'a mut bool,
    cell_h: f32,
    padding: f32,
}

const HANDLE_H: f32 = 12.0;

impl<'a> IconStrip<'a> {
    pub fn new(options: usize, open: &'a mut bool) -> Self {
        Self { options, open, cell_h: 26.0, padding: 4.0 }
    }

    pub fn cell_height(mut self, h: f32) -> Self {
        self.cell_h = h;
        self
    }

    /// Inset between a cell edge and its icon.
    pub fn padding(mut self, pad: f32) -> Self {
        self.padding = pad;
        self
    }

    pub fn show(
        self,
        ui: &mut Ui,
        pal: &Palette,
        selected: &[usize],
        draw: impl Fn(&Painter, Rect, usize, Color32),
    ) -> Vec<IconStripEdit> {
        let mut edits = Vec::new();
        let n = selected.len();
        let rows = if *self.open { self.options } else { 1 };
        let (rect, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), rows as f32 * self.cell_h + HANDLE_H),
            Sense::hover(),
        );
        if n == 0 {
            return edits;
        }
        let cell_w = rect.width() / n as f32;

        for c in 0..n {
            for r in 0..rows {
                let option = if *self.open { r } else { selected[c] };
                let is_sel = option == selected[c];
                let cell = Rect::from_min_size(
                    pos2(rect.left() + c as f32 * cell_w, rect.top() + r as f32 * self.cell_h),
                    vec2(cell_w, self.cell_h),
                )
                .shrink(2.0);
                let resp = ui.interact(cell, ui.scope_id().with(("iconcell", r, c)), Sense::click());
                let hovered = resp.hovered();
                // Accent-highlight the chosen option only in the expanded matrix,
                // where selection actually varies; collapsed cells are neutral.
                let (bg, border, icon_col) = if *self.open && is_sel {
                    (pal.accent.linear_multiply(0.30), pal.accent, pal.on_accent)
                } else if hovered {
                    (pal.control_hover, pal.grid, pal.text)
                } else {
                    (pal.control, pal.line, if *self.open { pal.text_dim } else { pal.text })
                };
                let p = ui.painter();
                p.rect_filled(cell, CornerRadius::same(3), bg);
                p.rect_stroke(cell, CornerRadius::same(3), Stroke::new(1.0, border), StrokeKind::Inside);
                let s = (cell.width().min(cell.height()) - 2.0 * self.padding).max(4.0);
                draw(p, Rect::from_center_size(cell.center(), vec2(s, s)), option, icon_col);

                if resp.clicked() {
                    let opt = if *self.open { r } else { (selected[c] + 1) % self.options.max(1) };
                    edits.push(IconStripEdit { col: c, option: opt });
                }
                if hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        }

        // Chevron handle below the strip toggles collapsed/expanded.
        let hy = rect.top() + rows as f32 * self.cell_h;
        let tab = Rect::from_center_size(pos2(rect.center().x, hy + HANDLE_H * 0.5), vec2(46.0, HANDLE_H));
        let resp = ui.interact(tab, ui.scope_id().with("iconhandle"), Sense::click());
        let p = ui.painter();
        p.rect_filled(tab, CornerRadius::same(3), if resp.hovered() { pal.control_hover } else { pal.control });
        let (cx, cy) = (tab.center().x, tab.center().y);
        let s = Stroke::new(1.5, pal.text_dim);
        if *self.open {
            p.line_segment([pos2(cx - 4.0, cy + 2.0), pos2(cx, cy - 2.0)], s);
            p.line_segment([pos2(cx, cy - 2.0), pos2(cx + 4.0, cy + 2.0)], s);
        } else {
            p.line_segment([pos2(cx - 4.0, cy - 2.0), pos2(cx, cy + 2.0)], s);
            p.line_segment([pos2(cx, cy + 2.0), pos2(cx + 4.0, cy - 2.0)], s);
        }
        if resp.clicked() {
            *self.open = !*self.open;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        edits
    }
}
