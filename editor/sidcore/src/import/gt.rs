//! GoatTracker import.
//!
//! The container half reads the header, orderlists and tempo in `gsong.c loadsong`'s shape; the
//! table walkers, the decision layer and the lowering follow. GT's command triples go onto the
//! step directly rather than through a deduped table.

use std::collections::BTreeMap;

/// GT command numbers (GTUltra's `src/gcommon.h`).
pub const C_PORTAUP: u8 = 1;
pub const C_PORTADOWN: u8 = 2;
pub const C_TONEPORTA: u8 = 3;
pub const C_VIBRATO: u8 = 4;
pub const C_FUNKTEMPO: u8 = 14;
pub const C_TEMPO: u8 = 15;
/// Speed table, the fourth of the four.
pub const STBL: usize = 3;

/// GT's note index 0 is C-0; ours is one semitone below, so C-0 is our index 1.
pub const NOTE_OFFSET: u8 = 1;

/// Serialised as a 10-element list, not an object: the tuple
/// `[ad, sr, wtbl, ptbl, ftbl, stbl, vibdelay, gatetimer, firstwave, name]`.
#[derive(PartialEq, Debug, Clone)]
pub struct Instr {
    pub ad: u8,
    pub sr: u8,
    pub wtbl: u8,
    pub ptbl: u8,
    pub ftbl: u8,
    pub stbl: u8,
    pub vibdelay: u8,
    pub gatetimer: u8,
    pub firstwave: u8,
    pub name: String,
}

/// Everything the container half decides.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct Container {
    pub ident: String,
    pub songname: String,
    pub authorname: String,
    pub nchn: u8,
    pub nsub: u8,
    pub mult: u32,
    pub orderlists: Vec<Vec<u8>>,
    pub instr: Vec<Instr>,
    pub ltable: Vec<Vec<u8>>,
    pub rtable: Vec<Vec<u8>>,
    pub patterns: Vec<Vec<u8>>,
    pub info: BTreeMap<String, u32>,
    /// per channel: the (transpose, pattern) placements the orderlist expands to
    pub placements: Vec<Vec<(i16, u8)>>,
    /// per channel: [why it cannot be a loop point, or null] + [the placement, or null]
    pub restart: Vec<(Option<String>, Option<usize>)>,
    pub loop_clip: usize,
    pub used_patt: Vec<u8>,
    pub tempo_vals: Vec<u32>,
    pub funk_pairs: Vec<(u8, u8)>,
    pub use_swing: bool,
    pub song_speed: u32,
    pub song_swing: u32,
    /// bytes from an unknown trailing block to the end of the file, which nothing reads
    #[serde(skip)]
    pub unread: usize,
    /// note rows on channels 4-6 of a 6-channel file that plays three voices
    #[serde(skip)]
    pub skipped_rows: usize,
}

type InstrTuple = (u8, u8, u8, u8, u8, u8, u8, u8, u8, String);

impl serde::Serialize for Instr {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (self.ad, self.sr, self.wtbl, self.ptbl, self.ftbl, self.stbl, self.vibdelay,
         self.gatetimer, self.firstwave, self.name.clone()).serialize(s)
    }
}

impl<'de> serde::Deserialize<'de> for Instr {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let t = InstrTuple::deserialize(d)?;
        Ok(Instr { ad: t.0, sr: t.1, wtbl: t.2, ptbl: t.3, ftbl: t.4, stbl: t.5,
                   vibdelay: t.6, gatetimer: t.7, firstwave: t.8, name: t.9 })
    }
}

struct Cur<'a> {
    raw: &'a [u8],
    pos: usize,
}

