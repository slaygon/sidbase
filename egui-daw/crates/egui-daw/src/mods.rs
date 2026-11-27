//! The modifier keys a widget's mouse gestures take, each one the caller's to change: a copy-drag on
//! Ctrl where a composer's hands expect it rather than on Alt, say. The defaults are the gestures as
//! the widgets ship.

/// The modifier keys one gesture takes: any of Shift, Ctrl and Alt. Ctrl is egui's `command`, which
/// is Cmd on a Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    pub const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };
    pub const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };
    pub const ALT: Mods = Mods { shift: false, ctrl: false, alt: true };
    pub const CTRL_SHIFT: Mods = Mods { shift: true, ctrl: true, alt: false };
    pub const ALT_SHIFT: Mods = Mods { shift: true, ctrl: false, alt: true };
    pub const CTRL_ALT: Mods = Mods { shift: false, ctrl: true, alt: true };
    /// Every choice a gesture offers, in the order a list of them reads.
    pub const CHOICES: [Mods; 6] = [Mods::SHIFT, Mods::CTRL, Mods::ALT, Mods::CTRL_SHIFT, Mods::ALT_SHIFT, Mods::CTRL_ALT];

    /// Every key it takes is held -- whatever else is.
    pub fn held(self, m: egui::Modifiers) -> bool {
        (!self.shift || m.shift) && (!self.ctrl || m.command) && (!self.alt || m.alt)
    }

    /// How many keys it takes: where two gestures' keys are both held, the one taking more is meant.
    pub fn count(self) -> u8 {
        self.shift as u8 + self.ctrl as u8 + self.alt as u8
    }

    /// As a key reads on screen, and as a file keeps it: "Ctrl+Shift", "Alt+Shift".
    pub fn text(self) -> String {
        [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")].into_iter().filter(|m| m.0).map(|m| m.1).collect::<Vec<_>>().join("+")
    }

    /// Read back from `text`: None for anything else, and for no key at all.
    pub fn parse(s: &str) -> Option<Mods> {
        let mut m = Mods::default();
        for part in s.split('+') {
            match part.trim() {
                "Ctrl" => m.ctrl = true,
                "Shift" => m.shift = true,
                "Alt" => m.alt = true,
                _ => return None,
            }
        }
        (m.count() > 0).then_some(m)
    }
}

/// The piano roll's gestures that take a modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RollMods {
    /// Held as a drag of notes or of the lane's marks ends: copies of them land there instead.
    pub copy: Mods,
    /// A click on a step of the grid: a gate off, or the one standing there taken off.
    pub gate: Mods,
    /// A click on a step of the grid: a gate on, or the one standing there taken off.
    pub gate_on: Mods,
    /// A click on a note, a mark or a point takes it into the selection or out of it, and a band adds.
    pub pick: Mods,
    /// A double-click on the grid, held and dragged: a note on every step it crosses.
    pub scribble: Mods,
    /// A point dragged off the whole rows.
    pub free: Mods,
}

impl Default for RollMods {
    fn default() -> Self {
        RollMods { copy: Mods::ALT, gate: Mods::CTRL, gate_on: Mods::CTRL_SHIFT, pick: Mods::SHIFT, scribble: Mods::SHIFT, free: Mods::SHIFT }
    }
}

impl RollMods {
    /// The click's gate off, or its gate on, of what `m` holds: the one taking more keys where both
    /// are held. (off, on)
    pub fn gate(&self, m: egui::Modifiers) -> (bool, bool) {
        let (off, on) = (self.gate.held(m), self.gate_on.held(m));
        let on = on && (!off || self.gate_on.count() >= self.gate.count());
        (off && !on, on)
    }
}

/// The timeline's gestures that take a modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneMods {
    /// A clip dragged: a linked copy lands there, the clip staying.
    pub link: Mods,
    /// A clip dragged: a copy with material of its own lands there.
    pub copy: Mods,
    /// A press on a clip splits it there.
    pub split: Mods,
    /// A click takes a clip into the selection or out of it, and a drag draws a band.
    pub pick: Mods,
    /// A drag on the ruler: the view zooms to the span.
    pub zoom: Mods,
    /// A press or a drag on the ruler sets the record range.
    pub range: Mods,
}

impl Default for LaneMods {
    fn default() -> Self {
        LaneMods { link: Mods::ALT, copy: Mods::ALT_SHIFT, split: Mods::CTRL, pick: Mods::SHIFT, zoom: Mods::CTRL, range: Mods::SHIFT }
    }
}

impl LaneMods {
    /// The drag's copy, or its linked copy, of what `m` holds: the one taking more keys where both
    /// are held. (link, copy)
    pub fn drag_copy(&self, m: egui::Modifiers) -> (bool, bool) {
        let (l, c) = (self.link.held(m), self.copy.held(m));
        let copy = c && (!l || self.copy.count() >= self.link.count());
        (l && !copy, copy)
    }

    /// The pick's keys are held and no drag copy's are.
    pub fn picking(&self, m: egui::Modifiers) -> bool {
        let (l, c) = self.drag_copy(m);
        self.pick.held(m) && !l && !c
    }
}
