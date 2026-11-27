//! The merged wave table: the two lane walkers (pitch and waveform) unrolled over the LCM window
//! into one GT-style table of (waveform+delay, note) rows, whose walk must give frame for frame
//! what the two lanes give.

use crate::song::Lane;

/// (pre, loop) frame sequences of absolute row indices, exactly as the lane walker runs them:
/// the start row stands alone for one frame, every other row lasts (speed>>4)+1 frames, the
/// loop re-enters at `repeat`. `None` for an empty lane.
pub fn lane_walk(l: &Lane) -> Result<Option<(Vec<usize>, Vec<usize>)>, String> {
    if l.data.is_empty() {
        return Ok(None);
    }
    let (start, end, rep, speed) = (l.start as usize, l.end as usize, l.repeat as usize, l.speed as usize);
    let n = l.data.len();
    if end >= n {
        return Err(format!("lane window end {end} outside {n} rows"));
    }
    let per = (speed >> 4) + 1;
    let order: Vec<usize> = if start > end || rep > end {
        if n != 256 {
            return Err("wrapping window needs 256 rows".into());
        }
        (start..256).chain(0..=end).collect()
    } else {
        (start.min(rep)..=end).collect()
    };
    let s_pos = order.iter().position(|&r| r == start).ok_or("lane start outside its window")?;
    let r_pos = order.iter().position(|&r| r == rep).ok_or("lane repeat outside its window")?;
    let mut pre = vec![order[s_pos]];
    for &r in &order[s_pos + 1..] {
        pre.extend(std::iter::repeat(r).take(per));
    }
    let mut lp = Vec::new();
    for &r in &order[r_pos..] {
        lp.extend(std::iter::repeat(r).take(per));
    }
    Ok(Some((pre, lp)))
}

/// The first frame from which a lane's own walk repeats with its loop's length; 0 for no lane.
/// A merged table may enter its loop no earlier than the later of its two lanes' floors: from
/// there every lap walks the rows the first lap did, which is what the readback's map
/// (`place::wave_prog`) names them by. Earlier, a row of the first pass can hold the same value
/// as a row of the loop and play right while the map names the wrong one.
pub fn walk_floor(l: Option<&Lane>) -> Result<usize, String> {
    let Some(l) = l else { return Ok(0) };
    let Some((pre, lp)) = lane_walk(l)? else { return Ok(0) };
    let at = |f: usize| if f < pre.len() { pre[f] } else { lp[(f - pre.len()) % lp.len()] };
    let mut a = pre.len();
    while a > 0 && at(a - 1) == at(a - 1 + lp.len()) {
        a -= 1;
    }
    Ok(a)
}

/// A pitch lane's (value, fixed) per frame: (pre, loop). No lane: a relative 0 for ever.
pub fn pitch_values(l: Option<&Lane>) -> Result<(Vec<(u8, u8)>, Vec<(u8, u8)>), String> {
    let Some(l) = l else { return Ok((vec![], vec![(0, 0)])) };
    let Some((pre, lp)) = lane_walk(l)? else { return Ok((vec![], vec![(0, 0)])) };
    let val = |i: usize| -> (u8, u8) {
        // bit 0: a fixed (absolute) row; bit 1: a frame a GT wave row with a note column fires
        // on -- kept a row boundary of its own by encode_wave, since
        // GoatTracker re-sets the frequency and zeroes the vibrato phase on every such row
        let fixed = if i < l.fixed.len() { l.fixed[i] & 3 } else { 0 };
        (l.data[i], fixed)
    };
    Ok((pre.iter().map(|&i| val(i)).collect(), lp.iter().map(|&i| val(i)).collect()))
}

/// A wave lane's byte per frame: (pre, loop). No lane: wave byte 0 for ever.
pub fn wave_values(l: Option<&Lane>) -> Result<(Vec<u8>, Vec<u8>), String> {
    let Some(l) = l else { return Ok((vec![], vec![0])) };
    let Some((pre, lp)) = lane_walk(l)? else { return Ok((vec![], vec![0])) };
    Ok((pre.iter().map(|&i| l.data[i]).collect(), lp.iter().map(|&i| l.data[i]).collect()))
}

