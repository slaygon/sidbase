//! Flat dark theme modelled on the Amiga Sample Lab look: near-black navy
//! surfaces, a single blue accent, thin cool-grey separators, light-grey text.
//! `Palette` is the source of truth so downstream apps (a colour-grading tool,
//! etc.) can restyle by swapping colours, not by touching widget code.

use egui::{Color32, CornerRadius, Stroke, Visuals};

/// Every colour the kit draws with. Construct `Palette::DARK` or make your own.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// App backdrop, behind all panels.
    pub window: Color32,
    /// A raised panel surface (the EQ/comp/clip-lane boxes).
    pub panel: Color32,
    /// A recessed well inside a panel (graph areas, waveform, lane body).
    pub well: Color32,
    /// A section/title strip on top of a panel.
    pub header: Color32,
    /// Interactive control at rest (button/field face).
    pub control: Color32,
    /// Interactive control while hovered.
    pub control_hover: Color32,
    /// The one accent, used for active/selected/on states.
    pub accent: Color32,
    /// An active control's glyph: the accent lit brighter, so what is on reads at a glance.
    pub accent_lit: Color32,
    /// Text drawn on the accent.
    pub on_accent: Color32,
    /// Primary text.
    pub text: Color32,
    /// Secondary / label text.
    pub text_dim: Color32,
    /// Hairline separators and panel borders.
    pub line: Color32,
    /// A brighter line for grid beats / emphasis.
    pub grid: Color32,
    /// Positive / active-drag / loop-region accent (green).
    pub ok: Color32,
    /// Warning / value-callout accent (red).
    pub warn: Color32,
    /// Playback cursor line -- brighter than `accent` so it reads over clips.
    pub playhead: Color32,
    /// Numbers set apart from the text for a reader who scans for them (cyan): a knob's big
    /// value.
    pub number: Color32,
}

impl Palette {
    pub const DARK: Palette = Palette {
        window: Color32::from_rgb(0x0b, 0x0f, 0x17),
        panel: Color32::from_rgb(0x11, 0x17, 0x22),
        well: Color32::from_rgb(0x0a, 0x0e, 0x16),
        header: Color32::from_rgb(0x16, 0x1d, 0x2b),
        control: Color32::from_rgb(0x1b, 0x24, 0x33),
        control_hover: Color32::from_rgb(0x24, 0x30, 0x44),
        accent: Color32::from_rgb(0x2f, 0x6f, 0xb0),
        accent_lit: Color32::from_rgb(0x37, 0x93, 0xef),
        on_accent: Color32::from_rgb(0xea, 0xf2, 0xff),
        text: Color32::from_rgb(0xc7, 0xce, 0xd9),
        text_dim: Color32::from_rgb(0x7c, 0x86, 0x97),
        line: Color32::from_rgb(0x21, 0x2a, 0x3a),
        grid: Color32::from_rgb(0x2c, 0x38, 0x4d),
        ok: Color32::from_rgb(0x4f, 0xc0, 0x6a),
        warn: Color32::from_rgb(0xcc, 0x46, 0x46),
        playhead: Color32::from_rgb(0x6f, 0xc2, 0xff),
        number: Color32::from_rgb(0x3d, 0xa5, 0xbf),
    };
}

/// A text field's margin: a line of text with 2 px above and below it, a field the kit's rows hold.
/// egui's own default is a button's padding, which the theme's makes too tall for them.
pub const FIELD_MARGIN: egui::Margin = egui::Margin::symmetric(4, 2);

/// Apply the palette to an egui context: sets `Visuals` plus a few spacing
/// tweaks so stock egui widgets (buttons, sliders) already match the kit.
pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut v = Visuals::dark();
    v.override_text_color = Some(p.text);
    v.panel_fill = p.panel;
    v.window_fill = p.window;
    v.extreme_bg_color = p.well;
    v.faint_bg_color = p.header;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.selection.bg_fill = p.accent.linear_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;

    let r = CornerRadius::same(3);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text_dim);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = p.control;
    w.inactive.weak_bg_fill = p.control;
    w.inactive.bg_stroke = Stroke::new(1.0, p.line);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = p.control_hover;
    w.hovered.weak_bg_fill = p.control_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, p.grid);
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = r;

    w.active.bg_fill = p.accent;
    w.active.weak_bg_fill = p.accent;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.0, p.on_accent);
    w.active.corner_radius = r;

    w.open.corner_radius = r;

    let mut text_styles = egui::Style::default().text_styles;
    for f in text_styles.values_mut() {
        f.size = crate::ts(f.size);
    }
    // Checkbox/radio boxes and the minimum control size sit beside or hold a line of text.
    let sp = egui::style::Spacing::default();
    ctx.all_styles_mut(|style| {
        style.visuals = v.clone();
        style.text_styles = text_styles.clone();
        style.spacing.icon_width = crate::ts(sp.icon_width);
        style.spacing.icon_width_inner = crate::ts(sp.icon_width_inner);
        style.spacing.icon_spacing = crate::ts(sp.icon_spacing);
        // 18 high, the height the kit's rows are laid out for; egui's default is 20, and every
        // horizontal row starts at it.
        style.spacing.interact_size = egui::vec2(40.0, 18.0) * crate::text_scale();
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
    });
}
