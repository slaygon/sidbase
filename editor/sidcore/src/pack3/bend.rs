//! CMD_BND, a pitch-bend breakpoint (`crate::cmds::BND`), lowered to the player's `c_bend`.
//!
//! A breakpoint is the pitch at its step: whole semitones from the note sounding there, plus
//! 1/256ths of one. Two in a row are joined by a line, and the step a line leaves from gets a
//! `c_bend` row naming a rate and the frequency the line ends on -- both worked out here, per
//! placement, from the notes the song plays there, so nothing stored goes stale when a note moves
//! or a clip is transposed. The player's slide lands on that frequency whatever the frame rule and
//! holds it, so the rate decides only when a line arrives; it is estimated from the ticks between
//! the two ends, a frame early rather than late.
//!
//! A line crosses a gate-off, a clip edge and a gap -- the release bends too. A note starting
//! strictly inside a line cuts it, because a struck note re-inits the pitch and a tie snaps it: a
//! line may end on a note's own step, never pass one. A note's first line leaves from the note's
//! own step, an implicit breakpoint there, which is a second command row on that step when the
//! step already carries a command.

use std::collections::HashMap;

use super::{is_note, Entry};

/// How the player plays a line, and what stops a portamento where the pitch then holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// `c_bend`: the rate, and the frequency the line lands on.
    Bend { rate: u16, freq: u16 },
    /// `c_fx` 2 (up) or 6 (down): a portamento at the rate.
    Porta { up: bool, rate: u16 },
    /// `c_fxreset`, where a portamento's line ends and nothing else stops it.
    Stop,
    /// `c_bendpu` / `c_bendpd` (Bend lines: Pitch): `pitch_walk` from `step` and `k` over `calls`
    /// calls, the last snapping onto `freq`.
    Pitch { up: bool, step: u16, k: u16, freq: u16, calls: u8 },
    /// `c_bendl` (Layered pitch): the line as an offset of its own, which the player adds at the
    /// register write -- the rate, 16.8 and signed, added every call but a tick's own; the offset it
    /// lands on, from the frequency the voice has under the line; and its calls, the last of which
    /// snaps onto that offset.
    Layered { rate: i32, off: u16, calls: u16 },
}

/// `(voice, absolute tick)` -> the row every step a line leaves from, or a portamento stops on, gets.
pub type Lines = HashMap<(usize, u32), Line>;

/// `(voice, the tick a line leaves)` -> the effect calls it gets, and the frequency the voice is on
/// when it first moves (`image::build_caps`'s probe run).
pub type Measured = HashMap<(usize, u32), (u32, Option<u16>)>;

/// How far a breakpoint on step `j` of these steps may bend, in 256ths of a semitone from the note
/// sounding there: the values whose pitch the frequency register holds, among what a point can
/// store. A line lands from any distance within it, so a composer is held to nothing narrower,
/// and a drag stops at this bound. The steps as `view` takes them, played at transpose `tr`;
/// `None` where no note sounds at `j`.
pub fn reach(st: &[u8], cl: &[u8], tr: u8, ftab: &[u32], top: usize, j: usize) -> Option<(i32, i32)> {
    let mut evs = Vec::new();
    events(st, cl, tr, 0, &mut evs);
    let note = evs.iter().filter_map(|e| match *e { Ev::Note { t, note, .. } if t <= j as u32 => Some(note), _ => None }).last()?;
    // a point's frequency rises with its value: the first value whose word rounds to 1 or more,
    // the last under one past $ffff
    let f = |v: i32| target_f(ftab, top, note, v);
    let first = |ok: &dyn Fn(i32) -> bool| {
        let (mut a, mut b) = (-128 * 256, 128 * 256);
        while a < b {
            let m = a + (b - a) / 2;
            if ok(m) { b = m } else { a = m + 1 }
        }
        a
    };
    let (a, b) = (first(&|v| f(v) >= 0.5), first(&|v| f(v) >= 65535.5) - 1);
    (a <= b).then_some((a, b))
}

