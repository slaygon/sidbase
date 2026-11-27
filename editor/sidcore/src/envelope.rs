//! The envelope a voice plays, stepped over the player's own writes to its control, AD and SR
//! registers: how loud a note is, frame by frame, where a register trace says only when its gate
//! moved (the clip editor fades an open note's tail by it).
//!
//! The counters are reSIDfp's (`csrc/residfp/EnvelopeGenerator`), without its one- to three-cycle
//! pipelines: a rate counter that no gate edge or rate change resets, so a rate lowered below where
//! it stands waits for it to come round (the ADSR delay bug); an exponential counter whose period
//! changes where the level crosses the chip's six break points; a decay that holds only where the
//! level equals the sustain level; and a fall that freezes at 0 until the next attack. Checked
//! against the chip itself. Which attacks the delay bug holds back turns on the counter's phase
//! to the cycle, and that depends on where play started, so an onset here can be a lap of the
//! counter (up to 1.7 frames) off what a given playback does.

/// Cycles per rate period for each rate nibble (reSID's rate_counter_period; reSIDfp encodes the
/// same periods as LFSR match values in EnvelopeGenerator.cpp's adsrtable).
pub const RATE_PERIOD: [u32; 16] = [9, 32, 63, 95, 149, 220, 267, 313, 392, 977, 1954, 3126, 3907, 11720, 19532, 31251];

/// The rate counter is a 15-bit LFSR: one that has passed its match value comes round in this many.
pub const LFSR_PERIOD: u32 = 32767;

/// The levels that load the exponential counter's period, falling, and the period each loads
/// (reSIDfp's set_exponential_counter; the ploguechipsounds die analysis and reSID's ENV3
/// sampling agree on them). Level 0 loads 1 again. `Envelope::step` keeps them as a match,
/// which an unoptimised build runs several times faster in its hottest loop; each copy is
/// tested against the chip on its own.
const EXP_PERIODS: [(u8, u32); 6] = [(0xff, 1), (0x5d, 2), (0x36, 4), (0x1a, 8), (0x0e, 16), (0x06, 30)];

/// Rate periods a step down from `level` takes on a fall from above it: the period the lowest
/// break at or above it loaded, so the step from 6 already waits 30.
pub fn fall_divider(level: u8) -> u32 {
    EXP_PERIODS.iter().rev().find(|&&(at, _)| at >= level).map_or(1, |&(_, p)| p)
}

/// Rate periods a fall from `hi` to `lo` takes: 756 for the whole of it, against the attack's 255.
pub fn fall_periods(hi: u8, lo: u8) -> u32 {
    (lo as u32 + 1..=hi as u32).map(|v| fall_divider(v as u8)).sum()
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Attack,
    Decay,
    Release,
}

#[derive(Clone, Copy)]
pub struct Envelope {
    gate: bool,
    attack: u8,
    decay: u8,
    sustain: u8,
    release: u8,
    state: State,
    level: u8,
    /// Cycles since the rate counter last matched.
    rate: u32,
    exp: u32,
    exp_period: u32,
    /// Off once a fall reaches 0, until the next attack.
    counting: bool,
}

impl Default for Envelope {
    /// A chip that has been let fall silent: released, at 0, frozen there.
    fn default() -> Self {
        Envelope { gate: false, attack: 0, decay: 0, sustain: 0, release: 0, state: State::Release, level: 0,
                   rate: 0, exp: 0, exp_period: 1, counting: false }
    }
}

impl Envelope {
    pub fn level(&self) -> u8 {
        self.level
    }

    /// Cycles until the rate counter next matches the period it is comparing against: the wait
    /// before the next step, and up to a whole lap of the counter where the period was lowered
    /// below where it stands (the ADSR delay bug).
    pub fn next_match(&self) -> u32 {
        let p = self.period();
        if self.rate < p { p - self.rate } else { LFSR_PERIOD - self.rate + p }
    }

    /// Leave the rate counter at `cycles` past its last match, as whatever played before on the
    /// voice may have.
    pub fn set_counter(&mut self, cycles: u32) {
        self.rate = cycles % LFSR_PERIOD;
    }

    fn period(&self) -> u32 {
        RATE_PERIOD[match self.state {
            State::Attack => self.attack,
            State::Decay => self.decay,
            State::Release => self.release,
        } as usize]
    }

    /// A write to the voice's control (4), AD (5) or SR (6) register, by its offset in the voice's
    /// seven; the others are not the envelope's.
    pub fn write(&mut self, reg: u8, val: u8) {
        match reg % 7 {
            4 => {
                let gate = val & 1 != 0;
                if gate != self.gate {
                    self.gate = gate;
                    self.state = if gate { State::Attack } else { State::Release };
                    self.counting |= gate;
                }
            }
            5 => (self.attack, self.decay) = (val >> 4, val & 15),
            // both nibbles of the level are compared with the sustain nibble
            6 => (self.sustain, self.release) = (val & 0xf0 | val >> 4, val & 15),
            _ => {}
        }
    }