impl<'a> Cur<'a> {
    fn u8(&mut self) -> Result<u8, String> {
        let v = *self.raw.get(self.pos).ok_or("unexpected end of file")?;
        self.pos += 1;
        Ok(v)
    }
    fn blk(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos + n;
        if end > self.raw.len() {
            return Err("unexpected end of file".into());
        }
        let v = &self.raw[self.pos..end];
        self.pos = end;
        Ok(v)
    }
    fn le32(&mut self) -> Result<u32, String> {
        let b = self.blk(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

fn latin1(b: &[u8]) -> String {
    let end = b.iter().rposition(|&c| c != 0).map_or(0, |i| i + 1);
    b[..end].iter().map(|&c| c as char).collect()
}

/// `determinechannels` (gsong.c:2151): try 6 channels and require a valid $ff endmark plus an
/// in-range restart position on every orderlist; fall back to 3 when that fails.
fn channels_fit(raw: &[u8], mut q: usize, n: usize) -> bool {
    let songs = match raw.get(q) { Some(&v) => v, None => return false };
    q += 1;
    for _ in 0..songs {
        for _ in 0..n {
            let ln = match raw.get(q) { Some(&v) => v as usize, None => return false };
            q += 1;
            if q + ln + 1 > raw.len() {
                return false;
            }
            let buf = &raw[q..q + ln + 1];
            q += ln + 1;
            if buf.len() < 2 || buf[buf.len() - 2] != 0xff || (buf[buf.len() - 1] as usize) >= ln + 1 {
                return false;
            }
        }
    }
    true
}

/// `updateCompressedSeq` (gplay.c:1449-1492): the code sets `repeat = byte - $D0` and re-reads
/// the pattern number `repeat` more times, so the stored byte $D0 plays a pattern once and $DF
/// sixteen times. The editor shows the byte as `(n+1) & $F` (gdisplay.c:285), so the readme's
/// `R0`, which repeats a pattern 16 times, is the byte $DF.
///
/// Returns the placements, the restart byte, the transpose the list ends on, and per orderlist
/// byte the placement a restart there plays first. A restart reaches a pattern byte with the
/// repeat spent, so inside a $Dx run it re-enters at the last repetition.
fn expand_ol(ol: &[u8]) -> (Vec<(i16, u8)>, Option<u8>, i16, BTreeMap<usize, usize>) {
    let mut place: Vec<(i16, u8)> = Vec::new();
    let (mut trans, mut rep, mut i, mut guard) = (0i16, 0u8, 0usize, 0);
    let mut loop_at = None;
    let mut at: BTreeMap<usize, usize> = BTreeMap::new();
    while i < ol.len() && guard < 4096 {
        guard += 1;
        let b = ol[i];
        if b == 0xff {
            loop_at = Some(if i + 1 < ol.len() { ol[i + 1] } else { 0 });
            break;
        }
        if (0xe0..0xff).contains(&b) {
            at.entry(i).or_insert(place.len());
            trans = b as i16 - 0xf0;
            i += 1;
            continue;
        }
        if (0xd0..0xe0).contains(&b) {
            at.entry(i).or_insert(place.len());
            rep = b - 0xd0;
            i += 1;
            continue;
        }
        place.push((trans, b));
        if rep != 0 {
            rep -= 1;
        } else {
            at.insert(i, place.len() - 1);
            i += 1;
        }
    }
    (place, loop_at, trans, at)
}

fn swing_word(prog: &[u32], base: u32) -> Option<u32> {
    if prog.is_empty() || prog.len() > 4 {
        return None;
    }
    let offs: Vec<i64> = prog.iter().map(|&v| v as i64 - base as i64).collect();
    if offs.iter().any(|&o| !(0..=7).contains(&o)) {
        return None;
    }
    Some(((prog.len() as u32) << 12)
        | offs.iter().enumerate().map(|(i, &o)| (o as u32) << (3 * i)).sum::<u32>())
}

/// A GT tempo (ticks a row) as the song's tick length, undivided: the model carries
/// `params.multispeed` = N and every length in the file is in calls of the play routine, so an 8x
/// tune's tempo 48 stays 48 and its shortest tick is 8 calls, not one frame.
fn frames(t: u8) -> u32 {
    (t as u32).max(1)
}

pub fn parse(raw: &[u8], subtune: usize, mult_override: Option<u32>) -> Result<Container, String> {
    let mut c = Cur { raw, pos: 0 };
    let ident = c.blk(4)?.to_vec();
    if ident == b"GTS2" || ident == b"GTS!" {
        return Err(format!("{} is a GoatTracker 1/2 song -- only the 4-table GTS3/GTS4/GTS5 shape \
                            is supported (its speedtable is synthesised on load)",
                           String::from_utf8_lossy(&ident)));
    }
    if ident != b"GTS3" && ident != b"GTS4" && ident != b"GTS5" {
        return Err(format!("not a GoatTracker song (ident {:?})", String::from_utf8_lossy(&ident)));
    }
    let songname = latin1(c.blk(32)?);
    let authorname = latin1(c.blk(32)?);
    c.blk(32)?; // copyright

    let nchn: usize = if channels_fit(raw, c.pos, 6) { 6 } else { 3 };
    let nsub = c.u8()? as usize;
    let mut orderlists: Vec<Vec<Vec<u8>>> = Vec::new();
    for _ in 0..nsub {
        let mut sub = Vec::new();
        for _ in 0..nchn {
            let n = c.u8()? as usize;
            sub.push(c.blk(n + 1)?.to_vec());
        }
        orderlists.push(sub);
    }
    if subtune >= nsub {
        return Err(format!("subtune {subtune} requested, song has {nsub}"));
    }

    let ninstr = c.u8()? as usize;
    // instrument 0 is the empty one
    let mut instr = vec![Instr { ad: 0, sr: 0, wtbl: 0, ptbl: 0, ftbl: 0, stbl: 0,
                                 vibdelay: 0, gatetimer: 0, firstwave: 0, name: String::new() }];
    for _ in 0..ninstr {
        let f = c.blk(9)?.to_vec();
        let name = latin1(c.blk(16)?);
        instr.push(Instr { ad: f[0], sr: f[1], wtbl: f[2], ptbl: f[3], ftbl: f[4], stbl: f[5],
                           vibdelay: f[6], gatetimer: f[7], firstwave: f[8], name });
    }

    let (mut ltable, mut rtable) = (Vec::new(), Vec::new());
    for _ in 0..4 {
        let n = c.u8()? as usize;
        ltable.push(c.blk(n)?.to_vec());
        rtable.push(c.blk(n)?.to_vec());
    }

    let npatt = c.u8()? as usize;
    let mut patterns = Vec::new();
    for _ in 0..npatt {
        let rows = c.u8()? as usize;
        patterns.push(c.blk(rows * 4)?.to_vec());
    }

    // Trailing GTUltra blocks. Only $1f carries anything needed (the HR ADSR and the speed
    // multiplier); $9a pan and $9b SIDTracker64 are read past so a bad parse is visible.
    let mut info: BTreeMap<String, u32> = BTreeMap::new();
    let mut unread = 0usize;
    while c.pos < raw.len() {
        let at = c.pos;
        let b = c.u8()?;
        if b == 0x1f {
            let f = c.blk(5)?.to_vec();
            for (k, v) in ["finevib", "optpulse", "optrt", "ntsc", "sidmodel"].iter().zip(f) {
                info.insert(k.to_string(), v as u32);
            }
            info.insert("adparam".into(), c.le32()?);
            info.insert("multiplier".into(), c.le32()?);
            info.insert("maxsidchn".into(), c.le32()?);
            let st = c.u8()?;
            info.insert("stereo".into(), st as u32);
        } else if b == 0x9a {
            c.blk(ninstr)?;
        } else if b == 0x9b {
            c.u8()?;
        } else {
            unread = raw.len() - at; // unknown trailing block; stopped reading
            break;
        }
    }
    let consumed_all = c.pos == raw.len();

    // Ticks per frame, not a tempo scale: GT calls its play routine MULT times per refresh. A
    // plain GT2 file carries no trace of it, so the caller can give it.
    let mult = mult_override.or_else(|| info.get("multiplier").copied()).unwrap_or(1).max(1);

    // A 6-channel file is not necessarily a two-SID song: GTUltra saves channels 4-6 whenever one
    // of their orderlists names a pattern holding data, and its player never runs a channel past
    // the song's voice count, so maxsidchn 3 makes them silent whatever they hold.
    if nchn != 3 && (info.get("maxsidchn") != Some(&3) || !consumed_all) {
        return Err(format!(
            "{nchn}-channel (two-SID) song (maxsidchn {}). SIDbase is one SID / three voices, and \
             picking three of six voices would be a different arrangement, not a lossy one.",
            info.get("maxsidchn").map_or("absent".to_string(), |v| v.to_string())));
    }
    let skipped_rows = (3..nchn)
        .flat_map(|ch| expand_ol(&orderlists[subtune][ch]).0)
        .map(|(_, p)| patterns.get(p as usize).map_or(0, |d| {
            d.chunks_exact(4).take_while(|r| r[0] != 0xff).filter(|r| (0x60..=0xbc).contains(&r[0])).count()
        }))
        .sum();

    // The loop point. A GT channel restarts at its own orderlist byte; ours is one clip index for
    // all three voices, each wrapping to its own clip of that index -- GT's wrap exactly when the
    // three restart at the same placement.
    let mut placements: Vec<Vec<(i16, u8)>> = Vec::new();
    let mut restart: Vec<(Option<String>, Option<usize>)> = Vec::new();
    for ch in 0..3 {
        let ol = &orderlists[subtune][ch];
        let (p, loop_at, end_trans, at) = expand_ol(ol);
        let la = loop_at.unwrap_or(0) as usize;
        let k = at.get(&la).copied();
        let entry = match k {
            None => (Some("past the end".to_string()), None),
            Some(k) if k >= p.len() => (Some("past the end".to_string()), None),
            Some(k) => {
                let b = ol.get(la).copied().unwrap_or(0);
                if !(0xe0..0xff).contains(&b) && p[k].0 != end_trans {
                    (Some(format!("transpose {end_trans:+} at the wrap, {:+} on the first pass", p[k].0)), None)
                } else {
                    (None, Some(k))
                }
            }
        };
        placements.push(p);
        restart.push(entry);
    }
    let mut loop_clip = 0usize;
    let ks: std::collections::BTreeSet<Option<usize>> = restart.iter().map(|r| r.1).collect();
    if ks.len() == 1 {
        if let Some(k) = restart[0].1 {
            loop_clip = k;
        }
    }

    let mut used_patt: Vec<u8> = Vec::new();
    for pl in &placements {
        for &(_, p) in pl {
            if !used_patt.contains(&p) {
                used_patt.push(p);
            }
        }
    }
    used_patt.sort_unstable();
    for &p in &used_patt {
        if p as usize >= npatt {
            return Err(format!("orderlist references pattern {p}, song has {npatt}"));
        }
    }

    // GoatTracker's default tempo scales with the multiplier (gplay.c:63 `tempo = 6*multiplier-1`),
    // so a song with no FXY row runs 6*N calls a row.
    let default_tempo = 6 * mult;
    let mut tempo_vals: Vec<u32> = vec![default_tempo];
    let mut funk_pairs: Vec<(u8, u8)> = Vec::new();
    let stbl_pair = |idx: u8| -> Option<(u8, u8)> {
        if idx == 0 || (idx as usize - 1) >= ltable[STBL].len() {
            None
        } else {
            Some((ltable[STBL][idx as usize - 1], rtable[STBL][idx as usize - 1]))
        }
    };
    for &p in &used_patt {
        let d = &patterns[p as usize];
        for row in d.chunks_exact(4) {
            if row[0] == 0xff {
                break;
            }
            let (cmd, dat) = (row[2], row[3]);
            if cmd == C_TEMPO {
                if (3..0x80).contains(&dat) {
                    tempo_vals.push(frames(dat));
                }
            } else if cmd == C_FUNKTEMPO {
                if let Some(pr) = stbl_pair(dat) {
                    funk_pairs.push(pr);
                    tempo_vals.push(frames(pr.0));
                    tempo_vals.push(frames(pr.1));
                }
            }
        }
    }
    // A funktempo groove and a flat tempo must share one base: CMD_SWING carries offsets above
    // song_speed and CMD_TEMPO rewrites song_speed without clearing them.
    let mut use_swing = !funk_pairs.is_empty();
    let mut song_speed = default_tempo;
    if use_swing {
        song_speed = *tempo_vals.iter().min().unwrap();
        if tempo_vals.iter().max().unwrap() - song_speed > 7 {
            use_swing = false;
            song_speed = default_tempo;
        }
    }
    let song_swing = if use_swing { swing_word(&[default_tempo], song_speed).unwrap_or(0) } else { 0 };

    Ok(Container {
        ident: String::from_utf8_lossy(&ident).to_string(),
        songname, authorname,
        nchn: nchn as u8, nsub: nsub as u8, mult,
        orderlists: orderlists[subtune].clone(),
        instr, ltable, rtable, patterns, info,
        placements, restart, loop_clip, used_patt,
        tempo_vals, funk_pairs, use_swing, song_speed, song_swing,
        unread, skipped_rows,
    })
}

// ==== the table walkers ====
//
// GT keeps four tables of (left, right) byte pairs, walked from a 1-based pointer. Every walker
// shares the same trap set: a $ff jump whose right side is a 1-based destination (0 = stop), a
// self-jump that parks rather than loops, a fall-through into rows already emitted, and a row
// index that can run off the end of the table.

/// The editor's curve-row shape, shared with the SF2 import: one format, one type.
pub use super::sf2::CurveRow;

pub const WTBL: usize = 0;
pub const PTBL: usize = 1;
pub const FTBL: usize = 2;

/// GT wave-table note column -> (our pitch-lane value, fixed-note flag), or None to hold.
///
/// gplay.c:965-973: $80 keeps the frequency; below it the value is added to the played note and
/// masked to 7 bits, so $60-$7f are -32..-1; above it the low 7 bits are an absolute note.
pub fn map_note(n: u8) -> Option<(u8, u8)> {
    if n == 0x80 {
        return None;
    }
    if n < 0x80 {
        let v = if n >= 0x60 { n as i32 - 0x100 } else { n as i32 };
        Some(((v & 0xff) as u8, 0))
    } else {
        Some((((n & 0x7f) + NOTE_OFFSET) & 0xff, 1))
    }
}

/// GT's 12-bit pulse width -> our 8-bit lane value. $7f is the packed flat table's loop marker,
/// so it is nudged here, before both walks see it.
pub fn to_native_8(v12: u16) -> u8 {
    let v = ((v12 >> 4) & 0xff) as u8;
    if v == 0x7f { 0x7e } else { v }
}

const HOLD_LAST: i64 = -1;

/// A frame of a wave program: (waveform or hold, note column or hold).
pub type WaveFrame = (Option<u8>, Option<(u8, u8)>);

/// GT WTBL walk from 1-based `wptr`, unrolled to one entry per frame.
///
/// Left side (gplay.c:716-770): $00 no wave change, $01-$0f delay v frames and apply the note
/// column on frame v+1, $10-$df waveform, $e0-$ef waveform with no waveform bits, $f0-$fe execute
/// a pattern command (1 frame, waveform unchanged, note column skipped), $ff jump.
pub fn extract_wave_program(
    l: &[u8], r_tbl: &[u8], wptr: u8, firstwave: u8,
) -> (Vec<WaveFrame>, usize, usize) {
    let mut frames: Vec<WaveFrame> = Vec::new();
    let mut row_start: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut rep: Option<i64> = None;
    let mut hops = 0;
    let mut r: i64 = wptr as i64 - 1;
    let mut n_embedded_cmd = 0usize;
    while frames.len() < 1024 && hops < 64 {
        if r < 0 || r as usize >= l.len() {
            break;
        }
        let (v, n) = (l[r as usize], r_tbl[r as usize]);
        if v == 0xff {
            hops += 1;
            if n == 0 {
                rep = Some(HOLD_LAST);
                break;
            }
            let d = n as i64 - 1;
            if d == r {
                rep = Some(HOLD_LAST);
                break;
            }
            if let Some(&i) = row_start.get(&d) {
                rep = Some(i as i64);
                break;
            }
            r = d;
            continue;
        }
        if let Some(&i) = row_start.get(&r) {
            rep = Some(i as i64);
            break;
        }
        row_start.insert(r, frames.len());
        if v <= 0x0f {
            for _ in 0..v {
                frames.push((None, None));
            }
            frames.push((None, map_note(n)));
        } else if v <= 0xdf {
            frames.push((Some(v), map_note(n)));
        } else if v <= 0xef {
            frames.push((Some(v & 0x0f), map_note(n)));
        } else {
            n_embedded_cmd += 1;
            frames.push((None, None));
        }
        r += 1;
    }
    if frames.is_empty() {
        frames.push((None, None));
    }
    let mut rep = match rep {
        Some(i) if i != HOLD_LAST => i as usize,
        _ => {
            // A stopped program executes its last row once and never again, so the lane's loop
            // must sit on a hold frame with no note column -- looping the row itself would fire
            // its note column every frame.
            frames.push((None, None));
            frames.len() - 1
        }
    };
    // GT's wave program starts one frame late: the trigger frame writes `firstwave` and the note's
    // own pitch and jumps to NEXTCHN, so WAVEEXEC first runs on the frame after. The firstwave is
    // written raw, as GoatTracker writes it -- $09 is gate+test with no waveform, and that is what
    // its own export shows on every init frame.
    let first_wf = frames.iter().find_map(|&(w, _)| w).unwrap_or(0x10);
    let gate = match firstwave {
        0x01..=0xfd => firstwave,
        0xff => (first_wf & 0xf0) | 0x01, // gate on, wave unchanged
        0xfe => first_wf & 0xf0,          // gate off, wave unchanged
        _ => first_wf,                    // $00: legato, all unchanged
    };
    frames.insert(0, (Some(gate), Some((0, 0))));
    rep += 1; // every row shifted; the gate frame is never looped to
    (frames, rep, n_embedded_cmd)
}

/// GT PTBL walk from 1-based `pptr`, one 8-bit value per frame (gplay.c:1108-1157).
///
/// $8X sets a 12-bit width and takes one frame; $01-$7f is a ramp adding the signed right side
/// every frame for `left` frames; $ff jumps. A left side of $00 is degenerate -- the driver never
/// advances off it -- so it holds the last value.
pub fn extract_pulse_program(l: &[u8], r_tbl: &[u8], pptr: u8) -> (Vec<u8>, usize) {
    let mut frames: Vec<u16> = Vec::new();
    let mut row_start: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut rep: Option<i64> = None;
    let (mut hops, mut cur, mut r) = (0, 0u16, pptr as i64 - 1);
    while frames.len() < 1024 && hops < 64 {
        if r < 0 || r as usize >= l.len() {
            break;
        }
        let (v, n) = (l[r as usize], r_tbl[r as usize]);
        if v == 0xff {
            hops += 1;
            if n == 0 {
                rep = Some(HOLD_LAST);
                break;
            }
            let d = n as i64 - 1;
            if d == r {
                rep = Some(HOLD_LAST);
                break;
            }
            if let Some(&i) = row_start.get(&d) {
                rep = Some(i as i64);
                break;
            }
            r = d;
            continue;
        }
        if let Some(&i) = row_start.get(&r) {
            rep = Some(i as i64);
            break;
        }
        row_start.insert(r, frames.len());
        if v >= 0x80 {
            cur = (((v & 0x0f) as u16) << 8) | n as u16;
            frames.push(cur);
        } else if v == 0 {
            rep = Some(HOLD_LAST);
            break;
        } else {
            let step = if n >= 0x80 { n as i32 - 0x100 } else { n as i32 };
            for _ in 0..v {
                cur = ((cur as i32 + step) & 0xfff) as u16;
                frames.push(cur);
            }
        }
        r += 1;
    }
    if frames.is_empty() {
        frames.push(0);
    }
    let rep = match rep {
        Some(i) if i != HOLD_LAST => i as usize,
        _ => frames.len() - 1,
    };
    (frames.into_iter().map(to_native_8).collect(), rep)
}

/// The same PTBL walk kept as the polyline GT already stores. GT's rows are our rows, so nothing
/// is approximated: the width keeps all 12 bits and the frame counts are GT's own.
pub fn extract_pulse_curve(l: &[u8], r_tbl: &[u8], pptr: u8) -> (Vec<CurveRow>, usize) {
    let mut rows: Vec<CurveRow> = Vec::new();
    let mut row_start: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut rep: Option<usize> = None;
    let (mut hops, mut r) = (0, pptr as i64 - 1);
    while rows.len() < 120 && hops < 64 {
        if r < 0 || r as usize >= l.len() {
            break;
        }
        let (v, n) = (l[r as usize], r_tbl[r as usize]);
        if v == 0xff {
            hops += 1;
            if n == 0 {
                // `$ff 00` stops the program and the width holds. A last Ramp repeated would ramp
                // on, so a zero-ramp tail is pack3's stop; a last Set repeated already settles.
                if matches!(rows.last(), Some(CurveRow::Ramp { .. })) {
                    rows.push(CurveRow::Ramp { d: 0, n: 1 });
                }
                rep = Some(rows.len().saturating_sub(1));
                break;
            }
            let d = n as i64 - 1;
            if d == r {
                rep = Some(rows.len().saturating_sub(1));
                break;
            }
            if let Some(&i) = row_start.get(&d) {
                rep = Some(i);
                break;
            }
            r = d;
            continue;
        }
        if let Some(&i) = row_start.get(&r) {
            rep = Some(i);
            break;
        }
        row_start.insert(r, rows.len());
        if v >= 0x80 {
            rows.push(CurveRow::Set((((v & 0x0f) as u16) << 8) | n as u16));
        } else if v == 0 {
            rep = Some(rows.len().saturating_sub(1));
            break;
        } else {
            let step = if n >= 0x80 { n as i32 - 0x100 } else { n as i32 };
            let mut left = v as u32;
            while left > 0 {
                // a duration byte stops below the $7f marker
                let take = left.min(0x7e);
                rows.push(CurveRow::Ramp { d: step, n: take });
                left -= take;
            }
        }
        r += 1;
    }
    if rows.is_empty() {
        rows.push(CurveRow::Set(0));
    }
    let rep = rep.unwrap_or(rows.len() - 1);
    (rows.clone(), rep.min(rows.len() - 1))
}

/// GT FTBL walk from 1-based `fptr`, one (cutoff, ctl) per frame (gplay.c:386-428).
///
/// $00 sets the cutoff from the right side, $01-$7f ramps it for `left` frames, $80-$f0 sets the
/// passband and $d417 -- and if the next row is a $00 it runs on the same frame -- $ff jumps.
pub fn extract_filt_program(
    l: &[u8], r_tbl: &[u8], fptr: u8,
) -> (Vec<(u8, Option<u8>)>, usize, Option<u8>) {
    let mut frames: Vec<(u8, Option<u8>)> = Vec::new();
    let mut row_start: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut rep: Option<i64> = None;
    let (mut hops, mut r) = (0, fptr as i64 - 1);
    let (mut cur, mut ctl, mut d417): (u8, Option<u8>, Option<u8>) = (0, None, None);
    while frames.len() < 1024 && hops < 64 {
        if r < 0 || r as usize >= l.len() {
            break;
        }
        let (v, n) = (l[r as usize], r_tbl[r as usize]);
        if v == 0xff {
            hops += 1;
            if n == 0 {
                rep = Some(HOLD_LAST);
                break;
            }
            let d = n as i64 - 1;
            if d == r {
                rep = Some(HOLD_LAST);
                break;
            }
            if let Some(&i) = row_start.get(&d) {
                rep = Some(i as i64);
                break;
            }
            r = d;
            continue;
        }
        if let Some(&i) = row_start.get(&r) {
            rep = Some(i as i64);
            break;
        }
        row_start.insert(r, frames.len());
        if v >= 0x80 {
            ctl = Some((n & 0xf0) | ((v & 0x70) >> 4)); // (resonance << 4) | passband
            d417 = Some(n);
            r += 1;
            if r >= 0 && (r as usize) < l.len() && l[r as usize] == 0x00 {
                // a set-cutoff row runs on the same frame
                row_start.insert(r, frames.len());
                cur = r_tbl[r as usize];
                r += 1;
            }
            frames.push((cur, ctl));
            continue;
        }
        if v == 0x00 {
            cur = n;
            frames.push((cur, ctl));
        } else {
            let step = if n >= 0x80 { n as i32 - 0x100 } else { n as i32 };
            for _ in 0..v {
                cur = ((cur as i32 + step) & 0xff) as u8;
                frames.push((cur, ctl));
            }
        }
        r += 1;
    }
    if frames.is_empty() {
        frames.push((0, None));
    }
    let rep = match rep {
        Some(i) if i != HOLD_LAST => i as usize,
        _ => frames.len() - 1,
    };
    (frames, rep, d417)
}

/// The same FTBL walk kept as the polyline GT already stores.
///
/// The cutoff accumulator is filt_val:filt_lo, so one GT cutoff step is 256 of it and a GT ramp
/// row is one of our Ramp rows. Deltas are emitted congruent mod 65536 rather than clamped: the
/// accumulator wraps there and only its high byte is read, so -256 and +65280 are the same step.
///
/// Returns (rows, repeat row, ctl per row, d417, routing per row).
pub fn extract_filt_curve(
    l: &[u8], r_tbl: &[u8], fptr: u8, goc_filt_stop: bool,
) -> (Vec<CurveRow>, usize, Vec<Option<u8>>, Option<u8>, Vec<u8>) {
    let mut rows: Vec<CurveRow> = Vec::new();
    let mut ctls: Vec<Option<u8>> = Vec::new();
    let mut routs: Vec<u8> = Vec::new();
    let mut row_start: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut rep: Option<usize> = None;
    let (mut hops, mut r) = (0, fptr as i64 - 1);
    let (mut cur, mut ctl, mut d417): (u8, Option<u8>, Option<u8>) = (0, None, None);
    macro_rules! emit {
        ($d:expr, $n:expr) => {{
            let d = ($d + 0x8000).rem_euclid(0x10000) - 0x8000; // signed 16, congruent mod the accumulator
            let mut n: u32 = $n;
            while n > 0 {
                let take = n.min(0x7e);
                rows.push(CurveRow::Ramp { d, n: take });
                ctls.push(ctl);
                routs.push(d417.unwrap_or(0) & 0x0f);
                n -= take;
            }
        }};
    }
    while rows.len() < 120 && hops < 64 {
        if r < 0 || r as usize >= l.len() {
            break;
        }
        let (v, n) = (l[r as usize], r_tbl[r as usize]);
        if v == 0xff {
            hops += 1;
            if n == 0 {
                break; // stop: park on the hold row appended below
            }
            let d = n as i64 - 1;
            if d == r {
                break; // a self-jump is GT's park, same as $ff 00
            }
            if let Some(&i) = row_start.get(&d) {
                rep = Some(i);
                break;
            }
            r = d;
            continue;
        }
        if let Some(&i) = row_start.get(&r) {
            rep = Some(i);
            break;
        }
        row_start.insert(r, rows.len());
        if v >= 0x80 {
            ctl = Some((n & 0xf0) | ((v & 0x70) >> 4));
            d417 = Some(n);
            r += 1;
            if r >= 0 && (r as usize) < l.len() && l[r as usize] == 0x00 {
                // GT's set row is absolute and so is the lane's Set (12-bit, the pulse
                // convention); the packer lands it on the seize frame under the origin's `none`
                // seed. A one-frame ramp in its place would be relative to the cutoff this walk
                // assumes, which the SID need not hold.
                row_start.insert(r, rows.len());
                cur = r_tbl[r as usize];
                r += 1;
                rows.push(CurveRow::Set((cur as u16) << 4));
                ctls.push(ctl);
                routs.push(d417.unwrap_or(0) & 0x0f);
            } else {
                emit!(0i32, 1u32);
            }
            continue;
        }
        if v == 0x00 {
            rows.push(CurveRow::Set((n as u16) << 4));
            ctls.push(ctl);
            routs.push(d417.unwrap_or(0) & 0x0f);
            cur = n;
        } else {
            let step = if n >= 0x80 { n as i32 - 0x100 } else { n as i32 };
            emit!(step * 256, v as u32);
            cur = ((cur as i32 + step * v as i32) & 0xff) as u8;
        }
        r += 1;
    }
    let rep = match rep {
        Some(i) => i,
        None => {
            // GT's stop holds the cutoff where it left it. Looping the last row instead would keep
            // ramping for ever, so the park is its own d:0 row.
            if !(goc_filt_stop && matches!(rows.last(), Some(CurveRow::Set(_)))) {
                rows.push(CurveRow::Ramp { d: 0, n: 1 });
                ctls.push(ctl);
                routs.push(d417.unwrap_or(0) & 0x0f);
            }
            rows.len() - 1
        }
    };
    // The routing nibble per row where the program changes it; a lane's single `routing` is the
    // last set row's, so with that alone every earlier row would lose a voice.
    let uniq: std::collections::BTreeSet<u8> = routs.iter().copied().collect();
    let routs = if uniq.len() > 1 { routs } else { Vec::new() };
    let _ = cur;
    (rows.clone(), rep.min(rows.len().saturating_sub(1)), ctls, d417, routs)
}

/// Every walker over every table index, as one dump.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct WalkDump {
    /// keyed "<wptr>.<firstwave>", the four firstwave branches plus a plain waveform
    pub wave: BTreeMap<String, (Vec<WaveFrame>, usize)>,
    pub pulse: Vec<(Vec<u8>, usize)>,
    pub pulse_curve: Vec<(Vec<CurveRow>, usize)>,
    pub filt: Vec<(Vec<(u8, Option<u8>)>, usize, Option<u8>)>,
    pub filt_curve: Vec<(Vec<CurveRow>, usize, Vec<Option<u8>>, Option<u8>, Vec<u8>)>,
}

/// The firstwave values that separate `extract_wave_program`'s four branches.
pub const FIRSTWAVE_PROBES: [u8; 5] = [0x00, 0x09, 0x41, 0xfe, 0xff];

pub fn walk_all(raw: &[u8], subtune: usize, mult: Option<u32>, goc_filt_stop: bool)
    -> Result<WalkDump, String>
{
    let c = parse(raw, subtune, mult)?;
    let (lw, rw) = (&c.ltable[WTBL], &c.rtable[WTBL]);
    let (lp, rp) = (&c.ltable[PTBL], &c.rtable[PTBL]);
    let (lf, rf) = (&c.ltable[FTBL], &c.rtable[FTBL]);
    let mut wave = BTreeMap::new();
    for p in 1..=lw.len().min(255) {
        for fw in FIRSTWAVE_PROBES {
            let (f, rep, _) = extract_wave_program(lw, rw, p as u8, fw);
            wave.insert(format!("{p}.{fw}"), (f, rep));
        }
    }
    Ok(WalkDump {
        wave,
        pulse: (1..=lp.len().min(255)).map(|i| extract_pulse_program(lp, rp, i as u8)).collect(),
        pulse_curve: (1..=lp.len().min(255)).map(|i| extract_pulse_curve(lp, rp, i as u8)).collect(),
        filt: (1..=lf.len().min(255)).map(|i| extract_filt_program(lf, rf, i as u8)).collect(),
        filt_curve: (1..=lf.len().min(255))
            .map(|i| extract_filt_curve(lf, rf, i as u8, goc_filt_stop)).collect(),
    })
}

// ==== the decision layer ====
//
// A lane carries one rate for its whole program, so a frame-by-frame unroll of every pulse or
// filter program has to fit one 256-row flat table between them. When it does not, the frame
// sequence is sampled every N frames and the lane's speed byte replays it at that rate -- per
// program, not one step for the song, because decimating a hold is exact while decimating a
// 4-frame PWM sweep throws half its steps away.
//
// `dwell_steps` is a greedy optimiser scoring error-per-row-bought, and a different tie-break
// moves a whole song's lane data.

/// Shorten a per-frame program without changing what it emits: the loop section is replaced by
/// its minimal whole period, a lane that never moves becomes one row, and a one-shot tail already
/// holding the loop's value is dropped (only valid when the loop is a single value -- with a
/// longer loop, dropping a prefix row shifts the loop's phase).
/// A compressed program as `compress` gives it -- (rows, loop row) -- which is what identifies it.
type WaveKey = (Vec<(u8, u8)>, usize);

pub fn compress<T: PartialEq + Clone>(seq: &[T], rep: usize) -> (Vec<T>, usize) {
    if seq.is_empty() {
        return (Vec::new(), rep);
    }
    let rep = rep.min(seq.len());
    let tail = &seq[rep..];
    let m = tail.len();
    let mut lp = tail.to_vec();
    for p in 1..=m {
        if m % p == 0 && (0..m).all(|i| tail[i] == tail[i % p]) {
            lp = tail[..p].to_vec();
            break;
        }
    }
    let mut out: Vec<T> = seq[..rep].to_vec();
    out.extend(lp.iter().cloned());
    if out.is_empty() {
        return (out, rep);
    }
    if out.iter().all(|x| *x == out[0]) {
        return (vec![out[0].clone()], 0);
    }
    if lp.len() == 1 {
        let mut pre: Vec<T> = seq[..rep].to_vec();
        while pre.last().map_or(false, |x| *x == lp[0]) {
            pre.pop();
        }
        let r = pre.len();
        pre.extend(lp.iter().cloned());
        return (pre, r);
    }
    (out, rep)
}

/// Whatever the lane would do at or after frame `cap` is unobservable, so `rep` just clamps.
fn clip_reach<T: Clone>(frames: &[T], rep: usize, cap: Option<u64>) -> (Vec<T>, usize) {
    match cap {
        Some(c) if (c as usize) < frames.len() => {
            let n = (c as usize).max(1);
            (frames[..n].to_vec(), rep.min(n - 1))
        }
        _ => (frames.to_vec(), rep),
    }
}

fn sample<T: Clone>(frames: &[T], rep: usize, step: usize) -> (Vec<T>, usize) {
    let out: Vec<T> = frames.iter().step_by(step).cloned().collect();
    let r = (rep / step).min(out.len().saturating_sub(1));
    (out, r)
}

/// Frames whose value the sampled lane gets wrong, replaying it at `step` frames per row. 0 for
/// a program that only holds; large for one that moves every frame.
fn sample_error<T: PartialEq + Clone>(frames: &[T], rep: usize, step: usize) -> usize {
    if step == 1 {
        return 0;
    }
    let (vals, r2) = sample(frames, rep, step);
    let (vals, r2) = compress(&vals, r2);
    if vals.is_empty() {
        return frames.len();
    }
    let mut bad = 0;
    for (f, want) in frames.iter().enumerate() {
        let mut k = f / step;
        if k >= vals.len() {
            // past the one-shot part: the lane is looping
            let span = vals.len() - r2;
            k = if span > 0 { r2 + (k - r2) % span } else { vals.len() - 1 };
        }
        if vals[k] != *want {
            bad += 1;
        }
    }
    bad
}

/// Start everything exact, then raise the step of whichever program buys the most rows for the
/// least error until the whole set fits. `soft` returns None instead of failing when even the
/// coarsest sampling is over, so a caller can drop the curve mix and re-run with the whole table.
fn dwell_steps<T: PartialEq + Clone>(
    progs: &[(u8, Vec<T>, usize)], budget: i64, soft: bool,
) -> Result<Option<BTreeMap<u8, usize>>, String> {
    if progs.is_empty() {
        return Ok(Some(BTreeMap::new()));
    }
    // opt[i][st-1] = (rows at that step, frames wrong at that step)
    let opt: Vec<Vec<(usize, usize)>> = progs
        .iter()
        .map(|(_, f, rep)| {
            (1..=16)
                .map(|st| {
                    let (v, r) = sample(f, *rep, st);
                    (compress(&v, r).0.len(), sample_error(f, *rep, st))
                })
                .collect()
        })
        .collect();
    let mut step: Vec<usize> = vec![1; progs.len()];
    let total = |step: &[usize]| -> i64 {
        (0..progs.len()).map(|i| opt[i][step[i] - 1].0 as i64).sum()
    };
    while total(&step) > budget {
        let mut best: Option<(f64, usize)> = None;
        for i in 0..progs.len() {
            if step[i] >= 16 {
                continue;
            }
            let (rows0, err0) = opt[i][step[i] - 1];
            let (rows1, err1) = opt[i][step[i]];
            if rows1 >= rows0 {
                continue;
            }
            let saved = (rows0 - rows1) as f64;
            let score = (err1 as f64 - err0 as f64) / saved; // error paid per row bought
            if best.map_or(true, |(b, _)| score < b) {
                best = Some((score, i));
            }
        }
        match best {
            Some((_, i)) => step[i] += 1,
            None => break, // nothing left to coarsen
        }
    }
    if total(&step) > budget {
        if soft {
            return Ok(None);
        }
        return Err(format!("flat table overflow: {} rows at the coarsest sampling, budget {budget}",
                           total(&step)));
    }
    Ok(Some(progs.iter().zip(step).map(|((i, _, _), s)| (*i, s)).collect()))
}

/// What `extract_filt_curve` plays, frame by frame: the accumulator's high byte, entering at 0.
fn curve_frames(rows: &[CurveRow], rep: usize, want: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut i, mut left) = (0u32, 0usize, 0u32);
    while out.len() < want {
        if i >= rows.len() {
            i = rep;
        }
        if i >= rows.len() {
            break;
        }
        match rows[i] {
            CurveRow::Set(v) => {
                acc = ((v as u32) << 4) & 0xff00;
                out.push((acc >> 8) as u8);
                i += 1;
                if i >= rows.len() {
                    i = rep;
                }
            }
            CurveRow::Ramp { d, n } => {
                if left == 0 {
                    left = n;
                }
                acc = ((acc as i64 + d as i64) & 0xffff) as u32;
                out.push((acc >> 8) as u8);
                left -= 1;
                if left == 0 {
                    i += 1;
                    if i >= rows.len() {
                        i = rep;
                    }
                }
            }
        }
    }
    out
}

/// GT's own FTBL replay, absolute and following its jumps for real. A second parse on purpose:
/// it checks `extract_filt_curve`, and a check sharing that walk could not disagree with it
/// about the one thing at issue -- what the cutoff is when a jump re-enters a set row.
fn gt_filt_frames(l: &[u8], r_tbl: &[u8], fptr: u8, want: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let (mut r, mut cur, mut hops) = (fptr as i64 - 1, 0u8, 0);
    while out.len() < want && hops < 4096 {
        if r < 0 || r as usize >= l.len() {
            break;
        }
        let (v, n) = (l[r as usize], r_tbl[r as usize]);
        if v == 0xff {
            hops += 1;
            if n == 0 || n as i64 - 1 == r {
                break;
            }
            r = n as i64 - 1;
            continue;
        }
        hops += 1;
        if v >= 0x80 {
            r += 1;
            if r >= 0 && (r as usize) < l.len() && l[r as usize] == 0x00 {
                cur = r_tbl[r as usize];
                r += 1;
            }
            out.push(cur);
            continue;
        }
        if v == 0x00 {
            cur = n;
            out.push(cur);
            r += 1;
            continue;
        }
        let step = if n >= 0x80 { n as i32 - 0x100 } else { n as i32 };
        for _ in 0..v {
            cur = ((cur as i32 + step) & 0xff) as u8;
            out.push(cur);
            if out.len() >= want {
                break;
            }
        }
        r += 1;
    }
    while out.len() < want && !out.is_empty() {
        let last = *out.last().unwrap();
        out.push(last); // GT's stop holds
    }
    out
}

/// Does the curve translation play what GT's own walk of the table does, frame by frame and well
/// past the loop? A program that does not is imported as a table instead (`decide`).
fn filt_curve_faithful(l: &[u8], r_tbl: &[u8], fptr: u8, goc_filt_stop: bool, frames: usize) -> bool {
    let (rows, rep, _, _, _) = extract_filt_curve(l, r_tbl, fptr, goc_filt_stop);
    curve_frames(&rows, rep, frames) == gt_filt_frames(l, r_tbl, fptr, frames)
}

impl Container {
    /// A pattern's playable rows, endmark excluded (gplay.c:1183 stops at $ff).
    pub fn pattern_rows(&self, p: u8) -> Vec<[u8; 4]> {
        let d = &self.patterns[p as usize];
        let mut out = Vec::new();
        for row in d.chunks_exact(4) {
            if row[0] == 0xff {
                break;
            }
            out.push([row[0], row[1], row[2], row[3]]);
        }
        out
    }

