//! When the notes on the metronome's beats are heard as the song plays: the image the transport
//! plays, run from tick 0 on a chip of its own whose voices are clocked between the player's writes
//! at their cycles, and every note struck on a beat timed off the chip's own state three ways
//! (`Def`). A note is timed where it stands in the song -- the envelope its voice holds, a hard
//! restart's wait, a legato note, the voice's previous note still sounding, the filter it plays
//! through -- which a note played alone cannot know.
//!
//! Times are ms after the click's anchor, the first cycle of the frame that began the step plus a
//! multispeed call's slot (`metro::Metro::place`); the output hears them `lag_ms` later.

use crate::edpack3::Preview;
use crate::pack3::image::Image3;
use crate::sidfp::Sid;
use crate::{filtershape, metro, warmup_chip, CLOCK_PAL, CYCLES_PER_FRAME};
use std::collections::{HashMap, VecDeque};

/// What counts as a note being heard, each `Heard::at`'s index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Def {
    /// The first moment the note changes what is heard: its voice has a waveform (a waveform bit and
    /// no TEST), at a tenth of the level the note reaches, and the waveform, the frequency, the
    /// pulse's width or the envelope differs from what the voice held before the note.
    NewSound = 0,
    /// The note's attack: a tenth of its peak where the voice was quiet before it, and where it was
    /// not, its level past twice what it was then -- failing both, the envelope's first rise. Only a
    /// note that sounds a waveform has one.
    Attack = 1,
    /// The note's own frequency sounding: its first frequency write after its init, with a waveform
    /// and a nonzero envelope.
    Pitch = 2,
}

/// One note struck on a beat, as the song plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub tick: u32,
    pub voice: u8,
    /// the song instrument
    pub instr: u8,
    pub note: u8,
    /// ms of chip time after the click's anchor, by `Def`; None where the note's window holds no such
    /// moment
    pub at: [Option<f32>; 3],
    /// the note's loudest in its window, a share of a voice at full scale
    pub level: f32,
}

// A voice's state after a slice of the chip's clock, `at` cycles after its window's start: its
// registers and envelope, and what of it reaches the output, in the 16-bit output's units (`Path`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Slice {
    pub(crate) at: u32,
    pub(crate) env: u8,
    pub(crate) ctl: u8,
    pub(crate) freq: u16,
    pub(crate) pw: u16,
    pub(crate) y: f32,
}

// The voice as the note found it: at the frame's first cycle, and its level over the 10 ms before.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Pre {
    pub(crate) ctl: u8,
    pub(crate) freq: u16,
    pub(crate) pw: u16,
    pub(crate) env: u8,
    /// what of the voice reached the output, its mean over the 10 ms
    pub(crate) base: f32,
    /// and its largest swing about it there
    pub(crate) peak: f32,
}

// One note's window: from the first cycle of the frame that began its step to the voice's next
// struck note or 250 ms, whichever comes first.
pub(crate) struct Window<'a> {
    pub(crate) tick: u32,
    pub(crate) voice: usize,
    pub(crate) instr: u8,
    pub(crate) note: u8,
    /// the click's anchor, cycles after the window's start
    pub(crate) anchor: u32,
    /// where the note's own writes begin: its init's call
    pub(crate) init: u32,
    /// the note's first frequency write after its init
    pub(crate) pitch_from: Option<u32>,
    pub(crate) pre: Pre,
    pub(crate) trace: &'a [Slice],
}

const SLICE: u32 = 16;
const WINDOW_MS: f64 = 250.0;
const PRE_MS: f64 = 10.0;
// Levels in the 16-bit output's units: quiet below -40 dBFS, and a note too faint to time below 400.
const QUIET: f32 = 328.0;
const FAINT: f32 = 400.0;
// The 16-bit output a voice's amplitude modulator moves at volume 15, a unit of it (`Sid::voice_out`).
pub(crate) fn output_scale(model: u8) -> f32 {
    if model == crate::song::SID_MODEL_6581 { 8400.0 } else { 7500.0 }
}

