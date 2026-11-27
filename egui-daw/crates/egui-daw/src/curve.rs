//! Draggable-node curve graph: a grid, a smooth (Catmull-Rom) curve through a
//! set of control points, a soft fill underneath, and draggable handles. Points
//! are normalised (x,y in 0..1, y up). Generic -- an EQ response, a tone curve
//! for colour grading, an envelope, etc.
//!
//! Immediate-mode contract (like the timeline): the caller owns the points.
//! `CurveView::show` draws them and returns the moves made this frame as
//! `Vec<CurveEdit>`. Endpoints keep their x (0 and 1); interior points drag in
//! x (clamped between neighbours) and y.

use egui::epaint::Mesh;
use egui::{Color32, CornerRadius, Pos2, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};

use crate::theme::Palette;

#[derive(Clone, Copy, Debug)]
pub struct CurveEdit {
    pub index: usize,
    pub x: f32,
    pub y: f32,
}

pub struct CurveView {
    pub height: f32,
    /// Straight segments between handles instead of a smooth spline (e.g. ADSR).
    pub linear: bool,
    grid_x: u32,
    grid_y: u32,
    snap: bool,
    hex: bool,
    drag: Option<usize>,
    /// Normalised position of the handle hovered/dragged last frame -- feeds
    /// [`CurveView::readout`] for a header value display.
    active: Option<Pos2>,
}

const HANDLE_R: f32 = 4.5;
const GRAB_PX: f32 = 12.0;

impl CurveView {
    pub fn new(height: f32) -> Self {
        Self { height, linear: false, grid_x: 4, grid_y: 4, snap: false, hex: false, drag: None, active: None }
    }

    /// Show the active-handle readout as zero-padded hex.
    pub fn hex(mut self, yes: bool) -> Self {
        self.hex = yes;
        self
    }

    /// Formatted "x, y" value of the handle hovered/dragged last frame, scaled
    /// to the grid (or 0-100 per axis when that axis has no grid). `None` when
    /// no handle is active. Feed it to a panel header for a live value display.
    pub fn readout(&self) -> Option<String> {
        let n = self.active?;
        let axis = |norm: f32, div: u32| -> i64 {
            let max = if div > 0 { div as f32 } else { 100.0 };
            (norm * max).round() as i64
        };
        let (x, y) = (axis(n.x, self.grid_x), axis(n.y, self.grid_y));
        Some(if self.hex {
            format!("{:02X}, {:02X}", x, y)
        } else {
            format!("{}, {}", x, y)
        })
    }

    /// Use straight lines between handles (piecewise linear) rather than a
    /// Catmull-Rom spline.
    pub fn linear(mut self, yes: bool) -> Self {
        self.linear = yes;
        self
    }

    /// Number of grid divisions per axis (0 = no lines on that axis). For a
    /// 0-F value axis pass 15 (16 grid values). Every 4th line is emphasised.
    pub fn grid(mut self, x: u32, y: u32) -> Self {
        self.grid_x = x;
        self.grid_y = y;
        self
    }

    /// Snap dragged handles to the nearest grid value on each axis.
    pub fn snap(mut self, yes: bool) -> Self {
        self.snap = yes;
        self
    }

    /// Draw the graph filling the available width (and `self.height`) and return
    /// this frame's point moves. `points` must be sorted by x.
    pub fn show(&mut self, ui: &mut Ui, pal: &Palette, points: &[Pos2]) -> Vec<CurveEdit> {
        let mut edits = Vec::new();
        let h = if self.height > 0.0 { self.height } else { 120.0 };
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click_and_drag());
        let gr = rect.shrink(HANDLE_R + 2.0); // inset so handles stay inside