    /// Ticks are not all the same length, so a gap has to be measured in frames along the real
    /// timeline. Tempo is global -- an FXY on any voice retimes all of them -- so the map is
    /// built once over all three, with the events collected first and applied in tick order.
    fn tick_len_map(&self) -> Vec<u32> {
        let mut span = 1usize;
        for v in 0..3 {
            span = span.max(self.placements[v].iter().map(|&(_, p)| self.pattern_rows(p).len()).sum());
        }
        let n_sw = self.song_swing >> 12;
        let swing_max = if n_sw != 0 {
            (0..n_sw).map(|i| (self.song_swing >> (3 * i)) & 7).max().unwrap_or(0)
        } else {
            0
        };
        let base = self.song_speed + swing_max; // conservative: the longest tick of the swing set
        let mut ev: Vec<(usize, u32)> = Vec::new();
        for v in 0..3 {
            let mut tick = 0usize;
            for &(_, pat) in &self.placements[v] {
                for row in self.pattern_rows(pat) {
                    let (c, dat) = (row[2], row[3]);
                    if c == C_TEMPO && (3..0x80).contains(&dat) {
                        ev.push((tick, dat as u32 + swing_max));
                    } else if c == C_FUNKTEMPO {
                        if let Some(pr) = self.stbl_pair(dat) {
                            ev.push((tick, frames(pr.0).max(frames(pr.1))));
                        }
                    }
                    tick += 1;
                }
            }
        }
        ev.sort();
        let mut lens = vec![base; span + 1];
        let (mut cur, mut i) = (base, 0usize);
        for t in 0..lens.len() {
            while i < ev.len() && ev[i].0 <= t {
                cur = ev[i].1;
                i += 1;
            }
            lens[t] = cur;
        }
        lens
    }

