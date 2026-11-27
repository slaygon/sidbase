//! The SID filter's response as the editor draws it, measured off reSIDfp's own filter, per chip
//! model: the cutoff frequency each of the 2048 cutoff values gives, and at each resonance the low,
//! band and high pass outputs' complex response to a tone around the cutoff. A pass band's
//! response is the sum of its outputs, as the chip sums them, so a drawing of any setting is a
//! lookup cheap enough to make every frame, following the cutoff while a song plays.
//!
//! The tones are at one level, a voice's at about a third of full. The 8580's filter is close to
//! linear, so its curve is the chip's at any level; the 6581's moves with the level through it, most
//! at its lowest cutoffs, where a voice at full volume opens it by an octave and more, so its curve
//! is approximate. Tones and not a step: a step answers for a tone only where the filter is linear,
//! and on the 6581 a step gives curves up to 8 dB from anything the chip does to a tone at any
//! level.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use crate::sidfp::Sid;

/// The clock the filter's integrators step at, once a cycle.
const CLOCK: f64 = super::CLOCK_PAL as f64;

/// The grid the outputs are measured on: multiples of the cutoff a sixth of an octave apart, from a
/// sixteenth of it to sixteen times.
const NX: usize = 49;
fn x_at(k: usize) -> f64 {
    2f64.powf(k as f64 / 6.0 - 4.0)
}

/// The floor a drawing of the response stands on, in dB below the pass band.
pub const FLOOR_DB: f32 = -30.0;

/// The cutoffs the outputs are measured at, an octave apart: the shape about the cutoff changes along
/// the range -- the 8580's notch shallows as its cutoff climbs, the 6581's slopes change most near its
/// floor -- so a cutoff between two takes the shape between theirs.
const REFS_HZ: [f32; 7] = [250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

/// The tones' amplitude on EXT IN, where a voice at full volume swings about 32000.
const TONE: f64 = 12000.0;

/// One chip model's filter at one resonance, as reSIDfp plays it.
pub struct Shape {
    /// The cutoff frequency, in Hz, of each of the 2048 cutoff values, as the filter rings at it.
    f0: Vec<f32>,
    /// The cutoffs the outputs were measured at, rising, and at each the low, band and high pass
    /// outputs' complex response over the grid, relative to the low pass's own gain far below the
    /// cutoff, and where the band pass is centred, as a multiple of the cutoff.
    refs: Vec<(f32, [[(f32, f32); NX]; 3], f32)>,
}

static CUTOFFS: [OnceLock<Vec<f32>>; 2] = [const { OnceLock::new() }; 2];
static SHAPES: [[OnceLock<Shape>; 16]; 2] = [const { [const { OnceLock::new() }; 16] }; 2];
static MEASURING: [[AtomicBool; 16]; 2] = [const { [const { AtomicBool::new(false) }; 16] }; 2];

/// The filter of `model` (1 = 6581, 2 = 8580) at resonance `res`, once it is measured. The first ask
/// for a resonance starts its measuring on a thread of its own, so a caller drawing every frame never
/// waits on it.
pub fn shape(model: u8, res: u8) -> Option<&'static Shape> {
    let (m, r) = ((model == 1) as usize, (res & 15) as usize);
    if let Some(s) = SHAPES[m][r].get() {
        return Some(s);
    }
    if !MEASURING[m][r].swap(true, Ordering::Relaxed) {
        std::thread::spawn(move || {
            let f0 = CUTOFFS[m].get_or_init(|| cutoff_table(&mut Probe::new(model), model));
            let _ = SHAPES[m][r].set(measure(model, r as u8, f0));
        });
    }
    None
}

impl Shape {
    /// The cutoff frequency, in Hz, of cutoff value `fc`: where the band pass is centred, midway by
    /// octaves between its points 3 dB down. On the 8580 that is where the filter rings; on the
    /// 6581, rung by a step and drawn from tones, the two part by up to two thirds of an octave at
    /// its lowest cutoffs, and the line that marks the cutoff has to stand on the curve drawn.
    pub fn cutoff_hz(&self, fc: u16) -> f32 {
        let f0 = self.f0[(fc & 0x7ff) as usize];
        f0 * self.between(f0, |r| self.refs[r].2.log2()).exp2()
    }

    /// `at`, a quantity of each measured cutoff, at a cutoff of `f0` Hz: between the two measured
    /// cutoffs either side, by octaves, and past the outer ones, theirs.
    fn between(&self, f0: f32, at: impl Fn(usize) -> f32) -> f32 {
        let n = self.refs.len();
        match self.refs.iter().position(|r| r.0 >= f0) {
            None => at(n - 1),
            Some(0) => at(0),
            Some(i) => {
                let t = (f0 / self.refs[i - 1].0).log2() / (self.refs[i].0 / self.refs[i - 1].0).log2();
                at(i - 1) + (at(i) - at(i - 1)) * t
            }
        }
    }

