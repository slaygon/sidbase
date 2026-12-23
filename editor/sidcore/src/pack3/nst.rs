//! The Note start command (`cmds::NST`): whether a voice's notes start the pulse and the cutoff programs
//! over, hard restart and re-attack. What a command sets stays with the voice until one sets it again.
//!
//! The player keeps it in a byte a voice, `v_nst`, which a prefix on the command's event changes ahead of
//! the note's own fetch -- a command row runs after the note has started -- so it takes no row and is none
//! of the two commands an event holds. Where each switch has its bit in that byte is the packer's to say
//! (`Nst::bit`), and a song pays for the switches it sets alone.

use crate::cmds;

/// A voice's state: the pulse program runs on, the cutoff program does; the hard restart and the gate-off
/// on, and off, whatever the instrument has. Those four stand where player3.s's `nst_cls` reads them, off
/// over the record's own two bits in `ins_cls` and on two below.
pub const PULSE: u8 = 0x01;
pub const CUTOFF: u8 = 0x02;
pub const HR_ON: u8 = 0x10;
pub const GOFF_ON: u8 = 0x20;
pub const HR_OFF: u8 = 0x40;
pub const GOFF_OFF: u8 = 0x80;

/// What a command does to the state: the bits it leaves as they are, and the ones it sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Op {
    pub keep: u8,
    pub set: u8,
}

impl Default for Op {
    fn default() -> Op {
        Op::NONE
    }
}

impl Op {
    pub const NONE: Op = Op { keep: 0xff, set: 0 };

    /// A command by its operands.
    pub fn of(p1: u8, p2: u8) -> Op {
        // a switch, and the state where it is off and on: a program that starts over is every instrument's own
        const SWITCHES: [(u8, u8, u8); 4] = [(cmds::NST_PULSE, PULSE, 0), (cmds::NST_CUTOFF, CUTOFF, 0),
                                             (cmds::NST_HR, HR_OFF, HR_ON), (cmds::NST_REATTACK, GOFF_OFF, GOFF_ON)];
        SWITCHES.iter().fold(Op::NONE, |o, &(switch, off, on)| {
            let set = match cmds::nst_switch((p1, p2), switch) {
                None => return o,
                Some(cmds::Switch::On) => on,
                Some(cmds::Switch::Off) => off,
                Some(cmds::Switch::Own) => 0,
            };
            Op { keep: o.keep & !(off | on), set: o.set | set }
        })
    }

    /// This one, then `next`.
    pub fn then(self, next: Op) -> Op {
        Op { keep: self.keep & next.keep, set: self.set & next.keep | next.set }
    }

    /// What it makes of `state`.
    pub fn on(self, state: u8) -> u8 {
        state & self.keep | self.set
    }
}

// A prefix's first byte; how many rows the prefix names by itself from there; and the one whose row is the
// byte after it.
const FIRST: u8 = 0xb8;
const SHORT: usize = 6;
const LONG: u8 = FIRST + SHORT as u8;

/// The song's commands as its player takes them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Nst {
    /// the bits of the state the song sets: none where no command changes how a note starts
    pub used: u8,
    /// a prefix's own low bits are the voice's state, every command setting all the song uses
    pub direct: bool,
    /// ...and else one of these, the song's different commands
    pub rows: Vec<Op>,
}

impl Nst {
    /// The form for a song of these commands, its voices starting in the states `from`; `idle` the bits
    /// that say no more than every instrument says itself.
    pub fn new(ops: impl Iterator<Item = Op>, from: [u8; 3], idle: u8) -> Nst {
        let ops: Vec<Op> = ops.collect();
        let used = ops.iter().map(|o| o.set).chain(from).fold(0, |u, s| u | s) & !idle;
        let mut n = Nst { used, direct: false, rows: Vec::new() };
        n.rows = ops.iter().map(|&o| n.cut(o)).filter(|&o| o != Op::NONE).collect();
        n.rows.sort_unstable();
        n.rows.dedup();
        n.direct = !n.forces() && n.rows.iter().all(|o| o.keep & used == 0 && (n.low(o.set) as usize) < SHORT);
        n
    }

    // As much of a command as the song has a use for.
    fn cut(&self, o: Op) -> Op {
        Op { keep: o.keep | !self.used, set: o.set & self.used }
    }

    /// Whether a command does anything, and so needs a prefix.
    pub fn changes(&self, o: Op) -> bool {
        self.cut(o) != Op::NONE
    }

    /// A hard restart or a gate-off is switched ON somewhere, so the player asks what each instrument has
    /// itself (`ins_cls`); for one switched off, the order of the records says enough.
    pub fn forces(&self) -> bool {
        self.used & (HR_ON | GOFF_ON) != 0
    }

    /// More rows than a prefix names by itself.
    pub fn long(&self) -> bool {
        !self.direct && self.rows.len() > SHORT
    }

    // The bits of `state`, the used ones side by side from bit 0.
    fn low(&self, state: u8) -> u8 {
        (0..8).filter(|k| self.used >> k & 1 != 0).enumerate().fold(0, |m, (n, k)| m | (state >> k & 1) << n)
    }

    /// Where the player's byte has the bits of `state`.
    pub fn bit(&self, state: u8) -> u8 {
        if self.direct { self.low(state) } else { state }
    }

    /// The player's byte for a voice in `state`, less the top bits a direct prefix leaves there, which nothing reads...
    pub fn raw(&self, state: u8) -> u8 {
        self.bit(state & self.used)
    }

    /// ...and the state it stands for.
    pub fn state(&self, raw: u8) -> u8 {
        (0..8).map(|k| 1 << k).filter(|b| self.used & b != 0 && raw & self.bit(*b) != 0).fold(0, |s, b| s | b)
    }

    /// A command as the stream has it, nothing where it does nothing.
    pub fn prefix(&self, o: Op) -> Vec<u8> {
        let o = self.cut(o);
        match self.rows.iter().position(|r| *r == o) {
            None => Vec::new(),
            Some(_) if self.direct => vec![FIRST | self.low(o.set)],
            Some(k) if self.long() => vec![LONG, k as u8],
            Some(k) => vec![FIRST + k as u8],
        }
    }

    /// The command whose prefix is `at`, the stream from its first byte, and how many bytes it is there. None
    /// where it names no row.
    pub fn read(&self, at: &[u8]) -> Option<(Op, usize)> {
        let b = *at.first()?;
        if self.direct {
            return Some((Op { keep: !self.used, set: self.state(b) }, 1));
        }
        let (k, n) = if b == LONG { (*at.get(1)?, 2) } else { (b - FIRST, 1) };
        Some((*self.rows.get(k as usize)?, n))
    }

    /// What the player is assembled with: the form, and each bit's place in the byte.
    pub fn defs(&self) -> Vec<(&'static str, u8)> {
        if self.used == 0 {
            return Vec::new();
        }
        let mut d = vec![("NST", 1)];
        for (name, on) in [("NST_TAB", !self.direct), ("NST_LONG", self.long()), ("NST_ON", self.forces())] {
            if on {
                d.push((name, 1));
            }
        }
        let window = if self.forces() { 0 } else { HR_OFF | GOFF_OFF }; // `nst_cls` has its own place for them
        for (name, bits) in [("NST_P", PULSE), ("NST_C", CUTOFF), ("NST_H", window & HR_OFF), ("NST_R", window & GOFF_OFF), ("NST_NW", window)] {
            if self.used & bits != 0 {
                d.push((name, self.bit(self.used & bits)));
            }
        }
        d
    }
}