fn ms(cycles: f64) -> f32 {
    (cycles * 1000.0 / CLOCK_PAL) as f32
}

pub(crate) fn sounds(ctl: u8, env: u8) -> bool {
    ctl & 0xf0 != 0 && ctl & 0x08 == 0 && env > 0
}

impl Window<'_> {
    // How far the voice stands from where it stood before the note, in the output's units.
    fn level(&self, s: &Slice) -> f32 {
        (s.y - self.pre.base).abs()
    }

    fn top(&self) -> f32 {
        self.trace.iter().map(|s| self.level(s)).fold(0.0, f32::max)
    }

    fn after(&self, at: u32) -> f32 {
        ms(at as f64 - self.anchor as f64)
    }

    // The voice as the note's own writes find it: at its init, which a late note's frames put after
    // the frame's start.
    fn at_init(&self) -> (u8, u16, u16, u8) {
        match self.trace.iter().take_while(|s| s.at < self.init).last() {
            Some(s) => (s.ctl, s.freq, s.pw, s.env),
            None => (self.pre.ctl, self.pre.freq, self.pre.pw, self.pre.env),
        }
    }
}

/// When `w`'s note is heard by each `Def`, ms of chip time after the click's anchor.
fn rules(w: &Window) -> [Option<f32>; 3] {
    [new_sound(w), attack(w), pitch(w)]
}

pub(crate) fn new_sound(w: &Window) -> Option<f32> {
    let (ctl, freq, pw, env) = w.at_init();
    let from = w.trace.iter().position(|s| s.at >= w.init)?;
    let tr = &w.trace[from..];
    // A note that opens silent (TEST, or no waveform) in its first frame is heard against what the
    // voice holds through that gap once its first 2 ms have passed -- the DC the gap leaves -- and
    // any other against the voice about its own centre.
    let silent = |s: &Slice| s.ctl & 0xf0 == 0 || s.ctl & 0x08 != 0;
    let opens = tr.iter().position(silent).filter(|&i| tr[i].at < w.init + CYCLES_PER_FRAME);
    let (gap, rest) = match opens {
        Some(i) => {
            let end = i + tr[i..].iter().take_while(|s| silent(s)).count();
            let settled = tr[i].at + (0.002 * CLOCK_PAL) as u32;
            let held: Vec<f32> = tr[i..end].iter().filter(|s| s.at >= settled).map(|s| s.y).collect();
            let rest = if held.is_empty() { tr[i..end].iter().map(|s| s.y).sum::<f32>() / (end - i).max(1) as f32 } else { held.iter().sum::<f32>() / held.len() as f32 };
            (end, rest)
        }
        None => (0, 0.0),
    };
    let swing = |s: &Slice| (s.y - rest).abs();
    let floor = 0.1 * tr[gap..].iter().map(swing).fold(0.0, f32::max);
    let silent_before = !sounds(ctl, env);
    let mut env_zero = env == 0;
    for s in tr {
        env_zero |= s.env == 0;
        if !sounds(s.ctl, s.env) || swing(s) < floor {
            continue;
        }
        let pulse = s.ctl & 0x40 != 0;
        if silent_before || env_zero || s.ctl & 0xf0 != ctl & 0xf0 || s.freq != freq || (pulse && s.pw != pw) || s.env > env {
            return Some(w.after(s.at));
        }
    }
    None
}

// A note that never sounds a waveform is no attack, whatever its envelope does to the DC under TEST.
fn attack(w: &Window) -> Option<f32> {
    let share = 0.1;
    let top = w.top();
    if top < FAINT || !w.trace.iter().any(|s| s.at >= w.init && sounds(s.ctl, s.env)) {
        return None;
    }
    if w.pre.peak < QUIET {
        return w.trace.iter().find(|s| w.level(s) >= share * top).map(|s| w.after(s.at));
    }
    let floor = (2.0 * w.pre.peak).max(share * top);
    if let Some(s) = w.trace.iter().find(|s| w.level(s) > floor) {
        return Some(w.after(s.at));
    }
    let gate = w.trace.iter().position(|s| s.at >= w.init && s.ctl & 1 != 0)?;
    w.trace[gate..].windows(2).find(|x| x[1].env > x[0].env).map(|x| w.after(x[1].at))
}

