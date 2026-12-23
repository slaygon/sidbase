//! GoatTracker import.
//!
//! The container half reads the header, orderlists and tempo in `gsong.c loadsong`'s shape; the
//! table walkers and the lowering follow. GT's command triples go onto the
//! step directly rather than through a deduped table.

use super::folded;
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
// GT keeps four tables of (left, right) byte pairs, walked from a 1-based pointer. A program is followed
// until it is back at a row it has run, with whatever that row does not set itself as it was then.

/// The row a program at `r` runs and its two columns, or `None` where it has stopped. A $ff jumps to the 1-based row its
/// right side says, 0 to stop, and the row it lands on is run as a row, were it another $ff. GoatTracker's tables are 255
/// rows in memory, those past what the song has of them all 0.
fn runs(l: &[u8], r_tbl: &[u8], r: usize) -> Option<(usize, u8, u8)> {
    let cell = |r: usize| (l.get(r).copied().unwrap_or(0), r_tbl.get(r).copied().unwrap_or(0));
    let at = match cell(r) {
        (0xff, n) => (n as usize).wrapping_sub(1),
        _ => r,
    };
    let (v, n) = cell(at);
    (at < 255).then_some((at, v, n))
}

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
    // By row and by what it finds there: a row that keeps the waveform or the pitch has another to
    // keep on a later lap, wherever the rows before it on that lap set one.
    let mut seen: std::collections::HashMap<(usize, WaveFrame), usize> = Default::default();
    let mut found: WaveFrame = (None, None);
    let mut cmds: std::collections::BTreeSet<usize> = Default::default();
    let mut rep: Option<usize> = None;
    let mut r = (wptr as usize).wrapping_sub(1);
    while let Some((at, v, n)) = runs(l, r_tbl, r).filter(|_| frames.len() < 2048) {
        if let Some(&i) = seen.get(&(at, found)) {
            rep = Some(i);
            break;
        }
        seen.insert((at, found), frames.len());
        match v {
            0x00..=0x0f => {
                frames.extend(vec![(None, None); v as usize]);
                frames.push((None, map_note(n)));
            }
            0x10..=0xdf => frames.push((Some(v), map_note(n))),
            0xe0..=0xef => frames.push((Some(v & 0x0f), map_note(n))),
            0xf0..=0xfe => {
                cmds.insert(at);
                frames.push((None, None));
            }
            0xff => frames.push((None, map_note(n))),
        }
        let &(w, p) = frames.last().unwrap();
        found = (w.or(found.0), p.or(found.1));
        r = at + 1;
    }
    if frames.is_empty() {
        frames.push((None, None));
    }
    let mut rep = rep.unwrap_or_else(|| {
        // A stopped program executes its last row once and never again, so the lane's loop
        // must sit on a hold frame with no note column -- looping the row itself would fire
        // its note column every frame.
        frames.push((None, None));
        frames.len() - 1
    });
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
    (frames, rep, cmds.len())
}

/// The same PTBL walk kept as the polyline GT already stores. GT's rows are our rows, so nothing
/// is approximated: the width keeps all 12 bits and the frame counts are GT's own.
pub fn extract_pulse_curve(l: &[u8], r_tbl: &[u8], pptr: u8) -> (Vec<CurveRow>, usize) {
    let mut rows: Vec<CurveRow> = Vec::new();
    let mut seen: std::collections::HashMap<usize, usize> = Default::default();
    let mut rep: Option<usize> = None;
    let mut r = (pptr as usize).wrapping_sub(1);
    while let Some((at, v, n)) = runs(l, r_tbl, r) {
        if let Some(&i) = seen.get(&at) {
            rep = Some(i);
            break;
        }
        seen.insert(at, rows.len());
        rows.push(match v {
            0 => break, // a ramp of no frames, which the driver never leaves
            0x80.. => CurveRow::Set((((v & 0x0f) as u16) << 8) | n as u16),
            _ => CurveRow::Ramp { d: (n as i8) as i32, n: v as u32 },
        });
        r = at + 1;
    }
    let rep = rep.unwrap_or_else(|| {
        // A program that stops holds the width. A last Ramp repeated would ramp on, so a zero-ramp
        // tail is pack3's stop; a last Set repeated already settles.
        match rows.last() {
            None => rows.push(CurveRow::Set(0)),
            Some(CurveRow::Ramp { .. }) => rows.push(CurveRow::Ramp { d: 0, n: 1 }),
            Some(CurveRow::Set(_)) => {}
        }
        rows.len() - 1
    });
    (rows, rep)
}

