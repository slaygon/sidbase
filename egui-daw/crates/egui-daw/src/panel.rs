//! A framed module panel: a titled header strip with an optional power/bypass
//! toggle, over a body you fill with widgets. Modelled on the EQ/COMPRESSOR/
//! LIMITER boxes of an effects rack. When bypassed, the body dims and stops
//! taking input. Drawn with `show_folding` it folds from its header, to the
//! header alone or, `sideways`, to a narrow upright strip. A `draggable` panel's
//! header also senses a drag, which the caller turns into a move; `lifted` draws
//! the panel as it is while it moves.
//!
//! Panels are fixed-width -- immediate mode can't size the header strip to
//! not-yet-drawn body content, so the caller states the width.

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, InnerResponse, Margin, Painter, Pos2, Rect,
    Response, Sense, Shadow, Stroke, StrokeKind, Ui,
};

use crate::theme::Palette;

/// The width a sideways fold leaves standing, before the text scale.
pub const FOLDED_W: f32 = 24.0;

pub struct Panel<'a> {
    title: &'a str,
    power: Option<&'a mut bool>,
    width: f32,
    header_right: &'a str,
    switch: Option<(&'a mut usize, &'a [&'a str])>,
    sideways: bool,
    drag: Option<(Id, &'a mut Option<Response>)>,
    lifted: bool,
}

impl<'a> Panel<'a> {
    pub fn new(title: &'a str) -> Self {
        Self { title, power: None, width: 160.0, header_right: "", switch: None, sideways: false, drag: None, lifted: false }
    }

    /// Let the panel be moved by its header: the header senses a drag as well as the click that
    /// folds it, under `id` -- one id wherever the panel is drawn, so a drag outlives the panel
    /// being drawn somewhere else while it moves -- and hands its response to `header`. What a
    /// drag does is the caller's.
    pub fn draggable(mut self, id: Id, header: &'a mut Option<Response>) -> Self {
        self.drag = Some((id, header));
        self
    }

    /// Draw the panel lifted off what it stands on, as it is while it is dragged: a shadow under
    /// it, and a header that takes no input, the gesture staying with the header it began on.
    pub fn lifted(mut self) -> Self {
        self.lifted = true;
        self
    }

    /// Fold to a narrow upright strip the height of the room, rather than to the header: for a
    /// panel standing as a column beside others, which take the width it gives up.
    pub fn sideways(mut self) -> Self {
        self.sideways = true;
        self
    }

    /// Right-aligned text in the header (e.g. a live value readout). Empty
    /// string draws nothing.
    pub fn header_right(mut self, text: &'a str) -> Self {
        self.header_right = text;
        self
    }

    /// A segmented switch at the header's right end over `labels`, `selected` the index it holds:
    /// the forms of one view (e.g. List | Graph). Interacted after the strip, so a click on it is
    /// its own and never folds or drags the panel; `header_right` text stands left of it.
    pub fn header_switch(mut self, selected: &'a mut usize, labels: &'a [&'a str]) -> Self {
        self.switch = Some((selected, labels));
        self
    }

    /// Add a power/bypass toggle bound to `on`. Clicking it flips the bool.
    pub fn power(mut self, on: &'a mut bool) -> Self {
        self.power = Some(on);
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    /// Draw the panel and its `body`. Returns whatever `body` returns.
    pub fn show<R>(self, ui: &mut Ui, pal: &Palette, body: impl FnOnce(&mut Ui) -> R) -> R {
        self.draw(ui, pal, None, body).inner.expect("a panel that cannot fold always draws its body")
    }

    /// Draw the panel folding from its header: a click on the header -- anywhere but the power
    /// toggle -- flips `open`, and a folded panel shows its header alone, or `sideways` a narrow
    /// strip that a click opens again. The body runs only while open; the response covers the
    /// panel as drawn, folded or not.
    pub fn show_folding<R>(self, ui: &mut Ui, pal: &Palette, open: &mut bool, body: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
        self.draw(ui, pal, Some(open), body)
    }

    fn draw<R>(self, ui: &mut Ui, pal: &Palette, fold: Option<&mut bool>, body: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
        let Panel { title, power, width, header_right, switch, sideways, drag, lifted } = self;
        let open = fold.as_ref().map_or(true, |o| **o);
        if sideways && !open {
            return folded_strip(ui, pal, title, fold);
        }
        let power_on = power.as_ref().map(|b| **b);
        let mut toggled = false;
        let mut fold_click = false;
        let chevron = fold.as_ref().map(|_| match (sideways, open) {
            (true, _) => Chevron::Left,
            (false, true) => Chevron::Down,
            (false, false) => Chevron::Right,
        });
        let (drag_id, header_out) = match drag {
            Some((id, out)) if !lifted => (Some(id), Some(out)),
            _ => (None, None),
        };
        let mut header_resp = None;

        let enabled = power_on.unwrap_or(true);
        let ir = Frame::new()
            .fill(pal.panel)
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(5))
            .shadow(if lifted { Shadow { offset: [4, 8], blur: 18, spread: 0, color: Color32::from_black_alpha(150) } } else { Shadow::NONE })
            .show(ui, |ui| {
                // Force vertical stacking: the frame's ui inherits the caller's
                // layout, which is usually horizontal (panels sit side by side).
                ui.vertical(|ui| {
                    ui.set_width(width);
                    header_resp = Some(header(ui, pal, title, power_on, header_right, switch, chevron, &mut toggled, &mut fold_click,
                                              drag_id, lifted));
                    open.then(|| {
                        Frame::new()
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| ui.add_enabled_ui(enabled, body).inner)
                            .inner
                    })
                })
                .inner
            });
        if let Some(out) = header_out {
            *out = header_resp;
        }

        if toggled {
            if let Some(b) = power {
                *b = !*b;
            }
        }
        if fold_click {
            if let Some(o) = fold {
                *o = !*o;
            }
        }
        ir
    }
}

#[derive(Clone, Copy)]
enum Chevron {
    Down,
    Right,
    Left,
}

fn chevron(p: &Painter, c: Pos2, dir: Chevron, color: Color32) {
    let s = Stroke::new(1.5, color);
    let (a, b, d) = match dir {
        Chevron::Down => (pos2(c.x - 4.0, c.y - 2.0), pos2(c.x, c.y + 2.0), pos2(c.x + 4.0, c.y - 2.0)),
        Chevron::Right => (pos2(c.x - 2.0, c.y - 4.0), pos2(c.x + 2.0, c.y), pos2(c.x - 2.0, c.y + 4.0)),
        Chevron::Left => (pos2(c.x + 2.0, c.y - 4.0), pos2(c.x - 2.0, c.y), pos2(c.x + 2.0, c.y + 4.0)),
    };
    p.line_segment([a, b], s);
    p.line_segment([b, d], s);
}

// A sideways fold: a strip the room's height with the panel's header cap, a chevron that says it
// opens, and the title running down it. A click anywhere on it opens the panel.
fn folded_strip<R>(ui: &mut Ui, pal: &Palette, title: &str, fold: Option<&mut bool>) -> InnerResponse<Option<R>> {
    let (rect, resp) = ui.allocate_exact_size(vec2(crate::ts(FOLDED_W), ui.available_height()), Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(5), pal.panel);
    p.rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.0, pal.line), StrokeKind::Inside);
    let cap = Rect::from_min_size(rect.min, vec2(rect.width(), crate::ts(22.0)));
    p.rect_filled(cap, CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, pal.header);
    p.line_segment([cap.left_bottom(), cap.right_bottom()], Stroke::new(1.0, pal.line));
    chevron(p, cap.center(), Chevron::Right, pal.text_dim);
    let len = p.layout_no_wrap(title.to_owned(), crate::prop(12.0), pal.text).size().x;
    crate::vertical_text(p, pos2(rect.center().x, cap.bottom() + 10.0 + len / 2.0), title, crate::prop(12.0), pal.text);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        if let Some(o) = fold {
            *o = true;
        }
    }
    InnerResponse::new(None, resp)
}