/// The steps of the glide notes a line lands on, on the note's own step and its own pitch: there
/// the line is the note's slide and the glide's own never moves, so a tie plays the same and says
/// what plays. A line landing off the note's pitch leaves the glide a slide home
/// to make, and is left out. The steps as `reach` takes them.
pub fn glides_landed_on(st: &[u8], cl: &[u8], tr: u8, ftab: &[u32], top: usize) -> Vec<usize> {
    let mut evs = Vec::new();
    events(st, cl, tr, 0, &mut evs);
    let segs = walk(&evs, ftab, top);
    evs.iter()
        .filter_map(|e| match *e {
            Ev::Note { t, note, resets: false, .. } if segs.iter().any(|s| s.to == t && s.tq == ftab[note as usize & 127] as u16) => Some(t as usize),
            _ => None,
        })
        .collect()
}

/// The frequency a breakpoint names: `note` plus `val` 1/256ths of a semitone. Between two notes
/// of the song's own table where both are in it, so a whole-semitone bend lands exactly on the
/// note it reaches; past either end, equal temperament from the note itself.
pub fn target(ftab: &[u32], top: usize, note: u8, val: i32) -> u16 {
    target_f(ftab, top, note, val).round().clamp(1.0, 65535.0) as u16
}

/// `target` before it is rounded into the register, which says where the register runs out.
fn target_f(ftab: &[u32], top: usize, note: u8, val: i32) -> f64 {
    let k = note as i32 + val.div_euclid(256);
    let frac = val.rem_euclid(256) as f64 / 256.0;
    let at = |k: i32| (1..=top as i32).contains(&k).then(|| ftab[k as usize] as f64);
    match (at(k), at(k + 1)) {
        (Some(a), _) if frac == 0.0 => a,
        (Some(a), Some(b)) => a * (b / a).powf(frac),
        _ => ftab[note as usize & 127] as f64 * 2f64.powf(val as f64 / 3072.0),
    }
}

enum Ev {
    Note { t: u32, note: u8, resets: bool, tie: bool },
    Point { t: u32, val: i32 },
}

/// A stretch of steps' notes and breakpoints, in time order (a note before a breakpoint on its
/// step), at absolute ticks from `t0` and transposed by `tr`.
fn events(st: &[u8], cl: &[u8], tr: u8, t0: u32, evs: &mut Vec<Ev>) {
    for i in 0..st.len() / 4 {
        let t = t0 + i as u32;
        let (nt, fl) = (st[4 * i], st[4 * i + 1]);
        if is_note(nt) {
            let note = if fl & 0x40 != 0 { nt } else { nt.wrapping_add(tr) };
            // a glide ($10 without a tie's $80) is still sliding from the old pitch
            evs.push(Ev::Note { t, note, resets: fl & 0x80 != 0 || fl & 0x10 == 0, tie: fl & 0x80 != 0 });
        }
        if cl.get(3 * i) == Some(&crate::cmds::BND) {
            evs.push(Ev::Point { t, val: (cl[3 * i + 1] as i8 as i32) * 256 + cl[3 * i + 2] as i32 });
        }
    }
}

/// A line as the player slides it: it leaves `from` at frequency `fq` -- on a note's own step when
/// `on_note`, a plain struck one when `trig` -- and lands on `tq` by `to`, the breakpoint it runs
/// to: `end_val` from `end_note`, which a note struck there (not tied) cuts when `cut`. `fq == tq`
/// is a flat one. `base` is the frequency the note it runs on leaves the voice at (`sets`), which
/// Layered pitch measures the line's offset from.
struct Seg {
    from: u32,
    fq: u16,
    on_note: bool,
    trig: bool,
    to: u32,
    tq: u16,
    end_note: u8,
    end_val: i32,
    cut: bool,
    base: u16,
}

/// The lines a voice's events make. A breakpoint with no note before it starts none and ends none.
fn walk(evs: &[Ev], ftab: &[u32], top: usize) -> Vec<Seg> {
    walk_at(evs, ftab, top).0
}

