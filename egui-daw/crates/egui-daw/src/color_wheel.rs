//! A colour picked by hand: a wheel (hue round the disc, saturation out from its middle,
//! brightness on a bar beside it) and a field for its hex value.

use std::f32::consts::TAU;

use egui::{pos2, vec2, AsIdSalt, Color32, Mesh, Rect, Response, Sense, Stroke, TextEdit, Ui, Vec2};

use crate::theme::Palette;

const BAR_W: f32 = 14.0;
const SECTORS: usize = 90;
const RINGS: usize = 14;

fn from_hsv([h, s, v]: [f32; 3]) -> Color32 {
    let sextant = h.rem_euclid(1.0) * 6.0;
    let f = sextant.fract();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - f * s), v * (1.0 - (1.0 - f) * s));
    let (r, g, b) = match sextant as u32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    let byte = |x: f32| (x * 255.0).round() as u8;
    Color32::from_rgb(byte(r), byte(g), byte(b))
}

fn to_hsv(c: Color32) -> [f32; 3] {
    let (r, g, b) = (c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    [h, if max == 0.0 { 0.0 } else { d / max }, max]
}

/// Six hex digits, with or without a leading `#`.
pub fn color_from_hex(text: &str) -> Option<Color32> {
    let t = text.trim();
    let t = t.strip_prefix('#').unwrap_or(t);
    if t.len() != 6 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(t, 16).ok()?;
    Some(Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

fn paint_disc(ui: &Ui, pal: &Palette, disc: Rect, [h, s, v]: [f32; 3]) {
    let (c, r) = (disc.center(), disc.width() * 0.5);
    let mut mesh = Mesh::default();
    for ring in 0..=RINGS {
        for sector in 0..=SECTORS {
            let (a, f) = (sector as f32 / SECTORS as f32, ring as f32 / RINGS as f32);
            mesh.colored_vertex(c + Vec2::angled(a * TAU) * r * f, from_hsv([a, f, v]));
        }
    }
    let at = |ring: usize, sector: usize| (ring * (SECTORS + 1) + sector) as u32;
    for ring in 0..RINGS {
        for sector in 0..SECTORS {
            mesh.add_triangle(at(ring, sector), at(ring + 1, sector), at(ring + 1, sector + 1));
            mesh.add_triangle(at(ring, sector), at(ring + 1, sector + 1), at(ring, sector + 1));
        }
    }
    let p = ui.painter();
    p.add(mesh);
    p.circle_stroke(c, r, Stroke::new(1.0, pal.line));
    let mark = c + Vec2::angled(h * TAU) * r * s;
    p.circle_stroke(mark, 4.5, Stroke::new(2.5, Color32::BLACK));
    p.circle_stroke(mark, 4.5, Stroke::new(1.0, Color32::WHITE));
}

fn paint_bar(ui: &Ui, pal: &Palette, bar: Rect, [h, s, v]: [f32; 3]) {
    let top = from_hsv([h, s, 1.0]);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(bar.left_top(), top);
    mesh.colored_vertex(bar.right_top(), top);
    mesh.colored_vertex(bar.right_bottom(), Color32::BLACK);
    mesh.colored_vertex(bar.left_bottom(), Color32::BLACK);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    let p = ui.painter();
    p.add(mesh);
    p.rect_stroke(bar, 0, Stroke::new(1.0, pal.line), egui::StrokeKind::Outside);
    let y = bar.bottom() - v * bar.height();
    p.line_segment([pos2(bar.left() - 2.0, y), pos2(bar.right() + 2.0, y)], Stroke::new(2.5, Color32::BLACK));
    p.line_segment([pos2(bar.left() - 2.0, y), pos2(bar.right() + 2.0, y)], Stroke::new(1.0, Color32::WHITE));
}

/// Edits `color` in place, and returns the disc's response.
pub fn color_wheel(ui: &mut Ui, pal: &Palette, id_salt: impl AsIdSalt, size: f32, color: &mut Color32) -> Response {
    let id = ui.scope_id().with(id_salt);
    // Black has no hue and grey none either, so a drag goes on from what it last set while the
    // colour is still the one it left.
    let mut hsv = ui.data(|d| d.get_temp::<(Color32, [f32; 3])>(id))
        .filter(|kept| kept.0 == *color)
        .map_or_else(|| to_hsv(*color), |kept| kept.1);
    let moved = hsv;
    let resp = ui.horizontal_top(|ui| {
        let (disc, on_disc) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
        let (bar, on_bar) = ui.allocate_exact_size(vec2(BAR_W, size), Sense::click_and_drag());
        let primary = ui.input(|i| i.pointer.primary_down());
        if let Some(p) = on_disc.interact_pointer_pos().filter(|_| primary && on_disc.is_pointer_button_down_on()) {
            let d = p - disc.center();
            hsv[0] = (d.y.atan2(d.x) / TAU).rem_euclid(1.0);
            hsv[1] = (d.length() / (size * 0.5)).min(1.0);
        }
        if let Some(p) = on_bar.interact_pointer_pos().filter(|_| primary && on_bar.is_pointer_button_down_on()) {
            hsv[2] = 1.0 - ((p.y - bar.top()) / bar.height()).clamp(0.0, 1.0);
        }
        paint_disc(ui, pal, disc, hsv);
        paint_bar(ui, pal, bar, hsv);
        on_disc
    }).inner;
    if hsv != moved {
        *color = from_hsv(hsv);
    }
    ui.data_mut(|d| d.insert_temp(id, (*color, hsv)));
    resp
}

/// `color` as `#RRGGBB`. Typing changes it the moment the field holds a whole colour; anything
/// else is left in the field until it loses the keys, and then the colour is shown again.
pub fn color_hex_field(ui: &mut Ui, id_salt: impl AsIdSalt, color: &mut Color32) -> Response {
    let id = ui.scope_id().with(id_salt);
    let mut text = ui.data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b()));
    let r = ui.add(TextEdit::singleline(&mut text).id(id.with("field")).char_limit(7)
        .desired_width(crate::ts(60.0)).font(crate::mono(11.0)));
    if r.changed() {
        if let Some(c) = color_from_hex(&text) {
            *color = c;
        }
    }
    let typing = r.has_focus();
    ui.data_mut(|d| {
        if typing {
            d.insert_temp(id, text);
        } else {
            d.remove::<String>(id);
        }
    });
    r
}