/// The `first` byte `pack_wave` takes: the instrument's `instr_fw`, or 0 when it has no waveform
/// program. `wave_values` models "no program" as a loop of one `$00` -- the same two conditions
/// `lane_walk` returns None on -- and that `$00` is no step anybody authored: compared against an
/// authored first frame it reads as a change and writes `$00` over the frame on the next row.
pub fn first_for(l: Option<&Lane>, instr_fw: u8) -> u8 {
    match l {
        Some(l) if !l.data.is_empty() => instr_fw,
        _ => 0,
    }
}

/// Per frame, the lane walk's (target, is_fixed): the value the pitch lane hands the frequency
/// write, as an offset from the sounding note -- except a fixed row, which is the note. `lacc_on`
/// clear is the accumulate rule: old_note follows the target.
pub fn frame_offsets(pp: &[(u8, u8)], pl: &[(u8, u8)], n: usize, lacc_on: bool) -> Vec<(u8, u8)> {
    let at = |f: usize| if f < pp.len() { pp[f] } else { pl[(f - pp.len()) % pl.len()] };
    let mut old: u32 = 0;
    let mut out = Vec::with_capacity(n);
    for f in 0..n {
        let (v, fixed) = at(f);
        if fixed & 1 != 0 {
            out.push((v, fixed));
        } else {
            let t = (v as u32 + old) & 0xff;
            if !lacc_on {
                old = t;
            }
            out.push((t as u8, fixed & 2));
        }
    }
    out
}

/// Whether the accumulate rule changes this pitch lane's walk at all. It does only where a relative
/// frame follows a nonzero relative step, which a looping lane shows within two laps.
pub fn accumulation_moves(l: Option<&Lane>) -> Result<bool, String> {
    let (pp, pl) = pitch_values(l)?;
    let n = pp.len() + 2 * pl.len() + 1;
    Ok(frame_offsets(&pp, &pl, n, true) != frame_offsets(&pp, &pl, n, false))
}

pub type Frame = ((u8, u8), u8);

fn lcm(a: usize, b: usize) -> usize {
    fn gcd(mut a: usize, mut b: usize) -> usize {
        while b != 0 {
            let t = a % b;
            a = b;
            b = t;
        }
        a
    }
    a * b / gcd(a, b)
}

/// Combined per-frame (pitch, wave) sequence: preamble then (1 + extra) LCM cycles, and the
/// frame the loop re-enters at -- or `None` when the target tail is constant and the table
/// stops. The constant-tail test is taken on the target plus `fr(P) == fr(P + L)`, which is
/// what proves an accumulator has stopped under a cycle that merely looks constant.
pub fn merge_wave(
    pp: &[(u8, u8)], pl: &[(u8, u8)], wp: &[u8], wl: &[u8], lacc_on: bool, extra: usize, limit: usize,
) -> Result<(Vec<Frame>, Option<usize>), String> {
    let p = pp.len().max(wp.len());
    let l = lcm(pl.len(), wl.len());
    if p + l > limit {
        return Err(format!("merged program {} frames", p + l));
    }
    let n = p + (1 + extra) * l;
    let offs = frame_offsets(pp, pl, n + l + 1, lacc_on);
    let atw = |f: usize| if f < wp.len() { wp[f] } else { wl[(f - wp.len()) % wl.len()] };
    let fr = |f: usize| -> Frame { (offs[f], atw(f)) };
    let tail: Vec<Frame> = (p..p + l).map(fr).collect();
    let constant = tail.iter().all(|&x| x == tail[0]);
    if constant && fr(p) == fr(p + l) {
        return Ok(((0..(p + 1).max(2)).map(fr).collect(), None));
    }
    Ok(((0..n).map(fr).collect(), Some(p + extra * l)))
}

/// A row of the packed table: L = delay 0-15 | raw+$10 | $ff jump, R = note column (0 keep,
/// $80+ relative, else absolute; on the $ff row a local 1-based jump target, 0 = stop).
pub type WRow = (u8, u16);

pub struct WaveEncoded {
    pub rows: Vec<WRow>,
    pub firstwave: u8,
    pub clamped: usize,
    pub folded: usize,
}