/// GT FTBL walk from 1-based `fptr` (gplay.c's filter code, ahead of its channels), kept as the polyline GT already
/// stores: $00 sets the cutoff from the right side, $01-$7f ramps it for `left` frames, $80-$f0 sets the passband and
/// $d417 -- and if the next row is a $00 it runs on the same frame -- $ff jumps.
///
/// The cutoff accumulator is filt_val:filt_lo, so one GT cutoff step is 256 of it and a GT ramp row is one of our Ramp
/// rows. GT's set row is absolute and so is the lane's Set (12-bit, the pulse convention); the packer lands it on the
/// seize frame under the origin's `none` seed.
///
/// Returns (rows, repeat row, ctl per row, d417, routing per row).
pub fn extract_filt_curve(
    l: &[u8], r_tbl: &[u8], fptr: u8,
) -> (Vec<CurveRow>, usize, Vec<Option<u8>>, Option<u8>, Vec<u8>) {
    // Each row with the control that stands as it runs: the lane's ctl, resonance << 4 | passband, and $d417.
    let mut rows: Vec<(CurveRow, Option<(u8, u8)>)> = Vec::new();
    // By row and by the control a program comes to it with: a later lap can have another, which a row that sets
    // one has no use for.
    let mut seen: std::collections::HashMap<(usize, Option<(u8, u8)>), usize> = Default::default();
    let mut stand: Option<(u8, u8)> = None;
    let mut rep: Option<usize> = None;
    let mut r = (fptr as usize).wrapping_sub(1);
    while let Some((at, v, n)) = runs(l, r_tbl, r) {
        let now = (at, stand.filter(|_| v < 0x80));
        if let Some(&i) = seen.get(&now) {
            rep = Some(i);
            break;
        }
        seen.insert(now, rows.len());
        r = at + 1;
        let mut set = (v == 0).then_some(n);
        if v >= 0x80 {
            stand = Some(((n & 0xf0) | ((v & 0x70) >> 4), n));
            if r < 255 && l.get(r).map_or(true, |&v| v == 0) {
                seen.insert((r, stand), rows.len());
                set = Some(r_tbl.get(r).copied().unwrap_or(0));
                r += 1;
            }
        }
        rows.push((match set {
            Some(c) => CurveRow::Set((c as u16) << 4),
            None if v >= 0x80 => CurveRow::Ramp { d: 0, n: 1 },
            None => CurveRow::Ramp { d: (n as i8) as i32 * 256, n: v as u32 },
        }, stand));
    }
    let rep = rep.unwrap_or_else(|| {
        // A stop holds the cutoff where it is. The program is parked on the last row that does anything, a cutoff it
        // sets, or after a ramp, which would go on for ever, on a row that does not move.
        let idle = |a: &(CurveRow, Option<(u8, u8)>), b: &(CurveRow, Option<(u8, u8)>)| a.1 == b.1 && match (&a.0, &b.0) {
            (_, CurveRow::Ramp { d: 0, .. }) => true,
            (CurveRow::Set(x), CurveRow::Set(y)) => x == y,
            _ => false,
        };
        while rows.len() > 1 && idle(&rows[rows.len() - 2], &rows[rows.len() - 1]) {
            rows.pop();
        }
        if !matches!(rows.last(), Some((CurveRow::Set(_) | CurveRow::Ramp { d: 0, .. }, _))) {
            rows.push((CurveRow::Ramp { d: 0, n: 1 }, stand));
        }
        rows.len() - 1
    });
    // rows ahead of the first control have that one: a row of a curve has one, or none has
    let first = rows.iter().find_map(|x| x.1);
    let ctls = rows.iter().map(|x| x.1.or(first).map(|c| c.0)).collect();
    // The routing nibble per row where the program changes it; a lane's single `routing` is the
    // last set row's, so with that alone every earlier row would lose a voice.
    let routs: Vec<u8> = rows.iter().map(|x| x.1.or(first).map_or(0, |c| c.1 & 0x0f)).collect();
    let routs = if routs.iter().any(|&x| x != routs[0]) { routs } else { Vec::new() };
    (rows.into_iter().map(|x| x.0).collect(), rep, ctls, stand.map(|c| c.1), routs)
}