    /// The response in dB at `f` Hz, at cutoff value `fc`, for the pass bands in `mode` -- bit 0 low,
    /// bit 1 band, bit 2 high -- held at `FLOOR_DB`; None with no pass band, where the filter passes
    /// nothing. A cutoff moves the curve along the frequencies, and its shape between the shapes of
    /// the measured cutoffs either side; past the grid's ends it carries on at the slope it ends with.
    pub fn response_db(&self, f: f32, fc: u16, mode: u8) -> Option<f32> {
        if mode & 7 == 0 {
            return None;
        }
        let f0 = self.f0[(fc & 0x7ff) as usize];
        let pos = ((f / f0).log2() + 4.0) * 6.0;
        // the shape one measured cutoff gives at this place on the grid
        let at = |r: usize| -> f32 {
            let b = &self.refs[r].1;
            let db = |k: usize| -> f32 {
                let (mut re, mut im) = (0.0f32, 0.0f32);
                for (i, band) in b.iter().enumerate() {
                    if mode & (1 << i) != 0 {
                        re += band[k].0;
                        im += band[k].1;
                    }
                }
                10.0 * (re * re + im * im).max(1e-12).log10()
            };
            let last = (NX - 1) as f32;
            if pos <= 0.0 {
                db(0) + (db(1) - db(0)) * pos
            } else if pos >= last {
                db(NX - 1) + (db(NX - 1) - db(NX - 2)) * (pos - last)
            } else {
                let k = pos.floor() as usize;
                db(k) + (db(k + 1) - db(k)) * (pos - k as f32)
            }
        };
        Some(self.between(f0, at).max(FLOOR_DB))
    }
}

/// Where a band pass response over the grid is centred, as a multiple of the cutoff it was measured
/// at: midway, by octaves, between where it falls 3 dB below its peak either side -- or the grid's
/// end, where it does not.
fn centre(bp: &[(f32, f32); NX]) -> f32 {
    let db: Vec<f32> = bp.iter().map(|z| 10.0 * (z.0 * z.0 + z.1 * z.1).max(1e-12).log10()).collect();
    let k = (0..NX).max_by(|&a, &b| db[a].total_cmp(&db[b])).unwrap_or(NX / 2);
    let edge = |dir: isize| -> f32 {
        let (mut j, half) = (k as isize, db[k] - 3.0);
        while (0..NX as isize).contains(&(j + dir)) && db[(j + dir) as usize] > half {
            j += dir;
        }
        if !(0..NX as isize).contains(&(j + dir)) {
            return j as f32;
        }
        let (a, b) = (db[j as usize], db[(j + dir) as usize]);
        j as f32 + dir as f32 * (a - half) / (a - b)
    };
    2f32.powf((edge(-1) + edge(1)) / 12.0 - 4.0)
}

/// The cutoff frequency, in Hz, of each of `model`'s 2048 cutoff values, as its filter rings: measured
/// the first time it is asked for, on the caller's thread.
pub(crate) fn cutoffs(model: u8) -> &'static [f32] {
    CUTOFFS[(model == 1) as usize].get_or_init(|| cutoff_table(&mut Probe::new(model), model))
}

/// The cutoff value whose frequency in `f0` is nearest `hz`.
fn nearest(f0: &[f32], hz: f32) -> u16 {
    (0..2048u16).min_by(|&a, &b| (f0[a as usize] - hz).abs().total_cmp(&(f0[b as usize] - hz).abs())).unwrap_or(0)
}

/// 1/Q for a resonance value: the 8580's `resGain` (residfp/FilterModelConfig8580.cpp), the 6581's
/// `(~res & 15) / 8` (residfp/FilterModelConfig6581.cpp), small-signal both. Only the cutoff's
/// timing uses it, to undo what the damping takes off the frequency a ring is timed at.
pub(crate) fn inv_q(model: u8, res: u8) -> f64 {
    const GAIN_8580: [f64; 16] = [
        1.4, 1.282_63, 1.174_71, 1.078_69, 1.0, 0.916_168, 0.839_08, 0.770_492,
        0.7, 0.641_317, 0.587_356, 0.539_344, 0.5, 0.458_084, 0.419_54, 0.385_246,
    ];
    let r = (res & 15) as usize;
    if model == 1 { (15 - r) as f64 / 8.0 } else { GAIN_8580[r] }
}