/// (rows, firstwave, clamped, folded): frame 0 is the note-init frame (its wave byte is the
/// instrument's firstwave and no frequency is written); rows cover frames 1.. .
/// Under WAVE_ACC the walker stores a relative row's result back into v_note, so R becomes
/// the change in the offset since the last relative row.
/// `top`: the highest fixed pitch row -- 96, B-7, the table's top as GoatTracker exports it (the
/// drum idiom's $DF row).
/// `first`: what `first_for` gives -- the instrument's `instr_fw`, 0 when the first frame is the
/// lane's own cell or there is no program.
/// `keep`: a frame that states both halves whatever it follows. `pack_wave` passes the loop target
/// for the table `merge_wave` lays out, and for a table whose loop it enters earlier the frame that
/// target falls on, where the walk still needs the restate (`earlier_entry`). The loop target
/// otherwise states a half only where lap 1 (from the frame before it) and the later laps (from the
/// loop's last frame) arrive holding different values.
pub fn encode_wave(
    frames: &[Frame], loop_at: Option<usize>, keep: Option<usize>, wave_acc: bool, top: u32, first: u8,
) -> Result<WaveEncoded, String> {
    let fires = |x: Frame| x.0.1 & 2 != 0;
    let same_note = |a: Frame, b: Frame| a.0.0 == b.0.0 && (a.0.1 & 1) == (b.0.1 & 1);
    let same = |a: Frame, b: Frame| a.1 == b.1 && same_note(a, b);
    let fw = frames[0].1;
    let last = frames[frames.len() - 1];
    let mut rows: Vec<WRow> = Vec::new();
    let mut clamped = 0usize;
    let mut folded = 0usize;
    let mut acc: u32 = 0;
    let mut rbyte = |pv: (u8, u8)| -> Result<u16, String> {
        let (mut v, fixed) = (pv.0 as u32, pv.1 & 1);
        if fixed != 0 {
            if v > top {
                clamped += 1;
                v = top;
            }
            if !(1..=0x7d).contains(&v) {
                return Err(format!("fixed pitch row {v} out of range"));
            }
            return Ok(v as u16);
        }
        if wave_acc {
            let d = (v.wrapping_sub(acc)) & 0x7f;
            acc = v;
            return Ok((0x80 | d) as u16);
        }
        Ok((0x80 | (v & 0x7f)) as u16)
    };
    let fillers = |rows: &mut Vec<WRow>, mut gap: usize| {
        while gap > 0 {
            let m = gap.min(16) - 1;
            rows.push((m as u8, 0));
            gap -= m + 1;
        }
    };
    let ev: Vec<usize> = (1..frames.len())
        // a frame the marker (bit 1 of the pitch's flag byte) sits on is a row of its own: GT's
        // note-column row fires there whether or not the pitch changed (the marker itself never
        // makes the next frame a boundary: the compare masks it)
        .filter(|&f| f == 1 || loop_at == Some(f) || keep == Some(f) || fires(frames[f]) || !same(frames[f], frames[f - 1]))
        .collect();
    let mut loop_row: Option<usize> = None;
    // What the player holds entering row 1 is the note's first frame, which is not always `fw`:
    // an authored `instr_fw` replaces it, and FW_KEEP's `$fe`/`$ff` carry an unknown byte. Row 1
    // compared against the lane's own first cell would hold whenever step 1 equalled it, so under
    // an authored first frame the chip would keep playing that byte where the matrix shows step 1.
    // Under Carry nothing is known, so row 1 always states.
    //
    // Not "always state row 1", though: a GT delay row imports as a step equal to the cell
    // before it, so the hold is the importer's signature for "keep what is sounding", and a wave
    // re-point (GT `8XY`) landing on row 1 needs it. Stating it always takes imported songs
    // further from GoatTracker's own render, and costs rows besides.
    let entry = match first {
        0 => Some(fw),
        0xfe | 0xff => None,
        b => Some(b),
    };
    let (mut prev_f, mut prev_wave) = (0usize, entry);
    for &f in &ev {
        let (pv, wv) = frames[f];
        let gap = f - prev_f - 1;
        let is_loop = loop_at == Some(f);
        let kept = keep == Some(f);
        // A stated note column fires: the frequency is set again and a vibrato's phase restarts,
        // so the loop target states the note only where lap 1 and the later laps arrive holding
        // different ones.
        let wave_change = prev_wave != Some(wv) || kept || (is_loop && prev_wave != Some(last.1));
        let note_change = f == 1 || kept || fires(frames[f]) || !same_note(frames[f], frames[f - 1])
            || (is_loop && !same_note(frames[f - 1], last));
        let r = if note_change { rbyte(pv)? } else { 0 };
        if wave_change || is_loop {
            fillers(&mut rows, gap);
            if is_loop {
                loop_row = Some(rows.len());
            }
            if wave_change {
                // wave L: $10-$ef is the raw $d404 byte + $10; a raw $e0-$ff is folded to the
                // control-only class $10 | (raw & $0f).
                if wv >= 0xe0 {
                    rows.push((0x10 | (wv & 0x0f), r));
                    folded += 1;
                } else {
                    rows.push((wv + 0x10, r));
                }
            } else {
                rows.push((0, r));
            }
        } else {
            let mut gap = gap;
            while gap > 15 {
                rows.push((15, 0));
                gap -= 16;
            }
            rows.push((gap as u8, r));
        }
        prev_f = f;
        prev_wave = Some(wv);
    }
    match loop_at {
        None => rows.push((0xff, 0)),   // stop: the wave byte stands
        Some(_) => {
            let gap = frames.len() - 1 - prev_f;
            fillers(&mut rows, gap);
            let lr = loop_row.expect("a loop target inside the frames");
            rows.push((0xff, (lr + 1) as u16));   // 1-based row index
            if rows[rows.len() - 1].1 as usize == rows.len() - 1 {
                // The self-loop rule: only an accumulating nonzero relative row may loop
                // onto itself; anything else re-fires R every frame and freezes the vibrato.
                let before = rows[rows.len() - 2].1;
                if !(wave_acc && (before & 0x80) != 0 && (before & 0x7f) != 0) {
                    return Err(format!(
                        "self-loop wave row for a non-accumulating or zero-delta program (row ${before:02x})"
                    ));
                }
            }
        }
    }
    Ok(WaveEncoded { rows, firstwave: fw, clamped, folded })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cur {
    Rel(u8),
    Abs(u8),
}

/// One frame of the merged walker: the L of the last row that set the waveform (0 before any),
/// the note it sounds as, and whether a note column fired.
pub type WalkFrame = (u8, Option<Cur>, bool);

/// The merged-table walker modelled in offset space, with the WAVE_ACC store: per frame from 1
/// on, the waveform, the index the voice sounds as (relative accumulator or absolute row) or the
/// value it is still holding, and whether a note column fired. Row cursors are local 1-based, as
/// `encode_wave` emits them. Two tables that walk alike here play alike, the note columns' fires
/// included.
pub fn wave_walk(rows: &[WRow], n: usize) -> Vec<WalkFrame> {
    let wl: Vec<u8> = rows.iter().map(|r| r.0).collect();
    let wr: Vec<u16> = rows.iter().map(|r| r.1).collect();
    let (mut ptr, mut time, mut acc, mut wave) = (1usize, 0u8, 0u8, 0u8);
    let mut cur: Option<Cur> = None;
    let mut out = vec![(0, None, false)];
    for _ in 1..n {
        let y = ptr;
        let mut fired = false;
        if y != 0 {
            let l = wl[y - 1];
            let mut spent = true;
            if l < 0x10 && time != l {
                time += 1;
                spent = false;
            }
            if spent {
                if (0x10..0xff).contains(&l) {
                    wave = l;
                }
                ptr = match wl.get(y) {
                    Some(&0xff) => (wr[y] & 0xff) as usize,
                    Some(_) => y + 1,
                    None => 0,
                };
                time = 0;
                let r = wr[y - 1];
                if r != 0 {
                    fired = true;
                    if r & 0x80 != 0 {
                        acc = (acc.wrapping_add((r & 0x7f) as u8)) & 0x7f;
                        cur = Some(Cur::Rel(acc));
                    } else {
                        cur = Some(Cur::Abs(r as u8));
                    }
                }
            }
        }
        out.push((wave, cur, fired));
    }
    out
}

/// `wave_walk`'s note alone.
pub fn wave_walk_offsets(rows: &[WRow], n: usize) -> Vec<Option<Cur>> {
    wave_walk(rows, n).into_iter().map(|w| w.1).collect()
}

pub struct PackedWave {
    pub rows: Vec<WRow>,
    pub firstwave: u8,
    pub clamped: usize,
    pub folded: usize,
    pub unrolled: usize,
}

/// A shorter table than `e`, whose loop `merge_wave` enters at `at`, after a first pass that spells
/// out what the loop plays again: the loop entered earlier, no earlier than `floor`, the frame both
/// lanes' own walks repeat from (`walk_floor`). Kept only where a walk of its rows gives `e`'s
/// frame for frame. The restate `e`'s loop target makes every lap is part of that walk -- a program
/// entered holding a waveform it never set gets its own back there -- so each candidate either
/// keeps it on the frame it falls on or enters a whole lap earlier, where it falls on the entry.
fn earlier_entry(
    frames: &[Frame], at: usize, e: &WaveEncoded, floor: usize, wave_acc: bool, top: u32, first: u8,
) -> Option<(Vec<Frame>, usize, WaveEncoded)> {
    let l = frames.len() - at;
    // frame 0 is the note-init frame, which no row stands for
    let lo = floor.max(1);
    let h = 3 * frames.len() + 8;
    let want = wave_walk(&e.rows, h);
    let mut qv = at;
    while qv > lo && frames[qv - 1] == frames[qv - 1 + l] {
        qv -= 1;
    }
    // the first entry whose lap still holds the frame `at` falls on
    let qk = lo.max((at + 1).saturating_sub(l));
    let mut cands = vec![(qv, qv), (qk, at), (qk + 1, at)];
    if at >= l + lo {
        cands.push((at - l, at - l));
    }
    let mut best: Option<(Vec<Frame>, usize, WaveEncoded)> = None;
    for (q, keep) in cands {
        if q < lo || q >= at {
            continue;
        }
        let f = &frames[..q + l];
        let Ok(c) = encode_wave(f, Some(q), Some(keep), wave_acc, top, first) else { continue };
        if c.rows.len() < best.as_ref().map_or(e.rows.len(), |b| b.2.rows.len()) && wave_walk(&c.rows, h) == want {
            best = Some((f.to_vec(), q, c));
        }
    }
    best
}

/// `encode_wave`'s driver. Under WAVE_ACC the R column is a delta, so the loop row's byte has
/// to be the same on every lap; where it is not, one cycle is unrolled into the preamble --
/// decided by simulation against the lane walk's per-frame target over the window plus two
/// cycles. A looping table is shortened where `earlier_entry` finds a shorter one that walks the
/// same; `floor` is its `walk_floor`.
pub fn pack_wave(
    pp: &[(u8, u8)], pl: &[(u8, u8)], wp: &[u8], wl: &[u8], lacc_on: bool, wave_acc: bool, limit: usize, top: u32,
    first: u8, floor: usize,
) -> Result<PackedWave, String> {
    let acc_ok = |frames: &[Frame], loop_at: Option<usize>, e: &WaveEncoded| -> bool {
        if !wave_acc {
            return true;
        }
        let l = match loop_at {
            Some(a) => frames.len() - a,
            None => 1,
        };
        let horizon = frames.len() + 2 * l.max(1);
        let want = frame_offsets(pp, pl, horizon, lacc_on);
        let got = wave_walk_offsets(&e.rows, horizon);
        (1..horizon).all(|f| {
            let (v, fixed) = want[f];
            // the ceiling is `top`'s, not a second copy of it: a literal here would drift from
            // encode_wave's own (96 for a GT table, 125 for an SF2 one)
            let exp = if fixed & 1 != 0 { Cur::Abs(if v as u32 > top { top as u8 } else { v }) } else { Cur::Rel(v & 0x7f) };
            got[f] == Some(exp)
        })
    };
    let packed = |e: WaveEncoded, extra: usize| PackedWave { rows: e.rows, firstwave: e.firstwave, clamped: e.clamped, folded: e.folded, unrolled: extra };
    for extra in 0..2usize {
        let (frames, loop_at) = merge_wave(pp, pl, wp, wl, lacc_on, extra, limit)?;
        let e = encode_wave(&frames, loop_at, loop_at, wave_acc, top, first)?;
        if let Some(at) = loop_at {
            if let Some((f, q, c)) = earlier_entry(&frames, at, &e, floor, wave_acc, top, first) {
                if acc_ok(&f, Some(q), &c) {
                    return Ok(packed(c, extra));
                }
            }
        }
        if acc_ok(&frames, loop_at, &e) {
            return Ok(packed(e, extra));
        }
    }
    Err("the emitted merged table does not reproduce the accumulating pitch lane, even with one cycle unrolled into the preamble".into())
}

