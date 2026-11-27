//! The metronome: a click on every beat while the transport plays, the bar's first beat an octave
//! above the rest. It is mixed into the output after the chip, so it takes no voice and reaches
//! no scope and no export. Where the beats fall is the song's (`Params::time_sig`,
//! `Params::beat_ticks`, set wherever an image is staged); what the click sounds like is the
//! editor's (its note and volume, which the editor keeps in editor.txt).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

/// A-5, 880 Hz: a metronome's usual pitch, and the bar's first beat an octave above it.
pub const NOTE_DEFAULT: u8 = 70;
/// The volume, in percent of `FULL`.
pub const LEVEL_DEFAULT: u8 = 50;
/// The notes a click can play: C-0 to A#7, the editor's own numbering (0x60 is its gate off).
pub const NOTES: std::ops::RangeInclusive<u8> = 1..=0x5f;
// The click's peak at 100%, against the chip's output at full scale.
const FULL: f32 = 0.6;
/// The step a count-in's click stands for in the log (`clicks_since`): none, since the song stands
/// still while the count-in runs.
pub const COUNT_STEP: u32 = u32::MAX >> 1;

static ON: AtomicBool = AtomicBool::new(false);
static NOTE: AtomicU8 = AtomicU8::new(NOTE_DEFAULT);
static LEVEL: AtomicU8 = AtomicU8::new(LEVEL_DEFAULT);
static BEAT: AtomicU8 = AtomicU8::new(4);
static BAR: AtomicU8 = AtomicU8::new(4);
static REC_CLICK: AtomicBool = AtomicBool::new(true);
static DELAY_US: AtomicU32 = AtomicU32::new(0);

/// How late a click starts after its beat, in microseconds.
pub(crate) fn set_delay_us(us: u32) {
    DELAY_US.store(us, Ordering::Relaxed);
}

pub fn delay_us() -> u32 {
    DELAY_US.load(Ordering::Relaxed)
}

pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The click's note (C-4 = 49) and its volume, 0 to 100.
pub fn set_sound(note: u8, level: u8) {
    NOTE.store(note.clamp(*NOTES.start(), *NOTES.end()), Ordering::Relaxed);
    LEVEL.store(level.min(100), Ordering::Relaxed);
}

pub fn sound() -> (u8, u8) {
    (NOTE.load(Ordering::Relaxed), LEVEL.load(Ordering::Relaxed))
}

/// The song's meter: the ticks a beat lasts and the beats a bar holds.
pub(crate) fn set_meter(beat_ticks: u8, beats_a_bar: u8) {
    BEAT.store(beat_ticks, Ordering::Relaxed);
    BAR.store(beats_a_bar, Ordering::Relaxed);
}

/// The song's Click while recording (`Params::rec_click`): whether the metronome clicks on through a take.
pub(crate) fn set_rec_click(on: bool) {
    REC_CLICK.store(on, Ordering::Relaxed);
}

pub(crate) fn rec_click() -> bool {
    REC_CLICK.load(Ordering::Relaxed)
}

/// Whether `step` is a beat, counted from the song's tick 0, and if it is, whether it is a bar's
/// first.
pub fn beat_at(step: u32, beat_ticks: u8, beats_a_bar: u8) -> Option<bool> {
    let beat = beat_ticks.max(1) as u32;
    (step % beat == 0).then(|| (step / beat) % beats_a_bar.max(1) as u32 == 0)
}

/// A note's pitch on an equal-tempered A-4 of 440 Hz, which the song's frequency tables are.
pub fn note_hz(note: u8) -> f32 {
    440.0 * 2f32.powf((note as f32 - 58.0) / 12.0)
}

/// One click: a sine at the note's pitch, up in a millisecond and gone in 80, so it marks the beat
/// without covering what plays under it.
pub struct Click {
    w: f32,
    ph: f32,
    amp: f32,
    env: f32,
    fall: f32,
    rise: u32,
    n: u32,
    len: u32,
}

impl Click {
    pub fn new(rate: u32, hz: f32, amp: f32) -> Click {
        let r = rate.max(1) as f32;
        Click { w: std::f32::consts::TAU * hz / r, ph: 0.0, amp, env: 1.0, fall: (-1.0 / (0.012 * r)).exp(),
                rise: (0.001 * r) as u32 + 1, n: 0, len: (0.08 * r) as u32 }
    }

    pub fn done(&self) -> bool {
        self.n >= self.len
    }

    pub fn next(&mut self) -> f32 {
        if self.done() {
            return 0.0;
        }
        let s = self.amp * self.env * (self.n as f32 / self.rise as f32).min(1.0) * self.ph.sin();
        self.env *= self.fall;
        self.ph = (self.ph + self.w) % std::f32::consts::TAU;
        self.n += 1;
        s
    }
}