/// `walk`, and where the voice is as each note's step begins, one per note in order: what a glide
/// slides from, which is where the voice is and not the note before it -- a line landing on the
/// glide's own step, or one that landed before it, left it somewhere else (a line drawn down to a
/// glide note, say, and a second one back up from the note before, on one voice).
fn walk_at(evs: &[Ev], ftab: &[u32], top: usize) -> (Vec<Seg>, Vec<u16>) {
    let word = |n: u8| ftab[n as usize & 127] as u16;
    let mut segs = Vec::new();
    let mut starts = Vec::new();
    let mut note: Option<u8> = None;
    // Where the voice is: a struck or tied note's own frequency, where a line landed, and past a
    // glide's step the glide's note, its slide taken to arrive as `view` draws it.
    let mut cur: Option<u16> = None;
    // The frequency the latest note leaves the voice at: its own, or for a glide where it was.
    let mut sets = 0u16;
    let mut glides = false;
    // Where the next line leaves from: (tick, the frequency it leaves at, on a note's own step, on
    // a plain struck one's, the note's `sets`).
    let mut from: Option<(u32, u16, bool, bool, u16)> = None;
    for k in 0..evs.len() {
        match evs[k] {
            Ev::Note { t, note: nn, resets, tie } => {
                let own = word(nn);
                sets = if resets { own } else { cur.unwrap_or(own) };
                glides = !resets;
                starts.push(sets);
                cur = Some(own);
                note = Some(nn);
                match evs.get(k + 1) {
                    // a breakpoint on this step: the line in ends there, and the line out leaves it
                    Some(&Ev::Point { t: pt, .. }) if pt == t => {}
                    Some(Ev::Point { .. }) => from = Some((t, sets, true, resets && !tie, sets)),
                    _ => from = None,
                }
            }
            Ev::Point { t, val } => {
                let Some(nn) = note else { continue };
                let to = target(ftab, top, nn, val);
                let landed = from.is_some();
                if let Some((ft, fq, on_note, trig, base)) = from {
                    let cut = k > 0 && matches!(evs[k - 1], Ev::Note { t: nt, tie: false, .. } if nt == t);
                    segs.push(Seg { from: ft, fq, on_note, trig, to: t, tq: to, end_note: nn, end_val: val, cut, base });
                }
                let on_note = k > 0 && matches!(evs[k - 1], Ev::Note { t: nt, .. } if nt == t);
                let trig = k > 0 && matches!(evs[k - 1], Ev::Note { t: nt, resets: true, tie: false, .. } if nt == t);
                // a glide re-inits nothing: a line landing on its step leaves the voice where it landed
                if on_note && glides && landed {
                    sets = to;
                    if let Some(s) = starts.last_mut() {
                        *s = to;
                    }
                }
                from = Some((t, if on_note { sets } else { to }, on_note, trig, sets));
                cur = Some(if on_note { word(nn) } else { to });
            }
        }
    }
    (segs, starts)
}

/// A line lowered: voice `v`'s slide from the tick it leaves to the one it lands by, from the
/// frequency the packer has it leave at -- what `image::build_caps` measures a probe run against.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub v: usize,
    pub from: u32,
    pub to: u32,
    pub fq: u16,
}

/// A portamento that plays line `s` from `fq` over `calls` effect calls -- `(up, rate)` -- where one
/// lands nearer the line's end than the end point's neighbour does: the point is the nearest one
/// to where it lands, which is what a point converted from a slide says, and all a point can say.
fn portamento(ftab: &[u32], top: usize, fq: u16, s: &Seg, calls: u32) -> Option<(bool, u16)> {
    let (d, n) = (s.tq as i64 - fq as i64, calls as i64);
    let rate = (d.abs() + n / 2) / n;
    let land = fq as i64 + d.signum() * rate * n;
    let beside = target(ftab, top, s.end_note, s.end_val + if land > s.tq as i64 { 1 } else { -1 }) as i64;
    ((1..=0x7fff).contains(&rate) && (1..=0xffff).contains(&land) && 2 * (land - s.tq as i64).abs() <= (beside - s.tq as i64).abs())
        .then_some((d > 0, rate as u16))
}

