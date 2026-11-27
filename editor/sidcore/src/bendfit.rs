//! Fitting bend dots to a played pitch wheel: a take's wheel, as the composer heard it, becomes
//! `CMD_BND` dots on its pattern's rows -- one at each turn of the pull, and between those as few
//! as keep every line within the tolerance (`TOLERANCE`) of what was played. A line is taken
//! straight in pitch, as the clip editor draws it. The wheel is a list of (row, semitones)
//! samples, a row being a step of the pattern and its fraction the frames into it, each value
//! holding until the next.
//!
//! The rest zone and the turn rule are still to be tuned on a pianist's takes, which is why they
//! are constants here and not settings.

/// A wheel this near its centre, in semitones, is at rest: three cents, where a spring-loaded
/// wheel lets go a value or two off its middle.
pub const REST: f32 = 0.03;

/// The tolerance a take's dots are first fitted with, in cents.
pub const TOLERANCE: f32 = 10.0;

/// The wheel at `p`: the last sample at or before it, the first where none is, and a value at rest
/// taken as its centre.
fn held(samples: &[(f64, f32)], p: f64) -> f32 {
    let i = samples.partition_point(|s| s.0 <= p);
    let v = if i > 0 { samples[i - 1].1 } else { samples.first().map_or(0.0, |s| s.1) };
    if v.abs() < REST { 0.0 } else { v }
}

/// Whether a straight line from (`d`, `vd`) to (`k`, `vk`) keeps within `tol` semitones of the wheel
/// at every sample after `d` up to `k`, and at every row boundary there -- where the wheel stood still
/// between messages, only the boundary shows it.
fn fits(samples: &[(f64, f32)], d: u32, vd: f32, k: u32, vk: f32, tol: f32) -> bool {
    let line = |p: f64| vd + (vk - vd) * ((p - d as f64) / (k - d) as f64) as f32;
    let lo = samples.partition_point(|s| s.0 <= d as f64);
    let hi = samples.partition_point(|s| s.0 <= k as f64);
    samples[lo..hi].iter().all(|s| (line(s.0) - if s.1.abs() < REST { 0.0 } else { s.1 }).abs() <= tol)
        && (d + 1..=k).all(|r| (line(r as f64) - held(samples, r as f64)).abs() <= tol)
}

/// The turns of the wheel between rows `a` and `b`, each where it first reaches its furthest before
/// going back by more than `tol`: (position, value). A smaller turn is the line's to cover.
fn turns(samples: &[(f64, f32)], a: u32, b: u32, start: f32, tol: f32) -> Vec<(f64, f32)> {
    let (mut out, mut ext, mut dir) = (Vec::new(), (a as f64, start), 0i8);
    for &(p, v) in samples.iter().filter(|s| s.0 > a as f64 && s.0 < b as f64) {
        let v = if v.abs() < REST { 0.0 } else { v };
        match dir {
            0 if v > start + tol => (dir, ext) = (1, (p, v)),
            0 if v < start - tol => (dir, ext) = (-1, (p, v)),
            1 if v > ext.1 => ext = (p, v),
            -1 if v < ext.1 => ext = (p, v),
            1 if v < ext.1 - tol => {
                out.push(ext);
                (dir, ext) = (-1, (p, v));
            }
            -1 if v > ext.1 + tol => {
                out.push(ext);
                (dir, ext) = (1, (p, v));
            }
            _ => {}
        }
    }
    out
}