/// The transport's clicks, a frame at a time: a frame says which steps it began and where its
/// samples start, and the output takes each click from the sample it is due on. Owned by the
/// audio callback, as the chip is.
pub(crate) struct Metro {
    rate: u32,
    // (output sample, step, the bar's first beat, pitch, peak), in the order they are due
    due: [(u64, u32, bool, f32, f32); 8],
    ndue: usize,
    click: Option<Click>,
}

impl Metro {
    pub(crate) fn new(rate: u32) -> Metro {
        Metro { rate, due: [(0, 0, false, 0.0, 0.0); 8], ndue: 0, click: None }
    }

    /// A frame of `calls` calls whose samples start at output sample `at` and last `len`, which began
    /// the steps `begun` (`Preview::begun`). The steps before `forced_to` are heard whatever the
    /// switch says -- a count-in playing the song's bars before the take -- and the rest when
    /// `on`: the metronome on, and no take running with Click while recording off.
    pub(crate) fn frame(&mut self, begun: &[(u8, u32)], at: u64, len: f64, calls: u8, forced_to: u32, on: bool) {
        // not "no step here is forced": most frames begin no step, and those would drop the forced
        // clicks still due
        if !on && forced_to == 0 {
            // switched off with clicks due: the one sounding finishes, and nothing new starts
            self.drop_beats();
            return;
        }
        let (note, level) = sound();
        for b in begun.iter().filter(|b| on || b.1 < forced_to) {
            self.place(std::slice::from_ref(b), at, len, calls, BEAT.load(Ordering::Relaxed), BAR.load(Ordering::Relaxed), note, level);
        }
    }

    /// One click of a count-in, due on output sample `at`, an octave up on a bar's first beat.
    pub(crate) fn count(&mut self, at: u64, first: bool) {
        if self.ndue < self.due.len() {
            let (note, level) = sound();
            let hz = note_hz(note) * if first { 2.0 } else { 1.0 };
            self.due[self.ndue] = (at + self.delay(), COUNT_STEP, first, hz, level as f32 / 100.0 * FULL);
            self.ndue += 1;
        }
    }

    // The song's beats due go and a count-in's stay: the count-in clicks whatever the switch says.
    fn drop_beats(&mut self) {
        let mut n = 0;
        for i in 0..self.ndue {
            if self.due[i].1 == COUNT_STEP {
                self.due[n] = self.due[i];
                n += 1;
            }
        }
        self.ndue = n;
    }

    #[allow(clippy::too_many_arguments)]
    fn place(&mut self, begun: &[(u8, u32)], at: u64, len: f64, calls: u8, beat: u8, bar: u8, note: u8, level: u8) {
        for &(call, step) in begun {
            let Some(first) = beat_at(step, beat, bar) else { continue };
            if self.ndue == self.due.len() {
                break;
            }
            // a multispeed frame's calls stand 1/calls of it apart, as the export's CIA timer sets them
            let off = (call as f64 * len / calls.max(1) as f64) as u64;
            let hz = note_hz(note) * if first { 2.0 } else { 1.0 };
            self.due[self.ndue] = (at + off + self.delay(), step, first, hz, level as f32 / 100.0 * FULL);
            self.ndue += 1;
        }
    }

    fn delay(&self) -> u64 {
        delay_us() as u64 * self.rate as u64 / 1_000_000
    }

    /// The samples the clicks were placed in are gone: a seek, a stop or a new image dropped them.
    pub(crate) fn abandon(&mut self) {
        self.ndue = 0;
    }

    /// Output sample `s`'s share of the clicks.
    pub(crate) fn next(&mut self, s: u64) -> f32 {
        if self.ndue > 0 && self.due[0].0 <= s {
            let (_, step, first, hz, amp) = self.due[0];
            self.due.copy_within(1..self.ndue, 0);
            self.ndue -= 1;
            self.click = Some(Click::new(self.rate, hz, amp));
            log(step, first);
        }
        self.click.as_mut().map_or(0.0, Click::next)
    }
}

// Every click as it starts, `step << 1 | first`, for a check to read; the audio thread is its one
// writer.
static LOG: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
static LOG_N: AtomicU32 = AtomicU32::new(0);

fn log(step: u32, first: bool) {
    let n = LOG_N.load(Ordering::Relaxed);
    LOG[n as usize % LOG.len()].store(step << 1 | first as u32, Ordering::Relaxed);
    LOG_N.store(n.wrapping_add(1), Ordering::Release);
}

/// How many clicks have started.
pub fn clicks() -> u32 {
    LOG_N.load(Ordering::Acquire)
}

/// The clicks started since the count was `from` (the last 256 at most), each as (step, the bar's
/// first beat).
pub fn clicks_since(from: u32) -> Vec<(u32, bool)> {
    let n = clicks();
    let e = (from.max(n.saturating_sub(LOG.len() as u32))..n).map(|k| LOG[k as usize % LOG.len()].load(Ordering::Relaxed));
    e.map(|e| (e >> 1, e & 1 != 0)).collect()
}

