//! CensorEd 1.7's vibrato ramp (its `vib_ramp`) simulated at pack time into curve rows whose
//! running sum is the offset sequence. The rule differs from its published statements in three
//! places, each checked against the 1.7 engine frame by frame: the falling flip is `>=`, the
//! speed ramps on the rising->falling flip and on a zero-speed rising frame only, and the cap
//! compares the whole byte 16.

use super::curve::Row;

pub struct Vib17Walk {
    /// The first entry is the frame after the note init; `offsets[preamble..]` repeats.
    pub offsets: Vec<i32>,
    pub preamble: usize,
    pub period: usize,
    pub stall: u8,
}

/// The ramp as a frame sequence, or `None` when byte 16 carries no amplitude (that instrument
/// is not on this rule). The future is a function of the finite state (lo, hi, dir, speed,
/// delay), so the walk must repeat and the first repeat gives an exact (preamble, period).
pub fn vib17(b16: u8, b17: u8, b18: u8, limit: usize) -> Result<Option<Vib17Walk>, String> {
    let amp = (b16 << 4) & 0xff;                   // IP_VAMP
    let ampb = !(b16 << 4) & 0xff;                 // IP_VAMPB
    let spd0 = if b17 != 0 { 0 } else { b16 & 0xf0 };   // IP_VSPD0: a delay folds it to 0
    let (cap, park, vinc) = (b16, b16 & 0xf0, b18);
    if amp == 0 {
        return Ok(None);
    }
    let (mut lo, mut hi): (u8, u8) = (0, 0);
    let (mut dr, mut sp) = (1u8, spd0);
    let mut dl = b17.wrapping_sub(1);
    let mut seen: std::collections::HashMap<(u8, u8, u8, u8, u8), usize> = std::collections::HashMap::new();
    let mut offs: Vec<i32> = Vec::new();
    let mut f = 0usize;
    while f < limit {
        let st = (lo, hi, dr, sp, dl);
        if let Some(&at) = seen.get(&st) {
            return Ok(Some(Vib17Walk { offsets: offs, preamble: at, period: f - at, stall: b17.wrapping_sub(1) }));
        }
        seen.insert(st, f);
        if dl != 0 {
            dl -= 1;                                // the delay counts down; nothing moves
        } else if dr != 0 {
            let mut ramp = true;                    // rising
            if sp != 0 {
                let v = lo as u32 + sp as u32;      // 16-bit add, carry into vib_hi
                lo = (v & 0xff) as u8;
                if v > 0xff {
                    hi = hi.wrapping_add(1);
                }
                if hi & 0x80 != 0 {
                    ramp = false;                   // negative: speed untouched
                } else if lo < amp {
                    ramp = false;                   // below the amplitude: still rising
                } else {
                    dr = 0;                         // flip to falling, and ramp on the way
                }
            }
            if ramp {
                sp = sp.wrapping_add(vinc);         // the only writer of vib_speed
                if sp == 0 || sp >= cap {
                    sp = park;
                }
            }
        } else {
            let v = lo as i32 - sp as i32;          // falling
            lo = (v & 0xff) as u8;
            if v < 0 {
                hi = hi.wrapping_sub(1);
            }
            if hi & 0x80 != 0 {
                if lo.wrapping_sub(ampb) >= lo {
                    dr = 1;                         // no speed ramp on this flip
                }
            }
        }
        let o = ((hi as u32) << 8) | lo as u32;
        offs.push(if o & 0x8000 != 0 { o as i32 - 0x10000 } else { o as i32 });
        f += 1;
    }
    Err(format!("the 1.7 ramp (${b16:02x},{b17},{b18}) did not repeat in {limit} frames"))
}

pub struct VibCurve {
    pub rows: Vec<Row>,
    pub repeat: usize,
    pub preamble: usize,
    pub period: usize,
}

/// The same rule as curve rows. `None` when the instrument needs no vibrato at all (the offset
/// never moves; such an instrument takes fx = 0). `gate_sample = false` drops the first sample
/// (the compat binding: the gate frame already carries it), moving nothing but the frame the
/// first value lands on.
pub fn vib17_curve(b16: u8, b17: u8, b18: u8, gate_sample: bool) -> Result<Option<VibCurve>, String> {
    let Some(r) = vib17(b16, b17, b18, 200000)? else { return Ok(None) };
    let (mut o, mut pre, per) = (r.offsets, r.preamble, r.period);
    if !gate_sample {
        o = o[1.min(o.len())..].to_vec();
        pre = pre.saturating_sub(1);
    }
    let mut d: Vec<i32> = Vec::with_capacity(o.len());
    let mut prev = 0i32;
    for &x in &o {
        let k = (x - prev) & 0xffff;
        d.push(if k & 0x8000 != 0 { k - 0x10000 } else { k });
        prev = x;
    }
    if d.iter().all(|&x| x == 0) {
        return Ok(None);                            // amplitude set, but the offset never moves
    }
    let rle = |seq: &[i32]| -> Vec<Row> {
        let mut out: Vec<(i32, u32)> = Vec::new();
        for &x in seq {
            match out.last_mut() {
                Some(last) if last.0 == x => last.1 += 1,
                _ => out.push((x, 1)),
            }
        }
        out.into_iter().map(|(x, n)| Row::Ramp { d: x, n }).collect()
    };
    let head = rle(&d[..pre.min(d.len())]);
    let end = (pre + per).min(d.len());
    let mut rows = head.clone();
    rows.extend(rle(&d[pre.min(end)..end]));
    Ok(Some(VibCurve { rows, repeat: head.len(), preamble: pre, period: per }))
}

