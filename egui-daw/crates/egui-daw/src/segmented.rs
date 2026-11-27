//! A horizontal segmented toggle: N options, words or glyphs, shown side by side, the selected one
//! highlighted in the accent colour, click a segment to select it -- or, with exactly two,
//! click anywhere on the strip to flip it. Domain-neutral -- the caller owns the `selected`
//! index. Good for view/mode switches (e.g. Retro | DAW).

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Painter, Rect, Response, Sense, Stroke, StrokeKind, Ui};

use crate::theme::Palette;
use crate::SvgIcon;

pub struct Segmented<'a> {
    selected: &'a mut usize,
    labels: &'a [&'a str],
    height: f32,
    marked: &'a [bool],
    icons: &'a [Option<&'a SvgIcon>],
    faces: &'a [Option<&'a dyn Fn(&Painter, Rect, Color32)>],
}

impl<'a> Segmented<'a> {
    pub fn new(selected: &'a mut usize, labels: &'a [&'a str]) -> Self {
        Self { selected, labels, height: 24.0, marked: &[], icons: &[], faces: &[] }
    }

    /// A face the caller paints in a segment's place of its label, where the slice holds one: given
    /// the square an icon would be fitted to and the colour the label would have. Outranks an icon.
    pub fn faces(mut self, faces: &'a [Option<&'a dyn Fn(&Painter, Rect, Color32)>]) -> Self {
        self.faces = faces;
        self
    }

    /// A filled glyph drawn in a segment's place of its label, where the slice holds one, needing a
    /// square as tall as the strip. A segment past the slice's end keeps its label.
    pub fn icons(mut self, icons: &'a [Option<&'a SvgIcon>]) -> Self {
        self.icons = icons;
        self
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// Segments drawn in the warning colour, for a choice that costs what the others do not: its
    /// label while another is selected, its face while it is. A segment past the slice's end is not.
    pub fn marked(mut self, marked: &'a [bool]) -> Self {
        self.marked = marked;
        self
    }

    pub fn show(self, ui: &mut Ui, pal: &Palette) -> Response {
        let n = self.labels.len();
        let font = crate::prop(12.0);
        // The height holds a line of text, so it is nominal and follows the text scale.
        let height = crate::ts(self.height);
        // Equal-width segments sized to the widest label so the strip stays balanced.
        let mut seg_w: f32 = 0.0;
        for (i, &l) in self.labels.iter().enumerate() {
            let square = self.faces.get(i).copied().flatten().is_some() || self.icons.get(i).copied().flatten().is_some();
            let w = if square { height } else { ui.painter().layout_no_wrap(l.to_owned(), font.clone(), pal.text).size().x + 20.0 };
            seg_w = seg_w.max(w);
        }
        let (rect, resp) = ui.allocate_exact_size(vec2((seg_w * n as f32).max(1.0), height), Sense::hover());
        if n == 0 {
            return resp;
        }

        ui.painter().rect_filled(rect, CornerRadius::same(4), pal.control);

        for i in 0..n {
            let seg = Rect::from_min_size(pos2(rect.left() + i as f32 * seg_w, rect.top()), vec2(seg_w, height));
            let cell = ui.interact(seg, resp.id.with(("seg", i)), Sense::click());
            let sel = i == *self.selected;
            let hovered = cell.hovered();
            let warn = self.marked.get(i).copied().unwrap_or(false);
            let (fill, text_col) = if sel {
                (Some(if warn { pal.warn } else { pal.accent }), pal.on_accent)
            } else if hovered {
                (Some(pal.control_hover), if warn { pal.warn } else { pal.text })
            } else {
                (None, if warn { pal.warn } else { pal.text_dim })
            };
            // Only the outermost corners are rounded; inner edges stay square so the
            // segments read as one strip split by dividers.
            let r = 4;
            let radius = if n == 1 {
                CornerRadius::same(r)
            } else if i == 0 {
                CornerRadius { nw: r, sw: r, ne: 0, se: 0 }
            } else if i == n - 1 {
                CornerRadius { nw: 0, sw: 0, ne: r, se: r }
            } else {
                CornerRadius::ZERO
            };
            let p = ui.painter();
            if let Some(f) = fill {
                p.rect_filled(seg, radius, f);
            }
            // Divider on the left edge of every segment past the first (drawn over the
            // fills so it stays visible against an accent-highlighted neighbour).
            if i > 0 {
                p.line_segment([pos2(seg.left(), seg.top()), pos2(seg.left(), seg.bottom())], Stroke::new(1.0, pal.grid));
            }
            let sq = Rect::from_center_size(seg.center(), vec2(height, height));
            match (self.faces.get(i).copied().flatten(), self.icons.get(i).copied().flatten()) {
                (Some(face), _) => face(p, sq, text_col),
                (None, Some(icon)) => icon.draw_padded(p, sq, text_col, height * 0.1),
                (None, None) => {
                    p.text(seg.center(), Align2::CENTER_CENTER, self.labels[i], font.clone(), text_col);
                }
            }
            if cell.clicked() {
                *self.selected = click_selects(n, *self.selected, i);
            }
            if hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }

        // Outer border last so it sits over the segment fills.
        ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, pal.line), StrokeKind::Inside);
        resp
    }
}

/// The index a click on segment `i` leaves selected. A selection that lights neither of two
/// segments (a caller's "none of these") takes the clicked one rather than flipping.
fn click_selects(n: usize, selected: usize, i: usize) -> usize {
    if n == 2 && selected < 2 { 1 - selected } else { i }
}