/// Every walker over every table index, as one dump.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct WalkDump {
    /// keyed "<wptr>.<firstwave>", the four firstwave branches plus a plain waveform
    pub wave: BTreeMap<String, (Vec<WaveFrame>, usize)>,
    pub pulse_curve: Vec<(Vec<CurveRow>, usize)>,
    pub filt_curve: Vec<(Vec<CurveRow>, usize, Vec<Option<u8>>, Option<u8>, Vec<u8>)>,
}

/// The firstwave values that separate `extract_wave_program`'s four branches.
pub const FIRSTWAVE_PROBES: [u8; 5] = [0x00, 0x09, 0x41, 0xfe, 0xff];

pub fn walk_all(raw: &[u8], subtune: usize, mult: Option<u32>) -> Result<WalkDump, String> {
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
        pulse_curve: (1..=lp.len().min(255)).map(|i| extract_pulse_curve(lp, rp, i as u8)).collect(),
        filt_curve: (1..=lf.len().min(255)).map(|i| extract_filt_curve(lf, rf, i as u8)).collect(),
    })
}

/// A program as `folded` gives it -- (steps, the step its loop comes back to, Speed) -- which is what identifies it.
type WaveKey = (Vec<(u8, u8)>, usize, u8);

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

/// What makes a curve lane the same as another: for a filter or a pulse, its rows and the one it loops to, and for
/// the filter its ctls and routing: two filter programs can be the same steps routed to three voices and to one.
type CurveKey = (bool, String, usize, Vec<u8>, Vec<u8>, u8);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct VKey { si: u8, vib: (u8, u8), wptr: u8, pptr: u8, fptr: u8 }

/// A lane of the song's pool: a program's steps, each a value and the pitch lane's `fixed` byte, or a curve's rows.
#[derive(Clone, Debug)]
enum Placed {
    Flat { steps: Vec<(u8, u8)>, rep: usize, speed: u8 },
    Curve { rows: Vec<CurveRow>, rep: usize, ctls: Vec<u8>, routes: Vec<u8> },
}

struct Low {
    c: Container,
    lanes: Vec<Placed>,
    placed: std::collections::HashMap<CurveKey, usize>,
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

impl Low {
    /// A lane of its own in the pool. Curves are shared where they are the same (`curve`), and a waveform and its
    /// pitch between the instruments on one wave program (`build_wave`).
    fn lane(&mut self, p: Placed) -> usize {
        self.lanes.push(p);
        self.lanes.len() - 1
    }

    fn curve(&mut self, key: CurveKey, p: Placed) -> usize {
        if let Some(&li) = self.placed.get(&key) {
            return li;
        }
        let li = self.lane(p);
        self.placed.insert(key, li);
        li
    }