fn pitch(w: &Window) -> Option<f32> {
    let from = w.pitch_from?;
    w.trace.iter().find(|s| s.at >= from && sounds(s.ctl, s.env)).map(|s| w.after(s.at))
}

static LAGS: std::sync::Mutex<Vec<(u32, f32)>> = std::sync::Mutex::new(Vec::new());

/// The output's lag behind the chip at `rate`: where a full-scale step on the chip crosses half its
/// height in the output, ms. The resampler's, and the same on both chips; measured the first time a
/// rate is asked for.
pub fn lag_ms(rate: u32) -> f32 {
    if let Some(l) = lag_cached(rate) {
        return l;
    }
    let mut sid = Sid::new();
    sid.set_sampling(CLOCK_PAL, rate);
    let mut tmp = [0i16; 4096];
    let max_cycles = ((tmp.len() as u64 - 2) * CLOCK_PAL as u64 / rate.max(1) as u64) as u32;
    warmup_chip(&mut sid, max_cycles);
    // voice 1 held at $ff on a pulse of frequency 0 whose width flips it from low to high
    for (r, v) in [(0u8, 0u8), (1, 0), (2, 0xff), (3, 0x0f), (5, 0), (6, 0xf0), (0x18, 0x0f), (4, 0x41)] {
        sid.write(r, v);
    }
    let mut out: Vec<i16> = Vec::new();
    let mut clock = |sid: &mut Sid, mut n: u32, out: &mut Vec<i16>| {
        while n > 0 {
            let s = n.min(max_cycles);
            let got = sid.clock(s, &mut tmp);
            out.extend_from_slice(&tmp[..got]);
            n -= s;
        }
    };
    let t0 = 100_000u32;
    clock(&mut sid, t0, &mut out);
    let pre = out.len();
    sid.write(2, 0);
    sid.write(3, 0);
    clock(&mut sid, 20_000, &mut out);
    let base = out[pre - 50..pre].iter().map(|&x| x as f32).sum::<f32>() / 50.0;
    let top = out[pre..].iter().map(|&x| (x as f32 - base).abs()).fold(0.0f32, f32::max);
    let half = out[pre..].iter().position(|&x| (x as f32 - base).abs() >= 0.5 * top).unwrap_or(0) + pre;
    let l = (half as f64 * 1000.0 / rate.max(1) as f64 - t0 as f64 * 1000.0 / CLOCK_PAL) as f32;
    LAGS.lock().unwrap().push((rate, l));
    l
}

/// `lag_ms` where `rate` has been measured.
pub fn lag_cached(rate: u32) -> Option<f32> {
    LAGS.lock().unwrap().iter().find(|x| x.0 == rate).map(|x| x.1)
}

// A voice on its way to the output, a sample a slice: through the filter where it is routed there --
// a state-variable filter at the chip's cutoff and resonance, its pass bands summed as the chip sums
// them, linear as the 8580's filter nearly is -- and at the volume, in the 16-bit output's units.
#[derive(Clone, Copy, Default)]
pub(crate) struct Path {
    routed: bool,
    mode: u8,
    gain: f32,
    k: f32,
    a: [f32; 3],
    ic: [f32; 2],
}

impl Path {
    pub(crate) fn set(&mut self, regs: &[u8; 0x19], v: usize, model: u8, cutoffs: &[f32]) {
        let vol = (regs[0x18] & 0x0f) as f32 / 15.0 * output_scale(model);
        self.routed = regs[0x17] & (1 << v) != 0;
        // voice 3 off is the mixer's, and leaves its path through the filter alone
        self.gain = if !self.routed && v == 2 && regs[0x18] & 0x80 != 0 { 0.0 } else { vol };
        self.mode = (regs[0x18] >> 4) & 7;
        let fc = cutoffs[((regs[0x15] & 7) as usize) | (regs[0x16] as usize) << 3];
        let g = (std::f32::consts::PI * fc / (CLOCK_PAL as f32 / SLICE as f32)).min(1.5).tan();
        self.k = (filtershape::inv_q(model, regs[0x17] >> 4) as f32).max(0.05);
        let a1 = 1.0 / (1.0 + g * (g + self.k));
        self.a = [a1, g * a1, g * g * a1];
    }

