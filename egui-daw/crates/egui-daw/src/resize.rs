//! A thin horizontal grab strip for resizing a stacked panel vertically.

use egui::{pos2, vec2, CursorIcon, Rect, Response, Sense, Stroke, Ui};

use crate::theme::Palette;

/// Draw a grab strip and return this frame's vertical drag delta in pixels (0 when
/// not dragged). The caller owns the height being resized; to grow the panel below
/// this handle on a drag-up, apply `h = (h - delta).clamp(min, max)`.
pub fn v_resize_handle(ui: &mut Ui, pal: &Palette) -> f32 {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::drag());
    v_grip(ui, pal, rect, &resp);
    if resp.dragged() {
        resp.drag_delta().y
    } else {
        0.0
    }
}

/// The same strip, answering with its whole response, for a caller that wants more of the
/// gesture than this frame's delta -- a double-click, or the pointer against where the press began.
pub fn v_resize_grip(ui: &mut Ui, pal: &Palette) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::click_and_drag());
    v_grip(ui, pal, rect, &resp);
    resp
}

fn v_grip(ui: &Ui, pal: &Palette, rect: Rect, resp: &Response) {
    let active = resp.hovered() || resp.dragged();
    if active {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }
    // A short centered grip so it reads as a handle, not a full-width border.
    let y = rect.center().y;
    let gw = (rect.width() * 0.15).min(40.0);
    let cx = rect.center().x;
    let color = if active { pal.accent } else { pal.line };
    ui.painter().line_segment([pos2(cx - gw, y), pos2(cx + gw, y)], Stroke::new(2.0, color));
}

/// Draw a vertical grab strip and return this frame's horizontal drag delta in pixels
/// (0 when not dragged). The caller owns the width being resized; to grow the panel to
/// the left of this handle on a drag-left, apply `w = (w - delta).clamp(min, max)`.
pub fn h_resize_handle(ui: &mut Ui, pal: &Palette) -> f32 {
    let resp = h_resize_grip(ui, pal);
    if resp.dragged() {
        resp.drag_delta().x
    } else {
        0.0
    }
}

/// The same grab strip, answering with its whole response, for a caller that wants more of the
/// gesture than the drag -- a double-click that puts the width back, say.
pub fn h_resize_grip(ui: &mut Ui, pal: &Palette) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(6.0, ui.available_height()), Sense::click_and_drag());
    let active = resp.hovered() || resp.dragged();
    if active {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    let x = rect.center().x;
    let gh = (rect.height() * 0.15).min(40.0);
    let cy = rect.center().y;
    let color = if active { pal.accent } else { pal.line };
    ui.painter().line_segment([pos2(x, cy - gh), pos2(x, cy + gh)], Stroke::new(2.0, color));
    resp
}
