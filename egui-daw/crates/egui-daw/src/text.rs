//! Font registration + rotated (vertical) text.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily, VariationCoords};
use egui::epaint::TextShape;
use egui::{Color32, Context, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Painter, Pos2};

/// Ubuntu (Dalton Maag for Canonical, Ubuntu Font Licence 1.0 -- assets/UFL.txt) as one variable
/// face holding every weight; the kit's bold is its weight 700. Egui's own proportional face is
/// Ubuntu Light.
const UBUNTU: &[u8] = include_bytes!("../assets/Ubuntu-Variable.ttf");
const BOLD: &str = "Ubuntu-Bold";
/// Ubuntu's cap height, the height of its figures, as a fraction of the em (OS/2 sCapHeight).
pub(crate) const BOLD_CAP: f32 = 0.693;

// f32 bits of the text scale; 0x3f80_0000 is 1.0. Global rather than per-Context because a
// popped-out viewport has a Context of its own and must read the same size as the main window.
static TEXT_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// Scale every size the kit draws text at (and, through [`apply`](crate::apply), egui's own
/// text styles) without touching control sizes. Takes effect on the next frame.
pub fn set_text_scale(s: f32) {
    TEXT_SCALE.store(s.to_bits(), Ordering::Relaxed);
}

pub fn text_scale() -> f32 {
    f32::from_bits(TEXT_SCALE.load(Ordering::Relaxed))
}

/// `px` at the current text scale: for a text size, or a length that has to hold text.
pub fn ts(px: f32) -> f32 {
    px * text_scale()
}

/// A proportional font of nominal size `px`, at the current text scale.
pub fn prop(px: f32) -> FontId {
    FontId::proportional(ts(px))
}

/// A monospace font of nominal size `px`, at the current text scale.
pub fn mono(px: f32) -> FontId {
    FontId::monospace(ts(px))
}

/// Register a TrueType font under `name`, reachable as
/// `FontId::new(size, FontFamily::Name(name.into()))`. Call once at startup
/// (it rebuilds the font set). The default families are preserved as fallbacks.
pub fn register_font(ctx: &Context, name: &str, bytes: Vec<u8>) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
    fonts
        .families
        .entry(FontFamily::Name(Arc::from(name)))
        .or_default()
        .push(name.to_owned());
    ctx.set_fonts(fonts);
}

/// Ubuntu Bold at `px`, added to `ctx`'s fonts the first time a widget asks. `None` until egui
/// has bound it: an added font lands at the start of the next pass, and laying text out in a
/// family that is not bound yet panics. Asks again if a later `set_fonts` drops it.
pub fn bold(ctx: &Context, px: f32) -> Option<FontId> {
    let family = FontFamily::Name(BOLD.into());
    if ctx.fonts(|f| f.definitions().families.contains_key(&family)) {
        return Some(FontId::new(px, family));
    }
    // Once a pass: each add_font queued before the font binds adds the family entry once more.
    let asked = egui::Id::unique("egui_daw::bold");
    let pass = ctx.cumulative_pass_nr();
    if ctx.data(|d| d.get_temp::<u64>(asked)) != Some(pass) {
        ctx.data_mut(|d| d.insert_temp(asked, pass));
        let weight = FontTweak { coords: VariationCoords::new([(b"wght", 700.0)]), ..Default::default() };
        ctx.add_font(FontInsert::new(
            BOLD,
            FontData::from_static(UBUNTU).tweak(weight),
            vec![InsertFontFamily { family, priority: FontPriority::Highest }],
        ));
    }
    None
}

/// Draw `text` rotated `angle` radians (clockwise), with the text box centred on
/// `center`. The caller owns everything: `font` (size + family), `color`
/// (including alpha for transparency), and `angle` (+PI/2 reads top-to-bottom,
/// -PI/2 bottom-to-top).
pub fn rotated_text(p: &Painter, center: Pos2, text: &str, font: FontId, color: Color32, angle: f32) {
    let galley = p.layout_no_wrap(text.to_owned(), font, color);
    // angle rotates about the galley's top-left; offset so its centre lands on `center`.
    let half = galley.rect.size() * 0.5;
    let pos = center - egui::emath::Rot2::from_angle(angle) * half;
    p.add(TextShape::new(pos, galley, color).with_angle(angle));
}

/// Convenience: [`rotated_text`] reading top-to-bottom (+90 degrees).
pub fn vertical_text(p: &Painter, center: Pos2, text: &str, font: FontId, color: Color32) {
    rotated_text(p, center, text, font, color, std::f32::consts::FRAC_PI_2);
}
