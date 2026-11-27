//! The curve grammar the player walks for pulse, cutoff and vibrato:
//! `$8X lo` Set (pulse) / `$00 v` Set (cutoff), `n dlo dhi` Ramp, `$7f dest` jump, `$ff` stop --
//! and the placement pools with exact-content dedup.

use std::collections::HashMap;

use crate::song::{CurveRow, Lane};

/// A curve row as the lowering carries it. Wider than `CurveRow` on purpose -- the 1.7 ramp's
/// RLE and the fusion make rows whose `n` exceeds a byte, and `encode_curve` is where they split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Set(u32),
    Ramp { d: i32, n: u32 },
}

impl From<CurveRow> for Row {
    fn from(r: CurveRow) -> Row {
        match r {
            CurveRow::Set(v) => Row::Set(v as u32),
            CurveRow::Ramp { d, n } => Row::Ramp { d: d as i32, n: n as u32 },
        }
    }
}

pub fn rows_of(l: &Lane) -> Vec<Row> {
    l.rows.iter().map(|&r| r.into()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LoopKind {
    Stop,
    Jump(usize),
}

/// A placed program, as the host has to read it back: the cursor the caller stores in its column,
/// where the program sits in the pool, and the byte offset (from `base`) at which each authored
/// lane row begins. `offs` is what turns a cursor into a row -- without it the pool's bytes are
/// not derivable from the lane, because the encoders split a long ramp, fold a seed, prepend a
/// head row and put a SETF ahead of a row whose control byte moved.
#[derive(Clone, Debug, Default)]
pub struct Placed {
    /// what the caller stores (the program's base, or a named row's cursor inside it)
    pub cur: usize,
    /// the program's own 1-based base in the pool
    pub base: usize,
    /// its byte length
    pub len: usize,
    /// the cutoff pool's page (`place_filt` only; 0 everywhere else)
    pub page: u8,
    /// per emitted row, its byte offset from `base` -- emitted, not authored, because the
    /// encoders are not 1:1: a pulse seed folds into the first step and leaves that authored row
    /// two rows, and a prepended seed is a row no lane authored at all
    pub offs: Vec<usize>,
    /// beside `offs`, the authored row each emitted row came from: `None` where the packer made
    /// it (a prepended pulse seed, the 1.7 vibrato ramp's own rows, which no lane holds)
    pub row_of: Vec<Option<u16>>,
    /// a cutoff table lane only, whose rows are expanded into frames before they are encoded so
    /// one emitted group can span several authored rows: per group, (byte offset, first frame,
    /// frames) and, beside it, the authored row of each frame
    pub groups: Vec<(usize, usize, usize)>,
    pub frame_row: Vec<u16>,
    /// byte offset of the `$7f`/`$ff` terminator: no frame ever rests on it, and it is the
    /// "this byte is a jump" mark the flat-table view draws
    pub term: usize,
    /// every walker row the encoder emitted, as (byte offset from `base`, frames) -- finer than
    /// `offs`, and the unit a frame inside an authored row is counted in: a ramp past $7e is
    /// several, a cutoff SETF is one of 0 frames (`.fsetf` runs the row after it in the same
    /// frame), a Set's carried nibble splits off its ramp's first frame and the seed's head is
    /// one of its own. A cursor's byte offset read in another encoder's layout lands a frame, a
    /// chunk or a row away.
    pub subs: Vec<(usize, usize)>,
}

/// (bytes, row byte offsets, loop kind, emitted walker rows -- `Placed::subs`) in the curve
/// grammar. A tail of one Set settles (stop); a tail of zero-delta ramps is dead and stops
/// under `park_stop`.
pub fn encode_curve(rows: &[Row], repeat: usize, park_stop: bool) -> Result<(Vec<u8>, Vec<usize>, LoopKind, Vec<(usize, usize)>), String> {
    let mut out: Vec<u8> = Vec::new();
    let mut offs: Vec<usize> = Vec::new();
    let mut subs: Vec<(usize, usize)> = Vec::new();
    for r in rows {
        offs.push(out.len());
        match *r {
            Row::Set(v) => {
                let v = v & 0xfff;
                subs.push((out.len(), 1));
                out.push((0x80 | (v >> 8)) as u8);
                out.push((v & 0xff) as u8);
            }
            Row::Ramp { d, mut n } => {
                while n > 0 {
                    let take = n.min(0x7e);
                    subs.push((out.len(), take as usize));
                    out.push(take as u8);
                    out.push((d & 0xff) as u8);
                    out.push(((d >> 8) & 0xff) as u8);
                    n -= take;
                }
            }
        }
    }
    let tail = if repeat <= rows.len() { &rows[repeat..] } else { &rows[rows.len()..] };
    let settles = tail.len() == 1 && matches!(tail[0], Row::Set(_));
    let dead = !tail.is_empty() && tail.iter().all(|r| matches!(r, Row::Ramp { d: 0, .. }));
    if settles || (dead && park_stop) {
        return Ok((out, offs, LoopKind::Stop, subs));
    }
    let at = *offs.get(repeat).ok_or_else(|| format!("curve repeat row {repeat} past its {} rows", rows.len()))?;
    Ok((out, offs, LoopKind::Jump(at), subs))
}

/// (rows, repeat) republished so the walker's first frame is the sweep's first stepped value
/// instead of its seed -- the seed is folded into that step and costs no frame. Row 0 must be
/// a Ramp (the caller checks). The loop is the delicate part: with `repeat == 0` the whole
/// sequence is the cycle and the loop must re-enter at the Set; otherwise the target moves by
/// however many rows the head now has.
pub fn seed_first_step(rows: &[Row], repeat: usize, seed: u32) -> (Vec<Row>, usize) {
    let Row::Ramp { d, n } = rows[0] else { unreachable!("seed_first_step on a Set row") };
    let first = Row::Set(((seed as i32 + d) & 0xfff) as u32);
    if n > 1 {
        let mut out = vec![first, Row::Ramp { d, n: n - 1 }];
        out.extend_from_slice(&rows[1..]);
        (out, if repeat == 0 { 0 } else { repeat + 1 })
    } else {
        let mut out = vec![first];
        out.extend_from_slice(&rows[1..]);
        (out, if repeat == 0 { 0 } else { repeat })
    }
}

/// `encode_curve`'s length without the trailing loop/stop byte -- the number `push_folded_lane`
/// refuses past 253.
pub fn fold_curve_bytes(rows: &[Row]) -> usize {
    let mut n = 0;
    for r in rows {
        match *r {
            Row::Set(_) => n += 2,
            Row::Ramp { n: mut left, .. } => {
                while left > 0 {
                    n += 3;
                    left -= left.min(0x7e);
                }
            }
        }
    }
    n
}

/// A byte table with exact-content dedup and 1-based cursors.
pub struct Pool {
    pub name: &'static str,
    pub bytes: Vec<u16>,   // u16: a patched cursor may exceed a byte in a pool the cap refuses
    pub seen: HashMap<(Vec<u8>, Option<usize>), usize>,
    /// (base cursor, length) per distinct placement, in placement order: what a refusal names.
    pub log: Vec<(usize, usize)>,
}

impl Pool {
    pub fn new(name: &'static str) -> Pool {
        Pool { name, bytes: Vec::new(), seen: HashMap::new(), log: Vec::new() }
    }

    /// `body`: the program bytes; `patch`: index into it holding a 1-based cursor relative to
    /// the program start (fixed up after placement). Returns the 1-based base cursor.
    pub fn place(&mut self, body: &[u8], patch: Option<usize>) -> usize {
        let key = (body.to_vec(), patch);
        if let Some(&base) = self.seen.get(&key) {
            return base;
        }
        let base = self.bytes.len() + 1;
        let mut b: Vec<u16> = body.iter().map(|&x| x as u16).collect();
        if let Some(p) = patch {
            b[p] = (base + body[p] as usize) as u16;   // relative row offset -> absolute cursor
        }
        self.bytes.extend_from_slice(&b);
        self.seen.insert(key, base);
        self.log.push((base, body.len()));
        base
    }

    /// `place` with no sharing either way: a region the host writes into after the build must be no
    /// other program's, and no later program's either.
    pub fn place_own(&mut self, body: &[u8], patch: Option<usize>) -> usize {
        let base = self.bytes.len() + 1;
        let mut b: Vec<u16> = body.iter().map(|&x| x as u16).collect();
        if let Some(p) = patch {
            b[p] = (base + body[p] as usize) as u16;
        }
        self.bytes.extend_from_slice(&b);
        self.log.push((base, body.len()));
        base
    }

    pub fn has(&self, body: &[u8], patch: Option<usize>) -> bool {
        self.seen.contains_key(&(body.to_vec(), patch))
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn out(&self) -> Vec<u8> {
        self.bytes.iter().map(|&x| (x & 0xff) as u8).collect()
    }
}

/// A vibrato lane placed in the vibrato pool: Set rows become `Ramp{v - acc, 1}`, then
/// the curve grammar with its loop or stop. `row`: the cursor of that row (CMD_VIBRATO's entry).
///
/// The step is taken from the value the walk reaches the Set at, and a loop can come back to its
/// first Set from another value than the way in reached it: then the loop's rows up to that Set
/// are emitted once more with the Set's step from where a lap ends, and the loop comes back to
/// the row after the Set's first copy, so every lap lands on the drawn value.
pub fn place_vib(l: &Lane, poolv: &mut Pool, park_stop: bool, row: Option<usize>) -> Result<Placed, String> {
    if l.rows.is_empty() {
        return Err("vibrato lane has no curve rows".into());
    }
    let rows = rows_of(l);
    let step = |v: u32, acc: i64| -> Row {
        let d = (v as i64 - acc) & 0xffff;
        Row::Ramp { d: (if d < 0x8000 { d } else { d - 0x10000 }) as i32, n: 1 }
    };
    let walk = |acc: i64, r: &Row| -> i64 {
        match *r {
            Row::Set(v) => v as i64,
            Row::Ramp { d, n } => (acc + d as i64 * n as i64) & 0xffff,
        }
    };
    let (mut rws, mut enter, mut acc) = (Vec::with_capacity(rows.len()), Vec::with_capacity(rows.len()), 0i64);
    for r in &rows {
        enter.push(acc);
        rws.push(match *r {
            Row::Set(v) => step(v, acc),
            ramp => ramp,
        });
        acc = walk(acc, r);
    }
    let mut repeat = l.repeat as usize;
    let mut row_of: Vec<Option<u16>> = (0..rows.len() as u16).map(Some).collect();
    if let Some(s) = (repeat..rows.len()).find(|&i| matches!(rows[i], Row::Set(_))) {
        let lap = rows[repeat..s].iter().fold(acc, walk);
        if let (Row::Set(v), true) = (rows[s], lap != enter[s]) {
            rws.extend_from_within(repeat..s);
            rws.push(step(v, lap));
            row_of.extend((repeat..=s).map(|r| Some(r as u16)));
            repeat = s + 1;
        }
    }
    let (mut body, offs, kind, subs) = encode_curve(&rws, repeat, park_stop)?;
    let term = body.len();
    let base = match kind {
        LoopKind::Jump(dest) => {
            body.push(0x7f);
            body.push(dest as u8);
            let p = body.len() - 1;
            poolv.place(&body, Some(p))
        }
        LoopKind::Stop => {
            body.push(0xff);
            poolv.place(&body, None)
        }
    };
    let cur = match row {
        None => base,
        Some(r) => base + offs[r.min(rows.len() - 1)],
    };
    Ok(Placed { cur, base, len: body.len(), page: 0, offs, row_of, term, subs, ..Placed::default() })
}

/// The per-frame $d416 values a cutoff table lane publishes, plus the loop entry frame, walked as
/// the waveform and pitch lanes are (`wave::lane_walk`): the first row is held one frame on the
/// way in, and every row of the loop Speed+1, the one it comes back to included.
pub fn filt_table_frames(l: &Lane) -> Result<(Vec<u8>, Vec<Option<u8>>, Option<usize>, bool, Vec<u16>), String> {
    let lo = (l.start.min(l.repeat)) as usize;
    let hi = l.end as usize;
    let rows: Vec<u8> = l.data.iter().skip(lo).take(hi + 1 - lo.min(hi + 1)).copied().collect();
    let per = (l.speed >> 4) as usize;
    let rep = l.repeat as usize - lo;
    if rep >= rows.len() {
        return Err(format!("cutoff table lane window {}..{} repeat {} outside {} rows", l.start, l.end, l.repeat, l.data.len()));
    }
    let ctl: Vec<u8> = if l.ctl.len() == l.data.len() {
        l.ctl.iter().skip(lo).take(hi + 1 - lo.min(hi + 1)).copied().collect()
    } else {
        vec![]
    };
    let (mut frames, mut fctl, mut entry) = (Vec::new(), Vec::new(), None);
    let mut frow: Vec<u16> = Vec::new();   // the authored row each expanded frame came from
    for (k, &v) in rows.iter().enumerate() {
        if k == rep {
            entry = Some(frames.len());
        }
        let n = if k == 0 { 1 } else { per + 1 };
        frames.extend(std::iter::repeat(v).take(n));
        fctl.extend(std::iter::repeat(ctl.get(k).copied()).take(n));
        frow.extend(std::iter::repeat((lo + k) as u16).take(n));
    }
    let park = rep + 1 == rows.len();
    // A loop back to the first row holds it Speed+1 frames from the second lap on, where the way
    // in held it one: it plays again at the end, and the loop comes back at the second row.
    if rep == 0 && per != 0 && !park {
        frames.extend(std::iter::repeat(rows[0]).take(per + 1));
        fctl.extend(std::iter::repeat(ctl.first().copied()).take(per + 1));
        frow.extend(std::iter::repeat(lo as u16).take(per + 1));
        entry = Some(1);
    }
    Ok((frames, fctl, entry, park, frow))
}

/// A table cutoff lane in the cutoff grammar: runs of a constant step collapse into one
/// `n $00 dhi` Ramp, the loop destination is forced to a Set, a parked tail is the stop.
pub fn encode_filt_table(
    frames: &[u8], fctl: &[Option<u8>], entry: Option<usize>, park: bool, routing: u8, lo_set: bool,
) -> (Vec<u8>, Option<usize>, Vec<(usize, usize, usize)>) {
    let mut frames = frames.to_vec();
    let mut fctl = fctl.to_vec();
    let mut entry = entry;
    if park {
        while frames.len() > 1
            && frames[frames.len() - 1] == frames[frames.len() - 2]
            && fctl[fctl.len() - 1] == fctl[fctl.len() - 2]
        {
            frames.pop();
            fctl.pop();
        }
        entry = None;
    }
    let mut body: Vec<u8> = Vec::new();
    let mut offs: HashMap<usize, usize> = HashMap::new();
    // per emitted group, (byte offset, first frame, frames). The offset is the group's own, with
    // any SETF ahead of it folded in: the cursor rests on the SETF for a frame (`.fsetf` runs the
    // row after it in the same frame), so the host has to resolve both bytes to one step.
    let mut groups: Vec<(usize, usize, usize)> = Vec::new();
    let mut i = 0usize;
    let mut prev: Option<i32> = None;
    let mut pctl: Option<u8> = None;
    while i < frames.len() {
        offs.insert(i, body.len());
        if let Some(c) = fctl[i] {
            if Some(c) != pctl || entry == Some(i) {
                body.push(0x80 | ((c & 7) << 3));
                body.push((c & 0xf0) | routing);
                pctl = Some(c);
            }
        }
        let (mut n, mut d) = (0usize, 0i32);
        if let Some(pv) = prev {
            if !(entry.is_some() && entry == Some(i)) {
                d = frames[i] as i32 - pv;
                let mut p = pv;
                while i + n < frames.len() && frames[i + n] as i32 - p == d && n < 0x7e && fctl[i + n] == fctl[i] {
                    p = frames[i + n] as i32;
                    n += 1;
                }
                if let Some(e) = entry {
                    if i < e {
                        n = n.min(e - i);
                    }
                }
            }
        }
        let (at, first) = (offs[&i], i);
        if n >= 2 {
            body.push(n as u8);
            body.push(0x00);
            body.push((d & 0xff) as u8);
            i += n;
        } else {
            body.push(0x00);
            body.push(frames[i]);
            if lo_set {
                body.push(0x00);   // FILT_LO: every Set row carries its low byte (a table's is 0)
            }
            i += 1;
        }
        groups.push((at, first, i - first));
        prev = Some(frames[i - 1] as i32);
    }
    if park {
        body.push(0xff);
        return (body, None, groups);
    }
    let e = entry.expect("a loop entry on an unparked table");
    body.push(0x7f);
    body.push(offs[&e] as u8);
    let p = body.len() - 1;
    (body, Some(p), groups)
}

/// The cutoff seed's frame per origin (`params.cutoff_seed`): `Head` publishes FV0 as its own
/// `[$00 fv0]` row on the seize frame; `Fold` has no row of its own, the program's first value
/// landing on that frame with its control, and a curve opening on a ramp takes that value from FV0;
/// `Hold` writes nothing on the seize frame -- a one-frame zero ramp holds whatever $d416
/// carries, and the program's own row 0 lands one frame after the seize, which is SidFactory2's
/// order (driver 11 $1644: the trigger's own frame publishes the old state and does not step --
/// driver 11's filter runs after its three voices, $15d0 falling into $15d6 -- and the walker
/// steps from the next). Read as "the frame after the trigger" it is one frame out, and where
/// the head row is consumed is what decides it. With the player's filter block first (GT's
/// order) a seize is not seen until the frame after, so this row holds there and row 0 lands two
/// frames after the seize; under `FILT_LAST` it is consumed on the seize's own frame, which is
/// driver 11's, and row 0 lands on SidFactory2's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seed {
    Head,
    Fold,
    Hold,
    /// No head: the program's row 0 runs on the first frame the walker sees the seize, from the
    /// cutoff the SID holds, as GoatTracker's filter table does (a set row is absolute, a
    /// modulation row adds to the running cutoff; no instrument has a seed). GoatTracker runs its
    /// filter first as we do, so for a GoatTracker song the frame is the one after the seize on
    /// both sides. Not a substitute for `Hold` on a SidFactory2 song: it costs the seize frame's
    /// hold, and because a `Ramp` row adds, one extra step of the outgoing program per note is a
    /// drift rather than a blip.
    None,
}

/// The cutoff program of one instrument: a table lane through `encode_filt_table`, or a curve
/// lane with SETF rows where the ctl changes and the seed either folded into the first step
/// (`fold`), published as its own `[$00 fv0]` head (`Head`), or held (SF2's frame), with the head
/// and hold rows ahead of a table too.  A curve's `Set` row is the 12-bit
/// value SF2 and the editor author (the pulse convention): the Set row carries its high byte
/// and the low nibble rides into the first frame of the ramp that follows, so a slow sweep from
/// a fractional start steps $d416 on SF2's frame.
/// Place a cutoff program: the first pool while it fits (the common case, page 0), else the
/// second page (`ftab+256`, page 1, `ins_fpg`) when one is given, else the first pool regardless
/// (the cap check refuses it by name).
fn put_filt(body: &[u8], patch: Option<usize>, poolf: &mut Pool, poolf2: Option<&mut Pool>) -> (usize, u8) {
    if poolf.has(body, patch) || poolf.len() + body.len() <= 255 {
        return (poolf.place(body, patch), 0);
    }
    if let Some(p2) = poolf2 {
        if p2.has(body, patch) || p2.len() + body.len() <= 255 {
            return (p2.place(body, patch), 1);
        }
    }
    (poolf.place(body, patch), 0)
}

pub fn place_filt(
    l: &Lane, fv0: u8, routing: u8, poolf: &mut Pool, poolf2: Option<&mut Pool>, park_stop: bool, seed: Seed, notes: &mut Vec<String>,
    lo_set: bool,
) -> Result<Placed, String> {
    // the seize frame's row under Head (FV0 published) and Hold (a one-frame zero ramp: the
    // register keeps its value, the program's row 0 lands one frame after the seize). Under
    // FILT_LO (`lo_set`) every Set row is `$00 v lo`, this one's lo 0.
    let head_row: Vec<u8> = match seed {
        Seed::Hold => vec![0x01, 0x00, 0x00],
        Seed::None | Seed::Fold => vec![],
        _ if lo_set => vec![0x00, fv0, 0x00],
        _ => vec![0x00, fv0],
    };
    if l.rows.is_empty() {
        if l.data.is_empty() || l.len == 0 {
            return Err("cutoff lane is empty".into());
        }
        let (fr, fc, entry, park, frow) = filt_table_frames(l)?;
        let (tbody, patch, groups) = encode_filt_table(&fr, &fc, entry, park, routing, lo_set);
        let hl = head_row.len();
        let mut body = head_row.clone();
        body.extend_from_slice(&tbody);
        let patch = patch.map(|p| {
            let p = p + hl;
            body[p] += hl as u8;
            p
        });
        notes.push(format!("cutoff TABLE lane packed as {} bytes", body.len()));
        let term = patch.map(|p| p - 1).unwrap_or(body.len() - 1);
        let (base, page) = put_filt(&body, patch, poolf, poolf2);
        return Ok(Placed {
            cur: base, base, len: body.len(), page, term, frame_row: frow,
            groups: groups.iter().map(|&(o, f, n)| (o + hl, f, n)).collect(),
            offs: Vec::new(), row_of: Vec::new(),   // a table lane is frames: `groups` carries its map
            subs: Vec::new(),
        });
    }
    let rows = rows_of(l);
    let armed = l.ctl.len() == rows.len();
    let fold = seed == Seed::Fold && matches!(rows[0], Row::Ramp { .. });
    let mut body: Vec<u8> = Vec::new();
    let mut prev_ctl: Option<u8> = None;
    let repeat = l.repeat as usize;
    let mut loop_off: Option<usize> = None;
    let mut frac: i32 = 0;   // a Set row's low nibble, in accumulator units, owed to the next ramp's first frame
    let mut offs: Vec<usize> = Vec::new();
    let mut subs: Vec<(usize, usize)> = Vec::new();
    let mut lap: Option<(i32, u8)> = None;   // a folded loop's first step: its slope and frames
    // Under GOC_FILT_STOP a tail that stops (a lone Set, or zero ramps under park_stop) is
    // never re-entered, so its target restates no ctl, and a zero ramp there that changes nothing
    // is not emitted -- the $ff lands right after the program's last real row, as GT's `$ff 00`
    let tail0 = &rows[repeat.min(rows.len())..];
    let stops = (tail0.len() == 1 && matches!(tail0[0], Row::Set(_)))
        || (park_stop && !tail0.is_empty() && tail0.iter().all(|r| matches!(r, Row::Ramp { d: 0, .. })));
    let filt_stop = stops && std::env::var_os("GOC_FILT_STOP").is_some();
    for (i, r) in rows.iter().enumerate() {
        offs.push(body.len());   // the row's own first byte, SETF prefix included
        if i == repeat {
            loop_off = Some(body.len());
            if !filt_stop {
                prev_ctl = None;   // the loop target restates its ctl
            }
        }
        if filt_stop && i >= repeat && matches!(r, Row::Ramp { d: 0, .. })
            && (!armed || Some(l.ctl[i]) == prev_ctl)
            && (i == 0 || l.routes.get(i) == l.routes.get(i - 1))
        {
            continue;
        }
        let rt = l.routes.get(i).copied().filter(|&r| r != 0).unwrap_or(routing);   // per-row routing (Lane.routes)
        if armed && (Some(l.ctl[i]) != prev_ctl || (i > 0 && l.routes.get(i) != l.routes.get(i - 1))) {
            let c = l.ctl[i];
            subs.push((body.len(), 0));
            body.push(0x80 | ((c & 7) << 3));
            body.push((c & 0xf0) | rt);
            prev_ctl = Some(c);
            if i == repeat {
                loop_off = Some(body.len() - 2);
            }
        }
        let (mut d, mut n) = match *r {
            Row::Set(v) => {
                // `$00 v`: the high byte of the 12-bit value; the walker zeroes the accumulator's
                // low byte, so the low nibble (bits 4-7 of the 16-bit accumulator) is carried into
                // the first frame of the ramp that follows, where SF2's own accumulator has it.
                // Under FILT_LO the row carries it (`$00 v lo`), so a Set that holds keeps it too.
                subs.push((body.len(), 1));
                body.push(0x00);
                body.push(((v >> 4) & 0xff) as u8);
                if lo_set {
                    body.push(((v & 0x0f) << 4) as u8);
                } else {
                    frac = ((v & 0x0f) << 4) as i32;
                }
                continue;
            }
            Row::Ramp { d, n } => (d, n),
        };
        if i == 0 && fold {
            let acc = ((fv0 as i32) << 8) + d;
            subs.push((body.len(), 1));
            body.push(0x00);
            body.push((acc >> 8) as u8);
            if lo_set {
                body.push(acc as u8);
            } else {
                frac = acc & 0xff;
            }
            n -= 1;
        }
        let owed = frac != 0 && n > 0;
        if owed {
            let d1 = d + frac;
            subs.push((body.len(), 1));
            body.push(1);
            body.push((d1 & 0xff) as u8);
            body.push(((d1 >> 8) & 0xff) as u8);
            n -= 1;
        }
        frac = 0;
        if i == 0 && fold && repeat == 0 {
            // A lap carries the running value on, so it must not come back through the Set: the
            // frames the way in spent on it are played again at the end, and the loop lands after.
            loop_off = Some(body.len());
            lap = Some((d, 1 + owed as u8));
        }
        let _ = &mut d;
        while n > 0 {
            let take = n.min(0x7e);
            subs.push((body.len(), take as usize));
            body.push(take as u8);
            body.push((d & 0xff) as u8);
            body.push(((d >> 8) & 0xff) as u8);
            n -= take;
        }
    }
    let mut loop_off = loop_off.ok_or_else(|| format!("cutoff curve repeat row {repeat} past its {} rows", rows.len()))?;
    if !head_row.is_empty() {
        let mut head = head_row.clone();   // set the seize's cutoff (FV0), or hold it
        head.extend_from_slice(&body);
        body = head;
        loop_off += head_row.len();
        for o in offs.iter_mut() {
            *o += head_row.len();
        }
        for s in subs.iter_mut() {
            s.0 += head_row.len();
        }
        subs.insert(0, (0, 1));   // the seize frame's own row, which no lane row owns
    }
    let tail = &rows[repeat.min(rows.len())..];
    let dead = !tail.is_empty() && tail.iter().all(|r| matches!(r, Row::Ramp { d: 0, .. }));
    let settles = tail.len() == 1 && matches!(tail[0], Row::Set(_));
    if let Some((d, steps)) = lap.filter(|_| !(settles || (dead && park_stop))) {
        offs.push(body.len());
        if armed {
            let c = l.ctl[0];
            subs.push((body.len(), 0));
            body.push(0x80 | ((c & 7) << 3));
            body.push((c & 0xf0) | l.routes.first().copied().filter(|&r| r != 0).unwrap_or(routing));
        }
        subs.push((body.len(), steps as usize));
        body.push(steps);
        body.push((d & 0xff) as u8);
        body.push(((d >> 8) & 0xff) as u8);
    }
    let term = body.len();
    if settles || (dead && park_stop) {
        body.push(0xff);
        let (base, page) = put_filt(&body, None, poolf, poolf2);
        let row_of = (0..offs.len() as u16).map(Some).collect();
        return Ok(Placed { cur: base, base, len: body.len(), page, offs, row_of, term, subs, ..Placed::default() });
    }
    body.push(0x7f);
    body.push(loop_off as u8);
    let p = body.len() - 1;
    let (base, page) = put_filt(&body, Some(p), poolf, poolf2);
    // a cutoff curve is 1:1 with its lane, but for a folded loop's first step, which is row 0's
    let row_of = (0..offs.len() as u16).map(|r| Some(if r as usize >= rows.len() { 0 } else { r })).collect();
    Ok(Placed { cur: base, base, len: body.len(), page, offs, row_of, term, subs, ..Placed::default() })
}