    /// A WTBL index -> (waveform lane, the note column's pitch lane), each as long as it has to be.
    fn build_wave(&mut self, wptr: u8, firstwave: u8) -> (usize, usize) {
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
                    // its value. A fire that follows a hold and leaves the pitch as it was is
                    // marked in `fixed` bit 1, so the packer keeps it a row of its own. One that
                    // changes the pitch is a row anyway, and the mark would keep it from being a
                    // step as long as the others; and right after another fire the phase was
                    // zeroed the frame before.
                    pv.push((p.0, p.1 | if fired || p != cp { 0 } else { 2 }));
                    cp = p;
                    fired = true;
                }
                None => {
                    pv.push(cp);
                    fired = false;
                }
            }
        }
        // An arp program that never transposes and never pins an absolute note does nothing.
        let pk = if pv.iter().all(|&p| p == (0, 0)) { None } else { Some(folded(&pv, rep)) };
        let wave = folded(&wv, rep);
        // One pair of lanes per (waveform, pitch) program, shared by every instrument that plays
        // it: instruments on one GoatTracker wave program share it here as they did there. The
        // pair, not the waveform alone: a wave re-point names a waveform lane and the packer finds
        // its pitch half through the instrument carrying it (`variant` makes that record for
        // exactly this), so a waveform lane beside two different pitch programs would send the
        // re-point into the wrong one. And both halves, as SF2's `wave_content` does: a shared
        // waveform over per-instrument pitch copies splits the pair again at the first edit or
        // Clone of one of them.
        if let Some(&v) = self.wave_pair.get(&(wave.clone(), pk.clone())) {
            return v;
        }
        let steps = |p: &WaveKey| Placed::Flat { steps: p.0.clone(), rep: p.1, speed: p.2 };
        let arp = match &pk {
            None => self.dummy,
            Some(p) => self.lane(steps(p)),
        };
        let wl = self.lane(steps(&wave));
        self.wave_pair.insert((wave, pk), (wl, arp));
        (wl, arp)
    }

    fn build_pulse(&mut self, pptr: u8) -> usize {
        let (rows, rep) = extract_pulse_curve(&self.c.ltable[PTBL], &self.c.rtable[PTBL], pptr);
        let key = (false, serde_json::to_string(&rows).unwrap(), rep, Vec::new(), Vec::new(), 0);
        self.curve(key, Placed::Curve { rows, rep, ctls: Vec::new(), routes: Vec::new() })
    }

    fn build_filt(&mut self, fptr: u8) -> usize {
        let (rows, rep, ctls, d417, routes) = extract_filt_curve(&self.c.ltable[FTBL], &self.c.rtable[FTBL], fptr);
        self.filt_d417.insert(fptr, d417);
        // The ctl travels per row here; omitted entirely when the program never sets a passband,
        // which is what leaves the song's global filter alone (a full-length list of zeros would
        // blank it).
        let ctls: Vec<u8> = ctls.into_iter().flatten().collect();
        let routing = d417.unwrap_or(0) & 0x0f;
        let key = (true, serde_json::to_string(&rows).unwrap(), rep, ctls.clone(), routes.clone(), routing);
        let li = self.curve(key, Placed::Curve { rows, rep, ctls, routes });
        if d417.is_some() {
            self.lane_routing.insert(li, routing);
        }
        li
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
            self.build_wave(k.wptr, src.firstwave)
        } else {
            (self.dummy, self.dummy)
        };
        let pl = if k.pptr != 0 { self.build_pulse(k.pptr) } else { self.dummy };
        let fl = if k.fptr != 0 { self.build_filt(k.fptr) } else { self.dummy };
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
                    let l = if dat != 0 { self.build_pulse(dat) } else { 0 };
                    ptr_cmd = if l > 255 { None } else { Some((CMD_RPT, 2, l as u8)) };
                } else {
                    let l = if dat != 0 { self.build_filt(dat) } else { 0 };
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
            Placed::Flat { steps, rep, speed } => {
                let (data, fixed): (Vec<u8>, Vec<u8>) = steps.iter().copied().unzip();
                let mut d = json!({"start": 0, "end": data.len() - 1, "repeat": rep, "speed": speed,
                                   "len": data.len(), "data": data});
                if fixed.iter().any(|&x| x != 0) {
                    d["fixed"] = json!(fixed);
                }
                d
            }
        }
    }
}

/// Import a GoatTracker song as a v3 editor SaveFile, and what did not come across as it plays
/// in GoatTracker.
pub fn import(raw: &[u8], subtune: usize, mult: Option<u32>) -> Result<(Value, super::Notes), String> {
    let c = parse(raw, subtune, mult)?;
    let mult = c.mult;
    let mut lw = Low {
        c,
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
    // Lane 0 is the dummy -- "no program in this slot".
    lw.dummy = lw.lane(Placed::Flat { steps: vec![(0, 0)], rep: 0, speed: 0 });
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