    pub(crate) fn run(&mut self, x: f32) -> f32 {
        if !self.routed {
            return x * self.gain;
        }
        let v3 = x - self.ic[1];
        let v1 = self.a[0] * self.ic[0] + self.a[1] * v3;
        let v2 = self.ic[1] + self.a[1] * self.ic[0] + self.a[2] * v3;
        self.ic = [2.0 * v1 - self.ic[0], 2.0 * v2 - self.ic[1]];
        let bands = [v2, v1, x - self.k * v1 - v2];
        (0..3).filter(|b| self.mode & (1 << b) != 0).map(|b| bands[b]).sum::<f32>() * self.gain
    }
}

/// The notes each voice strikes, by tick, as the image's own stream has them: (instrument, note,
/// late frames). A tie or a glide strikes nothing.
fn struck(m: &Preview, end: u32) -> [HashMap<u32, (u8, u8, u8)>; 3] {
    let idx = m.index();
    std::array::from_fn(|v| {
        let mut out = HashMap::new();
        for t in 0..end {
            let Some((step, row, looped)) = idx.at_pass(v, t) else { break };
            if row.dur_left as u32 + 1 != row.dur as u32 || !(1..=0x7d).contains(&row.term) || row.tie || row.glide {
                continue;
            }
            let rec = idx.instr(&step, &row, looped);
            let instr = m.img.packed.places.recs.get(rec as usize).map_or(0, |p| p.instr);
            out.insert(t, (instr, row.term.wrapping_add(step.transpose), row.late));
        }
        out
    })
}

struct Open {
    tick: u32,
    instr: u8,
    note: u8,
    start: u64,
    anchor: u64,
    end: u64,
    init_call: u64,
    init: u64,
    pitch_from: Option<u64>,
    pre: Pre,
    trace: Vec<Slice>,
}

