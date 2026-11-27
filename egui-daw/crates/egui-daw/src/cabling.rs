//! Connection ports and cables for wiring widgets together (e.g. lane-to-lane
//! branches). Domain-neutral: `PortRow` draws a row of ports and reports which
//! was pressed/hovered; `cable` draws a bezier between two points. The caller
//! owns the connection list and the rule for what may connect to what
//! (downward-only, one-to-many, ...).

use egui::{pos2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

use crate::theme::Palette;

pub struct PortRowOut {
    /// Screen centre of each port (index by column).
    pub centers: Vec<Pos2>,
    /// The row's full rectangle (for whole-cell hit testing).
    pub rect: Rect,
    /// A drag started on this port this frame (begin a cable here).
    pub pressed: Option<usize>,
    /// Port under the pointer this frame (pointer genuinely over the row).
    pub hovered: Option<usize>,
    /// A port double-clicked this frame (e.g. to remove its connection).
    pub double_clicked: Option<usize>,
    /// Each socket allows at most one connection (see [`PortRow::single`]).
    pub single: bool,
}

impl PortRowOut {
    /// The port whose cell (full column width x row height) contains `p`.
    /// Accepts a drop anywhere in the cell, not just on the circle.
    pub fn port_at(&self, p: Pos2) -> Option<usize> {
        let n = self.centers.len();
        if n == 0 || !self.rect.contains(p) {
            return None;
        }
        let cw = self.rect.width() / n as f32;
        let i = ((p.x - self.rect.left()) / cw).floor();
        (i >= 0.0 && (i as usize) < n).then_some(i as usize)
    }
}

pub struct PortRow {
    radius: f32,
    height: f32,
    single: bool,
}

impl Default for PortRow {
    fn default() -> Self {
        Self { radius: 6.0, height: 20.0, single: false }
    }
}

impl PortRow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// Each socket in this row allows at most one connection: reported back via
    /// [`PortRowOut::single`] so the owner can replace an existing connection
    /// instead of adding a second. Default: many connections allowed.
    pub fn single(mut self, yes: bool) -> Self {
        self.single = yes;
        self
    }

    /// Draw `count` ports across the available width. `filled` (indexed by port)
    /// marks connected ports; short/empty means none.
    pub fn show(&self, ui: &mut Ui, pal: &Palette, count: usize, filled: &[bool]) -> PortRowOut {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), self.height), Sense::click_and_drag());
        let cw = rect.width() / count.max(1) as f32;
        let cy = rect.center().y;
        let centers: Vec<Pos2> = (0..count).map(|i| pos2(rect.left() + (i as f32 + 0.5) * cw, cy)).collect();

        // Whole-cell hit test: the column the x falls in.
        let col_of = |x: f32| -> Option<usize> {
            let i = ((x - rect.left()) / cw).floor();
            (i >= 0.0 && (i as usize) < count).then_some(i as usize)
        };
        // Highlight only when the pointer is geometrically over this row.
        // (hover_pos stays set on a captured drag, which would wrongly light up
        // the source row while dragging away from it -- contains_pointer doesn't.)
        let hovered = if resp.contains_pointer() {
            ui.input(|i| i.pointer.hover_pos()).and_then(|p| col_of(p.x))
        } else {
            None
        };
        // Source port is the press position, not the post-threshold hover.
        let pressed = if resp.drag_started_by(egui::PointerButton::Primary) {
            ui.input(|i| i.pointer.press_origin()).map(|p| p.x).and_then(col_of)
        } else {
            None
        };
        let double_clicked = if resp.double_clicked() { hovered } else { None };

        let p = ui.painter();
        for (i, c) in centers.iter().enumerate() {
            let on = filled.get(i).copied().unwrap_or(false);
            let hot = hovered == Some(i);
            let fill = if on || hot { pal.accent } else { pal.control };
            p.circle_filled(*c, self.radius, fill);
            p.circle_stroke(*c, self.radius, Stroke::new(1.0, if hot { pal.on_accent } else { pal.line }));
        }
        if hovered.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        PortRowOut { centers, rect, pressed, hovered, double_clicked, single: self.single }
    }
}

/// Draw a cable (cubic bezier) from `from` down to `to`, with vertical stubs so
/// it leaves/enters the ports smoothly.
pub fn cable(p: &Painter, from: Pos2, to: Pos2, color: Color32, width: f32) {
    let dy = ((to.y - from.y).abs() * 0.5).clamp(18.0, 90.0);
    let c1 = pos2(from.x, from.y + dy);
    let c2 = pos2(to.x, to.y - dy);
    let n = 24;
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let x = u * u * u * from.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * to.x;
        let y = u * u * u * from.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * to.y;
        pts.push(pos2(x, y));
    }
    p.add(Shape::line(pts, Stroke::new(width, color)));
}