#[allow(clippy::too_many_arguments)]
fn header(ui: &mut Ui, pal: &Palette, title: &str, power: Option<bool>, header_right: &str,
          switch: Option<(&mut usize, &[&str])>, fold: Option<Chevron>,
          toggled: &mut bool, fold_click: &mut bool, drag: Option<Id>, lifted: bool) -> Response {
    // The whole strip is the fold's target; a power toggle drawn on it is interacted with after it,
    // so a click on the toggle stays the toggle's. A drag is a press that moves: egui reports no
    // click for it, so the fold stays where it was.
    let sense = match (fold.is_some(), drag.is_some()) {
        _ if lifted => Sense::hover(),
        (true, true) => Sense::click_and_drag(),
        (true, false) => Sense::click(),
        (false, true) => Sense::drag(),
        (false, false) => Sense::hover(),
    };
    let size = vec2(ui.available_width(), crate::ts(22.0));
    let (rect, resp) = match drag {
        Some(id) => {
            let rect = ui.allocate_exact_size(size, Sense::hover()).0;
            (rect, ui.interact(rect, id, sense))
        }
        None => ui.allocate_exact_size(size, sense),
    };
    if drag.is_some() && (resp.hovered() || resp.dragged()) {
        ui.ctx().set_cursor_icon(if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    let top = CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
    let p = ui.painter();
    p.rect_filled(rect, top, pal.header);
    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, pal.line));

    let mut text_x = rect.left() + 10.0;
    if let Some(dir) = fold {
        let cx = rect.left() + 12.0;
        chevron(p, pos2(cx, rect.center().y), dir, pal.text_dim);
        text_x = cx + 12.0;
        if resp.clicked() {
            *fold_click = true;
        }
        if resp.hovered() && drag.is_none() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    if let Some(on) = power {
        let led = Rect::from_center_size(pos2(text_x + 4.0, rect.center().y), vec2(11.0, 11.0));
        let resp = ui.interact(led, ui.scope_id().with(("egui_daw_pwr", title)), Sense::click());
        let (fill, stroke) = if on { (pal.accent, pal.accent) } else { (pal.control, pal.line) };
        let pp = ui.painter();
        pp.rect_filled(led, CornerRadius::same(3), fill);
        pp.rect_stroke(led, CornerRadius::same(3), Stroke::new(1.0, stroke), StrokeKind::Inside);
        if resp.clicked() {
            *toggled = true;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        text_x = led.right() + 8.0;
    }

    let title_col = if power.unwrap_or(true) { pal.text } else { pal.text_dim };
    ui.painter().text(
        pos2(text_x, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        crate::prop(12.0),
        title_col,
    );

    // A child ui over the strip's right end, which allocates nothing in the panel: the switch takes
    // no room from the body under the header.
    let mut right = rect.right() - 10.0;
    if let Some((selected, labels)) = switch {
        let h = crate::ts(16.0);
        let area = Rect::from_min_max(pos2(rect.left(), rect.center().y - h / 2.0), pos2(rect.right() - 4.0, rect.center().y + h / 2.0));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt(("egui_daw_header_switch", title))
            .layout(egui::Layout::right_to_left(egui::Align::Center)));
        right = crate::Segmented::new(selected, labels).height(16.0).show(&mut c, pal).rect.left() - 8.0;
    }
    if !header_right.is_empty() {
        ui.painter().text(
            pos2(right, rect.center().y),
            Align2::RIGHT_CENTER,
            header_right,
            crate::mono(11.0),
            pal.text,
        );
    }
    resp
}
