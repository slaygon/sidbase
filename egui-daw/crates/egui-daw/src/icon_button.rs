//! A square, tintable icon button backed by an [`SvgIcon`]. Domain-neutral: the
//! caller owns the icon and reads `.clicked()` off the returned response.

use egui::{vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Response, Sense, Stroke, StrokeKind, Ui};

use crate::svg_icon::SvgIcon;
use crate::theme::Palette;

pub struct IconButton<'a> {
    icon: &'a SvgIcon,
    size: f32,
    active: bool, // highlighted (e.g. the current transport state)
    fill: bool,   // fill the icon instead of stroking it (for solid glyphs)
    framed: bool, // draw a resting control face + border, like a toggle cell
    tint: Option<Color32>, // the active highlight's colour, in place of the accent
    label: Option<String>, // drawn in the icon's place
}

impl<'a> IconButton<'a> {
    pub fn new(icon: &'a SvgIcon) -> Self {
        Self { icon, size: 28.0, active: false, fill: false, framed: false, tint: None, label: None }
    }

    /// A few characters in the icon's place -- a count running down, say -- in the white drawn on
    /// the accent, which reads on a tinted face where the tint itself does not.
    pub fn label(mut self, text: impl Into<String>) -> Self {
        self.label = Some(text.into());
        self
    }

    /// Highlight the active state in this colour rather than the palette's accent, for a toggle
    /// whose ON has to stand apart from every other lit button (a record button's red).
    pub fn tint(mut self, c: Color32) -> Self {
        self.tint = Some(c);
        self
    }

    pub fn size(mut self, s: f32) -> Self {
        self.size = s;
        self
    }

    pub fn active(mut self, on: bool) -> Self {
        self.active = on;
        self
    }

    /// Render the icon filled rather than stroked (for solid, non-outline glyphs).
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// Draw a control face + border at rest (matching [`crate::ToggleRow`] cells) so the
    /// button reads as a physical control instead of a floating glyph.
    pub fn framed(mut self) -> Self {
        self.framed = true;
        self
    }

    pub fn show(self, ui: &mut Ui, pal: &Palette) -> Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(self.size, self.size), Sense::click());
        let pressed = resp.is_pointer_button_down_on();
        let p = ui.painter();
        let (hi, lit) = self.tint.map_or((pal.accent, pal.accent_lit), |c| (c, c));
        let color = if self.framed {
            let (bg, border, glyph) = if self.active || pressed {
                (hi.linear_multiply(0.30), hi, lit)
            } else if resp.hovered() {
                (pal.control_hover, pal.grid, pal.text)
            } else {
                (pal.control, pal.line, pal.text)
            };
            p.rect_filled(rect, CornerRadius::same(4), bg);
            p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, border), StrokeKind::Inside);
            glyph
        } else {
            let bg = if self.active || pressed {
                pal.control_hover
            } else if resp.hovered() {
                pal.control
            } else {
                Color32::TRANSPARENT
            };
            p.rect_filled(rect, CornerRadius::same(4), bg);
            if self.active { lit } else { pal.text }
        };
        // Stroke width + inset scale with the button so the glyph keeps its weight.
        let pad = self.size * 0.22;
        if let Some(t) = &self.label {
            // sized from the button's own box, which the text scale does not grow
            p.text(rect.center(), Align2::CENTER_CENTER, t, FontId::proportional(self.size * 0.5), pal.on_accent);
        } else if self.fill {
            self.icon.draw_padded(p, rect, color, pad);
        } else {
            self.icon.draw_stroked_padded(p, rect, color, self.size / 14.0, pad);
        }
        if resp.hovered() && ui.is_enabled() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        resp
    }
}