    fn stbl_pair(&self, idx: u8) -> Option<(u8, u8)> {
        if idx == 0 || (idx as usize - 1) >= self.ltable[STBL].len() {
            None
        } else {
            Some((self.ltable[STBL][idx as usize - 1], self.rtable[STBL][idx as usize - 1]))
        }
    }

    /// Frames between two ticks, plus one tick of margin (the HR window fetches early).
    fn gap_frames(&self, tick_len: &[u32], t0: usize, t1: usize) -> u64 {
        let n = tick_len.len();
        (t0..=t1).map(|t| tick_len[t.min(n - 1)] as u64).sum()
    }

    /// {program: max frames it can run}. Only a plain note restarts a lane -- a tie or a glide
    /// (GT spells a tie as `3 00`) does not, so counting every note would under-measure the gaps
    /// and truncate live program.
    ///
    /// Per program, not per (instrument, program): capping each instrument by its own reach gives
    /// shorter lanes but makes two instruments' copies of one program differ, so they stop
    /// deduping in the flat table and it overflows.
    fn reach_caps(&self, tick_len: &[u32], filter: bool) -> BTreeMap<u8, Option<u64>> {
        let mut caps: BTreeMap<u8, Option<u64>> = BTreeMap::new();
        for v in 0..3 {
            let mut ev: Vec<(usize, u8)> = Vec::new();
            let (mut tick, mut live) = (0usize, 1u8);
            for &(_, pat) in &self.placements[v] {
                for row in self.pattern_rows(pat) {
                    let (note, ins, c, dat) = (row[0], row[1], row[2], row[3]);
                    if ins != 0 {
                        live = ins;
                    }
                    if (0x60..=0xbc).contains(&note) && c != C_TONEPORTA {
                        let want = if filter { 10 } else { 9 }; // C_FILTPTR / C_PULSEPTR
                        let pr = if c == want {
                            dat
                        } else if (live as usize) < self.instr.len() {
                            if filter { self.instr[live as usize].ftbl } else { self.instr[live as usize].ptbl }
                        } else {
                            0
                        };
                        ev.push((tick, pr));
                    }
                    tick += 1;
                }
            }
            if ev.is_empty() {
                continue;
            }
            let loop_tick: usize = self.placements[v][..self.loop_clip.min(self.placements[v].len())]
                .iter().map(|&(_, p)| self.pattern_rows(p).len()).sum();
            let after: Vec<usize> = ev.iter().map(|&(t, _)| t).filter(|&t| t >= loop_tick).collect();
            for k in 0..ev.len() {
                let (t, pr) = ev[k];
                // the arrangement loops, so the last run continues past the wrap to the first
                // restart at or after the loop point -- and for ever when there is none
                let nxt = if k + 1 < ev.len() {
                    ev[k + 1].0
                } else if let Some(&a) = after.first() {
                    tick + a - loop_tick
                } else {
                    if pr != 0 {
                        caps.insert(pr, None); // inf
                    }
                    continue;
                };
                if pr != 0 {
                    let g = self.gap_frames(tick_len, t, nxt);
                    let e = caps.entry(pr).or_insert(Some(0));
                    *e = match *e {
                        None => None,
                        Some(prev) => Some(prev.max(g)),
                    };
                }
            }
        }
        caps
    }

    /// Every program index the song can reach: an instrument's own field, plus every 9XY/AXY.
    fn reachable(&self, filter: bool) -> Vec<u8> {
        let mut s: std::collections::BTreeSet<u8> = self.instr.iter()
            .map(|i| if filter { i.ftbl } else { i.ptbl })
            .filter(|&x| x != 0).collect();
        let want = if filter { 10u8 } else { 9u8 };
        for &p in &self.used_patt {
            for row in self.pattern_rows(p) {
                if row[2] == want && row[3] != 0 {
                    s.insert(row[3]);
                }
            }
        }
        s.into_iter().collect()
    }
}

/// The decision layer's output.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct DecideDump {
    pub tick_len: Vec<u32>,
    /// `null` is "nothing restarts it": the program can run for ever
    pub pulse_caps: BTreeMap<String, Option<u64>>,
    pub filt_caps: BTreeMap<String, Option<u64>>,
    pub pulse_reach: Vec<u8>,
    pub filt_reach: Vec<u8>,
    pub curve_bytes: usize,
    pub pulse_curves: bool,
    pub pulse_steps: BTreeMap<String, usize>,
    pub fcurve_cost: BTreeMap<String, usize>,
    pub ftable_cost: BTreeMap<String, usize>,
    pub fcurve_ok: Vec<u8>,
    pub filt_tab: Vec<u8>,
    pub fcurve_bytes: usize,
    pub filt_curve_set: Vec<u8>,
    pub filt_steps: BTreeMap<String, usize>,
}