/// The pitch code path's walk exactly as `bendp_up` / `bendp_dn` run it (player3.s): the register
/// and its fraction byte as one 24-bit value, the step (8.8) added every call -- taken, going down --
/// and `k` added to the step on a call whose add carries out of the register's low byte (taken
/// from it on a borrow). Pushes the register after each call, the last one where the walk got
/// to, which the player then snaps onto the line's end. False where the step would leave 16 bits
/// or the register run past either end, both of which the player wraps -- and a search needs that
/// read as "too far", since a wrapped register reads as one that never got there.
pub fn pitch_walk(f0: u16, up: bool, step: u16, k: u16, calls: u32, out: &mut Vec<u16>) -> bool {
    let (mut acc, mut st) = ((f0 as u32) << 8, step as i32);
    for _ in 0..calls {
        let next = if up { acc + st as u32 } else { acc.wrapping_sub(st as u32) };
        if next > 0xff_ffff {
            return false;
        }
        if next >> 16 != acc >> 16 {
            st += if up { k as i32 } else { -(k as i32) };
            if !(0..=0xffff).contains(&st) {
                return false;
            }
        }
        acc = next;
        out.push((acc >> 8) as u16);
    }
    true
}

/// Cents in one unit of a natural log.
const CENTS: f64 = 1200.0 / std::f64::consts::LN_2;

/// How far from straight in pitch a line may stray on the pitch code path where the slide in
/// frequency would stray less (a short line): under it the two are one line to the ear, and one
/// code path serves the song.
const PITCH_TOL: f64 = 3.0;

/// The most the pitch code path's walk may end from the line's end, in cents: the jump its snap
/// makes.
/// A walk the carries cannot steer closer -- one whose step would have to pass 16 bits to get
/// there -- would end its line on a jump however straight the rest, which a slide in frequency
/// never does.
const PITCH_MISS: f64 = 6.0;

/// The farthest `path` -- the register after each call -- strays from the straight pitch line from
/// `f0` to `tq`, in cents: call i against i/n of the way. Stops counting at `cap`.
pub fn stray(f0: u16, tq: u16, path: &[u16], cap: f64) -> f64 {
    let (n, span) = (path.len() as f64, (tq as f64 / f0 as f64).ln());
    let mut worst = 0.0f64;
    for (i, &f) in path.iter().enumerate() {
        let d = ((f.max(1) as f64 / f0 as f64).ln() - span * (i + 1) as f64 / n).abs() * CENTS;
        if d > worst {
            worst = d;
            if worst >= cap {
                break;
            }
        }
    }
    worst
}

/// The step and K that play a line from `f0` to `tq` over `calls` calls straight in pitch, and how
/// far that walk strays (`stray`, its last call before the snap included) -- the pair straying
/// least of those tried, where it strays less than `cap` and its last call ends within
/// `PITCH_MISS` of `tq`. A constant ratio a call is a step
/// proportional to the frequency, so through one 256-unit piece the step is the chord's slope at
/// the piece's middle, and K is the growth from one piece's middle to the next. Both are then
/// searched over the exact walk, because the carries quantise them: K over a few units and a few
/// tenths of a percent, and for each the step by bisection to the least that reaches `tq`, then
/// the six either side, since the end is a staircase in the step and the stray is not monotone
/// along it.
pub fn pitch_line(f0: u16, tq: u16, calls: u32, cap: f64) -> Option<(u16, u16, f64)> {
    if !(2..=255).contains(&calls) || f0 == tq || f0 == 0 {
        return None;
    }
    let up = tq > f0;
    let r = (tq as f64 / f0 as f64).ln() / calls as f64;
    let c = if up { r.exp() - 1.0 } else { 1.0 - r.exp() };
    let piece = ((if up { f0 } else { f0 - 1 }) & 0xff00) as f64;
    let (s0, k0) = (c * (piece + 128.0) * 256.0, c * 65536.0);
    if !(0.5..65535.5).contains(&s0) || k0 > 65535.0 {
        return None;
    }
    let mut ks: Vec<u16> = (-6..=6).map(|j: i32| (k0 * (1.0 + j as f64 / 200.0)).round())
        .chain((-3..=3).map(|d: i32| k0.round() + d as f64))
        .filter(|k| (0.0..=65535.0).contains(k))
        .map(|k| k as u16)
        .collect();
    ks.sort_unstable();
    ks.dedup();
    let mut path = Vec::with_capacity(calls as usize);
    let mut best: Option<(u16, u16, f64)> = None;
    for k in ks {
        // a bigger step reaches no less far, and carries no later; a walk that breaks went too far
        let mut far = |st: u32| {
            path.clear();
            !pitch_walk(f0, up, st as u16, k, calls, &mut path) || if up { path[path.len() - 1] >= tq } else { path[path.len() - 1] <= tq }
        };
        let (mut lo, mut hi) = (1u32, 0xffffu32);
        while lo < hi {
            let m = (lo + hi) / 2;
            if far(m) { hi = m } else { lo = m + 1 }
        }
        for st in lo.saturating_sub(6).max(1)..=(lo + 6).min(0xffff) {
            path.clear();
            if !pitch_walk(f0, up, st as u16, k, calls, &mut path)
                || (path[path.len() - 1] as f64 / tq as f64).ln().abs() * CENTS > PITCH_MISS {
                continue;
            }
            let bound = best.map_or(cap, |b| b.2.min(cap));
            let d = stray(f0, tq, &path, bound);
            if d < bound {
                best = Some((st as u16, k, d));
            }
        }
    }
    best
}