        let to_screen = |p: Pos2| Pos2::new(gr.left() + p.x * gr.width(), gr.bottom() - p.y * gr.height());
        let to_norm = |s: Pos2| {
            Pos2::new(
                ((s.x - gr.left()) / gr.width()).clamp(0.0, 1.0),
                ((gr.bottom() - s.y) / gr.height()).clamp(0.0, 1.0),
            )
        };

        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(4), pal.well);

        // Grid (every 4th line emphasised).
        let grid = p.with_clip_rect(rect);
        let col = |k: u32| if k % 4 == 0 { pal.grid } else { pal.line };
        for k in 1..self.grid_x {
            let x = gr.left() + (k as f32 / self.grid_x as f32) * gr.width();
            grid.line_segment([Pos2::new(x, gr.top()), Pos2::new(x, gr.bottom())], Stroke::new(1.0, col(k)));
        }
        for k in 1..self.grid_y {
            let y = gr.top() + (k as f32 / self.grid_y as f32) * gr.height();
            grid.line_segment([Pos2::new(gr.left(), y), Pos2::new(gr.right(), y)], Stroke::new(1.0, col(k)));
        }

        if points.len() >= 2 {
            let screen: Vec<Pos2> = points.iter().map(|&p| to_screen(p)).collect();
            let samples = if self.linear { screen.clone() } else { sample_curve(&screen) };

            // Soft fill under the curve.
            let fill_col = Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 38);
            let mut mesh = Mesh::default();
            for (i, s) in samples.iter().enumerate() {
                mesh.colored_vertex(*s, fill_col);
                mesh.colored_vertex(Pos2::new(s.x, gr.bottom()), fill_col);
                if i > 0 {
                    let b = (i as u32) * 2;
                    mesh.add_triangle(b - 2, b - 1, b);
                    mesh.add_triangle(b - 1, b + 1, b);
                }
            }
            p.with_clip_rect(gr).add(mesh);

            p.add(Shape::line(samples, Stroke::new(2.0, pal.accent)));

            // Handles.
            let hovered = resp.hover_pos().and_then(|hp| {
                screen
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (i, hp.distance(*s)))
                    .filter(|(_, d)| *d <= GRAB_PX)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            });
            self.active = self.drag.or(hovered).and_then(|i| points.get(i).copied());
            for (i, s) in screen.iter().enumerate() {
                let near = hovered == Some(i) || self.drag == Some(i);
                let r = if near { HANDLE_R + 1.5 } else { HANDLE_R };
                p.circle_filled(*s, r, pal.panel);
                p.circle_stroke(*s, r, Stroke::new(1.5, pal.accent));
                if near {
                    p.circle_filled(*s, r - 2.0, pal.accent);
                }
            }
        } else {
            self.active = None;
        }

        p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, pal.line), StrokeKind::Inside);

        // Interaction.
        if resp.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pt) = ui.input(|i| i.pointer.press_origin()) {
                self.drag = points
                    .iter()
                    .enumerate()
                    .map(|(i, &pp)| (i, to_screen(pp).distance(pt)))
                    .filter(|(_, d)| *d <= GRAB_PX)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i);
            }
        }
        if let Some(i) = self.drag {
            if let Some(pt) = resp.interact_pointer_pos() {
                let mut n = to_norm(pt);
                if self.snap {
                    if self.grid_x > 0 {
                        n.x = (n.x * self.grid_x as f32).round() / self.grid_x as f32;
                    }
                    if self.grid_y > 0 {
                        n.y = (n.y * self.grid_y as f32).round() / self.grid_y as f32;
                    }
                }
                // Endpoints keep their x; interior points stay between neighbours
                // (at least one grid cell apart when snapping).
                if i == 0 {
                    n.x = 0.0;
                } else if i == points.len() - 1 {
                    n.x = 1.0;
                } else {
                    let gap = if self.snap && self.grid_x > 0 { 1.0 / self.grid_x as f32 } else { 0.001 };
                    n.x = n.x.clamp(points[i - 1].x + gap, points[i + 1].x - gap);
                }
                edits.push(CurveEdit { index: i, x: n.x, y: n.y });
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            self.drag = None;
        }

        edits
    }
}

/// Sample a Catmull-Rom spline through `pts` into a dense screen polyline.
fn sample_curve(pts: &[Pos2]) -> Vec<Pos2> {
    let n = pts.len();
    let mut out = Vec::new();
    for i in 0..n - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(n - 1)];
        let steps = 16;
        for s in 0..=steps {
            if i > 0 && s == 0 {
                continue; // avoid duplicate at segment joins
            }
            out.push(catmull_rom(p0, p1, p2, p3, s as f32 / steps as f32));
        }
    }
    out
}

fn catmull_rom(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let t2 = t * t;
    let t3 = t2 * t;
    let f = |a: f32, b: f32, c: f32, d: f32| {
        0.5 * ((2.0 * b) + (-a + c) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (-a + 3.0 * b - 3.0 * c + d) * t3)
    };
    Pos2::new(f(p0.x, p1.x, p2.x, p3.x), f(p0.y, p1.y, p2.y, p3.y))
}