/// Walk `img` from tick 0 to the song's `end` on a fresh chip of `model`, and hand every note struck on
/// a beat of `meter` (Ticks a beat, beats a bar) to `each` as its window closes. `stop` is asked
/// between frames whether to give up.
fn walk(img: Image3, model: u8, meter: (u8, u8), end: u32, stop: &dyn Fn() -> bool,
                   mut each: impl FnMut(&Window)) -> Result<(), String> {
    let mut m = Preview::new(img)?;
    m.init();
    let mut sid = Sid::new();
    sid.set_model(model);
    sid.set_sampling(CLOCK_PAL, 48000);
    warmup_chip(&mut sid, 40000);
    let mut regs = [0u8; 0x19];
    for &(_, r, v) in &m.bus.writes {
        sid.write(r, v);
        if (r as usize) < regs.len() {
            regs[r as usize] = v;
        }
    }
    let notes = struck(&m, end);
    let calls = m.img.packed.multi.max(1) as u64;
    let axes = m.img.packed.axes.clone();
    // a late note's frames are whole frames under the Instruments multispeed and calls otherwise;
    // Buffered writes' Full form hands a call's writes to the chip at the next call
    let late_unit = if axes.mulspeed { calls } else { 1 };
    let buffered = (axes.buf_writes && !axes.buf_voice) as u64;
    let frame = CYCLES_PER_FRAME as u64;
    let window = (WINDOW_MS / 1000.0 * CLOCK_PAL) as u64;
    let pre_cycles = (PRE_MS / 1000.0 * CLOCK_PAL) as u64;
    // per voice: what of it reached the output over the last 10 ms, and its way there
    let cutoffs = filtershape::cutoffs(model);
    let mut hist: [VecDeque<(u64, f32)>; 3] = Default::default();
    let mut paths = [Path::default(); 3];
    for (v, p) in paths.iter_mut().enumerate() {
        p.set(&regs, v, model, cutoffs);
    }
    let mut open: [Option<Open>; 3] = [None, None, None];
    let mut ends: Vec<usize> = Vec::with_capacity(16);
    let close = |o: Option<Open>, v: usize, each: &mut dyn FnMut(&Window)| {
        if let Some(o) = o {
            let w = Window {
                tick: o.tick, voice: v, instr: o.instr, note: o.note,
                anchor: (o.anchor - o.start) as u32,
                init: (o.init.max(o.start) - o.start) as u32,
                pitch_from: o.pitch_from.map(|p| (p - o.start) as u32),
                pre: o.pre, trace: &o.trace,
            };
            each(&w);
        }
    };
    let mut f: u64 = 0;
    let mut done = false;
    while !done || open.iter().any(|o| o.is_some()) {
        if stop() {
            return Err("stopped".into());
        }
        ends.clear();
        m.play_frame_each(|mm| ends.push(mm.bus.writes.len()));
        let base = m.frame_base();
        let start = f * frame;
        let writes = m.bus.writes.clone();
        if !done {
            for &(call, step) in m.begun() {
                if step >= end {
                    done = true;
                    continue;
                }
                for v in 0..3 {
                    let Some(&(instr, note, late)) = notes[v].get(&step) else { continue };
                    close(open[v].take(), v, &mut each);
                    if metro::beat_at(step, meter.0, meter.1).is_none() {
                        continue;
                    }
                    let anchor = start + call as u64 * frame / calls;
                    let init_call = f * calls + call as u64 + late as u64 * late_unit + buffered;
                    let init = init_call / calls * frame + init_call % calls * frame / calls;
                    let from = start.saturating_sub(pre_cycles);
                    let h: Vec<f32> = hist[v].iter().filter(|x| x.0 >= from).map(|x| x.1).collect();
                    let base = if h.is_empty() { 0.0 } else { h.iter().sum::<f32>() / h.len() as f32 };
                    let peak = h.iter().map(|x| (x - base).abs()).fold(0.0f32, f32::max);
                    let r = |i: usize| regs[v * 7 + i];
                    open[v] = Some(Open {
                        tick: step, instr, note, start, anchor, end: anchor + window, init_call, init, pitch_from: None,
                        pre: Pre { ctl: r(4), freq: u16::from_le_bytes([r(0), r(1)]), pw: u16::from_le_bytes([r(2), r(3) & 0x0f]),
                                   env: sid.env(v), base, peak },
                        trace: Vec::with_capacity(16384),
                    });
                }
            }
        }
        // the frame on the chip: every write on its cycle, the voices read every SLICE cycles
        let mut at = 0u32;
        let mut wi = 0usize;
        loop {
            let mut moved = false;
            while wi < writes.len() && ((writes[wi].0 - base) as u32).min(CYCLES_PER_FRAME - 1) <= at {
                let (_, r, x) = writes[wi];
                sid.write(r, x);
                if (r as usize) < regs.len() {
                    moved |= regs[r as usize] != x;
                    regs[r as usize] = x;
                }
                if r < 0x15 && r % 7 <= 1 {
                    let v = (r / 7) as usize;
                    let call = f * calls + ends.iter().filter(|&&e| e <= wi).count() as u64;
                    if let Some(o) = open[v].as_mut().filter(|o| o.pitch_from.is_none() && call > o.init_call) {
                        o.pitch_from = Some(start + at as u64);
                    }
                }
                wi += 1;
            }
            if moved {
                for (v, p) in paths.iter_mut().enumerate() {
                    p.set(&regs, v, model, cutoffs);
                }
            }
            if at >= CYCLES_PER_FRAME {
                break;
            }
            let next = writes.get(wi).map_or(CYCLES_PER_FRAME, |x| ((x.0 - base) as u32).min(CYCLES_PER_FRAME - 1));
            let to = next.min((at / SLICE + 1) * SLICE).min(CYCLES_PER_FRAME);
            sid.clock_voices(to - at);
            at = to;
            let now = start + at as u64;
            for v in 0..3 {
                let y = paths[v].run(sid.voice_out(v));
                let h = &mut hist[v];
                h.push_back((now, y));
                while h.front().is_some_and(|x| x.0 + pre_cycles + frame < now) {
                    h.pop_front();
                }
                if let Some(o) = open[v].as_mut() {
                    let r = |i: usize| regs[v * 7 + i];
                    o.trace.push(Slice { at: (now - o.start) as u32, env: sid.env(v), ctl: r(4), freq: u16::from_le_bytes([r(0), r(1)]),
                                         pw: u16::from_le_bytes([r(2), r(3) & 0x0f]), y });
                    if now >= o.end {
                        close(open[v].take(), v, &mut each);
                    }
                }
            }
        }
        f += 1;
        // a song whose last step never begins (its end past the image's) ends with the window's frames
        if f > end as u64 * 256 + 64 {
            break;
        }
    }
    Ok(())
}