/// Every voice's lines. A breakpoint that starts no line -- the last of its run, or the far end of
/// a flat one -- is taken off its step, so it costs the stream nothing. `tick_len` is the frames in
/// an absolute tick; `rt_skip0` says the effect also runs on a tick's own frame.
///
/// A line's rate is its distance over the effect calls it gets: `measured` where a probe run of the
/// image counted them (`image::build_caps`), else worked out from the tick lengths -- which cannot
/// see the frames the player skips, so such a line lands early or short. `probe` rates every line
/// one unit a call instead, so that no line lands inside its span and the run can count it all.
///
/// A line a portamento plays is played by one (`portamento`): it is how an imported slide came in,
/// and its end point can only say where one landed to within a point's precision, which a bend
/// line would land on instead. A struck note or the next line stops it, and where neither does, a
/// `c_fxreset` row on its end's step. Under `late` (FX_LATE) its first call goes to the late start.
/// A line leaves from where the voice is: where the line before it landed, until a note re-inits
/// the pitch, and after one where the probe run found it.
///
/// Under `pitch` (the song's Bend lines at Pitch) a line plays on the pitch code path wherever that
/// holds it at least as straight in pitch as the slide in frequency would, or within `PITCH_TOL` of
/// straight -- before a portamento can take it -- and falls back as above where it cannot: over
/// 255 calls, a step past 16 bits, or a walk the carries cannot steer onto its end.
///
/// Under `layered` (the song's Layered pitch) every line is a `Line::Layered`, imported slides' dots
/// and `pitch`'s lines included, and none is measured: its walk takes a step on every call but a
/// tick's own whatever the frame rule, so the tick lengths count its calls exactly.
pub(super) fn lower(entries: &mut [Vec<Entry>; 3], ftab: &[u32], top: usize, tick_len: &dyn Fn(u32) -> u32,
                    rt_skip0: bool, late: bool, probe: bool, measured: Option<&Measured>, pitch: bool,
                    layered: bool) -> Result<(Lines, Vec<Span>), String> {
    let mut lines = Lines::new();
    let mut spans = Vec::new();
    // one search per distinct line: a clip placed again plays the same lines
    let mut pitched_at: HashMap<(u16, u16, u32), Option<(u16, u16, f64)>> = HashMap::new();
    // The frames the effect runs between two ticks by the song's own tick lengths: every one but
    // the tick's own under RT_SKIP 1, and not the note's first when the line leaves a note's own
    // step (its wave row sets the frequency there).
    let frames = |a: u32, b: u32, on_note: bool| -> u32 {
        let f: u32 = (a..b).map(|t| tick_len(t) - if rt_skip0 { 0 } else { 1 }).sum();
        f.saturating_sub(on_note as u32).max(1)
    };
    for v in 0..3 {
        let mut evs = Vec::new();
        for e in &entries[v] {
            events(&e.st, &e.cl, e.tr, e.t0, &mut evs);
        }
        // A breakpoint with no note before it on the voice bends nothing, and is lowered to nothing
        // below with the rest that start no line: the clip editor shows it, so refusing the song
        // for it would only stop the preview.
        let segs = walk(&evs, ftab, top);
        let segs: Vec<&Seg> = segs.iter().filter(|s| s.fq != s.tq).collect();
        let struck: Vec<(u32, bool)> = evs.iter().filter_map(|e| match *e { Ev::Note { t, resets, .. } => Some((t, resets)), _ => None }).collect();
        // Whether the pitch is put somewhere else between ticks `a` and `b`: by a note struck or
        // tied there, or by a glide's own slide, which runs only where no line leaves the glide's
        // step -- one strictly between. A glide on `a` or `b` is a line's, and starts from it.
        let reinit = |a: u32, b: u32| struck.iter().any(|&(n, resets)| (a..=b).contains(&n) && (resets || (a < n && n < b)));
        // Where the line before ended: its tick, its frequency, and whether it moved at all -- one the
        // measurement gave no call (a click's fixed pitches over its whole span) leaves the voice
        // where the song put it, which the measurement saw.
        let mut landed: Option<(u32, u16, bool)> = None;
        for (k, s) in segs.iter().enumerate() {
            if layered {
                // Each line lands on its end exactly, so the next leaves from there (`s.fq`). The
                // rate is rounded to the nearest 256th: the walk ends within `calls`/512 units of
                // the end, and the last call's snap takes the rest.
                let calls = (s.from..s.to).map(|t| tick_len(t) - 1).sum::<u32>().clamp(1, 0xffff) as i64;
                let num = (s.tq as i64 - s.fq as i64) * 256;
                let rate = num.signum() * ((num.abs() + calls / 2) / calls);
                lines.insert((v, s.from), Line::Layered {
                    rate: rate.clamp(-0x7f_ffff, 0x7f_ffff) as i32,
                    off: s.tq.wrapping_sub(s.base),
                    calls: calls as u16,
                });
                continue;
            }
            let measured_line = measured.and_then(|m| m.get(&(v, s.from)).copied());
            let (calls, start) = measured_line.unwrap_or_else(|| (frames(s.from, s.to, s.on_note), None));
            let calls = calls.max(1);
            let fq = match landed {
                Some((t, f, moved)) if !reinit(t, s.from) && (moved || start.is_none()) => f,
                _ => start.unwrap_or(s.fq),
            };
            let dist = (fq as i32 - s.tq as i32).unsigned_abs();
            // FX_LATE's late start costs a portamento its first call, except on a plain struck
            // note's step, where the trigger takes the late bit off at once (`.cclr3`)
            let pcalls = calls - (late && !s.trig) as u32;
            // where a portamento lands: off its point by up to half a 256th of a semitone, and the
            // next line leaves from there unless a note is struck first
            let land = |up: bool, rate: u16| fq as i32 + if up { 1 } else { -1 } * rate as i32 * pcalls as i32;
            // The probe's line must not land inside its span, and a line after a crawling one leaves
            // from wherever that one got to, not from where the song has it leave -- so no target
            // worked out from the song is safe. $8000 is: a crawl reaches it only from a voice sitting
            // within a line's length of it.
            let pitched = (pitch && !probe && (2..=255).contains(&calls)).then(|| {
                *pitched_at.entry((fq, s.tq, calls)).or_insert_with(|| {
                    // what the line strays in frequency, at the rate a bend line would take
                    let rate = dist.div_ceil(calls);
                    let hz: Vec<u16> = (1..=calls).map(|i| (if s.tq > fq { fq as u32 + (rate * i).min(dist) } else { fq as u32 - (rate * i).min(dist) }) as u16).collect();
                    pitch_line(fq, s.tq, calls, stray(fq, s.tq, &hz, f64::MAX).max(PITCH_TOL))
                })
            }).flatten();
            let line = if probe {
                Line::Bend { rate: 1, freq: 0x8000 }
            } else if let Some((step, k, _)) = pitched {
                Line::Pitch { up: s.tq > fq, step, k, freq: s.tq, calls: calls as u8 }
            } else if let Some((up, rate)) = (pcalls > 0).then(|| portamento(ftab, top, fq, s, pcalls)).flatten() {
                Line::Porta { up, rate }
            } else {
                Line::Bend { rate: dist.div_ceil(calls).clamp(1, 0x7fff) as u16, freq: s.tq }
            };
            landed = Some((s.to, match line {
                Line::Porta { up, rate } => {
                    if !s.cut && segs.get(k + 1).is_none_or(|n| n.from != s.to) {
                        lines.insert((v, s.to), Line::Stop);
                    }
                    land(up, rate) as u16
                }
                _ => s.tq,
            }, measured_line.is_none_or(|(n, _)| n > 0)));
            lines.insert((v, s.from), line);
            spans.push(Span { v, from: s.from, to: s.to, fq: s.fq });
        }
        // A stored breakpoint that starts no line comes off its step.
        for e in entries[v].iter_mut() {
            for i in 0..e.cl.len() / 3 {
                if e.cl[3 * i] == crate::cmds::BND && !lines.contains_key(&(v, e.t0 + i as u32)) {
                    e.cl[3 * i..3 * i + 3].fill(0);
                }
            }
        }
    }
    Ok((lines, spans))
}

