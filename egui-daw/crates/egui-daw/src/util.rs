//! Small drawing/formatting helpers shared across widgets.

use egui::epaint::Mesh;
use egui::{Color32, Painter, Rect};

/// The width a control `w` wide claims for a name drawn at `base_font` px before text scaling.
/// At the base size a name wider than its control hangs over the margins beside it, and
/// layouts are spaced for that; only what the text scale adds beyond that overhang widens the cell.
pub(crate) fn label_cell_w(ui: &egui::Ui, label: &str, base_font: f32, w: f32) -> f32 {
    let over = |font: f32| {
        ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(font), Color32::WHITE).rect.width() + 4.0 - w
    };
    w + (over(crate::ts(base_font)) - over(base_font).max(0.0)).max(0.0)
}

/// A soft ring of `color` outside `rect`, `reach` px wide, as a picked thing's halo: drawn over what
/// stands beside it, so a dense neighbourhood cannot hide it. It brightens and dims by `time`, the
/// ui's clock, and requests no repaint: it moves while the host repaints.
pub(crate) fn halo(p: &Painter, rect: Rect, round: egui::CornerRadius, color: Color32, reach: f32, time: f64) {
    for (f, w, c) in halo_rings(color, reach, time) {
        let r = egui::CornerRadius::same((round.nw as f32 + f * reach).round().min(255.0) as u8);
        p.rect_stroke(rect.expand(f * reach), r, egui::Stroke::new(w, c), egui::StrokeKind::Middle);
    }
}

/// ...around the diamond standing in `rect`, a drum hit's.
pub(crate) fn halo_diamond(p: &Painter, rect: Rect, color: Color32, reach: f32, time: f64) {
    for (f, w, c) in halo_rings(color, reach, time) {
        // its corners pushed out sqrt(2) times as far as its edges are to stand off
        let r = rect.expand(f * reach * std::f32::consts::SQRT_2);
        p.add(egui::Shape::closed_line(vec![r.center_top(), r.right_center(), r.center_bottom(), r.left_center()], egui::Stroke::new(w, c)));
    }
}

// A halo's rings, inside out: how far out each stands (0..1 of the reach), its width and its colour,
// fading outwards, the whole brightening and dimming once every PULSE_SECS.
fn halo_rings(color: Color32, reach: f32, time: f64) -> impl Iterator<Item = (f32, f32, Color32)> {
    const PULSE_SECS: f64 = 1.6;
    const RINGS: usize = 3;
    let beat = 0.5 + 0.5 * (time * std::f64::consts::TAU / PULSE_SECS).sin() as f32;
    let a = 0.35 + 0.35 * beat;
    (0..RINGS).map(move |k| {
        let f = (k as f32 + 0.5) / RINGS as f32;
        (f, reach / RINGS as f32, color.gamma_multiply(a * (1.0 - f)))
    })
}

/// Linear per-channel blend from `a` to `b` (t in 0..1).
pub(crate) fn lerp_col(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Format a control value: decimals scale down as the range widens, with an
/// optional unit suffix.
pub(crate) fn fmt_value(v: f32, span: f32, suffix: &str) -> String {
    let decimals = if span >= 100.0 {
        0
    } else if span >= 10.0 {
        1
    } else {
        2
    };
    if suffix.is_empty() {
        format!("{:.*}", decimals, v)
    } else {
        format!("{:.*} {}", decimals, v, suffix)
    }
}

/// Snap `v` to the nearest `lo + k*step`.
pub(crate) fn snap_step(v: f32, lo: f32, step: f32) -> f32 {
    lo + ((v - lo) / step).round() * step
}

/// Format a control value. `hex` shows it as an uppercase hex integer (for SID
/// 0-F parity); whole-number `step`ped controls show as decimal integers;
/// otherwise defer to [`fmt_value`].
pub(crate) fn fmt_control(v: f32, span: f32, suffix: &str, step: Option<f32>, hex: bool) -> String {
    if hex {
        // Zero-padded to 2 digits (SID values run 00..FF), widening past 0xFF.
        let n = v.round() as i64;
        return if suffix.is_empty() {
            format!("{:02X}", n)
        } else {
            format!("{:02X} {}", n, suffix)
        };
    }
    match step {
        Some(s) if s > 0.0 && s.fract() == 0.0 => {
            if suffix.is_empty() {
                format!("{}", v.round() as i64)
            } else {
                format!("{} {}", v.round() as i64, suffix)
            }
        }
        _ => fmt_value(v, span, suffix),
    }
}

/// Fill `rect` with a vertical gradient (`top` color at the top edge, `bot` at
/// the bottom). Sharp corners.
pub(crate) fn vgrad_rect(p: &Painter, rect: Rect, top: Color32, bot: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(rect.left_top(), top);
    m.colored_vertex(rect.right_top(), top);
    m.colored_vertex(rect.right_bottom(), bot);
    m.colored_vertex(rect.left_bottom(), bot);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

