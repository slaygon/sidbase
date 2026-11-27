//! The box a knob's double-click opens, to type its value on the keyboard:
//! a field for each number the knob holds -- a [`crate::Knob`]'s one, a
//! [`crate::RangeKnob`]'s start and the two ends of its band -- under the knob's name and the range
//! it takes. A field opens holding its number, picked, so typing replaces it. `Enter`, or a press
//! anywhere outside the box, puts the numbers in, each clamped into the range and onto the knob's
//! step; `Esc` leaves the knob as it was.

use egui::text::{CCursor, CCursorRange};
use egui::{Align2, Color32, Event, Key, Order, Response, RichText, TextEdit, Ui};

use crate::text::{mono, prop};
use crate::theme::Palette;
use crate::util::{fmt_value, snap_step};

/// How a knob's numbers read: its range, its step, hex or decimal, and its unit.
#[derive(Clone, Copy)]
pub(crate) struct Fmt<'a> {
    pub lo: f32,
    pub hi: f32,
    pub step: Option<f32>,
    pub hex: bool,
    pub suffix: &'a str,
}

impl Fmt<'_> {
    /// `v` as a field shows it: in hex with as many digits as the range's top needs, as a whole
    /// number on a knob that steps by them, or to the decimals its span reads in.
    pub fn text(&self, v: f32) -> String {
        if self.hex {
            let w = format!("{:X}", self.hi.round() as i64).len();
            format!("{:0w$X}", v.round() as i64)
        } else if self.step.is_some_and(|s| s > 0.0 && s.fract() == 0.0) {
            format!("{}", v.round() as i64)
        } else {
            fmt_value(v, self.hi - self.lo, "")
        }
    }

    /// The number `t` puts in, clamped into the range and onto the step; `None` where it is none.
    /// A hex number may start with its `$`.
    pub fn value(&self, t: &str) -> Option<f32> {
        let t = t.trim();
        let v = if self.hex {
            i64::from_str_radix(t.strip_prefix('$').unwrap_or(t), 16).ok()? as f32
        } else {
            t.parse::<f32>().ok().filter(|v| v.is_finite())?
        };
        let v = v.clamp(self.lo, self.hi);
        Some(match self.step {
            Some(s) if s > 0.0 => snap_step(v, self.lo, s).clamp(self.lo, self.hi),
            _ => v,
        })
    }

    /// The range, as the box says it: `0-F`, `2-127`, `000-FFF`, `-60 to 6 dB`.
    pub fn range(&self) -> String {
        let (a, b) = (self.text(self.lo), self.text(self.hi));
        let r = if self.lo < 0.0 { format!("{a} to {b}") } else { format!("{a}-{b}") };
        if self.suffix.is_empty() { r } else { format!("{r} {}", self.suffix) }
    }

    /// Whether `c` can be part of a number here.
    fn takes(&self, c: char) -> bool {
        if self.hex { c.is_ascii_hexdigit() || c == '$' } else { c.is_ascii_digit() || "+-.".contains(c) }
    }
}

/// An open box, between passes, in egui's memory under its knob's id.
#[derive(Clone)]
struct Open {
    /// each field's text, and the text it opened with: a field left as it opened puts nothing in,
    /// so a value the knob took meanwhile -- from MIDI, say -- is not put back
    texts: Vec<String>,
    was: Vec<String>,
    /// the pass it opened in
    opened: u64,
    /// the last pass it was drawn in
    seen: u64,
    /// a field has had the keyboard: from then on, the keyboard going elsewhere puts it in
    armed: bool,
}

