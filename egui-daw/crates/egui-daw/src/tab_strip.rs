//! A horizontal tab strip: N named tabs standing in front of the area below the strip,
//! at most one of them active. Domain-neutral -- the caller owns the selection.
//!
//! Two things separate it from [`crate::segmented::Segmented`], and both are what makes it
//! a tab strip rather than a mode switch. The selection is optional, so clicking the active
//! tab deselects it and collapses whatever the strip fronts -- the strip itself stays on
//! screen, which is the point: it is the one place that says what can be shown and what is
//! showing. And the tabs take their natural widths, so a label is free to say what the tab
//! holds ("Clip: bass A") rather than being padded to the widest name in the row.
//!
//! The active tab is drawn joined to the pane below it: the strip's baseline runs under
//! every other tab and stops at its edges.

use egui::{pos2, vec2, Align2, CornerRadius, Rect, Response, Sense, Stroke, StrokeKind, Ui};

use crate::theme::Palette;

pub struct TabStrip<'a> {
    selected: &'a mut Option<usize>,
    labels: &'a [&'a str],
    height: f32,
}

/// What the strip drew. `tabs` is one rect per label, left to right -- the widget's own geometry,
/// so a caller that needs to place something over a tab or aim at one does not have to model the
/// layout a second time and drift from it.
pub struct TabStripOut {
    pub response: Response,
    pub tabs: Vec<Rect>,
}

impl<'a> TabStrip<'a> {
    pub fn new(selected: &'a mut Option<usize>, labels: &'a [&'a str]) -> Self {
        Self { selected, labels, height: 26.0 }
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// Draws the strip. The response is marked changed when a click moved the selection,
    /// including the click that clears it.
    pub fn show(self, ui: &mut Ui, pal: &Palette) -> TabStripOut {
        let n = self.labels.len();
        let font = crate::prop(12.0);
        // The height holds a line of text, so it is nominal and follows the text scale.
        let height = crate::ts(self.height);
        let pad = 14.0; // each side of the label
        let widths: Vec<f32> = self
            .labels
            .iter()
            .map(|l| {
                let w = ui.painter().layout_no_wrap((*l).to_owned(), font.clone(), pal.text).size().x;
                (w + pad * 2.0).max(crate::ts(54.0))
            })
            .collect();
        // The strip claims the full width even where the tabs do not fill it: the baseline
        // has to reach the pane's far edge or the join reads as a gap.
        let full_w = ui.available_width();
        let (rect, mut resp) = ui.allocate_exact_size(vec2(full_w, height), Sense::hover());
        let mut tabs = Vec::with_capacity(n);
        if n == 0 {
            return TabStripOut { response: resp, tabs };
        }

        let p = ui.painter();
        let base_y = rect.bottom() - 0.5;
        let mut changed = false;
        let mut active: Option<Rect> = None;
        let mut x = rect.left();

        for i in 0..n {
            let tab = Rect::from_min_size(pos2(x, rect.top()), vec2(widths[i], height));
            tabs.push(tab);
            x += widths[i];
            let cell = ui.interact(tab, resp.id.with(("tab", i)), Sense::click());
            let sel = *self.selected == Some(i);
            let radius = CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 };
            let (fill, text_col) = if sel {
                // The pane's own colour, so the tab and the body below read as one surface.
                (pal.panel, pal.text)
            } else if cell.hovered() {
                (pal.control_hover, pal.text)
            } else {
                (pal.control, pal.text_dim)
            };
            p.rect_filled(tab, radius, fill);
            if sel {
                // Accent along the top edge: the active tab is the pane colour, which on its
                // own is not enough contrast against a dim neighbour to read as selected.
                p.rect_filled(
                    Rect::from_min_size(tab.left_top(), vec2(tab.width(), 2.0)),
                    CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 },
                    pal.accent,
                );
                p.rect_stroke(tab, radius, Stroke::new(1.0, pal.line), StrokeKind::Inside);
                active = Some(tab);
            } else {
                // Divider on the left edge of every tab past the first, so a run of inactive
                // tabs reads as separate targets rather than one bar.
                if i > 0 {
                    p.line_segment(
                        [pos2(tab.left(), tab.top() + 4.0), pos2(tab.left(), tab.bottom() - 1.0)],
                        Stroke::new(1.0, pal.grid),
                    );
                }
            }
            p.text(tab.center(), Align2::CENTER_CENTER, self.labels[i], font.clone(), text_col);
            if cell.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if cell.clicked() {
                // Clicking the active tab collapses the pane -- the strip is the close button
                // as well as the opener, so there is one control and not two.
                *self.selected = if sel { None } else { Some(i) };
                changed = true;
            }
        }

        // Baseline under everything but the active tab, which is where the join is made.
        let stroke = Stroke::new(1.0, pal.line);
        match active {
            Some(a) => {
                p.line_segment([pos2(rect.left(), base_y), pos2(a.left(), base_y)], stroke);
                p.line_segment([pos2(a.right(), base_y), pos2(rect.right(), base_y)], stroke);
            }
            None => {
                p.line_segment([pos2(rect.left(), base_y), pos2(rect.right(), base_y)], stroke);
            }
        }

        if changed {
            resp.mark_changed();
        }
        TabStripOut { response: resp, tabs }
    }
}