fn key_map<V: Clone>(m: &BTreeMap<u8, V>) -> BTreeMap<String, V> {
    m.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

pub fn decide(raw: &[u8], subtune: usize, mult: Option<u32>, goc_filt_stop: bool)
    -> Result<DecideDump, String>
{
    let c = parse(raw, subtune, mult)?;
    let (lp, rp) = (c.ltable[PTBL].clone(), c.rtable[PTBL].clone());
    let (lf, rf) = (c.ltable[FTBL].clone(), c.rtable[FTBL].clone());
    let tick_len = c.tick_len_map();
    let pulse_caps = c.reach_caps(&tick_len, false);
    let filt_caps = c.reach_caps(&tick_len, true);
    let pulse_reach = c.reachable(false);
    let filt_reach = c.reachable(true);

    // Curves keep a pulse program whole, but all of them still share the one 256-row flat table.
    // Curves when they fit, the unrolled path (which decimates until it does) when they do not.
    let mut curve_bytes = 0usize;
    for &p in &pulse_reach {
        let (rows, _) = extract_pulse_curve(&lp, &rp, p);
        curve_bytes += rows.iter().map(|r| match r { CurveRow::Set(_) => 2, _ => 3 }).sum::<usize>() + 2;
    }
    let pulse_curves = curve_bytes <= 253;
    let pulse_steps = if pulse_curves {
        BTreeMap::new()
    } else {
        let progs: Vec<(u8, Vec<u8>, usize)> = pulse_reach.iter().map(|&i| {
            let (f, rep) = extract_pulse_program(&lp, &rp, i);
            let (f, rep) = clip_reach(&f, rep, pulse_caps.get(&i).copied().flatten());
            (i, f, rep)
        }).collect();
        dwell_steps(&progs, 253 - 2 * pulse_reach.len() as i64, false)?.unwrap()
    };

    // ...and the same question for the cutoff, per program: the lane kind is an instrument flag
    // bit, so one song may carry both. A program whose curve does not play what GT's walk does
    // (`filt_curve_faithful`) stays a table.
    let filt_extract = |i: u8| -> (Vec<(u8, Option<u8>)>, usize) {
        let (f, rep, _) = extract_filt_program(&lf, &rf, i);
        (f, rep)
    };
    let fcurve_cost: BTreeMap<u8, usize> = filt_reach.iter()
        .map(|&f| (f, 3 * extract_filt_curve(&lf, &rf, f, goc_filt_stop).0.len() + 2)).collect();
    let ftable_cost: BTreeMap<u8, usize> = filt_reach.iter().map(|&f| {
        let (fr, rep) = filt_extract(f);
        let (fr, rep) = clip_reach(&fr, rep, filt_caps.get(&f).copied().flatten());
        (f, compress(&fr, rep).0.len() + 2)
    }).collect();
    // Curves first, then give back the ones that are a loss as curves until the pair fits.
    // Biggest loss first, not biggest program.
    let mut fcurve_ok: Vec<u8> = filt_reach.iter().copied()
        .filter(|&f| filt_curve_faithful(&lf, &rf, f, goc_filt_stop, 1200)).collect();
    let mut filt_tab: Vec<u8> = filt_reach.iter().copied().filter(|f| !fcurve_ok.contains(f)).collect();
    let mut order: Vec<u8> = fcurve_ok.clone();
    order.sort_by_key(|f| ftable_cost[f] as i64 - fcurve_cost[f] as i64);
    for f in order {
        let cost: usize = fcurve_ok.iter().map(|x| fcurve_cost[x]).sum::<usize>()
            + filt_tab.iter().map(|x| ftable_cost[x]).sum::<usize>();
        if cost <= 253 {
            break;
        }
        fcurve_ok.retain(|&x| x != f);
        filt_tab.push(f);
    }
    let fcurve_bytes: usize = fcurve_ok.iter().map(|x| fcurve_cost[x]).sum();
    let tab_progs = |ids: &[u8]| -> Vec<(u8, Vec<(u8, Option<u8>)>, usize)> {
        ids.iter().map(|&i| {
            let (f, rep) = filt_extract(i);
            let (f, rep) = clip_reach(&f, rep, filt_caps.get(&i).copied().flatten());
            (i, f, rep)
        }).collect()
    };
    let mut filt_steps = if !fcurve_ok.is_empty() && fcurve_bytes <= 253 {
        dwell_steps(&tab_progs(&filt_tab),
                    253 - 2 * filt_tab.len() as i64 - fcurve_bytes as i64, true)?
    } else {
        None
    };
    let filt_curve_set: Vec<u8> = if filt_steps.is_some() { fcurve_ok.clone() } else { Vec::new() };
    if filt_steps.is_none() {
        filt_steps = dwell_steps(&tab_progs(&filt_reach), 253 - 2 * filt_reach.len() as i64, false)?;
    }
    let mut fok = fcurve_ok.clone();
    fok.sort_unstable();
    let mut ftab = filt_tab.clone();
    ftab.sort_unstable();
    let mut fset = filt_curve_set;
    fset.sort_unstable();
    Ok(DecideDump {
        tick_len,
        pulse_caps: key_map(&pulse_caps), filt_caps: key_map(&filt_caps),
        pulse_reach, filt_reach, curve_bytes, pulse_curves,
        pulse_steps: key_map(&pulse_steps),
        fcurve_cost: key_map(&fcurve_cost), ftable_cost: key_map(&ftable_cost),
        fcurve_ok: fok, filt_tab: ftab, fcurve_bytes,
        filt_curve_set: fset,
        filt_steps: key_map(&filt_steps.unwrap_or_default()),
    })
}

// ==== the lowering ====
//
// One slot per distinct (instrument, vibrato, wave-ptr, pulse-ptr, filter-ptr) combination
// actually used. GT re-reads the three table pointers from the instrument at every note init and
// the 8XY/9XY/AXY commands overwrite them afterwards, so an override lasts for one note and
// belongs in the key rather than in per-note state.
//
// Tone-portamento is not in the key: it rides the step's own glide byte, so a 3XY rate costs one
// stream byte on its note instead of a whole instrument slot, and GT songs change it constantly.

use serde_json::{json, Value};

/// The importer's own staging tables; the packer builds the song's, whose 255-row caps are real.
const STAGE: usize = 4096;
const NUM_INSTRUMENTS: usize = 64;

const CMD_TEMPO: u8 = crate::cmds::TEMPO;
const CMD_VOLUME: u8 = crate::cmds::VOLUME;
const CMD_FILTER: u8 = crate::cmds::FILTER;
const CMD_SWING: u8 = crate::cmds::SWING;
const CMD_ADSR: u8 = crate::cmds::ADSR;
const CMD_CUTOFF: u8 = crate::cmds::CUTOFF;
const CMD_AD: u8 = crate::cmds::AD;
const CMD_SR: u8 = crate::cmds::SR;
const CMD_FX: u8 = crate::cmds::FX;
const CMD_RPT: u8 = crate::cmds::RPT;
const CMD_VIBSET: u8 = crate::cmds::VIBSET;

const C_SETAD: u8 = 5;
const C_SETSR: u8 = 6;
const C_SETWAVE: u8 = 7;
const C_WAVEPTR: u8 = 8;
const C_PULSEPTR: u8 = 9;
const C_FILTPTR: u8 = 10;
const C_FILTCTRL: u8 = 11;
const C_CUTOFF: u8 = 12;
const C_MASTERVOL: u8 = 13;

const AUTO_TICK_MAX: usize = 0xffff;

#[derive(PartialEq, Eq, PartialOrd, Ord, Hash, Clone, Copy, Debug)]
enum Tbl { Arp, Wave, Pulse, Filt }

#[derive(PartialEq, Eq, Hash, Clone, Debug)]
enum LKey {
    Flat(Tbl, Vec<(u8, u8)>, usize, u8),
    /// a curve names its rows, and for the filter its ctls and routing, which are part of its
    /// identity: two filter programs can be the same steps routed to three voices and to one
    Curve(bool, String, usize, Vec<u8>, Vec<u8>, u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct VKey { si: u8, vib: (u8, u8), wptr: u8, pptr: u8, fptr: u8 }

/// A placed pool lane: which flat table (or curve) and the window into it.
#[derive(Clone, Debug)]
enum Placed {
    Flat { tbl: Tbl, start: usize, end: usize, repeat: usize, speed: u8 },
    Curve { rows: Vec<CurveRow>, rep: usize, ctls: Vec<u8>, routes: Vec<u8> },
}

struct Low {
    c: Container,
    d: DecideDump,
    goc_filt_stop: bool,
    arp_t: Vec<u8>, wave_t: Vec<u8>, pulse_t: Vec<u8>, filt_t: Vec<u8>,
    fixed_t: Vec<u8>, fctl_t: Vec<u8>,
    cur: BTreeMap<Tbl, usize>,
    lanes: Vec<Placed>,
    placed: std::collections::HashMap<LKey, usize>,
    lane_routing: BTreeMap<usize, u8>,
    dummy: usize,
    wave_prog: std::collections::HashMap<(u8, u8), (Vec<WaveFrame>, usize)>,
    wave_pair: std::collections::HashMap<(WaveKey, Option<WaveKey>), (usize, usize)>,
    filt_d417: BTreeMap<u8, Option<u8>>,
    variants: Vec<VKey>,
    variant_at: std::collections::HashMap<VKey, usize>,
    instruments: Vec<u8>,
    instr_lanes: Vec<Vec<usize>>,
    instr_glide: Vec<u8>,
    instr_fptr: Vec<Option<u8>>,
    instr_names: Vec<String>,
    instr_gt: Vec<u8>,
    instr_fw: Vec<u8>,
    instr_vibrato: Vec<[u8; 3]>,
    speeds: Vec<[u8; 2]>,
    speed_at: std::collections::HashMap<(u8, u8), usize>,
    auto_ev: Vec<Vec<[usize; 5]>>,
    auto_taken: Vec<std::collections::HashSet<usize>>,
    filt_notes: BTreeMap<usize, usize>,
    d417_votes: Vec<(u8, usize)>,
    notes: super::Notes,
    /// off in the pre-pass, which reads every row once before the clips read them again
    counting: bool,
}

// What does not come across as it plays in GoatTracker, in a GoatTracker composer's terms (the
// import page lists them, `super::Notes`). Each is counted where the lowering drops or bends it.
const N_SETWAVE: &str = "7XY set waveform: SIDbase has no command that sets the waveform from a pattern row";
const N_WAVECMD: &str = "wavetable rows running a command ($F0-$FE): a SIDbase waveform program runs no commands";
const N_TEMPO_CHN: &str = "FXY of $83 and over, one channel's tempo: SIDbase's tempo is the whole song's";
const N_TEMPO_LOW: &str = "FXY $00-$02 or $80-$82, the funktempo recall among them: SIDbase does not take them";
const N_TEMPO_SWING: &str = "FXY tempo that SIDbase's swing cannot hold beside the song's funktempo";
const N_FUNK: &str = "EXY funktempo that SIDbase's swing cannot hold";
const N_TIMING: &str = "DXY with X other than 0, which sets GoatTracker's timing mark: SIDbase's player has none";
const N_SEAT: &str = "5XY/6XY or an effect's end off a note row that the voice's automation lane could not take \
                      (one event a row there)";
const N_REPOINT: &str = "8XY/9XY/AXY off a note row pointing at a program past SIDbase's 255th lane";
const N_HELD: &str = "note rows on channels 4-6, which GTUltra does not play in a three-voice song";
const N_FXSPEED0: &str = "1XY/2XY/4XY pointing at no speed (00, or past the speed table): they stop the effect, but the \
                          instrument's own vibrato plays on under them, where GoatTracker silences it";
const N_RESTART: &str = "The voices' orderlists do not all restart at one place with one transpose, which SIDbase's \
                         one loop point needs: the song loops to its start";
const N_CAP: &str = "8XY/9XY/AXY past SIDbase's 64 instruments: those notes play their instrument's own tables";
const N_LEGATO0: &str = "instruments with 1stFrame Wave $00, keeping the waveform and the gate: SIDbase has no form \
                         for it, so the waveform program's first row stands in";
const N_PULSE_COARSE: &str = "pulse programs sampled coarser to fit SIDbase's pulse table: some of their frames are \
                              approximated";
const N_FILT_COARSE: &str = "filter programs sampled coarser to fit SIDbase's filter table: some of their frames are \
                             approximated";

impl Low {
    fn lane(&mut self, p: Placed) -> usize {
        self.lanes.push(p); // the pool is per-instrument; identical content shares flat rows only
        self.lanes.len() - 1
    }

    /// Stage a compressed program in its flat table and return a lane index. Identical content is
    /// stored once (mirroring the packer's dedup of exact runs), but every caller gets its own
    /// pool entry: the editor cannot yet show a lane shared between instruments, and two
    /// instruments pointing at one Lane reads as a lane that moves when you are not playing it.
    fn place(&mut self, tbl: Tbl, seq: &[(u8, u8)], rep: usize, speed: u8) -> Result<usize, String> {
        let key = LKey::Flat(tbl, seq.to_vec(), rep, speed);
        if let Some(&li) = self.placed.get(&key) {
            let p = self.lanes[li].clone();
            return Ok(self.lane(p));
        }
        let rs = self.cur[&tbl];
        let n = seq.len();
        let end = rs + n;
        if end + 1 > STAGE {
            return Err(format!("flat table overflow: a {n}-row program does not fit, only {} rows left",
                               STAGE - 1 - rs));
        }
        for (k, &(v, par)) in seq.iter().enumerate() {
            match tbl {
                Tbl::Arp => { self.arp_t[rs + k] = v; self.fixed_t[rs + k] = par; }
                Tbl::Wave => self.wave_t[rs + k] = v,
                Tbl::Pulse => self.pulse_t[rs + k] = v,
                Tbl::Filt => { self.filt_t[rs + k] = v; self.fctl_t[rs + k] = par; }
            }
        }
        self.cur.insert(tbl, end + 1);
        let li = self.lane(Placed::Flat { tbl, start: rs, end, repeat: rs + rep, speed });
        self.placed.insert(key, li);
        Ok(li)
    }

    /// A WTBL index -> (waveform lane, the note column's pitch lane), each compressed and placed
    /// on its own: a 12-row waveform program whose note column never moves costs 12 rows of
    /// wave_table and one of arp_table.
    fn build_wave(&mut self, wptr: u8, firstwave: u8) -> Result<(usize, usize), String> {
        let ck = (wptr, firstwave);
        if !self.wave_prog.contains_key(&ck) {
            let (lw, rw) = (self.c.ltable[WTBL].clone(), self.c.rtable[WTBL].clone());
            let (f, rep, cmds) = extract_wave_program(&lw, &rw, wptr, firstwave);
            self.wave_prog.insert(ck, (f, rep));
            if cmds > 0 {
                self.notes.lost(N_WAVECMD, cmds as u32);
            }
            if firstwave == 0 {
                self.notes.changed(N_LEGATO0, 1);
            }
        }
        let (frames, rep) = self.wave_prog[&ck].clone();
        let (mut wv, mut pv): (Vec<(u8, u8)>, Vec<(u8, u8)>) = (Vec::new(), Vec::new());
        let mut cw = 0u8;
        let mut cp = (0u8, 0u8);
        // The trigger is a fire, so frame 0 (the inserted init frame) is never marked: marked, it
        // would make pv[0] (0, 2) on every program and defeat the inert-arp park below.
        let mut fired = true;
        for (w, p) in frames {
            if let Some(w) = w {
                cw = w;
            }
            wv.push((cw, 0));
            match p {
                Some(p) => {
                    // A row with a note column is a frequency-setting row in GoatTracker whatever
                    // its value. A fire that follows a hold is marked in `fixed` bit 1 so the
                    // packer keeps it a row of its own even when the pitch does not change; a
                    // fire right after another fire is not -- the phase was zeroed the frame
                    // before, and marking every row of an arpeggio would double the merged table.
                    cp = p;
                    pv.push((cp.0, cp.1 | if fired { 0 } else { 2 }));
                    fired = true;
                }
                None => {
                    pv.push(cp);
                    fired = false;
                }
            }
        }
        // An arp program that never transposes and never pins an absolute note does nothing.
        let pk = if pv.iter().all(|&p| p == (0, 0)) { None } else { Some(compress(&pv, rep)) };
        let wave = compress(&wv, rep);
        // One pair of lanes per (waveform, pitch) program, shared by every instrument that plays
        // it: instruments on one GoatTracker wave program share it here as they did there. The
        // pair, not the waveform alone: a wave re-point names a waveform lane and the packer finds
        // its pitch half through the instrument carrying it (`variant` makes that record for
        // exactly this), so a waveform lane beside two different pitch programs would send the
        // re-point into the wrong one. And both halves, as SF2's `wave_content` does: a shared
        // waveform over per-instrument pitch copies splits the pair again at the first edit or
        // Clone of one of them.
        if let Some(&v) = self.wave_pair.get(&(wave.clone(), pk.clone())) {
            return Ok(v);
        }
        let arp = match &pk {
            None => self.dummy,
            Some((v, r)) => self.place(Tbl::Arp, v, *r, 0)?,
        };
        let wl = self.place(Tbl::Wave, &wave.0, wave.1, 0)?;
        self.wave_pair.insert((wave, pk), (wl, arp));
        Ok((wl, arp))
    }

    fn build_pulse(&mut self, pptr: u8) -> Result<usize, String> {
        let (lp, rp) = (self.c.ltable[PTBL].clone(), self.c.rtable[PTBL].clone());
        if self.d.pulse_curves {
            let (rows, rep) = extract_pulse_curve(&lp, &rp, pptr);
            let key = LKey::Curve(false, serde_json::to_string(&rows).unwrap(), rep,
                                  Vec::new(), Vec::new(), 0);
            // A curve lane is shared on a dedup hit -- the caller gets the same pool index --
            // where a flat one shares only its rows and takes a pool entry of its own. That split
            // decides every lane index downstream.
            if let Some(&li) = self.placed.get(&key) {
                return Ok(li);
            }
            let li = self.lane(Placed::Curve { rows, rep, ctls: Vec::new(), routes: Vec::new() });
            self.placed.insert(key, li);
            return Ok(li);
        }
        let (f, rep) = extract_pulse_program(&lp, &rp, pptr);
        let cap = self.d.pulse_caps.get(&pptr.to_string()).copied().flatten();
        let (f, rep) = clip_reach(&f, rep, cap);
        let st = self.d.pulse_steps.get(&pptr.to_string()).copied().unwrap_or(1);
        let (vals, rep) = sample(&f, rep, st);
        let spd = ((st - 1) << 4) as u8;
        let seq: Vec<(u8, u8)> = vals.into_iter().map(|v| (v, 0)).collect();
        let (v, r) = compress(&seq, rep);
        self.place(Tbl::Pulse, &v, r, spd)
    }

    fn build_filt(&mut self, fptr: u8) -> Result<usize, String> {
        let (lf, rf) = (self.c.ltable[FTBL].clone(), self.c.rtable[FTBL].clone());
        if self.d.filt_curve_set.contains(&fptr) {
            let (rows, rep, ctls, d417, routs) =
                extract_filt_curve(&lf, &rf, fptr, self.goc_filt_stop);
            self.filt_d417.insert(fptr, d417);
            // The ctl travels per row here where the table path carries it per frame; omitted
            // entirely when the program never sets a passband, which is what leaves the song's
            // global filter alone (a full-length list of zeros would blank it).
            let ctl_out: Vec<u8> = if ctls.iter().any(|c| c.is_some()) {
                ctls.iter().map(|c| c.unwrap_or(0)).collect()
            } else {
                Vec::new()
            };
            let key = LKey::Curve(true, serde_json::to_string(&rows).unwrap(), rep,
                                  ctls.iter().map(|c| c.unwrap_or(0)).collect(), routs.clone(),
                                  d417.unwrap_or(0) & 0x0f);
            let li = match self.placed.get(&key) {
                Some(&li) => li, // shared, as above
                None => {
                    let li = self.lane(Placed::Curve { rows, rep, ctls: ctl_out, routes: routs });
                    self.placed.insert(key, li);
                    li
                }
            };
            if let Some(d) = d417 {
                self.lane_routing.insert(li, d & 0x0f);
            }
            return Ok(li);
        }
        let (f, rep0, d417) = extract_filt_program(&lf, &rf, fptr);
        let cap = self.d.filt_caps.get(&fptr.to_string()).copied().flatten();
        let (f, rep0) = clip_reach(&f, rep0, cap);
        let st = self.d.filt_steps.get(&fptr.to_string()).copied().unwrap_or(1);
        let (vals, rep) = sample(&f, rep0, st);
        let spd = ((st - 1) << 4) as u8;
        self.filt_d417.insert(fptr, d417);
        let seq: Vec<(u8, u8)> = vals.into_iter().map(|(v, c)| (v, c.unwrap_or(0))).collect();
        let (v, r) = compress(&seq, rep);
        let li = self.place(Tbl::Filt, &v, r, spd)?;
        if let Some(d) = d417 {
            self.lane_routing.insert(li, d & 0x0f);
        }
        Ok(li)
    }
}

/// The per-channel state a clip is built from. GT state survives across patterns, so the voices
/// are simulated in orderlist order and a clip is emitted per placement, then deduped.
#[derive(Clone, Default)]
struct ChSt {
    instr: u8,
    slid: Option<u8>,
    fxc: Option<(u8, u8)>,
    sounding: Option<(u8, usize)>,
    tick: usize,
    trans: i16,
}

impl Low {
    fn instr_at(&self, i: u8) -> Instr {
        self.c.instr.get(i as usize).cloned().unwrap_or_else(|| self.c.instr[0].clone())
    }

    fn stbl_pair(&self, idx: u8) -> Option<(u8, u8)> {
        if idx == 0 || (idx as usize - 1) >= self.c.ltable[STBL].len() {
            None
        } else {
            Some((self.c.ltable[STBL][idx as usize - 1], self.c.rtable[STBL][idx as usize - 1]))
        }
    }

    /// GT STBL 1-based index -> the song's speed-table index (1-based); 0 past the table.
    fn spd_ref(&mut self, idx: u8) -> u8 {
        let pr = match self.stbl_pair(idx) { Some(p) => p, None => return 0 };
        if let Some(&i) = self.speed_at.get(&pr) {
            return i as u8;
        }
        self.speeds.push([pr.0, pr.1]);
        self.speed_at.insert(pr, self.speeds.len());
        self.speeds.len() as u8
    }

    /// A GT STBL vibrato entry as the Vibrato's values: the leg is the compare value + 2, bit 7
    /// of it is the note-relative depth, a relative depth is a shift written as 120 - 8s, and
    /// GoatTracker counts the delay from 1. An entry the values cannot hold is a leg of 1, which
    /// the packer refuses -- the form the editor's own upgrade of an older file gives.
    fn vib_values(&self, idx: u8, delay: u8) -> [u8; 3] {
        let pr = match self.stbl_pair(idx) { Some(p) => p, None => return [1, 0, 0] };
        let (leg, follows) = ((pr.0 & 0x7f) as u16 + 2, pr.0 & 0x80);
        let depth = if follows != 0 { 120u8.wrapping_sub(8 * pr.1) } else { pr.1 };
        if !(2..=127).contains(&leg) || (follows != 0 && pr.1 > 15) || delay > 128 {
            return [1, 0, 0];
        }
        [leg as u8 | follows, depth, delay.max(1) - 1]
    }

    /// The vibrato an instrument plays by itself. gplay.c:1019 gates it on a non-zero vibdelay --
    /// with 0 the fall-through never reaches CMD_VIBRATO, so the instrument simply has none.
    fn instr_vib(s: &Instr) -> (u8, u8) {
        if s.vibdelay != 0 { (s.stbl, s.vibdelay) } else { (0, 0) }
    }

    fn variant_name(&self, k: &VKey) -> String {
        let base = self.instr_at(k.si);
        let mut tags = Vec::new();
        if k.vib != Self::instr_vib(&base) { tags.push(format!("vib{:02x}", k.vib.0)); }
        if k.wptr != base.wtbl { tags.push(format!("wav{:02x}", k.wptr)); }
        if k.pptr != base.ptbl { tags.push(format!("pul{:02x}", k.pptr)); }
        if k.fptr != base.ftbl { tags.push(format!("flt{:02x}", k.fptr)); }
        let nm = if base.name.trim().is_empty() { format!("i{:02}", k.si) } else { base.name.trim().to_string() };
        if tags.is_empty() { nm } else { format!("{nm}+{}", tags.join("+")) }
    }

    fn variant(&mut self, k: VKey) -> Result<usize, String> {
        if let Some(&i) = self.variant_at.get(&k) {
            return Ok(i);
        }
        let di = self.variants.len();
        if di >= NUM_INSTRUMENTS {
            // Shed the cheapest override first and fold back onto the instrument's own defaults,
            // which the base-seeding pass has already reserved.
            let base = self.instr_at(k.si);
            if (k.wptr, k.pptr, k.fptr) != (base.wtbl, base.ptbl, base.ftbl) {
                self.notes.changed(N_CAP, 1);
                return self.variant(VKey { wptr: base.wtbl, pptr: base.ptbl, fptr: base.ftbl, ..k });
            }
            return Err(format!("too many distinct (instrument,vibrato) base combinations \
                                ({} > {NUM_INSTRUMENTS} slots)", di + 1));
        }
        self.variants.push(k);
        self.variant_at.insert(k, di);
        let src = self.instr_at(k.si);
        let (wl, pitch) = if k.wptr != 0 {
            self.build_wave(k.wptr, src.firstwave)?
        } else {
            (self.dummy, self.dummy)
        };
        let pl = if k.pptr != 0 { self.build_pulse(k.pptr)? } else { self.dummy };
        let fl = if k.fptr != 0 { self.build_filt(k.fptr)? } else { self.dummy };
        let p = di * 19;
        self.instruments[p + 3] = 0x01;
        self.instruments[p + 4] = src.ad;
        self.instruments[p + 5] = src.sr;
        // No pulse seed: GT holds the pulse width across notes and writes $d402/03 only while a
        // pulse program runs. PV0 stays 0 = "not authored"; the width is the program's.
        self.instruments[p + 8] = 0x00;
        self.instr_gt[di] = src.gatetimer & 0x3f;
        // A waveform byte is the instrument's Own first frame; $fe/$ff are GT's gate masks over
        // the waveform the note before left, the first-frame column's Carry (FW_KEEP); $00, GT's
        // keep-both, has no form here, so the wave program's own first cell stands in for it.
        self.instr_fw[di] = src.firstwave;
        // bit4/bit5 switch on the pulse/cutoff lane reads; bit6 is our disable-hard-restart, which
        // is GT's gatetimer bit $80 ("disables hard restart") directly, and bit1 is GT's $40
        // ("disables gateoff"), its instrument legato: no gate-off and no hard restart either.
        self.instruments[p + 15] = (if k.pptr != 0 { 0x10 } else { 0 })
            | (if k.fptr != 0 { 0x20 } else { 0 })
            | (if src.gatetimer & 0x80 != 0 { 0x40 } else { 0 })
            | (if src.gatetimer & 0x40 != 0 { crate::song::INSTR_NO_GOFF } else { 0 });
        if k.vib.0 != 0 {
            self.instr_vibrato[di] = self.vib_values(k.vib.0, k.vib.1);
        }
        self.instr_fptr[di] = Some(k.fptr);
        self.instr_lanes[di] = vec![pitch, wl, pl, fl, self.dummy];
        let nm = self.variant_name(&k);
        self.instr_names.push(nm);
        Ok(di)
    }

    /// The row's per-row command -> our command row, or None. Split out so the pre-pass can count
    /// the distinct rows a song needs without building lanes or variants.
    fn decide_cmd(&mut self, c: u8, dat: u8, src: &Instr, is_note: bool) -> Option<(u8, u8, u8)> {
        if c == C_PORTAUP || c == C_PORTADOWN || c == C_VIBRATO {
            // No data, or an operand past the table: GT runs the effect at speed 0 -- nothing
            // moves and the instrument's own vibrato is silenced for the row -- which the reset
            // (the instrument's own vibrato back) approximates.
            if dat == 0 || self.stbl_pair(dat).is_none() {
                if self.counting {
                    self.notes.changed(N_FXSPEED0, 1);
                }
                return Some((CMD_FX, 0, 0));
            }
            if c == C_VIBRATO {
                let v = self.vib_values(dat, 1);
                return Some((CMD_VIBSET, v[0], v[1]));
            }
            let k = self.spd_ref(dat);
            return Some((CMD_FX, if c == C_PORTAUP { 1 } else { 2 }, k));
        }
        if c == C_TONEPORTA && dat != 0 && !is_note {
            let k = self.spd_ref(dat); // a re-rated or restarted slide mid-note
            return Some(if k != 0 { (CMD_FX, 3, k) } else { (CMD_FX, 0, 0) });
        }
        if c == C_SETAD || c == C_SETSR {
            if !is_note {
                return None; // CMD_ADSR takes effect at a note's trigger; none here
            }
            let ad = if c == C_SETAD { dat } else { src.ad };
            let sr = if c == C_SETSR { dat } else { src.sr };
            return Some((CMD_ADSR, ad, sr));
        }
        if c == C_FILTCTRL {
            // X is resonance, Y the routing bitmask -> $d417 straight. GT does not touch the
            // passband here, so keep whatever the filter program last set: FILTER_KEEP. A 0 here
            // would be the pass band "none", and a B00 would clear it.
            return Some((CMD_FILTER, dat, crate::cmds::FILTER_KEEP));
        }
        if c == C_MASTERVOL {
            if dat < 0x10 {
                return Some((CMD_VOLUME, dat, 0));
            }
            if self.counting {
                self.notes.lost(N_TIMING, 1);
            }
            return None;
        }
        if c == C_FUNKTEMPO {
            let pr = self.stbl_pair(dat);
            if let (Some(pr), true) = (pr, self.c.use_swing) {
                if let Some(w) = swing_word(&[frames(pr.0), frames(pr.1)], self.c.song_speed) {
                    return Some((CMD_SWING, (w & 0xff) as u8, (w >> 8) as u8));
                }
            }
            if self.counting {
                self.notes.lost(N_FUNK, 1);
            }
            return None;
        }
        if c == C_TEMPO {
            let why = if (3..0x80).contains(&dat) {
                if !self.c.use_swing {
                    return Some((CMD_TEMPO, frames(dat) as u8, 0));
                }
                if let Some(w) = swing_word(&[frames(dat)], self.c.song_speed) {
                    return Some((CMD_SWING, (w & 0xff) as u8, (w >> 8) as u8));
                }
                N_TEMPO_SWING
            } else if dat >= 0x83 {
                N_TEMPO_CHN
            } else {
                N_TEMPO_LOW
            };
            if self.counting {
                self.notes.lost(why, 1);
            }
            return None;
        }
        if c == C_CUTOFF {
            // GT keeps one filtercutoff per SID that both the filter program and CXY write;
            // CMD_CUTOFF writes the owning voice's sweep value, so a running cutoff lane
            // overrides it on the next frame exactly as GT's program does. CUT_STEP is 1: the
            // cutoffs go out exact and the packer, which knows the count after its own command
            // fold, quantizes them itself when they do not fit.
            return Some((CMD_CUTOFF, dat, 0));
        }
        if c == C_SETWAVE && self.counting {
            self.notes.lost(N_SETWAVE, 1); // 7XY has no live waveform override here
        }
        None
    }

    /// Place `cmd` on seat v at an absolute tick; true if it went. One event per (seat, tick) --
    /// the packer refuses two, since the stream cannot say "no gap" -- so the taken ticks are a
    /// set rather than a look at the last event: seat 3 collects from all three voices and each
    /// is walked start to end in turn, so its ticks arrive out of order.
    fn seat_event(&mut self, v: usize, tick: usize, cmd: (u8, u8, u8)) -> bool {
        if tick > AUTO_TICK_MAX || self.auto_taken[v].contains(&tick) {
            return false;
        }
        self.auto_taken[v].insert(tick);
        self.auto_ev[v].push([tick & 0xff, tick >> 8, cmd.0 as usize, cmd.1 as usize, cmd.2 as usize]);
        true
    }
}

impl Low {
    fn build_clip(&mut self, v: usize, pat: u8, st: &mut ChSt)
        -> Result<(Vec<[i64; 4]>, Vec<[u8; 3]>), String>
    {
        let mut steps: Vec<[i64; 4]> = Vec::new();
        let mut cmds: Vec<[u8; 3]> = Vec::new();
        for (row_i, row) in self.c.pattern_rows(pat).into_iter().enumerate() {
            let (note, ins, c, dat) = (row[0], row[1], row[2], row[3]);
            if ins != 0 {
                st.instr = ins;
            }
            let src = self.instr_at(st.instr);
            // Per-note table pointers: the instrument's own, unless a command on this row
            // overrides one (the command switch runs after the new-note init).
            let (mut wptr, mut pptr, mut fptr) = (src.wtbl, src.ptbl, src.ftbl);
            let vib = Self::instr_vib(&src);
            let mut gld = 0u8;
            let mut tie = false;
            let is_note = (0x60..=0xbc).contains(&note);
            // The last effect since the note row that moved GT's frequency word off the note --
            // what a `300` below has to snap back from.
            if is_note {
                st.slid = if c == C_TONEPORTA && dat != 0 { Some(C_TONEPORTA) } else { None };
            } else if matches!(c, C_PORTAUP | C_PORTADOWN | C_TONEPORTA | C_VIBRATO) && dat != 0 {
                st.slid = Some(c);
            }
            if c == C_TONEPORTA {
                if dat == 0 {
                    tie = true; // "move pitch instantly" == our tie
                } else {
                    gld = self.spd_ref(dat); // a speed-table index (flag $20)
                }
            }
            let mut ptr_cmd: Option<(u8, u8, u8)> = None;
            if matches!(c, C_WAVEPTR | C_PULSEPTR | C_FILTPTR) && !is_note {
                // GoatTracker sets the channel's table pointer from any row; off a note row it is
                // CMD_RPT naming the program's pool lane (0 = stop). A wave program needs the
                // record that carries its (pitch, wave) pair -- the variant the note-row path
                // would make -- so it is made here too.
                if c == C_WAVEPTR {
                    if dat != 0 {
                        let di = self.variant(VKey { si: st.instr, vib, wptr: dat, pptr, fptr })?;
                        ptr_cmd = Some((CMD_RPT, 1, self.instr_lanes[di][1] as u8));
                        if self.instr_lanes[di][1] > 255 {
                            ptr_cmd = None;
                        }
                    }
                } else if c == C_PULSEPTR {
                    let l = if dat != 0 { self.build_pulse(dat)? } else { 0 };
                    ptr_cmd = if l > 255 { None } else { Some((CMD_RPT, 2, l as u8)) };
                } else {
                    let l = if dat != 0 { self.build_filt(dat)? } else { 0 };
                    ptr_cmd = if l > 255 { None } else { Some((CMD_RPT, 3, l as u8)) };
                }
                if ptr_cmd.is_none() && dat != 0 {
                    self.notes.lost(N_REPOINT, 1);
                }
            } else if matches!(c, C_WAVEPTR | C_PULSEPTR | C_FILTPTR) {
                if c == C_WAVEPTR {
                    if dat != 0 { wptr = dat; }
                } else if c == C_PULSEPTR {
                    pptr = dat;
                } else {
                    fptr = dat;
                }
            }
            let mut cmd = self.decide_cmd(c, dat, &src, is_note);
            if ptr_cmd.is_some() {
                cmd = ptr_cmd;
            }
            // GT re-reads the row's command every frame, so an effect lasts exactly the rows that
            // carry it. Our player's slot persists, so the command goes out on a change (a
            // repeated 4XY row would reset the phase every row), always on a note row, and as a
            // reset on the first row after the effect that does not carry it -- through the
            // voice's seat when the row has a command of its own.
            let fxc = if matches!(c, C_PORTAUP | C_PORTADOWN | C_VIBRATO)
                || (c == C_TONEPORTA && dat != 0)
            {
                Some((c, dat))
            } else {
                None
            };
            if is_note {
                st.fxc = None;
            }
            let is_live_fx = matches!(cmd, Some((CMD_VIBSET, _, _)))
                || matches!(cmd, Some((CMD_FX, k, _)) if k != 0);
            if is_live_fx {
                if fxc == st.fxc && !is_note {
                    cmd = None;
                }
            } else if fxc.is_none() && st.fxc.is_some() && !is_note {
                match cmd {
                    None => cmd = Some((CMD_FX, 0, 0)),
                    Some(_) => {
                        if !self.seat_event(v, st.tick + row_i, (CMD_FX, 0, 0)) {
                            self.notes.lost(N_SEAT, 1);
                        }
                    }
                }
            }
            st.fxc = fxc;
            // A global goes to the song lane, and stays in the clip only where that tick is taken
            // -- two voices carrying different globals on one row, which the stream cannot spell.
            if let Some(cc) = cmd {
                if cc.0 == CMD_VOLUME && self.seat_event(3, st.tick + row_i, cc) {
                    cmd = None;
                }
            }
            // 5XY/6XY on a row with no note: GoatTracker writes $d405/$d406 on the row it sits
            // on, note or not. One register, because that is all GT writes -- CMD_ADSR writes
            // both, so using it here would invent the half GT leaves alone.
            if (cmd.is_none() || cmd == Some((CMD_FX, 0, 0)))
                && (c == C_SETAD || c == C_SETSR) && !is_note
            {
                if !self.seat_event(v, st.tick + row_i, (if c == C_SETAD { CMD_AD } else { CMD_SR }, dat, 0)) {
                    self.notes.lost(N_SEAT, 1);
                }
            }

            if is_note {
                let di = self.variant(VKey { si: st.instr, vib, wptr, pptr, fptr })?;
                if fptr != 0 {
                    *self.filt_notes.entry(v).or_insert(0) += 1;
                    if let Some(Some(d)) = self.filt_d417.get(&fptr).copied() {
                        match self.d417_votes.iter_mut().find(|(k, _)| *k == d) {
                            Some((_, n)) => *n += 1,
                            None => self.d417_votes.push((d, 1)),
                        }
                    }
                }
                // $20: the glide byte is a speed-table index
                let ctl = (if tie { 0x80 } else { 0 }) | (if gld != 0 { 0x30 } else { 0 });
                let n = (note as i16 - 0x60 + NOTE_OFFSET as i16) as u8;
                steps.push([n as i64, ctl, di as i64, gld as i64]);
                st.sounding = Some(((n as i16 + st.trans) as u8, di));
            } else if note == 0xbe {
                steps.push([0x60, 0, 0, 0]); // key off
            } else if note == 0xbf {
                // GT's `+++` key-on -- a hold step flagged $80: the gate rises again without a
                // new note and with no restart.
                steps.push([0, 0x80, 0, 0]);
            } else if c == C_TONEPORTA && dat == 0 && st.sounding.is_some() && st.slid.is_some() {
                // `300` off a note row snaps the frequency to the last note row's (no retrigger)
                // -- a tie carrying that note, where an effect has moved the pitch off it. The
                // note is the voice's and may come from an earlier clip, so it is re-expressed
                // under this clip's transpose.
                let (abs_note, sdi) = st.sounding.unwrap();
                let tn = (abs_note as i16 - st.trans) as u8;
                if (1..=0x5f).contains(&tn) {
                    steps.push([tn as i64, 0x80, sdi as i64, 0]);
                    if cmd == Some((CMD_FX, 0, 0)) && st.slid == Some(C_TONEPORTA) {
                        cmd = None;
                    }
                } else {
                    steps.push([0, 0, 0, 0]);
                }
            } else {
                steps.push([0, 0, 0, 0]); // rest / hold
            }
            cmds.push(match cmd { Some(c) => [c.0, c.1, c.2], None => [0, 0, 0] });
        }
        if steps.is_empty() {
            return Ok((vec![[0, 0, 0, 0]], vec![[0, 0, 0]]));
        }
        Ok((steps, cmds))
    }
}

impl Low {
    fn lane_json(&self, li: usize) -> Value {
        if li == self.dummy {
            return json!({"start":0,"end":0,"repeat":0,"speed":0,"len":0,"data":[]});
        }
        match &self.lanes[li] {
            Placed::Curve { rows, rep, ctls, routes } => {
                // A curve lane is its rows: `data` cannot describe one, and `repeat` is a row
                // index.
                let mut d = json!({"start":0, "end": rows.len().saturating_sub(1), "repeat": rep,
                                   "speed":0, "len": rows.len(), "data": [], "rows": rows});
                if !ctls.is_empty() {
                    d["ctl"] = json!(ctls);
                }
                if !routes.is_empty() {
                    d["routes"] = json!(routes); // the routing nibble per row
                }
                if let Some(&r) = self.lane_routing.get(&li) {
                    if r != 0 {
                        d["routing"] = json!(r);
                    }
                }
                d
            }
            &Placed::Flat { tbl, start, end, repeat, speed } => {
                let src = match tbl {
                    Tbl::Arp => &self.arp_t, Tbl::Wave => &self.wave_t,
                    Tbl::Pulse => &self.pulse_t, Tbl::Filt => &self.filt_t,
                };
                let hi = end - 1;
                let lo = start.min(repeat);
                let mut d = json!({"start": start - lo, "end": hi - lo, "repeat": repeat - lo,
                                   "speed": speed, "len": hi - lo + 1, "data": &src[lo..=hi]});
                if tbl == Tbl::Arp {
                    let fx = &self.fixed_t[lo..=hi];
                    if fx.iter().any(|&x| x != 0) {
                        d["fixed"] = json!(fx);
                    }
                }
                if tbl == Tbl::Filt {
                    let fc = &self.fctl_t[lo..=hi];
                    if fc.iter().any(|&x| x != 0) {
                        d["ctl"] = json!(fc);
                    }
                }
                if let Some(&r) = self.lane_routing.get(&li) {
                    if r != 0 {
                        d["routing"] = json!(r);
                    }
                }
                d
            }
        }
    }
}

/// Import a GoatTracker song as a v3 editor SaveFile, and what did not come across as it plays
/// in GoatTracker.
pub fn import(raw: &[u8], subtune: usize, mult: Option<u32>, goc_filt_stop: bool)
    -> Result<(Value, super::Notes), String>
{
    let c = parse(raw, subtune, mult)?;
    let d = decide(raw, subtune, mult, goc_filt_stop)?;
    let mult = c.mult;
    let mut lw = Low {
        c, d, goc_filt_stop,
        arp_t: vec![0; STAGE], wave_t: vec![0; STAGE], pulse_t: vec![0; STAGE],
        filt_t: vec![0; STAGE], fixed_t: vec![0; STAGE], fctl_t: vec![0; STAGE],
        cur: [(Tbl::Arp, 1), (Tbl::Wave, 1), (Tbl::Pulse, 1), (Tbl::Filt, 1)].into_iter().collect(),
        lanes: Vec::new(), placed: Default::default(), lane_routing: Default::default(),
        dummy: 0,
        wave_prog: Default::default(), wave_pair: Default::default(), filt_d417: Default::default(),
        variants: Vec::new(), variant_at: Default::default(),
        instruments: vec![0; NUM_INSTRUMENTS * 19],
        instr_lanes: vec![Vec::new(); NUM_INSTRUMENTS],
        instr_glide: vec![0; NUM_INSTRUMENTS],
        instr_fptr: vec![None; NUM_INSTRUMENTS],
        instr_names: Vec::new(),
        instr_gt: vec![0; NUM_INSTRUMENTS], instr_fw: vec![0; NUM_INSTRUMENTS],
        instr_vibrato: vec![[0u8; 3]; NUM_INSTRUMENTS],
        speeds: Vec::new(), speed_at: Default::default(),
        auto_ev: vec![Vec::new(); 4], auto_taken: vec![Default::default(); 4],
        filt_notes: Default::default(), d417_votes: Vec::new(),
        notes: Default::default(), counting: false,
    };
    // what holds for the whole song, first
    if lw.c.unread > 0 {
        lw.notes.lost(&format!("The file ends in {} bytes SIDbase does not read, in a block it does not know",
                               lw.c.unread), 0);
    }
    if lw.c.skipped_rows > 0 {
        lw.notes.lost(N_HELD, lw.c.skipped_rows as u32);
    }
    let restarts: std::collections::BTreeSet<Option<usize>> = lw.c.restart.iter().map(|r| r.1).collect();
    if !(restarts.len() == 1 && lw.c.restart[0].1.is_some()) {
        lw.notes.changed(N_RESTART, 0);
    }
    if !lw.c.funk_pairs.is_empty() && !lw.c.use_swing {
        let spread = lw.c.tempo_vals.iter().max().unwrap() - lw.c.tempo_vals.iter().min().unwrap();
        lw.notes.changed(&format!("The song's tempos span {spread} frames, more than SIDbase's swing holds over one \
                                   base tempo (7): its EXY funktempo is dropped and its FXY tempos play as plain tempos"), 0);
    }
    for (steps, what) in [(&lw.d.pulse_steps, N_PULSE_COARSE), (&lw.d.filt_steps, N_FILT_COARSE)] {
        let n = steps.values().filter(|&&s| s > 1).count() as u32;
        if n > 0 {
            lw.notes.changed(what, n);
        }
    }
    // Lane 0 is the dummy -- "no program in this slot".
    lw.dummy = lw.place(Tbl::Pulse, &[(0, 0)], 0, 0)?;
    for i in 0..NUM_INSTRUMENTS {
        lw.instr_lanes[i] = vec![lw.dummy; 5];
    }

    // Pre-pass over every placement, in orderlist order so the instrument state matches the real
    // one: reserve a slot for every note's instrument-default combination before any command
    // override takes one, so the cap fold-back always has a base to land on. Its other effects
    // are load-bearing too -- `decide_cmd` interns speed-table entries, so running it changes the
    // order `speeds` comes out in.
    let placements = lw.c.placements.clone();
    for v in 0..3 {
        let mut seed: u8 = 1;
        for &(_, pat) in &placements[v] {
            for row in lw.c.pattern_rows(pat) {
                let (note, ins, cc, dat) = (row[0], row[1], row[2], row[3]);
                if ins != 0 {
                    seed = ins;
                }
                let s = lw.instr_at(seed);
                let is_note = (0x60..=0xbc).contains(&note);
                if is_note {
                    let vib = Low::instr_vib(&s);
                    lw.variant(VKey { si: seed, vib, wptr: s.wtbl, pptr: s.ptbl, fptr: s.ftbl })?;
                }
                lw.decide_cmd(cc, dat, &s, is_note);
            }
        }
    }
    lw.counting = true;

    // The clip identity is its lowered content: the same pattern under the same incoming state
    // lowers to the same bytes and shares one pool entry.
    let mut clips: Vec<Vec<[i64; 4]>> = Vec::new();
    let mut clip_cmds: Vec<Vec<[u8; 3]>> = Vec::new();
    let mut clip_index: std::collections::HashMap<(Vec<[i64; 4]>, Vec<[u8; 3]>), usize> =
        Default::default();
    let mut arrangement: Vec<Vec<Value>> = vec![Vec::new(), Vec::new(), Vec::new()];
    for v in 0..3 {
        let mut st = ChSt { instr: 1, ..Default::default() };
        let mut tick = 0usize;
        for &(trans, pat) in &placements[v] {
            st.tick = tick; // an effect run is simulated over its real frame span
            st.trans = trans;
            let (steps, cmds) = lw.build_clip(v, pat, &mut st)?;
            let key = (steps.clone(), cmds.clone());
            let idx = *clip_index.entry(key).or_insert_with(|| {
                clips.push(steps.clone());
                clip_cmds.push(cmds.clone());
                clips.len() - 1
            });
            arrangement[v].push(json!([tick, (trans & 0xff) as u8, idx, "", 0, 0]));
            tick += clips[idx].len();
        }
    }

    // ---- merge byte-identical instrument slots ----
    let nvar = lw.variants.len();
    let mut sig: std::collections::HashMap<(Vec<u8>, Vec<usize>, u8, u8, u8, [u8; 3]), usize> =
        Default::default();
    let mut remap = vec![0usize; nvar];
    for di in 0..nvar {
        let k = (lw.instruments[di * 19..(di + 1) * 19].to_vec(), lw.instr_lanes[di].clone(),
                 lw.instr_glide[di], lw.instr_gt[di], lw.instr_fw[di], lw.instr_vibrato[di]);
        let n = sig.len();
        remap[di] = *sig.entry(k).or_insert(n);
    }
    if sig.len() < nvar {
        let n_new = sig.len();
        let mut ni = vec![0u8; NUM_INSTRUMENTS * 19];
        // Four entries by default, not five: a slot no variant lands on keeps it, which is why
        // the emitted `instr_lanes` is ragged.
        let mut nl = vec![vec![0usize; 4]; NUM_INSTRUMENTS];
        let mut ng = vec![0u8; NUM_INSTRUMENTS];
        let mut ngt = vec![0u8; NUM_INSTRUMENTS];
        let mut nfw = vec![0u8; NUM_INSTRUMENTS];
        let mut nv = vec![[0u8; 3]; NUM_INSTRUMENTS];
        let mut nn: Vec<Option<String>> = vec![None; n_new];
        for di in 0..nvar {
            let t = remap[di];
            ni[t * 19..(t + 1) * 19].copy_from_slice(&lw.instruments[di * 19..(di + 1) * 19]);
            nl[t] = lw.instr_lanes[di].clone();
            ng[t] = lw.instr_glide[di];
            ngt[t] = lw.instr_gt[di];
            nfw[t] = lw.instr_fw[di];
            nv[t] = lw.instr_vibrato[di];
            if nn[t].is_none() {
                nn[t] = Some(lw.instr_names[di].clone());
            }
        }
        lw.instruments = ni;
        lw.instr_lanes = nl;
        lw.instr_glide = ng;
        lw.instr_gt = ngt;
        lw.instr_fw = nfw;
        lw.instr_vibrato = nv;
        lw.instr_names = nn.into_iter().map(|x| x.unwrap()).collect();
        for cl in clips.iter_mut() {
            for s in cl.iter_mut() {
                if s[0] != 0 && s[0] != 0x60 {
                    s[2] = remap[s[2] as usize] as i64;
                }
            }
        }
    }

    // ---- globals ----
    // GT's filter is one state per SID, but only one of our voices can own $d416, so the voice
    // whose notes start the most filter programs takes it.
    let filter_voice = lw.filt_notes.iter()
        .fold(None::<(usize, usize)>, |acc, (&v, &n)| match acc {
            Some((_, bn)) if bn >= n => acc,
            _ => Some((v, n)),
        })
        .map_or(1, |(v, _)| v + 1);
    // GoatTracker's init clears $d417 and the filter programs' set rows carry the routing from
    // there, so the song-level filter byte is 0 for a GT import: a voted byte would be written by
    // the image's init and could route a voice into a closed filter before any program runs.
    let song_filter = 0u8;

    let pool: Vec<Value> = (0..lw.lanes.len()).map(|li| lw.lane_json(li)).collect();
    let mut params = json!({
        "volume": 0x0f, "filter": song_filter, "speed": lw.c.song_speed,
        "swing": lw.c.song_swing, "barlength": 4, "filter_voice": filter_voice,
        "tunestart": 0, "tunelength": 0, "tunerestart": lw.c.loop_clip, "constant": 0,
        // GT's hard restart masks the gate and writes adparam to $d405/6 for the gatetimer
        // frames before the note while the wave, pulse and filter walkers keep running --
        // our HR_RUN window, not HR_PARK.
        "hr_window": 1,
        "hr_adsr": lw.c.info.get("adparam").copied().unwrap_or(0x0f00),
        "origin": 2,
        // GoatTracker's filter rule -- one filter state, seized by an instrument with a filter
        // program on any voice, each program's set row carries its own routing
        "filter_law": 3,
        // calls to `play` per frame; `speed` and every tick length are in calls
        "multispeed": mult,
    });
    // GTUltra's $1f settings the relocator packs with: a song that turned pulse or realtime
    // optimization off steps its pulse on the fetch frame and runs its effects on tick 0.
    // Written only then -- an absent key is the GoatTracker origin's default.
    if lw.c.info.get("optpulse") == Some(&0) {
        params["pulse_fetch"] = json!(2);
    }
    if lw.c.info.get("optrt") == Some(&0) {
        params["fx_tick0"] = json!(2);
    }
    let notes = std::mem::take(&mut lw.notes);
    Ok((json!({
        "version": crate::song::SAVE_VERSION,
        "params": params,
        "instruments": lw.instruments,
        "instr_glide": lw.instr_glide,
        "instr_gt": lw.instr_gt,
        "instr_fw": lw.instr_fw,
        "instr_vibrato": lw.instr_vibrato,
        "speeds": lw.speeds,
        "names": lw.instr_names,
        "lanes": pool,
        "instr_lanes": lw.instr_lanes,
        "pool": clips.iter().map(|c| c.iter().flatten().copied().collect::<Vec<i64>>()).collect::<Vec<_>>(),
        "cmds": clip_cmds.iter().map(|c| c.iter().flatten().copied().collect::<Vec<u8>>()).collect::<Vec<_>>(),
        "arrangement": arrangement,
        "ui": Value::Null,
        // Seats 0-2 are the voices; 3 is the song-anchored global lane.
        "automation": lw.auto_ev,
    }), notes))
}