/// A stretch of a clip as the clip editor draws it: from a note's start to the next note's, in
/// that note's own frame, and the line the voice's pitch follows through it as (step, semitones)
/// vertices -- the lines `lower` plays, sampled evenly in frequency, which is how a slide moves.
/// `arrive` is where an imported glide's own slide lands, where one plays.
pub struct Stretch {
    pub from: usize,
    pub to: usize,
    pub line: Vec<(f64, f32)>,
    pub arrive: Option<f64>,
}

/// One clip's steps as the lane draws them, at the pattern's own pitch. `glide(step)` is where a
/// glide note starting on that step arrives, in steps, by its own rate -- which plays unless a
/// breakpoint follows it before the next note, in which case the line from its step replaces it.
/// `measured(step)` is the slide the player played from that step, where a run has measured one
/// (`crate::slides`): a glide drawn from it lands where it landed, and a portamento or tone
/// portamento -- which only a measurement can draw -- runs as it ran. Steps before the clip's
/// first note have no frame to be drawn in and make no stretch. `pitch` is the song's Bend lines
/// at Pitch: a line is then drawn straight in pitch, as the pitch code path plays it -- every line,
/// the few `lower` leaves on the frequency code path included, which a view with no call counts
/// cannot tell.
pub fn view<'a>(st: &[u8], cl: &[u8], ftab: &[u32], top: usize, glide: &dyn Fn(usize) -> Option<f64>,
                measured: &dyn Fn(usize) -> Option<&'a crate::slides::Slide>, pitch: bool) -> Vec<Stretch> {
    use crate::slides::Kind;
    let mut evs = Vec::new();
    events(st, cl, 0, 0, &mut evs);
    let (segs, starts) = walk_at(&evs, ftab, top);
    let word = |n: u8| ftab[n as usize & 127] as f64;
    let notes: Vec<(u32, u8, bool)> = evs.iter()
        .filter_map(|e| match *e { Ev::Note { t, note, resets, .. } => Some((t, note, resets)), _ => None })
        .collect();
    let steps = (st.len() / 4) as u32;
    let mut out = Vec::new();
    for (k, &(t, nn, resets)) in notes.iter().enumerate() {
        let end = notes.get(k + 1).map_or(steps, |n| n.0);
        let base = word(nn);
        let sem = |f: f64| (12.0 * (f / base).log2()) as f32;
        let mine: Vec<&Seg> = segs.iter().filter(|s| s.from >= t && s.from < end).collect();
        let mut line: Vec<(f64, f32)> = Vec::new();
        let mut arrive = None;
        let slide = |line: &mut Vec<(f64, f32)>, (x0, f0): (f64, f64), (x1, f1): (f64, f64)| {
            for i in 0..=8 {
                let u = i as f64 / 8.0;
                line.push((x0 + (x1 - x0) * u, sem(f0 + (f1 - f0) * u)));
            }
        };
        // Where a glide finds the voice (`walk_at`): the note before it, or where a line left it.
        let old = k.checked_sub(1).map(|_| starts[k] as f64);
        let mut cur = base;
        let lifted = |line: &Vec<(f64, f32)>| base * 2f64.powf(line.last().map_or(0.0, |v| v.1) as f64 / 12.0);
        let mglide = (!resets).then(|| measured(t as usize)).flatten().filter(|m| m.kind == Kind::Glide);
        // `glide` times the slide from the note before; one that starts elsewhere has as far to go
        // as that start, at the same rate a frame
        let glide_from = |f0: f64| glide(t as usize).map(|a| {
            let prev = word(notes[k - 1].1);
            if prev == base { a } else { a * (base - f0).abs() / (base - prev).abs() }
        });
        match (resets, mine.first().is_some_and(|s| s.from == t), old, old.and_then(glide_from)) {
            // a glide as the player played it, where it has been measured and no line replaces it
            (false, false, _, _) if mglide.is_some() => {
                let m = mglide.unwrap();
                line.extend(m.line.iter().map(|&(x, d)| (t as f64 + x, m.from_note + d)).take_while(|v| v.0 <= end as f64));
                arrive = m.landed.map(|l| t as f64 + l).filter(|&a| a <= end as f64);
                cur = lifted(&line);
            }
            // an imported glide sliding on its own rate from where it finds the voice -- nothing to
            // draw where that is already its note
            (false, false, Some(f0), Some(a)) if f0 != base => {
                let x1 = t as f64 + a;
                if x1 <= end as f64 {
                    slide(&mut line, (t as f64, f0), (x1, base));
                    arrive = Some(x1);
                } else {
                    let f1 = f0 + (base - f0) * (end - t) as f64 / a;
                    slide(&mut line, (t as f64, f0), (end as f64, f1));
                    cur = f1;
                }
            }
            (false, true, Some(f0), _) => line.push((t as f64, sem(f0))),
            _ => line.push((t as f64, 0.0)),
        }
        // The note's lines and its measured portamentos, in the order they leave: a portamento is
        // drawn from where the line stands, a tone portamento from where it measured itself
        // starting, against the note it slides to.
        let fx: Vec<(u32, &crate::slides::Slide)> = (t..end)
            .filter_map(|j| measured(j as usize).filter(|m| m.kind != Kind::Glide).map(|m| (j, m)))
            .collect();
        let hold = |line: &mut Vec<(f64, f32)>, at: u32, cur: f64| {
            if (at as f64) > line.last().map_or(t as f64, |v| v.0) {
                line.push((at as f64, sem(cur)));
            }
        };
        let (mut bi, mut fi) = (0, 0);
        while bi < mine.len() || fi < fx.len() {
            if fi < fx.len() && mine.get(bi).is_none_or(|s| fx[fi].0 < s.from) {
                let (j, m) = fx[fi];
                fi += 1;
                hold(&mut line, j, cur);
                let y0 = if m.kind == Kind::Porta { m.from_note } else { sem(cur) };
                line.extend(m.line.iter().skip(1).map(|&(x, d)| (j as f64 + x, y0 + d)).take_while(|v| v.0 <= end as f64));
                cur = lifted(&line);
            } else {
                let s = mine[bi];
                bi += 1;
                hold(&mut line, s.from, cur);
                // A portamento measured starting inside the line took the voice's one effect slot
                // there, and the packer times a line by the calls it gets (`Packed::bend_spans`): it
                // arrives where the portamento takes over, and is drawn so -- never on past it and
                // back. One starting on the line's own step played instead of it.
                let to = fx.get(fi).map_or(s.to, |f| f.0.clamp(s.from, s.to));
                if to == s.from {
                    continue;
                }
                if pitch {
                    let (y0, y1) = (sem(s.fq as f64), sem(s.tq as f64));
                    line.extend((0..=8).map(|i| (s.from as f64 + (to - s.from) as f64 * i as f64 / 8.0, y0 + (y1 - y0) * i as f32 / 8.0)));
                } else {
                    slide(&mut line, (s.from as f64, s.fq as f64), (to as f64, s.tq as f64));
                }
                cur = s.tq as f64;
            }
        }
        if line.last().is_some_and(|v| v.0 < end as f64) {
            line.push((end as f64, sem(cur)));
        }
        out.push(Stretch { from: t as usize, to: end as usize, line, arrive });
    }
    out
}