/// Every note struck on a beat of `meter` in `img` from tick 0 to the song's `end`, its moments in chip
/// time: the output hears them `lag_ms` later.
pub fn measure(img: Image3, model: u8, meter: (u8, u8), end: u32, stop: &dyn Fn() -> bool) -> Result<Vec<Heard>, String> {
    let mut out = Vec::new();
    walk(img, model, meter, end, stop, |w| {
        out.push(Heard {
            tick: w.tick,
            voice: w.voice as u8,
            instr: w.instr,
            note: w.note,
            at: rules(w),
            level: w.top() / output_scale(model),
        });
    })?;
    out.sort_by_key(|h| (h.tick, h.voice));
    Ok(out)
}

/// A live event as the callback lands a key (`drain_live`): a note, a tie onto the note sounding, a
/// key-up, or a command row run on the voice (the vibrato stick).
#[derive(Clone, Copy, Debug)]
pub enum LiveEv {
    Note { note: u8, rec: u8 },
    Tie { note: u8 },
    Off,
    Cmd { row: u8 },
}

/// What a probe times: a note and a tie by `Def::NewSound`, a key-up by its gate going down; a command
/// by nothing of its own, the caller comparing two walks' frequencies (`Timed::voice_freqs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Note,
    Tie,
    Off,
    Cmd,
}

/// Where a probe's event is: the image's own on `tick`, `late` frames into it, timed from the click's
/// anchor; or a live event landed `cycle` cycles into frame `frame` of the walk, timed from its landing.
#[derive(Clone, Copy, Debug)]
pub enum At {
    Step { tick: u32, late: u8 },
    Land { frame: u64, cycle: u32, ev: LiveEv },
}

#[derive(Clone, Copy, Debug)]
pub struct Probe {
    pub voice: usize,
    pub kind: Kind,
    pub at: At,
}

/// What a probe walk found: each probe's time in ms of chip time after its anchor, the cycle of the walk
/// each anchor was at, and every frequency and control value each voice was given, (cycle, value).
pub struct Timed {
    pub at: Vec<Option<f32>>,
    pub anchors: Vec<Option<u64>>,
    pub voice_freqs: [Vec<(u64, u16)>; 3],
    pub voice_ctls: [Vec<(u64, u8)>; 3],
}