/// The dots one stretch wants, as (row, semitones), rounded to the 256ths a dot stores: the line
/// leaves row `from.0` at `from.1` -- a note's own row at 0, or a dot kept -- and runs to row `to`,
/// where it ends on `end` if that is given (a dot kept, which is not returned) or else is cut, by the
/// next note or the pattern's end, at whatever the wheel did. Every turn of the wheel is a dot, and
/// between them the fewest that keep each line within `tolerance` cents of what was played.
pub fn fit(samples: &[(f64, f32)], from: (u32, f32), to: u32, end: Option<f32>, tolerance: f32) -> Vec<(u32, f32)> {
    let tol = tolerance.max(0.1) / 100.0;
    let last = if end.is_some() { to } else { to.saturating_sub(1) };
    if last <= from.0 {
        return Vec::new();
    }
    // The points every line must pass: each turn on its nearest row -- owed, on the lines either
    // side of it, how far moving it there put it off the wheel -- and the end.
    let mut pins: Vec<(u32, f32, f32)> = Vec::new();
    for (p, v) in turns(samples, from.0, last, from.1, tol) {
        // between rows, the row after where the wheel still holds the turn there, so the line
        // does not arrive before the wheel did; else the nearer
        let after = (p.ceil() as u32).clamp(from.0 + 1, last);
        let r = if (held(samples, after as f64) - v).abs() <= tol { after } else { (p.round() as u32).clamp(from.0 + 1, last) };
        if end.is_some() && r == last {
            continue;
        }
        let slack = (v - held(samples, r as f64)).abs();
        match pins.last_mut() {
            Some(q) if q.0 == r => {
                if (v - from.1).abs() > (q.1 - from.1).abs() {
                    *q = (r, v, slack);
                }
            }
            _ => pins.push((r, v, slack)),
        }
    }
    // ...the end being, where none is kept, where the wheel comes to rest for the rest of the stretch
    pins.push(match end {
        Some(v) => (to, v, 0.0),
        None => {
            let v = held(samples, last as f64);
            let still = |r: u32| {
                (held(samples, r as f64) - v).abs() < REST
                    && samples.iter().filter(|s| s.0 >= r as f64 && s.0 <= last as f64)
                        .all(|s| ((if s.1.abs() < REST { 0.0 } else { s.1 }) - v).abs() < REST)
            };
            let from_row = pins.last().map_or(from.0, |p| p.0) + 1;
            ((from_row..=last).find(|&r| still(r)).unwrap_or(last), v, 0.0)
        }
    });
    // Each line runs as far as it may within the tolerance, to the wheel where it stops; a single
    // step is as short as a line gets.
    let (mut out, mut at, mut owed) = (Vec::new(), from, 0.0f32);
    for &(r, v, slack) in &pins {
        while at.0 < r {
            if at.0 + 1 == r || fits(samples, at.0, at.1, r, v, tol + slack.max(owed)) {
                at = (r, v);
                out.push(at);
                break;
            }
            let mut k = at.0 + 1;
            while k + 1 < r && fits(samples, at.0, at.1, k + 1, held(samples, (k + 1) as f64), tol + owed) {
                k += 1;
            }
            at = (k, held(samples, k as f64));
            out.push(at);
            owed = 0.0;
        }
        owed = slack;
    }
    // the kept end is the caller's
    if end.is_some() {
        out.pop();
    }
    // a dot on a flat line between two of its own value changes nothing, nor one the free end
    // holds at where it was
    let mut kept: Vec<(u32, f32)> = Vec::new();
    for (j, &d) in out.iter().enumerate() {
        let before = kept.last().map_or(from.1, |k| k.1);
        let after = out.get(j + 1).map(|n| n.1).or(end);
        if !(d.1 == before && after.is_none_or(|a| a == d.1)) {
            kept.push(d);
        }
    }
    kept.into_iter().map(|(r, v)| (r, (v * 256.0).round() / 256.0)).collect()
}

/// The semitones above its key a note struck on `row` is written at: the wheel there, to the
/// nearest one. A struck note starts at its own pitch, so one struck under a held wheel is written
/// at the pitch that sounds, and its lines are measured from it (`from_sounding`).
pub fn sounding(samples: &[(f64, f32)], row: u32) -> i32 {
    held(samples, row as f64).round() as i32
}

/// The wheel as the lines of a note struck on `row` take it: from the pitch it is written at.
fn from_sounding(samples: &[(f64, f32)], row: u32) -> std::borrow::Cow<'_, [(f64, f32)]> {
    match sounding(samples, row) {
        0 => std::borrow::Cow::Borrowed(samples),
        k => std::borrow::Cow::Owned(samples.iter().map(|&(p, v)| (p, v - k as f32)).collect()),
    }
}

/// Every dot a take's pattern wants: its notes strike or tie on `resets`, in order, where the pitch
/// restarts and a line leaves at 0 from the pitch the note is written at; the pattern runs `len`
/// rows. Nothing before its first note bends.
pub fn fit_pattern(samples: &[(f64, f32)], resets: &[u32], len: u32, tolerance: f32) -> Vec<(u32, f32)> {
    let mut out = Vec::new();
    for (i, &r) in resets.iter().enumerate() {
        out.extend(fit(&from_sounding(samples, r), (r, 0.0), resets.get(i + 1).copied().unwrap_or(len), None, tolerance));
    }
    out
}

/// The dots between two kept ones, fitted again at `tolerance`: from (`a`, `va`) to (`b`, `vb`). The
/// pattern's notes before `b` are struck or tied on `resets`: those between the two start their
/// lines again at 0, and the last at or before `a` says which pitch `va` is measured from.
pub fn refit(samples: &[(f64, f32)], resets: &[u32], (a, va): (u32, f32), (b, vb): (u32, f32), tolerance: f32) -> Vec<(u32, f32)> {
    let inner: Vec<u32> = resets.iter().copied().filter(|&r| r > a && r < b).collect();
    let mut out = Vec::new();
    let (mut from, mut base) = ((a, va), resets.iter().copied().filter(|&r| r <= a).last());
    for &r in &inner {
        out.extend(fit(&base.map_or(samples.into(), |n| from_sounding(samples, n)), from, r, None, tolerance));
        (from, base) = ((r, 0.0), Some(r));
    }
    out.extend(fit(&base.map_or(samples.into(), |n| from_sounding(samples, n)), from, b, Some(vb), tolerance));
    out
}

