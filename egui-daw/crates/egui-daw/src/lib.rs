//! egui-daw -- egui widgets for DAW-style editors, in a flat, dark look.
//!
//! Modelled on the Amiga Sample Lab aesthetic: near-black navy surfaces, one
//! blue accent, thin cool-grey lines. Tool-agnostic -- restyle by swapping a
//! [`theme::Palette`], not by editing widgets.

pub mod bar_grid;
pub mod cabling;
pub mod clip_lane;
pub mod color_wheel;
pub mod container;
pub mod curve;
pub mod fader;
pub mod fan;
pub mod icon_button;
pub mod icon_strip;
pub mod knob;
pub mod meter;
pub mod mods;
pub mod panel;
pub mod piano_roll;
pub mod range_knob;
pub mod resize;
pub mod scope;
pub mod segmented;
pub mod slider;
pub mod svg_icon;
pub mod switch;
pub mod tab_strip;
pub mod text;
pub mod theme;
pub mod toggle_row;
mod type_in;
mod util;

pub use bar_grid::{BarGrid, BarGridCfg, BarGridEdit, ColDecor, LabelStyle};
pub use cabling::{cable, PortRow, PortRowOut};
pub use clip_lane::{band_glyph, Clip, HeaderTag, LaneTime, LaneView, PointKind, TimelineEdit, Track};
pub use color_wheel::{color_from_hex, color_hex_field, color_wheel};
pub use container::Container;
pub use curve::{CurveEdit, CurveView};
pub use fader::Fader;
pub use fan::{Fan, FanCfg, FanEntry, FanOut, FanRow};
pub use icon_button::IconButton;
pub use icon_strip::{IconStrip, IconStripEdit};
pub use toggle_row::{ToggleRow, ToggleRowEdit};
pub use knob::Knob;
pub use meter::{paint_meter, Meter};
pub use mods::{LaneMods, Mods, RollMods};
pub use panel::Panel;
pub use piano_roll::{Around, LaneMark, MarkField, PianoEdit, PianoKeys, PianoNote, PianoRoll, PitchPath, PointDot};
pub use range_knob::RangeKnob;
pub use resize::{h_resize_grip, h_resize_handle, v_resize_grip, v_resize_handle};
pub use scope::{Scope, Spectrum, SpectrumLayout, WaveScope};
pub use segmented::Segmented;
pub use slider::Slider;
pub use tab_strip::{TabStrip, TabStripOut};
pub use svg_icon::SvgIcon;
pub use switch::Switch;
pub use text::{mono, prop, register_font, rotated_text, set_text_scale, text_scale, ts, vertical_text};
pub use theme::{apply, Palette, FIELD_MARGIN};

/// The fine gear: how far a value moves for the pointer's motion while shift is held, on every
/// drag that has one -- a caller's own (SIDbase's curve plot) and these widgets alike.
pub const FINE_GEAR: f32 = 0.125;
