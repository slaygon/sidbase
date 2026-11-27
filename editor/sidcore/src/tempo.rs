//! A tempo in BPM, for the New song window: a BPM, the note a tick is and the time signature in,
//! and the song's Tempo (frames/tick), Swing and Calls a frame out -- and back, the BPM a song's
//! own settings play at. BPM counts quarter notes, as a DAW's does, so in 6/8 the metronome's beat
//! is half of one.
//!
//! A tempo reaches the BPM asked for within `BPM_REACH`. Most cannot with every tick the same
//! length -- at 16ths only 125.3 and 150.4 between 100 and 200 do at one call a frame, and 128
//! needs 7 calls -- so where an even tick misses, the ticks may differ by one call, in a Swing
//! pattern that repeats inside every beat: each beat then lasts the same, and a song of whole
//! beats keeps its phase over the loop, where the player's swing index runs free. Only where that
//! still misses does the song take Whole player calls, the fewest that reach it (`plan`).

use crate::song::Params;

/// How near a tempo must come to the BPM asked for to reach it: near enough to round to it.
pub const BPM_REACH: f64 = 0.5;
/// The most calls a frame Whole player multispeed takes (Settings' Calls a frame).
pub const MAX_CALLS: u8 = 16;

/// The player's calls a second at one call a frame: a PAL raster frame's rate.
pub fn frame_hz() -> f64 {
    crate::CLOCK_PAL / crate::PAL_FRAME as f64
}

/// A song's tempo as Settings sets it: `speed` is Tempo (frames/tick), the shortest tick, in calls;
/// `swing` the Swing word as `Params::swing` packs it; `calls` the calls a frame its ticks count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    pub speed: u8,
    pub swing: u16,
    pub calls: u8,
}

impl Tempo {
    /// The tempo a song starts at, before any TMP or SWG command moves it.
    pub fn of(p: &Params) -> Tempo {
        Tempo { speed: p.speed, swing: p.swing, calls: p.tempo_calls() }
    }

    /// Its ticks in calls, one a step of the swing: `speed` alone where the tempo is flat. Read as
    /// Settings' Swing row reads the word.
    pub fn ticks(&self) -> Vec<u32> {
        let len = ((self.swing >> 12) as usize).clamp(1, 4);
        (0..len).map(|i| self.speed as u32 + ((self.swing >> (3 * i)) & 7) as u32).collect()
    }

    /// Quarter notes a minute, with `quarter` ticks a quarter note.
    pub fn bpm(&self, quarter: f64) -> f64 {
        let t = self.ticks();
        let calls_a_tick = t.iter().sum::<u32>() as f64 / t.len() as f64;
        60.0 * frame_hz() * self.calls as f64 / (calls_a_tick * quarter)
    }
}

/// The tempo that plays `bpm` at `quarter` ticks a quarter note and `beat` ticks a beat: at the
/// fewest calls a frame, up to `max_calls`, that reach it -- even ticks where they do, else the
/// nearest pattern that repeats inside a beat. Where none does (fast tempos at fine resolutions,
/// whose ticks are a few calls long), the fewest calls that come within `BPM_REACH` of the nearest
/// of all: 250.0 at 1/8 is 0.62 from one call's 250.62, and seven calls would buy 0.01 of it.
pub fn plan(bpm: f64, quarter: u32, beat: u32, max_calls: u8) -> Tempo {
    // the nearest each count of calls comes: (miss, tempo)
    let mut nearest: Vec<(f64, Tempo)> = Vec::new();
    for calls in 1..=max_calls.max(1) {
        let want = 60.0 * frame_hz() * calls as f64 / (bpm * quarter as f64);
        // (the pattern's length, the miss, the tempo) of what this count of calls reaches best
        let mut reached: Option<(u32, f64, Tempo)> = None;
        let mut near: Option<(f64, Tempo)> = None;
        for (k, len) in patterns(beat) {
            let fl = (want - k as f64 / len as f64).floor();
            for s in [fl, fl + 1.0] {
                // the shortest tick the packer takes, and the longest Settings does
                let s = s.clamp(2.0, (255 - (k > 0) as u32) as f64) as u8;
                let t = Tempo { speed: s, swing: swing_word(k, len), calls };
                let miss = (t.bpm(quarter as f64) - bpm).abs();
                if near.is_none_or(|n| miss < n.0) {
                    near = Some((miss, t));
                }
                if miss <= BPM_REACH && reached.is_none_or(|r| (len, miss) < (r.0, r.1)) {
                    reached = Some((len, miss, t));
                }
            }
        }
        if let Some((_, _, t)) = reached {
            return t;
        }
        nearest.extend(near);
    }
    let least = nearest.iter().map(|n| n.0).fold(f64::INFINITY, f64::min);
    nearest.iter().find(|n| n.0 <= least + BPM_REACH).map_or(Tempo { speed: 6, swing: 0, calls: 1 }, |n| n.1)
}

/// Every BPM in `range` the song plays at one call a frame, lowest first: where the New song
/// window's BPM stops with multispeed off. Each is the one `plan` takes it to, so a stop
/// makes the tempo it shows; an uneven tempo with an even one within `BPM_REACH` of it is no stop,
/// since `plan` takes the even ticks there -- 31.00 at 1/16 is 31.33.
pub fn steps(quarter: u32, beat: u32, range: std::ops::RangeInclusive<f64>) -> Vec<f64> {
    let mut out = Vec::new();
    for (k, len) in patterns(beat) {
        for s in 2..=255 - (k > 0) as u32 {
            let t = Tempo { speed: s as u8, swing: swing_word(k, len), calls: 1 };
            let bpm = t.bpm(quarter as f64);
            if range.contains(&bpm) && plan(bpm, quarter, beat, 1) == t {
                out.push(bpm);
            }
        }
    }
    out.sort_by(f64::total_cmp);
    out
}

/// The swing patterns that fit a beat of `beat` ticks, as (k, len): k of the pattern's `len` ticks
/// one call longer, in lowest terms, `len` dividing the beat. (0, 1) is even ticks.
fn patterns(beat: u32) -> impl Iterator<Item = (u32, u32)> {
    (1..=4u32)
        .filter(move |&len| beat % len == 0)
        .flat_map(|len| (0..len).filter(move |&k| (k == 0) == (len == 1) && (k == 0 || gcd(k, len) == 1)).map(move |k| (k, len)))
}

/// The Swing word whose `len` ticks hold `k` one call longer, spread so each tick starts within
/// half a call of where an even tick would: the start of tick i is i x k / len calls late, rounded.
/// Flat is 0, as Settings stores it.
fn swing_word(k: u32, len: u32) -> u16 {
    if k == 0 {
        return 0;
    }
    let at = |i: u32| (2 * i * k + len) / (2 * len);
    (0..len).fold((len as u16) << 12, |w, i| w | (((at(i + 1) - at(i)) as u16) << (3 * i)))
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