/// Walk `img` from tick 0 on a fresh chip of `model` for up to `frames` frames, or until every probe
/// has been timed, landing the live events in `probes` as the callback's drain lands a key
/// (`land_note`, `land_tie`, `land_off`): `cycle` cycles into the frame under way, after the writes due
/// by then, the rest of that frame's writes to the voice dropped for a note or a tie. `stop` is asked
/// between frames whether to give up.
pub fn probe_walk(img: Image3, model: u8, probes: &[Probe], frames: u64, stop: &dyn Fn() -> bool) -> Result<Timed, String> {
    let mut m = Preview::new(img)?;
    m.init();
    let mut sid = Sid::new();
    sid.set_model(model);
    sid.set_sampling(CLOCK_PAL, 48000);
    warmup_chip(&mut sid, 40000);
    let mut regs = [0u8; 0x19];
    for &(_, r, v) in &m.bus.writes {
        sid.write(r, v);
        if (r as usize) < regs.len() {
            regs[r as usize] = v;
        }
    }
    let calls = m.img.packed.multi.max(1) as u64;
    let axes = m.img.packed.axes.clone();
    let late_unit = if axes.mulspeed { calls } else { 1 };
    let buffered = (axes.buf_writes && !axes.buf_voice) as u64;
    let frame = CYCLES_PER_FRAME as u64;
    let window = (WINDOW_MS / 1000.0 * CLOCK_PAL) as u64;
    let cutoffs = filtershape::cutoffs(model);
    let mut paths = [Path::default(); 3];
    for (v, p) in paths.iter_mut().enumerate() {
        p.set(&regs, v, model, cutoffs);
    }
    struct Win {
        probe: usize,
        start: u64,
        anchor: u64,
        init: u64,
        pre: Pre,
        trace: Vec<Slice>,
        end: u64,
    }
    let mut open: [Option<Win>; 3] = [None, None, None];
    let mut out = Timed { at: vec![None; probes.len()], anchors: vec![None; probes.len()], voice_freqs: Default::default(),
                          voice_ctls: Default::default() };
    let judge = |w: Win, out: &mut Timed| {
        let p = probes[w.probe];
        let win = Window { tick: 0, voice: p.voice, instr: 0, note: 0, anchor: (w.anchor - w.start) as u32,
                           init: (w.init - w.start) as u32, pitch_from: None, pre: w.pre, trace: &w.trace };
        out.at[w.probe] = match p.kind {
            Kind::Note | Kind::Tie => new_sound(&win),
            Kind::Off => w.trace.iter().find(|s| s.at >= win.init && s.ctl & 1 == 0).map(|s| win.after(s.at)),
            Kind::Cmd => None,
        };
    };
    let mut lands: Vec<(u64, u32, usize)> = probes.iter().enumerate()
        .filter_map(|(i, p)| match p.at { At::Land { frame, cycle, .. } => Some((frame, cycle, i)), _ => None }).collect();
    lands.sort();
    let mut li = 0usize;
    let mut opened = 0usize;
    let mut between: Vec<(u64, u8, u8)> = Vec::new();
    let mut ends: Vec<usize> = Vec::with_capacity(16);
    // the frequency and the control each voice holds as a write leaves them
    let note_write = |out: &mut Timed, regs: &[u8; 0x19], at: u64, r: u8| {
        if r < 0x15 {
            let v = (r / 7) as usize;
            match r % 7 {
                0 | 1 => out.voice_freqs[v].push((at, u16::from_le_bytes([regs[v * 7], regs[v * 7 + 1]]))),
                4 => out.voice_ctls[v].push((at, regs[v * 7 + 4])),
                _ => {}
            }
        }
    };
    for f in 0..frames {
        if stop() {
            return Err("stopped".into());
        }
        if opened == probes.len() && open.iter().all(|o| o.is_none()) {
            break;
        }
        ends.clear();
        m.play_frame_each(|mm| ends.push(mm.bus.writes.len()));
        let base = m.frame_base();
        let start = f * frame;
        let mut writes = m.bus.writes.clone();
        for &(call, step) in m.begun() {
            for (i, p) in probes.iter().enumerate() {
                let At::Step { tick, late } = p.at else { continue };
                if tick != step || out.anchors[i].is_some() {
                    continue;
                }
                let v = p.voice;
                if let Some(w) = open[v].take() {
                    judge(w, &mut out);
                }
                let anchor = start + call as u64 * frame / calls;
                out.anchors[i] = Some(anchor);
                opened += 1;
                let init_call = f * calls + call as u64 + late as u64 * late_unit + buffered;
                let init = init_call / calls * frame + init_call % calls * frame / calls;
                let r = |k: usize| regs[v * 7 + k];
                open[v] = Some(Win { probe: i, start, anchor, init, end: anchor + window, trace: Vec::with_capacity(16384),
                                     pre: Pre { ctl: r(4), freq: u16::from_le_bytes([r(0), r(1)]), pw: u16::from_le_bytes([r(2), r(3) & 0x0f]),
                                                env: sid.env(v), base: 0.0, peak: 0.0 } });
            }
        }
        let mut at = 0u32;
        let mut wi = 0usize;
        loop {
            let mut moved = false;
            while wi < writes.len() && ((writes[wi].0 - base) as u32).min(CYCLES_PER_FRAME - 1) <= at {
                let (_, r, x) = writes[wi];
                sid.write(r, x);
                if (r as usize) < regs.len() {
                    moved |= regs[r as usize] != x;
                    regs[r as usize] = x;
                }
                note_write(&mut out, &regs, start + at as u64, r);
                wi += 1;
            }
            // a key landing here: the callback's drain, onto the frame under way
            while li < lands.len() && lands[li].0 == f && lands[li].1 <= at {
                let i = lands[li].2;
                li += 1;
                let p = probes[i];
                let At::Land { ev, .. } = p.at else { continue };
                let v = p.voice;
                if let Some(w) = open[v].take() {
                    judge(w, &mut out);
                }
                let r = |k: usize| regs[v * 7 + k];
                let pre = Pre { ctl: r(4), freq: u16::from_le_bytes([r(0), r(1)]), pw: u16::from_le_bytes([r(2), r(3) & 0x0f]),
                                env: sid.env(v), base: 0.0, peak: 0.0 };
                let took = match ev {
                    LiveEv::Note { note, rec } => {
                        crate::land_note(&mut m, &mut sid, &mut regs, &mut between, v, note, rec, None, 0, false);
                        true
                    }
                    LiveEv::Tie { note } => {
                        if !crate::land_tie(&mut m, &mut sid, &mut regs, &mut between, v, note) {
                            return Err("the image has no tie".into());
                        }
                        true
                    }
                    LiveEv::Off => {
                        crate::land_off(&mut m, &mut sid, &mut regs, v);
                        false
                    }
                    LiveEv::Cmd { row } => {
                        crate::land_cmd(&mut m, &mut sid, &mut regs, v, row);
                        false
                    }
                };
                between.clear();
                let now = start + at as u64;
                for &(_, r, _) in &m.bus.writes {
                    note_write(&mut out, &regs, now, r);
                }
                out.anchors[i] = Some(now);
                opened += 1;
                moved = true;
                if took {
                    crate::drop_voice_writes(&mut writes, wi, 1 << v);
                }
                open[v] = Some(Win { probe: i, start: now, anchor: now, init: now, end: now + window, trace: Vec::with_capacity(16384), pre });
            }
            if moved {
                for (v, p) in paths.iter_mut().enumerate() {
                    p.set(&regs, v, model, cutoffs);
                }
            }
            if at >= CYCLES_PER_FRAME {
                break;
            }
            let next_w = writes.get(wi).map_or(CYCLES_PER_FRAME, |x| ((x.0 - base) as u32).min(CYCLES_PER_FRAME - 1));
            let next_l = lands.get(li).filter(|l| l.0 == f).map_or(CYCLES_PER_FRAME, |l| l.1.max(at));
            let to = next_w.min(next_l).min((at / SLICE + 1) * SLICE).min(CYCLES_PER_FRAME);
            sid.clock_voices(to - at);
            at = to;
            let now = start + at as u64;
            for v in 0..3 {
                let y = paths[v].run(sid.voice_out(v));
                if let Some(o) = open[v].as_mut() {
                    let r = |k: usize| regs[v * 7 + k];
                    o.trace.push(Slice { at: (now - o.start) as u32, env: sid.env(v), ctl: r(4), freq: u16::from_le_bytes([r(0), r(1)]),
                                         pw: u16::from_le_bytes([r(2), r(3) & 0x0f]), y });
                    if now >= o.end {
                        let w = open[v].take().unwrap();
                        judge(w, &mut out);
                    }
                }
            }
        }
    }
    for v in 0..3 {
        if let Some(w) = open[v].take() {
            judge(w, &mut out);
        }
    }
    Ok(out)
}