/// The box `resp`'s knob opens on a double-click, drawn under it while it is open: `title` and the
/// range, then a field for each of `fields` -- its name, empty for a knob's one number, and the
/// number. Returns what it puts in, on the pass it does, one entry a field: `None` where the field
/// holds no number or the one it opened with. The box goes, putting nothing in, when its knob was
/// not drawn the pass before or is out of sight.
pub(crate) fn show(ui: &Ui, resp: &Response, pal: &Palette, title: &str, fields: &[(&str, f32)], fmt: Fmt)
    -> Option<Vec<Option<f32>>>
{
    let ctx = ui.ctx();
    let id = resp.id.with("type in");
    let field = |k: usize| id.with(("field", k));
    let pass = ctx.cumulative_pass_nr();
    let open = if resp.double_clicked() {
        let texts: Vec<String> = fields.iter().map(|f| fmt.text(f.1)).collect();
        Some(Open { was: texts.clone(), texts, opened: pass, seen: pass, armed: false })
    } else {
        ctx.data(|d| d.get_temp::<Open>(id)).filter(|o| o.seen + 1 >= pass)
    };
    let close = || {
        ctx.data_mut(|d| d.remove::<Open>(id));
        ctx.memory_mut(|m| (0..fields.len()).for_each(|k| m.surrender_focus(field(k))));
    };
    let Some(mut o) = open.filter(|_| ui.clip_rect().intersects(resp.rect)) else {
        close();
        return None;
    };
    // Esc whoever takes it: egui drops the keyboard on it before anything runs, which would read
    // as the keyboard going elsewhere
    if ctx.input(|i| i.raw.events.iter().any(|e| matches!(e, Event::Key { key: Key::Escape, pressed: true, .. }))) {
        close();
        return None;
    }
    o.seen = pass;
    let n = fmt.text(fmt.lo).len().max(fmt.text(fmt.hi).len()) + 1;
    let named = fields.iter().any(|f| !f.0.is_empty());
    let area = egui::Area::new(id.with(("box", o.opened)))
        .order(Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(resp.rect.center_bottom() + egui::vec2(0.0, 2.0))
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if !title.is_empty() {
                        ui.label(RichText::new(title).font(prop(11.0)).color(pal.text));
                    }
                    ui.label(RichText::new(fmt.range()).font(mono(10.0)).color(pal.text_dim));
                });
                let w = ui.painter().layout_no_wrap("0".repeat(n + 1), mono(11.0), Color32::WHITE).size().x + 8.0;
                let add = |ui: &mut Ui, k: usize, text: &mut String| {
                    let r = ui.add(TextEdit::singleline(text).id(field(k)).font(mono(11.0)).desired_width(w).char_limit(n + 2)
                        .margin(crate::FIELD_MARGIN));
                    if r.changed() {
                        text.retain(|c| fmt.takes(c));
                    }
                    r
                };
                if named {
                    egui::Grid::new(id.with("fields")).num_columns(2).spacing([6.0, 3.0]).show(ui, |ui| {
                        o.texts.iter_mut().enumerate().map(|(k, text)| {
                            ui.label(RichText::new(fields[k].0).font(prop(11.0)).color(pal.text_dim));
                            let r = add(ui, k, text);
                            ui.end_row();
                            r
                        }).collect::<Vec<_>>()
                    }).inner
                } else {
                    o.texts.iter_mut().enumerate().map(|(k, text)| add(ui, k, text)).collect::<Vec<_>>()
                }
            }).inner
        });
    let rs = area.inner;
    let enter = rs.iter().any(|r| r.lost_focus()) && ctx.input(|i| i.key_pressed(Key::Enter));
    let away = ctx.input(|i| i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| !area.response.rect.contains(p)));
    let focused = rs.iter().any(|r| r.has_focus());
    o.armed |= focused;
    if enter || away || (o.armed && !focused) {
        close();
        return Some(o.texts.iter().zip(&o.was).map(|(t, was)| if t == was { None } else { fmt.value(t) }).collect());
    }
    // The first field takes the keyboard -- asked again until it has it, as the pass the box opens in
    // only measures it -- while the window has the keyboard: each request interrupts the input
    // method, an input method server's round trip on X11, and asked every pass while the window is
    // away they pile up there and the window stops answering when it comes back.
    if !o.armed && ctx.input(|i| i.focused) {
        rs[0].request_focus();
    }
    // a field's number picked as it takes the keyboard -- the first as it is asked to above, the
    // others as Tab brings it -- so typing replaces it
    for k in (0..rs.len()).filter(|&k| rs[k].gained_focus()) {
        let mut st = egui::text_edit::TextEditState::load(ctx, field(k)).unwrap_or_default();
        st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(o.texts[k].chars().count()))));
        st.store(ctx, field(k));
    }
    ctx.data_mut(|d| d.insert_temp(id, o));
    None
}

