//! A generic grouping box: a framed surface with an optional title header and
//! optional collapse, into which you drop any content. Unlike [`crate::Panel`]
//! (which carries a power/bypass toggle and a fixed width for module racks),
//! `Container` is the neutral group used to assemble arbitrary control sets and
//! nest sections.

use egui::{pos2, vec2, Align2, CornerRadius, Frame, Margin, Sense, Stroke, Ui};

use crate::theme::Palette;

pub struct Container<'a> {
    title: &'a str,
    open: Option<&'a mut bool>,
    width: Option<f32>,
}

impl<'a> Container<'a> {
    pub fn new() -> Self {
        Self { title: "", open: None, width: None }
    }

    pub fn title(mut self, title: &'a str) -> Self {
        self.title = title;
        self
    }

    /// Make the container collapsible; `open` holds the expanded/collapsed state
    /// and is toggled by clicking the header.
    pub fn collapsible(mut self, open: &'a mut bool) -> Self {
        self.open = Some(open);
        self
    }

    /// Fixed width; omit for auto (fills available width).
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }

    /// Draw the container. Returns `Some(body result)` when expanded, `None`
    /// when collapsed (the body is not run).
    pub fn show<R>(self, ui: &mut Ui, pal: &Palette, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let Container { title, open, width } = self;
        let collapsible = open.is_some();
        let is_open = open.as_ref().map_or(true, |b| **b);
        let has_header = collapsible || !title.is_empty();
        let mut toggled = false;

        let inner = Frame::new()
            .fill(pal.panel)
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(5))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    if let Some(w) = width {
                        ui.set_width(w);
                    }
                    if has_header {
                        header(ui, pal, title, collapsible, is_open, &mut toggled);
                    }
                    if is_open {
                        Some(Frame::new().inner_margin(Margin::same(8)).show(ui, body).inner)
                    } else {
                        None
                    }
                })
                .inner
            })
            .inner;

        if toggled {
            if let Some(b) = open {
                *b = !*b;
            }
        }
        inner
    }
}

fn header(ui: &mut Ui, pal: &Palette, title: &str, collapsible: bool, is_open: bool, toggled: &mut bool) {
    let sense = if collapsible { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), crate::ts(22.0)), sense);
    let top = CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
    let p = ui.painter();
    p.rect_filled(rect, top, pal.header);
    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, pal.line));

    let mut text_x = rect.left() + 10.0;
    if collapsible {
        let cx = rect.left() + 12.0;
        let cy = rect.center().y;
        let s = Stroke::new(1.5, pal.text_dim);
        if is_open {
            p.line_segment([pos2(cx - 4.0, cy - 2.0), pos2(cx, cy + 2.0)], s);
            p.line_segment([pos2(cx, cy + 2.0), pos2(cx + 4.0, cy - 2.0)], s);
        } else {
            p.line_segment([pos2(cx - 2.0, cy - 4.0), pos2(cx + 2.0, cy)], s);
            p.line_segment([pos2(cx + 2.0, cy), pos2(cx - 2.0, cy + 4.0)], s);
        }
        text_x = cx + 12.0;
        if resp.clicked() {
            *toggled = true;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    if !title.is_empty() {
        ui.painter().text(
            pos2(text_x, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            crate::prop(12.0),
            pal.text,
        );
    }
}