/// How many cutoff values the 6581 is rung at, spread over its DAC's span.
const PICKS_6581: usize = 40;

fn measure(model: u8, res: u8, f0: &[f32]) -> Shape {
    let mut at: Vec<(f32, u16)> = REFS_HZ
        .iter()
        .map(|&hz| {
            let fc = nearest(f0, hz);
            (f0[fc as usize], fc)
        })
        .collect();
    at.sort_by(|a, b| a.0.total_cmp(&b.0));
    at.dedup_by(|a, b| a.0 == b.0);
    // Each cutoff on a chip and a thread of its own: they share nothing, and one after another they
    // take a debug build a second and a half.
    let refs = std::thread::scope(|sc| {
        let jobs: Vec<_> = at
            .iter()
            .map(|&(hz, fc)| {
                sc.spawn(move || {
                    let bands = Probe::new(model).outputs(fc, res, hz as f64);
                    (hz, bands, centre(&bands[1]))
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join().expect("a filter measurement panicked")).collect()
    });
    Shape { f0: f0.to_vec(), refs }
}

fn cutoff_table(probe: &mut Probe, model: u8) -> Vec<f32> {
    if model == 1 {
        // The 6581's cutoff moves with the register only through its DAC, and unevenly: ring it at
        // values spread over the DAC's span, then read every value's frequency off its voltage.
        let dac = crate::sidfp::filter_dac_6581();
        let mut by: Vec<u16> = (0..2048).collect();
        by.sort_by_key(|&fc| dac[fc as usize]);
        let mut pts: Vec<(f32, f32)> = (0..PICKS_6581)
            .map(|i| by[i * 2047 / (PICKS_6581 - 1)])
            .filter_map(|fc| probe.ring(fc).map(|hz| (dac[fc as usize] as f32, hz)))
            .collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        pts.dedup_by(|a, b| a.0 == b.0);
        dac.iter().map(|&v| interp(&pts, v as f32)).collect()
    } else {
        // The 8580's is linear in the register -- its DAC's W/L is the cutoff value in steps of one
        // size, half a step at 0 (residfp/Filter8580.cpp) -- so ring it where it is quick to time
        // and fit the one constant.
        let pts: Vec<(f32, f32)> = (2..32).map(|k| k * 64).filter_map(|fc| probe.ring(fc).map(|hz| (fc as f32, hz))).collect();
        let k = pts.iter().map(|p| p.0 * p.1).sum::<f32>() / pts.iter().map(|p| p.0 * p.0).sum::<f32>();
        (0..2048).map(|fc| k * if fc == 0 { 0.5 } else { fc as f32 }).collect()
    }
}

// Piecewise linear through `pts` (sorted by x), held flat past either end.
fn interp(pts: &[(f32, f32)], x: f32) -> f32 {
    match pts.iter().position(|p| p.0 >= x) {
        None => pts.last().map_or(0.0, |p| p.1),
        Some(0) => pts[0].1,
        Some(i) => {
            let (a, b) = (pts[i - 1], pts[i]);
            a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0)
        }
    }
}

/// A new chip of `model`.
fn new_chip(model: u8) -> Sid {
    let mut sid = Sid::new();
    sid.set_model(model);
    sid
}

/// A private chip whose filter is measured through EXT IN.
struct Probe {
    sid: Sid,
    model: u8,
}

impl Probe {
    fn new(model: u8) -> Self {
        Probe { sid: new_chip(model), model }
    }

    /// From a reset, at cutoff value `fc` and resonance `res`, EXT IN alone through the filter and
    /// the outputs in `mode` at full volume; then `settle` cycles with EXT IN held at `level`.
    fn rest(&mut self, fc: u16, res: u8, mode: u8, level: i16, settle: usize) {
        self.sid.reset();
        self.sid.write(0x15, (fc & 7) as u8);
        self.sid.write(0x16, (fc >> 3) as u8);
        self.sid.write(0x17, (res << 4) | 0x08);
        self.sid.write(0x18, mode | 0x0f);
        let mut out = vec![0u16; settle];
        self.sid.filter_probe(&vec![level; settle], &mut out);
    }

    /// The cutoff frequency at `fc`: a small step on EXT IN rings the band output at the cutoff,
    /// less the little the damping takes off it, and its zero crossings time the ring -- at a high
    /// resonance, to ring for several periods, and on the 6581 one short of F, whose undamped ring
    /// would swell out of the small signal measured. None where it did not ring through two
    /// crossings in the window.
    fn ring(&mut self, fc: u16) -> Option<f32> {
        const WINDOW: usize = 32_768;
        const STEP: i16 = 8000;
        let res = if self.model == 1 { 14 } else { 15 };
        self.rest(fc, res, 0x20, -STEP / 2, 20_000);
        let mut out = vec![0u16; WINDOW];
        self.sid.filter_probe(&vec![STEP / 2; WINDOW], &mut out);
        // The level it settles back to, from the window's last quarter, where the ring has died.
        let mut tail = out[WINDOW * 3 / 4..].to_vec();
        tail.sort_unstable();
        let base = tail[tail.len() / 2] as f64;
        let y: Vec<f64> = out.iter().map(|&v| v as f64 - base).collect();
        // A crossing counts once the swing has passed a threshold on the far side, so the flicker of
        // a least step or two about the level, which goes on long after the ring, counts none.
        let h = (0.15 * y.iter().fold(0.0f64, |m, v| m.max(v.abs()))).max(8.0);
        let (mut crossings, mut side) = (Vec::new(), 0i8);
        for t in 1..WINDOW {
            if y[t].abs() < h {
                continue;
            }
            let s = if y[t] > 0.0 { 1 } else { -1 };
            if side != 0 && s != side {
                let mut k = t;
                while (y[k - 1] > 0.0) == (y[t] > 0.0) {
                    k -= 1;
                }
                let (a, b) = (y[k - 1].abs(), y[k].abs());
                crossings.push((k - 1) as f64 + a / (a + b));
                if crossings.len() == 8 {
                    break;
                }
            }
            side = s;
        }
        if crossings.len() < 2 {
            return None;
        }
        let span = crossings[crossings.len() - 1] - crossings[0];
        let ring_hz = (crossings.len() - 1) as f64 / (2.0 * span) * CLOCK;
        let iq = inv_q(self.model, res);
        Some((ring_hz / (1.0 - iq * iq / 4.0).sqrt()) as f32)
    }

    /// The three outputs' complex response over the grid at cutoff value `fc` (whose frequency is
    /// `f0`) and resonance `res`, relative to the low pass's own gain far below the cutoff.
    fn outputs(&mut self, fc: u16, res: u8, f0: f64) -> [[(f32, f32); NX]; 3] {
        let mut out = [0x10u8, 0x20, 0x40].map(|mode| self.tones(fc, res, mode, f0));
        let g = (out[0][0].0.powi(2) + out[0][0].1.powi(2)).sqrt().max(1e-9);
        for band in out.iter_mut() {
            for z in band.iter_mut() {
                *z = (z.0 / g, z.1 / g);
            }
        }
        out
    }

    /// One output's complex response over the grid at cutoff value `fc` (whose frequency is `f0`): a
    /// tone at each grid frequency in turn, its phase carried from one to the next so the filter has
    /// only the change to settle -- for a few of the cutoff's periods, which is the filter's own time --
    /// then read over whole periods of itself.
    fn tones(&mut self, fc: u16, res: u8, mode: u8, f0: f64) -> [(f32, f32); NX] {
        let settle = (2.0 * CLOCK / f0).max(1000.0) as usize;
        self.rest(fc, res, mode, 0, 20_000);
        let (mut zr, mut zi) = (1.0f64, 0.0f64);
        let (mut input, mut out) = (Vec::new(), Vec::new());
        // The rotations are written out: a debug build calls a function for each, every cycle, and
        // the editor's own build is a debug one.
        std::array::from_fn(|k| {
            let w = std::f64::consts::TAU * f0 * x_at(k) / CLOCK;
            let (c, s) = (w.cos(), w.sin());
            let period = std::f64::consts::TAU / w;
            let n = (period * (2000.0 / period).max(1.0).ceil()).round() as usize;
            // the first tone comes from rest, so it settles the whole response and not a change
            let lead = if k == 0 { 4 * settle } else { settle };
            input.resize(lead + n, 0i16);
            out.resize(lead + n, 0u16);
            let (mut wr, mut wi) = (zr, zi);
            for (i, v) in input.iter_mut().enumerate() {
                if i == lead {
                    (wr, wi) = (zr, zi);
                }
                *v = (TONE * zi) as i16;
                (zr, zi) = (zr * c - zi * s, zr * s + zi * c);
            }
            self.sid.filter_probe(&input, &mut out);
            let tail = &out[lead..];
            let mean = tail.iter().map(|&v| v as f64).sum::<f64>() / n as f64;
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for &v in tail {
                re += (v as f64 - mean) * wi;
                im += (v as f64 - mean) * wr;
                (wr, wi) = (wr * c - wi * s, wr * s + wi * c);
            }
            let g = 2.0 / (n as f64 * TONE);
            ((re * g) as f32, (im * g) as f32)
        })
    }
}