    pub fn clock(&mut self, mut cycles: u32) {
        loop {
            let p = RATE_PERIOD[match self.state {
                State::Attack => self.attack,
                State::Decay => self.decay,
                State::Release => self.release,
            } as usize];
            let to = if self.rate < p { p - self.rate } else { LFSR_PERIOD - self.rate + p };
            if cycles < to {
                self.rate = (self.rate + cycles) % LFSR_PERIOD;
                return;
            }
            cycles -= to;
            self.rate = 0;
            // Holding -- a decay on its sustain level, or a fall frozen at 0 -- only the counters
            // move, so the matches left are counted rather than stepped: at rate 0 that is 2184
            // a frame per voice, and stepping each would make the slides run several times slower.
            if self.state != State::Attack && (!self.counting || self.state == State::Decay && self.level == self.sustain) {
                if self.counting {
                    self.exp = (self.exp + 1 + cycles / p) % self.exp_period;
                }
                self.rate = cycles % p;
                return;
            }
            self.step();
        }
    }

    fn step(&mut self) {
        if self.state == State::Attack {
            self.exp = 0;
            self.level = self.level.wrapping_add(1);
            if self.level == 0xff {
                self.state = State::Decay;
            }
        } else if self.counting {
            self.exp += 1;
            if self.exp != self.exp_period {
                return;
            }
            self.exp = 0;
            if self.state == State::Decay && self.level == self.sustain {
                return;
            }
            // a gate raised at 0 and dropped before the attack's first step leaves the counter
            // counting, and its fall from 0 is to $ff (reSIDfp, "sampling ENV3")
            self.level = self.level.wrapping_sub(1);
            self.counting = self.level != 0;
        } else {
            return;
        }
        if let Some(p) = match self.level {
            0xff | 0x00 => Some(1),
            0x5d => Some(2),
            0x36 => Some(4),
            0x1a => Some(8),
            0x0e => Some(16),
            0x06 => Some(30),
            _ => None,
        } {
            self.exp_period = p;
        }
    }
}

/// Each voice's level at the end of every frame, from each frame's writes to the voices' registers
/// as `(cycles into the frame, register, value)`, starting from a chip let fall silent.
pub fn levels(frames: &[Vec<(u32, u8, u8)>]) -> Vec<[u8; 3]> {
    let mut v = [Envelope::default(); 3];
    frames.iter().map(|writes| {
        let mut at = 0u32;
        for &(c, r, val) in writes {
            for e in v.iter_mut() {
                e.clock(c.saturating_sub(at));
            }
            at = at.max(c);
            if let Some(e) = v.get_mut(r as usize / 7) {
                e.write(r, val);
            }
        }
        for e in v.iter_mut() {
            e.clock((crate::PAL_FRAME as u32).saturating_sub(at));
        }
        v.map(|e| e.level)
    }).collect()
}

/// One voice's envelope over a run of writes, played once per starting position of the rate
/// counter: nothing resets that counter, so where it stood when the run began is whatever played
/// on the voice before, and the attack or release after a gate edge may wait up to a lap of it.
pub struct Spread {
    /// Per sample asked for, the lowest and highest level any start gave.
    pub lo: Vec<u8>,
    pub hi: Vec<u8>,
    /// Per gate edge in the writes: (its cycle, gate up, the shortest and longest cycles to the
    /// rate counter's next match after it, and the period it was matching against).
    pub edges: Vec<(u32, bool, u32, u32, u32)>,
}

/// `writes` as (cycle, register, value) in time order, all voices; the counter is set at `seed`
/// to one of `starts` positions spread over its lap, after the writes before it have run.
pub fn spread(writes: &[(u32, u8, u8)], voice: usize, seed: u32, at: &[u32], starts: u32) -> Spread {
    let mut out = Spread { lo: vec![u8::MAX; at.len()], hi: vec![0; at.len()], edges: Vec::new() };
    for k in 0..starts {
        let (mut e, mut t, mut gate, mut seeded) = (Envelope::default(), 0u32, false, false);
        let (mut w, mut s, mut edge) = (0, 0, 0);
        loop {
            let next_w = writes.get(w).map(|x| x.0);
            let next_s = at.get(s).copied();
            let now = match (next_w, next_s) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => break,
            };
            if !seeded && seed <= now {
                e.clock(seed.saturating_sub(t));
                t = t.max(seed);
                e.set_counter(k * LFSR_PERIOD / starts);
                seeded = true;
            }
            e.clock(now.saturating_sub(t));
            t = t.max(now);
            if next_s == Some(now) && next_w != Some(now) {
                out.lo[s] = out.lo[s].min(e.level);
                out.hi[s] = out.hi[s].max(e.level);
                s += 1;
                continue;
            }
            let (c, r, val) = writes[w];
            w += 1;
            if r as usize / 7 != voice {
                continue;
            }
            e.write(r, val);
            if r % 7 == 4 && (val & 1 != 0) != gate {
                gate = val & 1 != 0;
                let (wait, p) = (e.next_match(), e.period());
                match out.edges.get_mut(edge) {
                    Some(x) => (x.2, x.3) = (x.2.min(wait), x.3.max(wait)),
                    None => out.edges.push((c, gate, wait, wait, p)),
                }
                edge += 1;
            }
        }
    }
    out
}

