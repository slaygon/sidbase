//! SID-Wizard import.
//!
//! The container half reads the header, tail blocks, sequences, patterns, orderlists and tempo;
//! the instrument simulators and the lowering follow.
//!
//! The file is read from both ends: sequences and patterns forward from the header, and the
//! instruments, chord table, tempo table and subtune funktempos backwards from the last byte,
//! because every one of those is size-driven and that direction is unambiguous. The two walks
//! must meet, and a parse that does not is refused rather than half-trusted.

/// A pattern row: (note, instrument, effect, parameter), with `None` where a column is absent.
pub type Row = (u8, Option<u8>, Option<u8>, Option<u8>);

#[derive(PartialEq, Debug, Clone)]
pub struct Inst {
    pub name: String,
    pub body: Vec<u8>,
}

impl serde::Serialize for Inst {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (self.name.clone(), self.body.clone()).serialize(s)
    }
}
impl<'de> serde::Deserialize<'de> for Inst {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (name, body) = <(String, Vec<u8>)>::deserialize(d)?;
        Ok(Inst { name, body })
    }
}

/// A pattern: its row count and its raw bytes, serialised as a `(rowcount, bytes)` tuple.
#[derive(PartialEq, Debug, Clone)]
pub struct Ptn {
    pub rows: u8,
    pub data: Vec<u8>,
}

impl serde::Serialize for Ptn {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (self.rows, self.data.clone()).serialize(s)
    }
}
impl<'de> serde::Deserialize<'de> for Ptn {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (rows, data) = <(u8, Vec<u8>)>::deserialize(d)?;
        Ok(Ptn { rows, data })
    }
}

/// One orderlist entry: (transpose, pattern, main volume set on this entry).
pub type Ent = (i16, u8, Option<u8>);

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct Container {
    pub tag: String,
    pub framespd: u8,
    pub author: String,
    pub seqcount: u8,
    pub ptncount: u8,
    pub instcount: u8,
    pub chordlen: u8,
    pub tempolen: u8,
    pub subtunes: u32,
    pub funk: Vec<(u8, u8)>,
    pub tempotab: Vec<u8>,
    pub chordtab: Vec<u8>,
    /// 1-based: instrument 0 does not exist in SID-Wizard, so slot 0 is null
    pub insts: Vec<Option<Inst>>,
    /// 1-based, as the sequences reference them
    pub ptns: Vec<Option<Ptn>>,
    /// the same patterns through the row grammar -- the container's own function, which it
    /// otherwise only consults for the tempo scan
    pub ptn_rows: Vec<Option<Vec<Row>>>,
    pub seqs: Vec<Vec<u8>>,
    pub orderlists: Vec<(Vec<Ent>, u8)>,
    pub tempo_cands: Vec<Vec<u8>>,
    pub song_prog: Vec<u8>,
    pub tempo_flat: bool,
    pub song_speed: u32,
    pub song_swing: u32,
    /// Whether the song's player rates a slide from the note (`CALCVIBRATO_ON`): the normal,
    /// medium and extra players do; light, bare and demo do not (settings.cfg, altplayers.inc).
    /// The song names its player in header byte 19 (DRIVERTYPE_POS).
    pub calc_slide: bool,
    /// the subtune's sequences' track-tempo bytes ($b0-$ef), which nothing here plays
    #[serde(skip)]
    pub track_tempos: usize,
    /// the song's own groove did not fit at the base its tempo commands share, so it keeps its own
    #[serde(skip)]
    pub tempo_alone: bool,
}

/// Pattern bytes -> rows. A packed-rest byte $70-$77 stands for n+2 empty rows.
pub fn ptn_rows(raw: &[u8]) -> Vec<Row> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        let mut note = raw[i];
        i += 1;
        if (0x70..=0x77).contains(&note) {
            for _ in 0..(note - 0x70) as usize + 2 {
                out.push((0u8, None, None, None));
            }
            continue;
        }
        let (mut instr, mut fx, mut par) = (None, None, None);
        if note >= 0x80 {
            note &= 0x7f;
            let mut iv = raw[i];
            i += 1;
            if iv >= 0x80 {
                iv &= 0x7f;
                let f = raw[i];
                i += 1;
                if f < 0x20 {
                    par = Some(raw[i]);
                    i += 1;
                }
                fx = Some(f);
            }
            instr = Some(iv);
        }
        out.push((note, instr, fx, par));
    }
    out
}

fn swing_word(prog: &[u8], base: u32) -> Option<u32> {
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

/// A funktempo pair is a 2-entry program alternated row by row, unless the first entry has bit 7,
/// which marks the last entry of a program.
fn tempo_prog(t0: u8, t1: u8) -> Vec<u8> {
    if t0 & 0x80 != 0 { vec![t0 & 0x7f] } else { vec![t0 & 0x7f, t1 & 0x7f] }
}

/// One sequence -> its orderlist entries and loop point.
///
/// Sequence bytes: $00-$7f pattern, $80-$9f transpose (neutral $90), $a0-$af main volume,
/// $b0-$ef track tempo (per-voice, dropped here), $f0-$fd a NOP the editor uses as a label,
/// $fe end, $ff nn loop. The ranges are player.asm SEQ_FX's own compares: the tempo one runs to
/// $ef, not $bf, and everything up to $fd falls out of SEQ_FX doing nothing.
///
/// A volume belongs to the one entry after it: that entry takes it, and the entries after that
/// carry none unless they set their own.
pub fn decode_seq(s: &[u8]) -> (Vec<Ent>, u8) {
    let mut ents = Vec::new();
    let (mut tr, mut vol, mut i, mut loop_at) = (0i16, None, 0usize, 0u8);
    while i < s.len() {
        let v = s[i];
        i += 1;
        if v == 0xff {
            loop_at = *s.get(i).unwrap_or(&0);
            break;
        }
        if v == 0xfe {
            break;
        }
        if (0x80..=0x9f).contains(&v) {
            tr = v as i16 - 0x90;
        } else if (0xa0..=0xaf).contains(&v) {
            vol = Some(v & 0x0f);
        } else if (0xb0..=0xfd).contains(&v) {
            // track tempo and the editor's label NOP: both do nothing here
        } else {
            ents.push((tr, v, vol.take()));
        }
    }
    (ents, loop_at)
}

pub fn parse(raw: &[u8]) -> Result<Container, String> {
    parse_subtune(raw, 0)
}

/// `parse` with the subtune to read the orderlists and the tempo of: subtune k is sequences 3k
/// to 3k+2, one a track, and the k-th funktempo pair (the editor's SUBTUNES table).
pub fn parse_subtune(raw: &[u8], subtune: usize) -> Result<Container, String> {
    if raw.len() < 66 {
        return Err("too short for an SWM1 header".into());
    }
    let tag = &raw[2..6];
    if tag != b"SWM1" {
        return Err(format!("{:?} -- only single-SID SWM1 songs import (the 2SID .sws / 3SID \
                            .swt fold onto 3 voices first)", String::from_utf8_lossy(tag)));
    }
    const H: usize = 2;
    let framespd = raw[H + 4];
    let seqcount = raw[H + 12];
    let ptncount = raw[H + 13];
    let instcount = raw[H + 14];
    let chordlen = raw[H + 15];
    let tempolen = raw[H + 16];
    // 0 normal, 1 medium, 2 light, 3 extra, 4 bare, 5 demo
    let calc_slide = !matches!(raw[H + 19], 2 | 4 | 5);
    let author = String::from_utf8_lossy(&raw[H + 24..H + 64])
        .trim_end_matches(['\0', ' ']).to_string();
    let subtunes: u32 = if seqcount != 0 { (seqcount as u32 - 1) / 3 + 1 } else { 1 };
    if framespd < 1 {
        return Err(format!("framespeed {framespd} is not a rate"));
    }
    if subtune >= subtunes as usize {
        return Err(format!("subtune {subtune} requested, the song has {subtunes}"));
    }

    // --- tail blocks, backwards: every one is size-driven, so this direction is unambiguous ---
    let mut di = raw.len() as i64 - 1;
    let mut funk: Vec<(u8, u8)> = Vec::new();
    for _ in 0..subtunes {
        if di < 1 {
            return Err("truncated subtune funktempo block".into());
        }
        funk.insert(0, (raw[(di - 1) as usize], raw[di as usize]));
        di -= 2;
    }
    let take_back = |di: &mut i64, n: usize| -> Result<Vec<u8>, String> {
        let lo = *di - n as i64 + 1;
        if lo < 0 || *di < 0 {
            return Err("truncated tail block".into());
        }
        let v = raw[lo as usize..=*di as usize].to_vec();
        *di -= n as i64;
        Ok(v)
    };
    let tempotab = take_back(&mut di, tempolen as usize)?;
    let chordtab = take_back(&mut di, chordlen as usize)?;
    let mut insts: Vec<Option<Inst>> = vec![None];
    for _ in 0..instcount {
        di -= 8;
        if di < 0 {
            return Err("truncated instrument block".into());
        }
        let name = String::from_utf8_lossy(&raw[(di + 1) as usize..(di + 9) as usize]).to_string();
        let size = raw[di as usize] as i64;
        if di - size < 0 {
            return Err("truncated instrument body".into());
        }
        let body = raw[(di - size) as usize..di as usize].to_vec();
        insts.insert(1, Some(Inst { name, body }));
        di -= size + 1;
    }
    let ptn_end = (di + 1) as usize;

    // --- sequences, forwards: each ends on $fe or $ff nn, then carries its own size byte ---
    let mut p = H + 64;
    let mut seqs: Vec<Vec<u8>> = Vec::new();
    for _ in 0..seqcount {
        let st = p;
        loop {
            if p >= raw.len() {
                return Err("sequence runs past the end of the file".into());
            }
            let v = raw[p];
            if v == 0xfe {
                p += 1;
                break;
            }
            if v == 0xff {
                p += 2;
                break;
            }
            p += 1;
        }
        if p >= raw.len() || raw[p] as usize != p - st {
            return Err(format!("sequence size mismatch at {p} -- not a valid SWM1 body"));
        }
        seqs.push(raw[st..p].to_vec());
        p += 1;
    }

    // --- patterns, forwards. `size` is the expanded byte count: a packed-rest byte $70-$77
    // stands for n+2 zero bytes, so the file holds fewer bytes than `size` and the terminator has
    // to be found by walking the row grammar. Its value is the expanded count so far plus one,
    // and the byte after it is the row count -- two independent checks on the same byte.
    let mut ptns: Vec<Option<Ptn>> = vec![None];
    for n in 0..ptncount {
        let st = p;
        let mut i = p;
        let (mut exp, mut rows) = (0u32, 0u32);
        loop {
            if i + 1 >= raw.len() {
                return Err(format!("pattern {n} runs past the end of the file"));
            }
            let v = raw[i];
            if v as u32 == exp + 1 && raw[i + 1] as u32 == (rows & 0xff) {
                break;
            }
            i += 1;
            if (0x70..=0x77).contains(&v) {
                let k = (v - 0x70) as u32 + 2;
                exp += k;
                rows += k;
                continue;
            }
            exp += 1;
            rows += 1;
            if v >= 0x80 {
                let w = raw[i];
                i += 1;
                exp += 1;
                if w >= 0x80 {
                    let f = raw[i];
                    i += 1;
                    exp += 1;
                    if f < 0x20 {
                        i += 1;
                        exp += 1;
                    }
                }
            }
            if i - st > 512 {
                return Err(format!("pattern {n} does not terminate -- not a valid SWM1 body"));
            }
        }
        ptns.push(Some(Ptn { rows: raw[i + 1], data: raw[st..i].to_vec() }));
        p = i + 2;
    }
    if p != ptn_end {
        return Err(format!("pattern block ends at {p}, tail starts at {ptn_end}"));
    }

    // Sequence bytes: $00-$7f pattern, $80-$9f transpose (neutral $90), $a0-$af main volume,
    // $b0-$ef track tempo (per-voice, dropped), $f0-$fd a NOP the editor uses as a label, $fe
    // end, $ff nn loop. The ranges are player.asm SEQ_FX's own compares: the tempo one runs to
    // $ef, not $bf, and everything up to $fd falls out of SEQ_FX doing nothing.
    let mut orderlists: Vec<(Vec<Ent>, u8)> =
        (3 * subtune..(3 * subtune + 3).min(seqcount as usize)).map(|v| decode_seq(&seqs[v])).collect();
    while orderlists.len() < 3 {
        orderlists.push((Vec::new(), 0));
    }
    for (ents, _) in &orderlists {
        for &(_, n, _) in ents {
            if !(0 < n as usize && (n as usize) < ptns.len()) {
                return Err(format!("sequence references pattern {n}, only {} exist",
                                   ptns.len() - 1));
            }
        }
    }

    // Tempo program number n (1-based): programs sit back to back in the tempo table, each
    // ending on the entry whose bit 7 is set.
    let prog_num = |n: u8| -> Vec<u8> {
        let (mut at, mut k) = (0usize, 1u8);
        while k < n && at < tempotab.len() {
            if tempotab[at] & 0x80 != 0 {
                k += 1;
            }
            at += 1;
        }
        let mut prog = Vec::new();
        for r in at..tempotab.len() {
            prog.push(tempotab[r] & 0x7f);
            if tempotab[r] & 0x80 != 0 {
                break;
            }
        }
        prog
    };
    let tempo_of = |fx: u8, par: u8| -> Option<Vec<u8>> {
        match fx {
            0x10 => Some(vec![par & 0x7f]),
            0x11 => Some(vec![par >> 4, par & 0x0f]),
            0x12 => Some(prog_num(par)),
            _ => None,
        }
    };

    // song_speed is the minimum tick over the subtune's own tempo and every program a tempo
    // effect can select, so each of them is a pure swing word at that shared base.
    let mut tempo_cands: Vec<Vec<u8>> = vec![tempo_prog(funk[subtune].0, funk[subtune].1)];
    for (ents, _) in &orderlists {
        for &(_, n, _) in ents {
            for (_, _, fx, par) in ptn_rows(&ptns[n as usize].as_ref().unwrap().data) {
                if let (Some(f), Some(pa)) = (fx, par) {
                    if f < 0x20 {
                        if let Some(prog) = tempo_of(f, pa) {
                            if !prog.is_empty() {
                                tempo_cands.push(prog);
                            }
                        }
                    }
                }
            }
        }
    }
    let song_prog = tempo_cands[0].clone();
    // A song with no groove anywhere takes the CMD_TEMPO path instead, which expresses any tempo
    // rather than the base+0..7 a swing offset reaches. The two encodings must not be mixed.
    let tempo_flat = tempo_cands.iter().all(|p| p.len() == 1);
    let mut tempo_alone = false;
    let (song_speed, song_swing) = if tempo_flat {
        ((song_prog[0] as u32).max(1), 0)
    } else {
        let base = tempo_cands.iter().filter_map(|p| p.iter().min()).min().copied().unwrap_or(1) as u32;
        let base = base.max(1);
        match swing_word(&song_prog, base) {
            Some(w) if w != 0 => (base, w),
            _ => {
                tempo_alone = true;
                let b = (*song_prog.iter().min().unwrap() as u32).max(1);
                (b, swing_word(&song_prog, b).unwrap_or(0))
            }
        }
    };
    let track_tempos = (3 * subtune..(3 * subtune + 3).min(seqcount as usize))
        .map(|v| seqs[v].iter().take_while(|&&b| b != 0xfe && b != 0xff).filter(|&&b| (0xb0..=0xef).contains(&b)).count())
        .sum();

    Ok(Container {
        tag: String::from_utf8_lossy(tag).to_string(),
        framespd, author, seqcount, ptncount, instcount, chordlen, tempolen, subtunes,
        ptn_rows: ptns.iter().map(|p| p.as_ref().map(|p| ptn_rows(&p.data))).collect(),
        funk, tempotab, chordtab, insts, ptns, seqs, orderlists,
        tempo_cands, song_prog, tempo_flat, song_speed, song_swing, calc_slide,
        track_tempos, tempo_alone,
    })
}


// ==== the instrument simulators ====
//
// All three tables are 3 bytes per row inside the instrument record and share the same
// `$fe <row>` jump / `$ff` freeze markers. Every one is simulated frame by frame rather than
// translated row by row: SID-Wizard's walkers carry per-row dwell counts, a per-instrument arp
// speed, ramping sweeps and chord calls that advance on their own cursor, none of which a
// one-rate lane can express directly and all of which a frame simulation reproduces exactly.
//
// They loop on the walker's own state, not on the emitted values. A lane replays a fixed list
// and cannot carry an accumulator, so the honest loop point is where the program repeats
// structurally; keying on the values instead makes a drifting sweep run for its full wrap period
// (a +3-per-frame pulse ramp closes only after 1024 cycles, not 1).

/// The wave table sits at this fixed offset inside an instrument record.
pub const WFTABLEPOS: usize = 0x10;

/// One simulated wave frame: (waveform, pitch, absolute-note flag).
pub type WaveFrame = (u8, u8, u8);

impl Container {
    fn rec(&self, si: u8) -> &[u8] {
        match self.insts.get(si as usize).and_then(|x| x.as_ref()) {
            Some(i) if si > 0 => &i.body,
            _ => &[],
        }
    }
    /// `cell` answers $ff off the end.
    pub fn cell(&self, si: u8, off: usize) -> u8 {
        let d = self.rec(si);
        if off < d.len() { d[off] } else { 0xff }
    }
    /// Chord n's first byte. Chords run back to back, split on $7e/$7f; n is 1-based and chord 0
    /// does not exist (the exported player points chord 1 at offset 0).
    pub fn chord_base(&self, n: u8) -> usize {
        let (mut at, mut k) = (0usize, 1u8);
        while k < n && at < self.chordtab.len() {
            if self.chordtab[at] == 0x7e || self.chordtab[at] == 0x7f {
                k += 1;
            }
            at += 1;
        }
        at
    }

    /// The WF/ARP walker (player.asm WFARPTB), frame by frame from wave-table row `wf_row`.
    ///
    /// The first frame is the instrument's own, not the table's: SID-Wizard's trigger frame
    /// writes the frame-1 waveform (byte $0f, $09 by default -- SETWFR1) and the played note's
    /// frequency, and the table only starts on the next frame. Without it, an instrument whose
    /// row 0 carries an absolute note would sound that note on the trigger frame instead of the
    /// played one.
    pub fn sim_wave(&self, si: u8, wf_row: u8, chord: u8, arpspd: i32) -> (Vec<WaveFrame>, usize) {
        let (frames, rep, _) = self.wave_walk(si, wf_row, chord, arpspd);
        (frames, rep)
    }

    /// `sim_wave`, and how many detune rows it walked past, which the import notes.
    fn wave_walk(&self, si: u8, wf_row: u8, chord: u8, arpspd: i32) -> (Vec<WaveFrame>, usize, u32) {
        let d = self.rec(si);
        let mut detunes = 0u32;
        let at = |p: usize| -> u8 { if p < d.len() { d[p] } else { 0xff } };
        let base = WFTABLEPOS + wf_row as usize * 3;
        // SW sets ARPSCNT to $ff at note start, which underflows on the first pass -- so the arp
        // speed delays row 1 onward, never row 0.
        let (mut pos, mut cnt) = (base, 0i32);
        let cbase = self.chord_base(chord);
        let mut cpos = cbase;
        let mut wf = if self.cell(si, 0) & 0x08 != 0 { self.cell(si, 0x0f) } else { 0x01 };
        let (mut pitch, mut fix) = (0u8, 0u8);
        let mut frames: Vec<WaveFrame> = vec![(wf, 0, 0)];
        let mut seen: std::collections::HashMap<(usize, i32, usize), usize> = Default::default();
        let mut rep: Option<usize> = None;
        while frames.len() < 256 {
            let key = (pos, cnt, cpos);
            if let Some(&i) = seen.get(&key) {
                rep = Some(i);
                break;
            }
            seen.insert(key, frames.len());
            cnt -= 1;
            if cnt >= 0 {
                frames.push((wf, pitch, fix)); // counter still running: hold everything
                continue;
            }
            cnt = arpspd;
            let mut v = at(pos);
            if v == 0xfe {
                // a jump runs its target row this frame
                let dest = if pos + 1 < d.len() { d[pos + 1] as usize } else { WFTABLEPOS };
                if dest == pos {
                    break; // self-jump: nothing left to walk
                }
                pos = dest;
                v = at(pos);
            }
            if v == 0xff {
                frames.push((wf, pitch, fix));
                rep = Some(frames.len() - 1);
                break;
            }
            if v >= 0x10 {
                wf = v;
            } else {
                cnt = v as i32; // $00-$0f: a dwell, waveform kept
            }
            let a = if pos + 1 < d.len() { d[pos + 1] } else { 0x80 };
            if a == 0x7f {
                // chord call: walk the chord, hold the row
                let mut cv = if cpos < self.chordtab.len() { self.chordtab[cpos] } else { 0x7f };
                if cv == 0x7e {
                    cpos = cbase; // return to the wave table, same frame
                    pos += 3;
                    continue;
                }
                if cv == 0x7f {
                    cpos = cbase; // loop the chord
                    cv = if cpos < self.chordtab.len() { self.chordtab[cpos] } else { 0 };
                }
                cpos += 1;
                pitch = cv & 0x7f;
                fix = 0;
            } else {
                // the row's third byte detunes the note, which has no destination here
                if !matches!(d.get(pos + 2), None | Some(0) | Some(0xff)) {
                    detunes += 1;
                }
                if a == 0x80 {
                    // NOP: keep the running pitch
                } else if (0x81..=0xdf).contains(&a) {
                    pitch = a & 0x7f;
                    fix = 1;
                } else {
                    pitch = a; // relative up ($00-$7e) or down ($e0-$ff)
                    fix = 0;
                }
                pos += 3;
            }
            frames.push((wf, pitch, fix));
        }
        if frames.is_empty() {
            frames.push((wf, pitch, fix));
        }
        (frames.clone(), rep.unwrap_or(frames.len() - 1), detunes)
    }
}

/// $7f is the packed flat table's loop marker, so a pulse/cutoff $7f is nudged to $7e here
/// rather than on the way out of the packer -- otherwise the editor pool keeps $7f, the export
/// carries $7e, and the two walks disagree by one step.
pub fn nudge(v: u8) -> u8 {
    if v == 0x7f { 0x7e } else { v }
}

impl Container {
    /// The pulse walker (player.asm SETPWID). Col1 $00-$7f is a sweep cycle count -- the signed
    /// col2 is added to the 12-bit width on each of those frames and the row advances on the
    /// frame after, holding the value; $80-$fd latches; $fe jumps; $ff freezes.
    pub fn sim_pulse(&self, si: u8, row: u8) -> (Vec<u8>, usize) {
        let d = self.rec(si);
        let at = |p: usize| -> u8 { if p < d.len() { d[p] } else { 0xff } };
        let mut pos = self.cell(si, 0x0a) as usize + row as usize * 3;
        let (mut pw, mut cnt) = (0i32, 0u8);
        let mut frames: Vec<u8> = Vec::new();
        let mut seen: std::collections::HashMap<(usize, u8), usize> = Default::default();
        let mut rep: Option<usize> = None;
        while frames.len() < 512 {
            let key = (pos, cnt);
            if let Some(&i) = seen.get(&key) {
                rep = Some(i);
                break;
            }
            seen.insert(key, frames.len());
            let v = at(pos);
            if v == 0xff {
                frames.push(nudge((pw >> 4) as u8));
                rep = Some(frames.len() - 1);
                break;
            }
            if v == 0xfe {
                let dest = if pos + 1 < d.len() { d[pos + 1] as usize } else { pos };
                if dest == pos {
                    frames.push(nudge((pw >> 4) as u8)); // self-jump stops the program
                    rep = Some(frames.len() - 1);
                    break;
                }
                pos = dest;
                continue;
            }
            let b1 = if pos + 1 < d.len() { d[pos + 1] } else { 0 };
            if v & 0x80 != 0 {
                pw = (((v & 0x0f) as i32) << 8) | b1 as i32;
                pos += 3;
                cnt = 0;
            } else if cnt == v {
                pos += 3; // advance frame: the width is held
                cnt = 0;
            } else {
                cnt += 1;
                let step = if b1 & 0x80 != 0 { b1 as i32 - 256 } else { b1 as i32 };
                pw = (pw + step) & 0xfff;
            }
            frames.push(nudge((pw >> 4) as u8));
        }
        if frames.is_empty() {
            frames.push(0);
        }
        let rep = rep.unwrap_or(frames.len() - 1);
        (frames, rep)
    }

    /// The same SETPWID walk kept as the polyline the table already is: SW's rows are curve rows,
    /// so the width keeps all 12 bits where the lane path stores `pw >> 4`.
    pub fn curve_pulse(&self, si: u8, row: u8) -> (Vec<CurveRow>, usize) {
        let d = self.rec(si);
        let at = |p: usize| -> u8 { if p < d.len() { d[p] } else { 0xff } };
        let mut pos = self.cell(si, 0x0a) as usize + row as usize * 3;
        let mut rows: Vec<CurveRow> = Vec::new();
        let mut row_start: std::collections::HashMap<usize, usize> = Default::default();
        let (mut rep, mut hops) = (None::<usize>, 0);
        macro_rules! emit {
            ($r:expr) => {{ rows.push($r); }};
        }
        // the bytes the rows pack to: a Set is 2, a Ramp 3
        let bytes = |rows: &[CurveRow]| rows.iter().map(|r| if matches!(r, CurveRow::Set(_)) { 2 } else { 3 }).sum::<usize>();
        macro_rules! ramp {
            ($step:expr, $n:expr) => {{
                let mut n: u32 = $n;
                while n > 0 {
                    let take = n.min(0x7e); // a duration byte stays below the $7f marker
                    emit!(CurveRow::Ramp { d: $step, n: take });
                    n -= take;
                }
            }};
        }
        while bytes(&rows) < 253 && hops < 64 {
            let v = at(pos);
            if v == 0xfe {
                hops += 1;
                let dest = if pos + 1 < d.len() { d[pos + 1] as usize } else { pos };
                if dest == pos {
                    ramp!(0, 1); // self-jump: the program rests where it is
                    rep = Some(rows.len() - 1);
                    break;
                }
                if let Some(&i) = row_start.get(&dest) {
                    rep = Some(i);
                    break;
                }
                pos = dest;
                continue;
            }
            if let Some(&i) = row_start.get(&pos) {
                rep = Some(i);
                break;
            }
            row_start.insert(pos, rows.len());
            if v == 0xff {
                ramp!(0, 1);
                rep = Some(rows.len() - 1);
                break;
            }
            let b1 = if pos + 1 < d.len() { d[pos + 1] } else { 0 };
            if v & 0x80 != 0 {
                emit!(CurveRow::Set((((v & 0x0f) as u16) << 8) | b1 as u16));
            } else {
                let step = if b1 & 0x80 != 0 { b1 as i32 - 256 } else { b1 as i32 };
                // A zero-slope sweep and the advance frame are the same hold, so they fold into
                // one row -- which is what a delay row in a pulse table is, and it is common.
                if step != 0 {
                    ramp!(step, v as u32);
                    ramp!(0, 1);
                } else {
                    ramp!(0, v as u32 + 1);
                }
            }
            pos += 3;
        }
        if rows.is_empty() {
            ramp!(0, 1);
        }
        let rep = rep.unwrap_or(rows.len() - 1);
        (rows.clone(), rep.min(rows.len() - 1))
    }

    /// The filter walker (player.asm FilterProgram): col1 $00-$7f a sweep over an 11-bit cutoff
    /// (8 stored bits + 3 fine), $80-$fd sets band and resonance with col2 as the cutoff-hi.
    /// Returns the cutoff bytes plus the per-row `ctl` our lane carries, which is what lets the
    /// passband follow the program rather than the song.
    pub fn sim_filt(&self, si: u8, row: u8) -> (Vec<u8>, Vec<u8>, usize) {
        let d = self.rec(si);
        let at = |p: usize| -> u8 { if p < d.len() { d[p] } else { 0xff } };
        let mut pos = self.cell(si, 0x0b) as usize + row as usize * 3;
        let (mut hi, mut lo, mut cnt, mut ctl) = (0i32, 0i32, 0u8, 0u8);
        let (mut frames, mut ctls): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
        let mut seen: std::collections::HashMap<(usize, u8), usize> = Default::default();
        let mut rep: Option<usize> = None;
        while frames.len() < 512 {
            let key = (pos, cnt);
            if let Some(&i) = seen.get(&key) {
                rep = Some(i);
                break;
            }
            seen.insert(key, frames.len());
            let v = at(pos);
            if v == 0xff {
                frames.push(nudge(hi as u8));
                ctls.push(ctl);
                rep = Some(frames.len() - 1);
                break;
            }
            if v == 0xfe {
                let dest = if pos + 1 < d.len() { d[pos + 1] as usize } else { pos };
                if dest == pos {
                    frames.push(nudge(hi as u8));
                    ctls.push(ctl);
                    rep = Some(frames.len() - 1);
                    break;
                }
                pos = dest;
                continue;
            }
            let b1 = if pos + 1 < d.len() { d[pos + 1] } else { 0 };
            if v & 0x80 != 0 {
                ctl = ((v & 0x0f) << 4) | ((v & 0x70) >> 4);
                hi = b1 as i32;
                lo = 0;
                pos += 3;
                cnt = 0;
            } else if cnt == v {
                pos += 3;
                cnt = 0;
            } else {
                cnt += 1;
                let step = if b1 & 0x80 != 0 { b1 as i32 - 256 } else { b1 as i32 };
                let t = (((hi << 3) | lo) + step).clamp(0, 0x7ff);
                hi = t >> 3;
                lo = t & 7;
            }
            frames.push(nudge(hi as u8));
            ctls.push(ctl);
        }
        if frames.is_empty() {
            frames.push(0);
            ctls.push(0);
        }
        let rep = rep.unwrap_or(frames.len() - 1);
        (frames, ctls, rep)
    }
}

pub use super::sf2::CurveRow;

/// Every simulator over a generous sweep of (instrument, row), as one dump.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct WalkDump {
    /// keyed "<si>.<row>.<chord>.<arpspd>"
    pub wave: std::collections::BTreeMap<String, (Vec<WaveFrame>, usize)>,
    /// keyed "<si>.<row>"
    pub pulse: std::collections::BTreeMap<String, (Vec<u8>, usize)>,
    pub pulse_curve: std::collections::BTreeMap<String, (Vec<CurveRow>, usize)>,
    pub filt: std::collections::BTreeMap<String, (Vec<u8>, Vec<u8>, usize)>,
}

/// Rows swept per table, and the chord/arp-speed probes for the wave walk: the point is to
/// exercise the walkers, not to mirror the importer's own reach.
pub const SWEEP_ROWS: u8 = 8;

pub fn walk_all(raw: &[u8]) -> Result<WalkDump, String> {
    let c = parse(raw)?;
    let mut w = WalkDump { wave: Default::default(), pulse: Default::default(),
                           pulse_curve: Default::default(), filt: Default::default() };
    for si in 1..=c.instcount {
        let own_chord = if c.cell(si, 8) != 0 { c.cell(si, 8) } else { 1 };
        let own_spd = (c.cell(si, 7) & 0x3f) as i32;
        for row in 0..SWEEP_ROWS {
            for &chord in [1u8, own_chord].iter() {
                for &spd in [0i32, own_spd].iter() {
                    let k = format!("{si}.{row}.{chord}.{spd}");
                    if w.wave.contains_key(&k) {
                        continue;
                    }
                    w.wave.insert(k, c.sim_wave(si, row, chord, spd));
                }
            }
            w.pulse.insert(format!("{si}.{row}"), c.sim_pulse(si, row));
            w.pulse_curve.insert(format!("{si}.{row}"), c.curve_pulse(si, row));
            w.filt.insert(format!("{si}.{row}"), c.sim_filt(si, row));
        }
    }
    Ok(w)
}

// ==== the lowering ====
//
// One instrument slot per distinct (instrument, chord, arp speed, vibrato, wave row, pulse row,
// filter row) actually played -- SID-Wizard expresses all of those as pattern effects and our
// record holds one of each. Tone-portamento does not widen the key: the packed stream carries a
// per-step glide rate, so a slide rides on the note instead of costing a slot.
//
// The whole lowering runs twice. The first pass records which programs the song can reach
// without allocating a table row, so the sampling step can be chosen over the whole song at
// once; a guess made program by program cannot be undone once rows are laid.

use serde_json::{json, Value};

const NUM_INSTRUMENTS: usize = 64;
const CMD_TEMPO: u8 = crate::cmds::TEMPO;
const CMD_VOLUME: u8 = crate::cmds::VOLUME;
const CMD_SWING: u8 = crate::cmds::SWING;
const CMD_ADSR: u8 = crate::cmds::ADSR;
const CMD_FX: u8 = crate::cmds::FX;
/// player.asm NPORTAM: the speed a note-column $78 sets.
const DEFAULT_PORTA: u8 = 110;

/// Per-frame frequency step for vibrato amplitude nibble 1-15, at note 48.
///
/// The scale is not validated: measured against SID-Wizard's own export it comes out too deep.
/// The period is right.
const VIB_STEP: [i32; 16] = [0, 10, 13, 17, 21, 27, 34, 43, 55, 69, 87, 110, 139, 175, 221, 278];
/// The measured vibrato table: (speed, amp, period, swing), swept through the player itself.
/// The 1.7 vibrato's rules are not derivable -- closed forms hold for only 50 of the 208
/// reachable pairs -- so this is a measurement, not a formula.
pub const VIB_TABLE: [(u8, u8, i32, i32); 208] = [
    (1, 1, 6, 48), (1, 2, 10, 80), (1, 3, 14, 112), (1, 4, 18, 144),
    (1, 5, 22, 176), (1, 6, 26, 208), (1, 7, 30, 240), (1, 8, 34, 272),
    (1, 9, 38, 304), (1, 10, 42, 336), (1, 11, 46, 368), (1, 12, 50, 400),
    (1, 13, 54, 432), (1, 14, 58, 464), (1, 15, 62, 496), (2, 1, 4, 64),
    (2, 2, 6, 96), (2, 3, 8, 128), (2, 4, 10, 160), (2, 5, 12, 192),
    (2, 6, 14, 224), (2, 7, 16, 256), (2, 8, 18, 288), (2, 9, 20, 320),
    (2, 10, 22, 352), (2, 11, 24, 384), (2, 12, 26, 416), (2, 13, 28, 448),
    (2, 14, 30, 480), (3, 1, 4, 96), (3, 2, 4, 96), (3, 3, 6, 144),
    (3, 4, 8, 192), (3, 5, 8, 192), (3, 6, 10, 240), (3, 7, 12, 288),
    (3, 8, 12, 288), (3, 9, 14, 336), (3, 10, 16, 384), (3, 11, 16, 384),
    (3, 12, 18, 432), (3, 13, 20, 480), (3, 14, 20, 480), (3, 15, 42, 1008),
    (4, 1, 4, 128), (4, 2, 4, 128), (4, 3, 4, 128), (4, 4, 6, 192),
    (4, 5, 8, 256), (4, 6, 8, 256), (4, 7, 8, 256), (4, 8, 10, 320),
    (4, 9, 12, 384), (4, 10, 12, 384), (4, 11, 12, 384), (4, 12, 14, 448),
    (5, 1, 4, 160), (5, 2, 4, 160), (5, 3, 4, 160), (5, 4, 4, 160),
    (5, 5, 6, 240), (5, 6, 8, 320), (5, 7, 8, 320), (5, 8, 8, 320),
    (5, 9, 8, 320), (5, 10, 10, 400), (5, 11, 12, 480), (5, 12, 12, 480),
    (5, 13, 12, 480), (5, 14, 12, 480), (5, 15, 38, 1520), (6, 1, 4, 192),
    (6, 2, 4, 192), (6, 3, 4, 192), (6, 4, 4, 192), (6, 5, 4, 192),
    (6, 6, 6, 288), (6, 7, 8, 384), (6, 8, 8, 384), (6, 9, 8, 384),
    (6, 10, 8, 384), (6, 11, 8, 384), (6, 12, 14, 672), (6, 13, 20, 960),
    (6, 14, 26, 1248), (7, 1, 4, 224), (7, 2, 4, 224), (7, 3, 4, 224),
    (7, 4, 4, 224), (7, 5, 4, 224), (7, 6, 4, 224), (7, 7, 6, 336),
    (7, 8, 8, 448), (7, 9, 8, 448), (7, 10, 8, 448), (7, 11, 8, 448),
    (7, 12, 8, 448), (7, 13, 8, 448), (7, 14, 22, 1232), (7, 15, 50, 2800),
    (8, 1, 4, 256), (8, 2, 4, 256), (8, 3, 4, 256), (8, 4, 4, 256),
    (8, 5, 4, 256), (8, 6, 4, 256), (8, 7, 4, 256), (8, 8, 6, 384),
    (9, 1, 4, 288), (9, 2, 4, 288), (9, 3, 4, 288), (9, 4, 4, 288),
    (9, 5, 4, 288), (9, 6, 4, 288), (9, 7, 4, 288), (9, 8, 4, 288),
    (9, 9, 8, 576), (9, 10, 12, 864), (9, 11, 16, 1152), (9, 12, 20, 1440),
    (9, 13, 24, 1728), (9, 14, 28, 2016), (9, 15, 46, 3312), (10, 1, 4, 320),
    (10, 2, 4, 320), (10, 3, 4, 320), (10, 4, 4, 320), (10, 5, 4, 320),
    (10, 6, 4, 320), (10, 7, 4, 320), (10, 8, 4, 320), (10, 9, 4, 320),
    (10, 10, 8, 640), (10, 11, 12, 960), (10, 12, 12, 960), (10, 13, 12, 960),
    (10, 14, 22, 1760), (11, 1, 4, 352), (11, 2, 4, 352), (11, 3, 4, 352),
    (11, 4, 4, 352), (11, 5, 4, 352), (11, 6, 4, 352), (11, 7, 4, 352),
    (11, 8, 4, 352), (11, 9, 4, 352), (11, 10, 4, 352), (11, 11, 10, 880),
    (11, 12, 22, 1936), (11, 13, 34, 2992), (11, 14, 46, 4048), (11, 15, 58, 5104),
    (12, 1, 4, 384), (12, 2, 4, 384), (12, 3, 4, 384), (12, 4, 4, 384),
    (12, 5, 4, 384), (12, 6, 4, 384), (12, 7, 4, 384), (12, 8, 4, 384),
    (12, 9, 4, 384), (12, 10, 4, 384), (12, 11, 4, 384), (12, 12, 10, 960),
    (13, 1, 4, 416), (13, 2, 4, 416), (13, 3, 4, 416), (13, 4, 4, 416),
    (13, 5, 4, 416), (13, 6, 4, 416), (13, 7, 4, 416), (13, 8, 4, 416),
    (13, 9, 4, 416), (13, 10, 4, 416), (13, 11, 4, 416), (13, 12, 4, 416),
    (13, 13, 14, 1456), (13, 14, 34, 3536), (13, 15, 54, 5616), (14, 1, 4, 448),
    (14, 2, 4, 448), (14, 3, 4, 448), (14, 4, 4, 448), (14, 5, 4, 448),
    (14, 6, 4, 448), (14, 7, 4, 448), (14, 8, 4, 448), (14, 9, 4, 448),
    (14, 10, 4, 448), (14, 11, 4, 448), (14, 12, 4, 448), (14, 13, 4, 448),
    (14, 14, 18, 2016), (15, 1, 4, 480), (15, 2, 4, 480), (15, 3, 4, 480),
    (15, 4, 4, 480), (15, 5, 4, 480), (15, 6, 4, 480), (15, 7, 4, 480),
    (15, 8, 4, 480), (15, 9, 4, 480), (15, 10, 4, 480), (15, 11, 4, 480),
    (15, 12, 4, 480), (15, 13, 4, 480), (15, 14, 4, 480), (15, 15, 34, 4080),
];
pub const SW_EXP_FINE: [u8; 107] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x02,
    0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x03, 0x04,
    0x04, 0x04, 0x04, 0x05, 0x05, 0x05, 0x06, 0x06, 0x06, 0x07, 0x07, 0x08,
    0x08, 0x09, 0x09, 0x0a, 0x0a, 0x0b, 0x0c, 0x0d, 0x0d, 0x0e, 0x0f, 0x10,
    0x11, 0x12, 0x13, 0x14, 0x15, 0x17, 0x18, 0x1a, 0x1b, 0x1d, 0x1f, 0x20,
    0x22, 0x24, 0x27, 0x29, 0x2b, 0x2e, 0x31, 0x34, 0x37, 0x3a, 0x3e, 0x41,
    0x45, 0x49, 0x4e, 0x52, 0x57, 0x5c, 0x62, 0x68, 0x6e, 0x75, 0x7c, 0x83,
    0x8b, 0x93, 0x9c, 0xa5, 0xaf, 0xb9, 0xc4, 0xd0, 0xdd, 0xea, 0xf8,
];
pub const SW_FREQ_HI: [u8; 104] = [
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x03,
    0x04, 0x04, 0x04, 0x04, 0x05, 0x05, 0x05, 0x06, 0x06, 0x06, 0x07, 0x07,
    0x08, 0x08, 0x09, 0x09, 0x0a, 0x0a, 0x0b, 0x0c, 0x0d, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x17, 0x18, 0x1a, 0x1b, 0x1d, 0x1f,
    0x20, 0x22, 0x24, 0x27, 0x29, 0x2b, 0x2e, 0x31, 0x34, 0x37, 0x3a, 0x3e,
    0x41, 0x45, 0x49, 0x4e, 0x52, 0x57, 0x5c, 0x62, 0x68, 0x6e, 0x75, 0x7c,
    0x83, 0x8b, 0x93, 0x9c, 0xa5, 0xaf, 0xb9, 0xc4, 0xd0, 0xdd, 0xea, 0xf8,
    0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff, 0xff,
];
pub const SW_FREQ_LO: [u8; 96] = [
    0x07, 0x16, 0x27, 0x38, 0x4b, 0x5e, 0x73, 0x89, 0xa1, 0xba, 0xd4, 0xf0,
    0x0d, 0x2c, 0x4e, 0x71, 0x96, 0xbd, 0xe7, 0x13, 0x42, 0x74, 0xa8, 0xe0,
    0x1b, 0x59, 0x9c, 0xe2, 0x2c, 0x7b, 0xce, 0x27, 0x84, 0xe8, 0x51, 0xc0,
    0x36, 0xb3, 0x38, 0xc4, 0x59, 0xf6, 0x9d, 0x4e, 0x09, 0xd0, 0xa2, 0x81,
    0x6d, 0x67, 0x70, 0x88, 0xb2, 0xed, 0x3a, 0x9c, 0x13, 0xa0, 0x44, 0x02,
    0xda, 0xce, 0xe0, 0x11, 0x64, 0xda, 0x75, 0x38, 0x26, 0x40, 0x89, 0x04,
    0xb4, 0x9c, 0xc0, 0x22, 0xc8, 0xb4, 0xeb, 0x71, 0x4c, 0x80, 0x12, 0x08,
    0x68, 0x38, 0x80, 0x45, 0x90, 0x68, 0xd6, 0xe3, 0x98, 0x00, 0x24, 0x10,
];
pub const SW_EXPTRESHOLD: usize = 107;

/// (byte16, byte17, swing error) for a source vibrato of `step` frequency units a frame over a
/// full period of `period_frames`. Period first, then depth: the rate is what the ear judges
/// first and the reachable periods are sparse (22 distinct values) where the swing is nearly
/// continuous, so ranking the other way spends the scarce axis on the plentiful one.
pub fn vib_bytes(step: i32, period_frames: f64, delay_frames: f64) -> (u8, u8, f64) {
    let target_period = (py_round(period_frames) as i32).max(2);
    let target_swing = (py_round(step as f64 * period_frames / 2.0) as i32).max(1);
    let key = |r: &(u8, u8, i32, i32)| -> (f64, f64, i32) {
        ((r.2 - target_period).abs() as f64 / target_period as f64,
         (r.3 - target_swing).abs() as f64 / target_swing as f64,
         ((r.0 as i32) << 4) | r.1 as i32)
    };
    let best = VIB_TABLE.iter().min_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        ka.partial_cmp(&kb).unwrap()
    }).unwrap();
    let (speed, amp, _, sw) = *best;
    ((speed << 4) | amp,
     (py_round(delay_frames) as i64).clamp(1, 255) as u8,
     (sw - target_swing).abs() as f64 / target_swing as f64)
}

/// Round half to even, as Python's `round()` does, where Rust's `f64::round` is half away from
/// zero.
fn py_round(x: f64) -> f64 {
    let lo = x.floor();
    let frac = x - lo;
    if frac > 0.5 { lo + 1.0 }
    else if frac < 0.5 { lo }
    else if (lo as i64) % 2 == 0 { lo } else { lo + 1.0 }
}

/// A $01/$02 parameter at note `dpitch` -> the 16-bit (hi, lo) the player adds each frame, or
/// None for a parameter of 0 (which writes no slide at all). `calc` is the song's player's
/// `CALCVIBRATO_ON` (`Container::calc_slide`); without it SETFMOD indexes by the parameter alone,
/// from a base one byte below FREQTBH, so its fine half starts ten bytes into SW_EXP_FINE and its
/// threshold is 97 where the calculated one's is 107.
pub fn slide_rate(par: u8, dpitch: u8, calc: bool) -> Option<(u8, u8)> {
    if par == 0 {
        return None;
    }
    let (mut idx, thr) = if calc {
        (((par >> 1) as usize + dpitch as usize + (par & 1) as usize) & 0xff, SW_EXPTRESHOLD)
    } else {
        (par as usize, SW_FREQ_LO.len() + 1)
    };
    if idx >= thr + SW_FREQ_LO.len() {
        // MAXSLID clamps the index; in the player the low byte then reads past FREQTBL, which is
        // code. The table's last real entry is used instead of a byte that depends on where the
        // assembler put the next routine.
        idx = thr + SW_FREQ_LO.len() - 1;
    }
    if idx < thr {
        Some((0, SW_EXP_FINE[idx + SW_EXPTRESHOLD - thr]))
    } else {
        Some((SW_FREQ_HI[idx - thr], SW_FREQ_LO[idx - thr]))
    }
}

/// A simulated frame list -> (lane rows, repeat row, speed byte).
///
/// At step 1 the frames are run-length folded onto the lane's `speed` byte, which is exact and
/// keeps a 4-row program at arp speed 5 to 4 rows instead of 24; it only applies when every run
/// is the same length and the loop lands on a run boundary. Above step 1 the sequence is sampled
/// and the lane speed replays it at that rate, which stair-steps long ramps rather than dropping
/// them.
pub fn fit<T: PartialEq + Clone>(frames: &[T], rep: usize, step: usize) -> (Vec<T>, usize, u8) {
    if step > 1 {
        let s: Vec<T> = frames.iter().step_by(step).cloned().collect();
        let r = (rep / step).min(s.len().saturating_sub(1));
        return (s, r, ((step - 1) << 4) as u8);
    }
    let mut runs: Vec<(T, usize)> = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        match runs.last_mut() {
            Some((v, n)) if *v == *f && i != rep => *n += 1,
            _ => runs.push((f.clone(), 1)),
        }
    }
    if runs.is_empty() {
        return (frames.to_vec(), rep, 0);
    }
    let k = runs[0].1;
    if k == 1 || k > 16 || runs.iter().any(|r| r.1 != k) || rep % k != 0 {
        return (frames.to_vec(), rep, 0);
    }
    (runs.iter().map(|r| r.0.clone()).collect(), rep / k, ((k - 1) << 4) as u8)
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug, PartialOrd, Ord)]
enum Tbl { Arp, Wave, Pulse, Filt }

#[derive(PartialEq, Eq, Hash, Clone, Debug)]
enum LKey {
    Flat(Tbl, usize, usize, usize, u8),
    Curve(String, usize),
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
struct VKey {
    si: u8, chord: u8, arpspd: i32, vib: (u8, u8), wrow: u8, prow: u8, frow: u8,
}

/// The running per-voice state a SID-Wizard pattern mutates as it plays.
#[derive(Clone, Default)]
struct Voice {
    si: u8, chord: u8, arpspd: i32, vib: (u8, u8),
    wrow: u8, prow: u8, frow: u8,
    ad: u8, sr: u8,
    glide: u8,          // tone-portamento rate for the next note, 0 = none
    note: Option<u8>,   // last pitch played, for a $7d re-gate
    tr: i16,            // the placement's transpose, which DPITCH includes (CLEGATO)
}

/// An instrument's filter role (player.asm SETFLTP / STOPFLT).
#[derive(PartialEq, Clone, Copy, Debug)]
enum Role { None_, Routed, Drives }

struct Low<'a> {
    c: &'a Container,
    arp_t: Vec<u8>, wave_t: Vec<u8>, filt_t: Vec<u8>, pulse_t: Vec<u8>,
    fixed_t: Vec<u8>, fctl_t: Vec<u8>,
    wt_cur: usize, pulse_cur: usize, filt_cur: usize,
    lanes: Vec<LKey>,
    dummy: usize,
    curve_rows: BTreeMap<usize, (Vec<CurveRow>, usize)>,
    wave_cache: std::collections::HashMap<(u8, u8, u8, i32), (usize, usize)>,
    wave_pair: std::collections::HashMap<(Vec<(u8, u8, u8)>, usize, u8), (usize, usize)>,
    pulse_cache: std::collections::HashMap<(u8, u8), usize>,
    filt_cache: std::collections::HashMap<(u8, u8), usize>,
    step_wave: usize, step_pulse: usize, step_filt: usize,
    pulse_curves: bool,
    scan: bool,
    scan_keys: std::collections::HashSet<VKey>,
    variants: Vec<VKey>,
    variant_at: std::collections::HashMap<VKey, usize>,
    instruments: Vec<u8>,
    instr_lanes: Vec<Vec<usize>>,
    instr_glide: Vec<u8>,
    instr_names: Vec<String>,
    instr_role: Vec<Option<Role>>,
    instr_band: Vec<Option<(u8, u8)>>,
    /// a multispeed song's lane rates per record (`Song::instr_rates`), from its instrument's scope
    instr_rates: Vec<[u8; 5]>,
    speeds: Vec<[u8; 2]>,
    speed_at: std::collections::HashMap<(u8, u8), usize>,
    notes: super::Notes,
    /// the instruments whose control byte has been noted, once each
    flagged: std::collections::HashSet<u8>,
}

// What does not come across as it plays in SID-Wizard, in its composer's terms (the import page
// lists them, `super::Notes`), counted on the lowering pass and not the scan before it.
const N_DETUNE: &str = "wave table detune rows: SIDbase has nowhere to put them";
const N_CTL6: &str = "instruments that keep their pulse program running across notes (control bit 6): SIDbase \
                      restarts it on each note";
const N_CTL7: &str = "instruments that keep their filter program running across notes (control bit 7): SIDbase \
                      restarts it on each note";
const N_CTL2: &str = "instruments with the staccato hard restart (control bit 2): SIDbase has one hard restart";
const N_VIB0: &str = "vibratos of the ramp-in type (type 0): played at full depth from the start";
const N_VIB2: &str = "one-sided vibrato types (2 and 3): played centred";
const N_VIBDEPTH: &str = "vibratos deeper than SIDbase's Vibrato reaches: played at the widest swing it has";
const N_TEMPO_OUT: &str = "tempo effects outside what SIDbase's swing holds beside the song's groove (its base and \
                           up to 7 frames over)";
const N_PORTA0: &str = "portamento effects ($01/$02) before the voice's first note";
const N_OCTAVE: &str = "notes an instrument's octave shift pushes out of range: clamped into it";
const N_SYNCRING: &str = "note-column sync/ring toggles";
const N_GATEON: &str = "note-column gate-ons ($7D): played as a new note, which restarts the instrument";
const N_GOFF: &str = "gate-offs into a release program (instrument bytes $0C-$0E): SIDbase's programs play on \
                      from where they were";

/// A small effect SIDbase has no place for, by its high nibble.
fn small_lost(t: u8) -> Option<&'static str> {
    Some(match t {
        0x40 => "small effect $4x (waveform override)",
        0xb0 => "small effect $Bx (filter pass band, which the filter program owns here)",
        0xd0 => "small effect $Dx (detune)",
        0xe0 => "small effect $Ex (waveform register write)",
        0xf0 => "small effect $Fx (resonance, which the filter program owns here)",
        _ => return None,
    })
}

/// A big effect SIDbase has no place for.
fn big_lost(fx: u8) -> Option<&'static str> {
    Some(match fx {
        0x1e => "big effect $1E (note delay)",
        0x13..=0x15 => "big effects $13-$15 (one track's tempo): SIDbase's tempo is the whole song's",
        0x04 => "big effect $04 (waveform register write)",
        0x0d => "big effect $0D (detune)",
        0x0e => "big effect $0E (direct pulse width)",
        0x0f => "big effect $0F (direct cutoff)",
        0x16 => "big effect $16 (vibrato type)",
        0x1c => "big effect $1C (filter shift)",
        0x1d => "big effect $1D (track delay)",
        0x1f => "big effect $1F (filter control)",
        _ => return None,
    })
}

use std::collections::BTreeMap;

impl<'a> Low<'a> {
    /// SID-Wizard's pool dedupes: an identical window is one lane, where GoatTracker's gives
    /// every caller its own entry.
    fn lane(&mut self, k: LKey) -> usize {
        match self.lanes.iter().position(|x| *x == k) {
            Some(i) => i,
            None => { self.lanes.push(k); self.lanes.len() - 1 }
        }
    }
    fn spd_ref(&mut self, hi: u8, lo: u8) -> u8 {
        if let Some(&i) = self.speed_at.get(&(hi, lo)) { return i as u8; }
        self.speeds.push([hi, lo]);
        self.speed_at.insert((hi, lo), self.speeds.len());
        self.speeds.len() as u8
    }
    fn has_pulse(&self, si: u8) -> bool {
        let p = self.c.cell(si, 0x0a);
        p as usize >= WFTABLEPOS && self.c.cell(si, p as usize) != 0xff
    }
    fn filt_role(&self, si: u8) -> Role {
        if (self.c.cell(si, 0x0b) as usize) < WFTABLEPOS { return Role::None_; }
        match self.c.cell(si, self.c.cell(si, 0x0b) as usize) {
            0xff => Role::None_,
            0x00 => Role::Routed,
            _ => Role::Drives,
        }
    }
    /// A filter program's opening set row -> (passband 0-7, resonance 0-15). This seeds the
    /// global $d418 passband and $d417 resonance, which the lane's per-row `ctl` then takes over.
    fn first_set_row(&self, si: u8, frow: u8) -> Option<(u8, u8)> {
        let mut pos = self.c.cell(si, 0x0b) as usize + frow as usize * 3;
        for _ in 0..64 {
            let v = self.c.cell(si, pos);
            if v == 0xfe || v == 0xff { return None; }
            if v & 0x80 != 0 { return Some(((v & 0x70) >> 4, v & 0x0f)); }
            pos += 3;
        }
        None
    }

    fn build_wave(&mut self, si: u8, wf_row: u8, chord: u8, arpspd: i32) -> Result<(usize, usize), String> {
        let ck = (si, wf_row, chord, arpspd);
        if let Some(&v) = self.wave_cache.get(&ck) { return Ok(v); }
        let (fr, rep, detunes) = self.c.wave_walk(si, wf_row, chord, arpspd);
        if detunes > 0 {
            self.notes.lost(N_DETUNE, detunes);
        }
        let (frames, rep, spd) = fit(&fr, rep, self.step_wave);
        // One pair of lanes per (waveform, pitch) program, shared by every instrument that plays
        // it. An instrument placing its program at rows of its own would never meet another in
        // the window dedup in `lane`, so identical programs would be stored twice. The pair and
        // not the waveform alone, and both halves, for gt.rs `build_wave`'s reasons: a wave
        // re-point finds its pitch half through the instrument carrying the waveform lane.
        // Checked before the rows are staged, so a duplicate costs no table rows.
        let pk = (frames.clone(), rep, spd);
        if let Some(&v) = self.wave_pair.get(&pk) {
            self.wave_cache.insert(ck, v);
            return Ok(v);
        }
        let n = frames.len();
        if self.wt_cur + n + 1 > 256 {
            return Err(format!("wave/pitch table overflow: instrument {si}'s program needs {n} \
                                rows, only {} left (the flat tables are 256 rows)", 256 - self.wt_cur));
        }
        let rs = self.wt_cur;
        for (k, &(wf, pit, fx)) in frames.iter().enumerate() {
            self.wave_t[rs + k] = wf;
            self.arp_t[rs + k] = pit;
            self.fixed_t[rs + k] = fx;
        }
        self.wt_cur = rs + n + 1;
        // An all-zero arp program is walked every frame to add zero. The rows are shared with
        // the wave lane, so parking drops the lane, the column entry and the walk.
        let inert = frames.iter().all(|&(_, pit, fx)| pit == 0 && fx == 0);
        let wl = self.lane(LKey::Flat(Tbl::Wave, rs, rs + n, rs + rep, spd));
        let al = if inert { self.dummy } else { self.lane(LKey::Flat(Tbl::Arp, rs, rs + n, rs + rep, spd)) };
        self.wave_pair.insert(pk, (wl, al));
        self.wave_cache.insert(ck, (wl, al));
        Ok((wl, al))
    }

    fn build_pulse(&mut self, si: u8, row: u8) -> Result<usize, String> {
        if let Some(&v) = self.pulse_cache.get(&(si, row)) { return Ok(v); }
        if self.pulse_curves {
            // A curve costs nothing from the 256-row flat table -- which is what the sampling
            // existed to squeeze into -- and keeps what the unroll gave up, in value (12-bit)
            // and in time (SW's own frame counts).
            let (rows, rep) = self.c.curve_pulse(si, row);
            let li = self.lane(LKey::Curve(serde_json::to_string(&rows).unwrap(), rep));
            self.curve_rows.insert(li, (rows, rep));
            self.pulse_cache.insert((si, row), li);
            return Ok(li);
        }
        let (fr, rep) = self.c.sim_pulse(si, row);
        let (frames, rep, spd) = fit(&fr, rep, self.step_pulse);
        let n = frames.len();
        if self.pulse_cur + n > 256 {
            return Err(format!("pulse table overflow: instrument {si} needs {n} rows, only {} left",
                               256 - self.pulse_cur));
        }
        let rs = self.pulse_cur;
        for (k, &v) in frames.iter().enumerate() { self.pulse_t[rs + k] = v; }
        self.pulse_cur = rs + n;
        let li = self.lane(LKey::Flat(Tbl::Pulse, rs, rs + n, rs + rep, spd));
        self.pulse_cache.insert((si, row), li);
        Ok(li)
    }

    fn build_filt(&mut self, si: u8, row: u8) -> Result<usize, String> {
        if let Some(&v) = self.filt_cache.get(&(si, row)) { return Ok(v); }
        let (fr, ctls, rep) = self.c.sim_filt(si, row);
        let pairs: Vec<(u8, u8)> = fr.into_iter().zip(ctls).collect();
        let (pairs, rep, spd) = fit(&pairs, rep, self.step_filt);
        let n = pairs.len();
        if self.filt_cur + n > 256 {
            return Err(format!("filter table overflow: instrument {si} needs {n} rows, only {} left",
                               256 - self.filt_cur));
        }
        let rs = self.filt_cur;
        for (k, &(v, c)) in pairs.iter().enumerate() {
            self.filt_t[rs + k] = v;
            self.fctl_t[rs + k] = c;
        }
        self.filt_cur = rs + n;
        let li = self.lane(LKey::Flat(Tbl::Filt, rs, rs + n, rs + rep, spd));
        self.filt_cache.insert((si, row), li);
        Ok(li)
    }

    /// SW byte 5: high nibble amplitude, low nibble frequency. `SETVIBR` makes VIBFREQU =
    /// nibble*2 and `DOVIBRA` counts it down through one ADD half and one SUB half, so VIBFREQU
    /// is the full period. Byte 6 is the onset delay: `NORMVIB` waits for VIDELCNT to go
    /// negative, so byte 6 = 0 is one skipped frame and the vibrato first runs on frame b6+2.
    fn conv_vib(&mut self, b5: u8, b6: u8, vibtype: u8) -> (u8, u8) {
        let amp = (b5 >> 4) as usize;
        if amp == 0 { return (0, 0); }
        // Type 0 feeds byte 6 to INCVIBR as a per-frame depth increment, which has no
        // destination here; types 2 and 3 seed the phase to swing the note one way.
        if vibtype == 0 { self.notes.changed(N_VIB0, 1); }
        if vibtype >= 2 { self.notes.changed(N_VIB2, 1); }
        let step = VIB_STEP[amp];
        let (b16, b17, err) = vib_bytes(step, 2.0 * (b5 & 0x0f) as f64,
                                        if vibtype == 0 { 1.0 } else { b6 as f64 + 2.0 });
        if err > 0.5 { self.notes.changed(N_VIBDEPTH, 1); }
        (b16, b17)
    }

    fn variant(&mut self, k: VKey) -> Result<usize, String> {
        if self.scan {
            if !self.c.rec(k.si).is_empty() { self.scan_keys.insert(k); }
            return Ok(0);
        }
        if let Some(&i) = self.variant_at.get(&k) { return Ok(i); }
        if self.c.rec(k.si).is_empty() { return Ok(0); }
        // properties of the instrument, not of the note: noted once per source instrument
        if self.flagged.insert(k.si) {
            let ctl = self.c.cell(k.si, 0);
            for (bit, what) in [(0x40, N_CTL6), (0x80, N_CTL7), (0x04, N_CTL2)] {
                if ctl & bit != 0 {
                    self.notes.lost(what, 1);
                }
            }
        }
        let di = self.variants.len();
        if di >= NUM_INSTRUMENTS {
            return Err(format!("too many distinct (instrument, chord, arp-speed, vibrato, wave, \
                                pulse, filter) combinations in use ({} > {NUM_INSTRUMENTS} \
                                instrument slots)", di + 1));
        }
        self.variants.push(k);
        self.variant_at.insert(k, di);
        let (wl, pitch) = self.build_wave(k.si, k.wrow, k.chord, k.arpspd)?;
        let pu = if self.has_pulse(k.si) { self.build_pulse(k.si, k.prow)? } else { self.dummy };
        let role = self.filt_role(k.si);
        let fl = if role == Role::Drives { self.build_filt(k.si, k.frow)? } else { self.dummy };
        let p = di * 19;
        self.instruments[p + 3] = 0x01;  // bit0: arp offsets are from the base note, not stacked
        self.instruments[p + 4] = self.c.cell(k.si, 3);
        self.instruments[p + 5] = self.c.cell(k.si, 4);
        self.instruments[p + 8] = 0x08;
        // bit4/bit5 switch on the pulse/cutoff lane reads, bit6 is our disable-hard-restart, bit3
        // is the late gate-off phase (`GOFF_LATE`).
        //
        // SW's control bits 0-1 are not a frame count. They are a per-frame enable mask over the
        // two hard-restart phases, traced in `player.asm`: `SPDCNT` counts up from the tick
        // boundary, `TICK_0` (0) reaches `HARDRST` carrying 2 (`:1518`) and `TICK_1` (1) carrying 1
        // (`HRDR1FR`, `:1726`), `ISHARDR` (`:1564`) ANDs that against the byte and skips the
        // restart when the result is zero, and the note itself starts at `TICK_2` (`STRTINS` ->
        // `STRTSND`). So bit 1 restarts two frames before the note -- which is our default lead --
        // and bit 0 one frame before, which is bit 3 here. 3 would enable both.
        //
        // The lead is deliberately not moved for this (`instr_gt = HRtimer`): our lead is one
        // event doing the fetch and the gate-off, so moving it moves the data too, and a pulse
        // program's width at the gate-on with it. SID-Wizard fetches its row at a fixed phase
        // (`TICK_0` falls into `READROW`) and varies only the gate-off, which is what `GOFF_LATE`
        // expresses.
        self.instruments[p + 15] = (if pu != self.dummy { 0x10 } else { 0 })
            | (if fl != self.dummy { 0x20 } else { 0 })
            | (if self.c.cell(k.si, 0) & 3 == 0 { 0x40 } else { 0 });
        let (b16, b17) = self.conv_vib(k.vib.0, k.vib.1, (self.c.cell(k.si, 0) >> 4) & 3);
        self.instruments[p + 16] = b16;
        self.instruments[p + 17] = b17;
        self.instr_lanes[di] = vec![pitch, wl, pu, fl, self.dummy];
        // A multispeed song's passes step what the instrument's byte 7 scopes (player.asm MULCNTP):
        // the wave table always, the pulse on bit 6, the pulse and the filter on bit 7 -- each lane
        // at the voices' rate, the song's own (0), or once a frame (1). A pass never steps the
        // Vibrato or a slide (they sit above every MULCNTP entry), and no lane here is a Vibrato curve.
        if self.c.framespd > 1 {
            let scope = self.c.cell(k.si, 7);
            self.instr_rates[di] = [0, if scope & 0xc0 != 0 { 0 } else { 1 }, if scope & 0x80 != 0 { 0 } else { 1 }, 0, 0];
        }
        self.instr_role[di] = Some(role);
        if role != Role::None_ { self.instr_band[di] = self.first_set_row(k.si, k.frow); }
        let mut tags: Vec<String> = Vec::new();
        if k.chord != self.c.cell(k.si, 8) { tags.push(format!("ch{:02x}", k.chord)); }
        if k.arpspd != (self.c.cell(k.si, 7) & 0x3f) as i32 { tags.push(format!("as{:x}", k.arpspd)); }
        if k.vib != (self.c.cell(k.si, 5), self.c.cell(k.si, 6)) { tags.push("vib".into()); }
        if k.wrow != 0 { tags.push(format!("w{:x}", k.wrow)); }
        if k.prow != 0 { tags.push(format!("p{:x}", k.prow)); }
        if k.frow != 0 { tags.push(format!("f{:x}", k.frow)); }
        let base = format!("i{:02}", k.si);
        self.instr_names.push(if tags.is_empty() { base } else { format!("{base}+{}", tags.join("+")) });
        Ok(di)
    }
}

impl<'a> Low<'a> {
    fn select(&self, vc: &mut Voice, si: u8) {
        vc.si = si;
        vc.chord = if self.c.cell(si, 8) != 0 { self.c.cell(si, 8) } else { 1 };
        vc.arpspd = (self.c.cell(si, 7) & 0x3f) as i32;
        vc.vib = (self.c.cell(si, 5), self.c.cell(si, 6));
        vc.wrow = 0; vc.prow = 0; vc.frow = 0;
        vc.ad = self.c.cell(si, 3);
        vc.sr = self.c.cell(si, 4);
    }

    /// A small effect: high nibble picks the target, low nibble is the value.
    fn apply_small(&mut self, vc: &mut Voice, fx: u8) -> Option<(u8, u8, u8)> {
        let (t, n) = (fx & 0xf0, fx & 0x0f);
        match t {
            0x20 => vc.ad = (n << 4) | (vc.ad & 0x0f),
            0x30 => vc.ad = (vc.ad & 0xf0) | n,
            0x50 => vc.sr = (n << 4) | (vc.sr & 0x0f),
            0x60 => vc.sr = (vc.sr & 0xf0) | n,
            0x70 => vc.chord = if n != 0 { n } else { 1 },
            0x80 => vc.vib = ((n << 4) | (vc.vib.0 & 0x0f), vc.vib.1),
            0x90 => vc.vib = ((vc.vib.0 & 0xf0) | n, vc.vib.1),
            0xc0 => vc.arpspd = n as i32,
            0xa0 => return Some((CMD_VOLUME, n, 0)),
            _ => {
                // $4x waveform, $bx passband, $dx detune, $ex wave reg, $fx resonance
                if let (Some(what), false) = (small_lost(t), self.scan) {
                    self.notes.lost(what, 1);
                }
            }
        }
        None
    }

    /// A big effect and its parameter byte. Returns a global command row, or None.
    fn apply_big(&mut self, vc: &mut Voice, fx: u8, par: u8) -> Option<(u8, u8, u8)> {
        match fx {
            0x03 => { vc.glide = if par != 0 { par } else { 1 }; None }
            0x05 => { vc.ad = par; None }
            0x06 => { vc.sr = par; None }
            0x07 => { vc.chord = if par != 0 { par } else { 1 }; None }
            0x08 => { vc.vib = (par, vc.vib.1); None }
            0x09 => { vc.wrow = par; None }  // BIGFX09/0A/0B take a row index (x3)
            0x0a => { vc.prow = par; None }
            0x0b => { vc.frow = par; None }
            0x0c => { vc.arpspd = (par & 0x3f) as i32; None }
            0x10 | 0x11 | 0x12 => {
                // All three lower to one CMD_SWING at the song's shared base tick; swing_unpack
                // resets the cursor exactly as the driver's MAINTMP/MAINTM2 pointer reset does.
                // A song is either all-CMD_TEMPO or all-CMD_SWING, never a mix.
                let prog = self.c.tempo_of(fx, par)?;
                if prog.is_empty() { return None; }
                if self.c.tempo_flat {
                    return Some((CMD_TEMPO, (prog[0] as u32).clamp(1, 255) as u8, 0));
                }
                let Some(w) = swing_word(&prog, self.c.song_speed) else {
                    if !self.scan { self.notes.lost(N_TEMPO_OUT, 1); }
                    return None;
                };
                Some((CMD_SWING, (w & 0xff) as u8, (w >> 8) as u8))
            }
            0x01 | 0x02 => {
                // The pitch slide, at the rate the player computes from this row's note. A
                // parameter of 0 writes no slide in SID-Wizard, which is our reset.
                let Some(note) = vc.note else {
                    if !self.scan { self.notes.lost(N_PORTA0, 1); }
                    return None;
                };
                match slide_rate(par, (note as i16 + vc.tr) as u8, self.c.calc_slide) {
                    None => Some((CMD_FX, 0, 0)),
                    Some((hi, lo)) => {
                        let s = self.spd_ref(hi, lo);
                        Some((CMD_FX, if fx == 0x01 { 1 } else { 2 }, s))
                    }
                }
            }
            _ => {
                if let (Some(what), false) = (big_lost(fx), self.scan) {
                    self.notes.lost(what, 1);
                }
                None
            }
        }
    }

    /// One pattern -> (steps, cmds). `tr` is the placement's transpose: it is not applied to the
    /// steps -- the clip instance carries it -- but the slide rate depends on it, because
    /// DPITCH is the note after the transpose.
    fn lower_pattern(&mut self, n: u8, vc: &mut Voice, tr: i16)
        -> Result<(Vec<[i64; 4]>, Vec<[u8; 3]>), String>
    {
        let mut steps: Vec<[i64; 4]> = Vec::new();
        let mut cmds: Vec<[u8; 3]> = Vec::new();
        vc.tr = tr;
        let rows = ptn_rows(&self.c.ptns[n as usize].as_ref().unwrap().data);
        for (note, instr, fx, par) in rows {
            let mut glob: Option<(u8, u8, u8)> = None;
            let mut tie = false;
            if let Some(iv) = instr {
                if (1..=0x3e).contains(&iv) {
                    self.select(vc, iv);
                } else if iv == 0x3f {
                    tie = true; // legato: new pitch, no re-trigger
                } else if iv >= 0x40 {
                    glob = self.apply_small(vc, iv).or(glob);
                }
            }
            // The row's note is set before its effect runs, as SID-Wizard stores DPITCH (CLEGATO)
            // first: a slide on this row is rated from this note, not from the one before it.
            // The instrument's octave shift is added to the played note before the sequence
            // transpose (CLEGATO), so it folds into the step's pitch for free.
            let pitch = (1..=0x5f).contains(&note).then(|| {
                let o = self.c.cell(vc.si, 9);
                let oct = if o & 0x80 != 0 { o as i32 - 256 } else { o as i32 };
                ((note as i32 + oct) & 0xff).clamp(0, 255) as u8
            });
            let pitch = pitch.map(|p| {
                if (1..=0x5f).contains(&p) {
                    return p;
                }
                if !self.scan {
                    self.notes.changed(N_OCTAVE, 1);
                }
                p.clamp(1, 0x5f)
            });
            if pitch.is_some() {
                vc.note = pitch;
            }
            if let Some(f) = fx {
                let g = if f < 0x20 { self.apply_big(vc, f, par.unwrap_or(0)) } else { self.apply_small(vc, f) };
                glob = g.or(glob);
            }
            let mut step = [0i64; 4];
            if note == 0 {
                // no new note: hold
            } else if let Some(pitch) = pitch {
                let di = self.variant(VKey { si: vc.si, chord: vc.chord, arpspd: vc.arpspd,
                                             vib: vc.vib, wrow: vc.wrow, prow: vc.prow, frow: vc.frow })?;
                let flags = (if tie { 0x80 } else { 0 }) | (if vc.glide != 0 { 0x10 } else { 0 });
                step = [pitch as i64, flags, di as i64, vc.glide as i64];
                if vc.glide != 0 && self.instr_glide[di] == 0 {
                    self.instr_glide[di] = vc.glide;
                }
                vc.glide = 0;
                if (vc.ad, vc.sr) != (self.c.cell(vc.si, 3), self.c.cell(vc.si, 4)) {
                    // SW's ADSR effects write the chip immediately; CMD_ADSR takes effect at the
                    // next trigger, so an override on a rest row lands on the note that follows it.
                    glob = Some((CMD_ADSR, vc.ad, vc.sr));
                }
            } else if (0x60..=0x6f).contains(&note) {
                vc.vib = (((note & 0x0f) << 4) | (vc.vib.0 & 0x0f), vc.vib.1);
            } else if note == 0x78 {
                vc.glide = DEFAULT_PORTA; // makes the next note a slide
            } else if (0x79..=0x7c).contains(&note) {
                // note-column sync/ring toggle: no destination here
                if !self.scan {
                    self.notes.lost(N_SYNCRING, 1);
                }
            } else if note == 0x7d {
                // Re-open the gate without re-initialising the instrument. We have no gate-only
                // event, so the last pitch is re-triggered.
                if !self.scan {
                    self.notes.changed(N_GATEON, 1);
                }
                if let Some(nt) = vc.note {
                    let di = self.variant(VKey { si: vc.si, chord: vc.chord, arpspd: vc.arpspd,
                                                 vib: vc.vib, wrow: vc.wrow, prow: vc.prow, frow: vc.frow })?;
                    step = [nt as i64, 0, di as i64, 0];
                }
            } else if note == 0x7e {
                step = [0x60, 0, 0, 0]; // gate off
                // player.asm NGATEOF: nonzero gate-off pointers send the instrument's tables to a
                // release program, which our lanes never reach
                if !self.scan && !self.c.rec(vc.si).is_empty() && (0x0c..=0x0e).any(|o| self.c.cell(vc.si, o) != 0) {
                    self.notes.lost(N_GOFF, 1);
                }
            }
            steps.push(step);
            cmds.push(match glob { Some(g) => [g.0, g.1, g.2], None => [0, 0, 0] });
        }
        Ok((steps, cmds))
    }

    /// Lower each voice's own chain of patterns: the running state survives across a pattern
    /// boundary in SW, so a pattern must be lowered in the order its voice plays it. A pattern
    /// used by two voices with different incoming state lowers twice -- correctness over sharing.
    fn lower_song(&mut self) -> Result<(Vec<Vec<[i64; 4]>>, Vec<Vec<[u8; 3]>>, Vec<Vec<(usize, u8, usize)>>), String> {
        let mut clips: Vec<Vec<[i64; 4]>> = Vec::new();
        let mut cmd_lanes: Vec<Vec<[u8; 3]>> = Vec::new();
        let mut clip_of: std::collections::HashMap<(Vec<[i64; 4]>, Vec<[u8; 3]>), usize> = Default::default();
        let mut arr: Vec<Vec<(usize, u8, usize)>> = vec![Vec::new(), Vec::new(), Vec::new()];
        let ols = self.c.orderlists.clone();
        for v in 0..3 {
            let mut vc = Voice { chord: 1, ..Default::default() };
            let mut start = 0usize;
            for &(tr, n, vol) in &ols[v].0 {
                let (st, mut cd) = self.lower_pattern(n, &mut vc, tr)?;
                if let Some(vl) = vol {
                    if !st.is_empty() { cd[0] = [CMD_VOLUME, vl, 0]; }
                }
                let key = (st.clone(), cd.clone());
                let ci = *clip_of.entry(key).or_insert_with(|| {
                    clips.push(st.clone());
                    cmd_lanes.push(cd.clone());
                    clips.len() - 1
                });
                arr[v].push((start, (tr & 0xff) as u8, ci));
                start += clips[ci].len();
            }
        }
        Ok((clips, cmd_lanes, arr))
    }
}

impl Container {
    fn tempo_of(&self, fx: u8, par: u8) -> Option<Vec<u8>> {
        match fx {
            0x10 => Some(vec![par & 0x7f]),
            0x11 => Some(vec![par >> 4, par & 0x0f]),
            0x12 => {
                let (mut at, mut k) = (0usize, 1u8);
                while k < par && at < self.tempotab.len() {
                    if self.tempotab[at] & 0x80 != 0 { k += 1; }
                    at += 1;
                }
                let mut prog = Vec::new();
                for r in at..self.tempotab.len() {
                    prog.push(self.tempotab[r] & 0x7f);
                    if self.tempotab[r] & 0x80 != 0 { break; }
                }
                Some(prog)
            }
            _ => None,
        }
    }
}

/// The finest sampling step whose programs still fit `budget` rows together.
fn pick_step(lengths: &[usize], budget: i64) -> usize {
    for s in 1..=16usize {
        let t: i64 = lengths.iter().map(|&n| (n.div_ceil(s)).max(1) as i64).sum();
        if t <= budget { return s; }
    }
    16
}

/// The packed flat table is 256 rows opening with 3 dead ones, and each placed program costs its
/// rows plus a marker and a loop-dest row -- so the budget is 253 - 2*N, not 256.
fn budget(n: usize) -> i64 { 253 - 2 * n as i64 }

impl<'a> Low<'a> {
    fn lane_json(&self, li: usize) -> Value {
        if li == self.dummy {
            return json!({"start":0,"end":0,"repeat":0,"speed":0,"len":0,"data":[]});
        }
        match &self.lanes[li] {
            LKey::Curve(..) => {
                // A curve lane is its rows: `data` cannot describe one, and `repeat` is a row index.
                let (rows, rep) = &self.curve_rows[&li];
                json!({"start":0, "end": rows.len().saturating_sub(1), "repeat": rep,
                       "speed":0, "len": rows.len(), "data": [], "rows": rows})
            }
            &LKey::Flat(tbl, start, end, repeat, speed) => {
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
                    if fx.iter().any(|&x| x != 0) { d["fixed"] = json!(fx); }
                }
                if tbl == Tbl::Filt {
                    let fc = &self.fctl_t[lo..=hi];
                    if fc.iter().any(|&x| x != 0) { d["ctl"] = json!(fc); }
                }
                d
            }
        }
    }
}

/// Import a SID-Wizard song as a v3 editor SaveFile, and what did not come across as it plays
/// in SID-Wizard.
pub fn import(raw: &[u8]) -> Result<(Value, super::Notes), String> {
    import_subtune(raw, 0)
}

/// `import` of one of the song's subtunes.
pub fn import_subtune(raw: &[u8], subtune: usize) -> Result<(Value, super::Notes), String> {
    let c = parse_subtune(raw, subtune)?;
    let mut lw = Low {
        c: &c,
        arp_t: vec![0; 256], wave_t: vec![0; 256], filt_t: vec![0; 256], pulse_t: vec![0; 256],
        fixed_t: vec![0; 256], fctl_t: vec![0; 256],
        wt_cur: 1, pulse_cur: 1, filt_cur: 1,
        lanes: Vec::new(), dummy: 0, curve_rows: Default::default(),
        wave_cache: Default::default(), wave_pair: Default::default(), pulse_cache: Default::default(),
        filt_cache: Default::default(),
        step_wave: 1, step_pulse: 1, step_filt: 1, pulse_curves: false,
        scan: true, scan_keys: Default::default(),
        variants: Vec::new(), variant_at: Default::default(),
        instruments: vec![0; NUM_INSTRUMENTS * 19],
        instr_lanes: vec![Vec::new(); NUM_INSTRUMENTS],
        instr_glide: vec![0; NUM_INSTRUMENTS],
        instr_names: Vec::new(),
        instr_role: vec![None; NUM_INSTRUMENTS],
        instr_band: vec![None; NUM_INSTRUMENTS],
        instr_rates: vec![[0; 5]; NUM_INSTRUMENTS],
        speeds: Vec::new(), speed_at: Default::default(),
        notes: Default::default(), flagged: Default::default(),
    };
    // what holds for the whole song, first
    if c.orderlists.iter().any(|(_, lp)| *lp != 0) {
        lw.notes.changed("An orderlist loops to an entry past its start, which SIDbase's locator loop point does not \
                          follow here: the song loops to its start", 0);
    }
    if c.tempo_alone {
        lw.notes.changed("The song's tempo program and its tempo effects can't share one base tempo in \
                          SIDbase's swing: the program keeps its own, and tempo effects outside it are dropped", 0);
    }
    if c.track_tempos > 0 {
        lw.notes.lost("sequence tempo bytes ($B0-$EF), one track's tempo: SIDbase's tempo is the whole song's",
                      c.track_tempos as u32);
    }
    lw.dummy = lw.lane(LKey::Flat(Tbl::Pulse, 0, 1, 0, 0));
    for i in 0..NUM_INSTRUMENTS {
        lw.instr_lanes[i] = vec![lw.dummy; 5];
    }

    // Pass 1 collects every reachable program without allocating a table row, so the sampling
    // step can be chosen over the whole song at once.
    lw.lower_song()?;
    lw.scan = false;

    let keys: Vec<VKey> = lw.scan_keys.iter().copied().collect();
    let mut wave_keys: Vec<(u8, u8, u8, i32)> = keys.iter()
        .map(|k| (k.si, k.wrow, k.chord, k.arpspd)).collect();
    wave_keys.sort_unstable(); wave_keys.dedup();
    let mut pulse_keys: Vec<(u8, u8)> = keys.iter().filter(|k| lw.has_pulse(k.si))
        .map(|k| (k.si, k.prow)).collect();
    pulse_keys.sort_unstable(); pulse_keys.dedup();
    let mut filt_keys: Vec<(u8, u8)> = keys.iter().filter(|k| lw.filt_role(k.si) == Role::Drives)
        .map(|k| (k.si, k.frow)).collect();
    filt_keys.sort_unstable(); filt_keys.dedup();

    // Curves when they fit, the unrolled path (which samples until it does) when they do not --
    // the same rule as the GoatTracker import's (`gt::decide`).
    let mut seen: std::collections::HashSet<(String, usize)> = Default::default();
    let mut curve_bytes = 0usize;
    for &(si, row) in &pulse_keys {
        let (rows, rep) = c.curve_pulse(si, row);
        let k = (serde_json::to_string(&rows).unwrap(), rep);
        if seen.insert(k) {
            curve_bytes += rows.iter().map(|r| match r { CurveRow::Set(_) => 2, _ => 3 }).sum::<usize>() + 2;
        }
    }
    lw.pulse_curves = curve_bytes <= 253;

    lw.step_wave = pick_step(&wave_keys.iter().map(|&(si, w, ch, a)| c.sim_wave(si, w, ch, a).0.len())
                                 .collect::<Vec<_>>(), budget(wave_keys.len()));
    lw.step_pulse = if lw.pulse_curves { 1 } else {
        pick_step(&pulse_keys.iter().map(|&(si, r)| c.sim_pulse(si, r).0.len()).collect::<Vec<_>>(),
                  budget(pulse_keys.len()))
    };
    lw.step_filt = pick_step(&filt_keys.iter().map(|&(si, r)| c.sim_filt(si, r).0.len()).collect::<Vec<_>>(),
                             budget(filt_keys.len()));
    // Refused, not warned: sampling every s frames is the same scope call as the framespeed one
    // arriving by a different route, and it is lossy in a measured way -- a lane row's delta
    // applies every frame it is held, so a k-frame row makes the minimum step k semitones.
    for (name, s) in [("wave/pitch", lw.step_wave), ("pulse", lw.step_pulse), ("cutoff", lw.step_filt)] {
        if s > 1 {
            return Err(format!("{name} programs, written out step by step, need more rows than the \
                                256-row table holds -- fitting them means keeping one step in {s}, \
                                which makes every program {s} times coarser"));
        }
    }

    let (clips, cmd_lanes, arr) = lw.lower_song()?;
    if clips.is_empty() {
        return Err("no patterns are referenced by any sequence".into());
    }

    // The command lane is a parallel (type, p1, p2) per step; a row index only exists so the
    // packer can dedupe, and the $C0-$FF index holds 64 distinct rows. Counted after the
    // lowering, over what the clips actually carry, which is why it is a separate pass rather
    // than a check inside the walk.
    let mut cmd_rows: Vec<[u8; 3]> = Vec::new();
    for cd in &cmd_lanes {
        for c in cd {
            if c[0] != 0 && !cmd_rows.contains(c) {
                if cmd_rows.len() == 64 {
                    return Err("more than 64 distinct commands (the $C0-$FF row index)".into());
                }
                cmd_rows.push(*c);
            }
        }
    }

    // ---- the global filter ----
    // SW's filter routing is per note. Ours is one global nibble, so it has to be a majority
    // vote, not "did this voice ever play a filtered note": routing every voice that ever
    // touched one can put $d417 = $07 under a $d418 whose passband nibble is 0, and nothing
    // routed into a filter with no passband selected reaches the output at all.
    let mut notes_per_voice = [0usize; 3];
    let mut all_per_voice = [0usize; 3];
    let mut band_vote: Vec<((u8, u8), usize)> = Vec::new();
    for v in 0..3 {
        for &(_, _, ci) in &arr[v] {
            for st in &clips[ci] {
                if st[0] == 0 || st[0] == 0x60 { continue; }
                all_per_voice[v] += 1;
                let di = st[2] as usize;
                if matches!(lw.instr_role.get(di).copied().flatten(), Some(Role::Drives) | Some(Role::Routed)) {
                    notes_per_voice[v] += 1;
                    if let Some(row) = lw.instr_band[di] {
                        match band_vote.iter_mut().find(|(k, _)| *k == row) {
                            Some((_, n)) => *n += 1,
                            None => band_vote.push((row, 1)),
                        }
                    }
                }
            }
        }
    }
    let fvoice = (0..3).filter(|&v| notes_per_voice[v] > 0)
        .fold(None::<(usize, usize)>, |acc, v| match acc {
            Some((_, bn)) if bn >= notes_per_voice[v] => acc,
            _ => Some((v, notes_per_voice[v])),
        })
        .map_or(1, |(v, _)| v + 1);
    let (mode, routing) = match band_vote.iter().copied()
        .reduce(|a, b| if b.1 > a.1 { b } else { a }) {
        Some(((m, reso), _)) => {
            // A voice is routed only where SW would have it routed most of the time.
            // Under-routing leaves a voice dry that should have been filtered -- audible, but
            // nothing disappears, which is the right way to be wrong with one global nibble.
            let mut r = 0u8;
            for v in 0..3 {
                if notes_per_voice[v] * 2 > all_per_voice[v] { r |= 1 << v; }
            }
            (m, r | (reso << 4))
        }
        // No filter program at all -- route nothing. Routing a voice with no passband selected
        // is the silent case above, so this must never fall back to a non-zero mask.
        None => (0, 0),
    };
    if band_vote.len() > 1 {
        let ((m, reso), won) = band_vote.iter().copied().reduce(|a, b| if b.1 > a.1 { b } else { a }).unwrap();
        lw.notes.changed(&format!("The song's filter programs open on {} settings, and SIDbase's filter starts on \
                                   one: pass band {m}, resonance {reso}, the one {won} notes play through",
                                  band_vote.len()), 0);
    }
    let dry: Vec<String> = (0..3).filter(|&v| notes_per_voice[v] > 0 && routing >> v & 1 == 0)
        .map(|v| (v + 1).to_string()).collect();
    if !dry.is_empty() {
        let (who, verb) = match dry.len() {
            1 => (format!("Voice {}", dry[0]), "plays"),
            n => (format!("Voices {} and {}", dry[..n - 1].join(", "), dry[n - 1]), "play"),
        };
        lw.notes.changed(&format!("{who} {verb} filtered notes among mostly unfiltered ones, and SIDbase's filter \
                                   routing is the whole song's: left unfiltered"), 0);
    }

    let pool: Vec<Value> = (0..lw.lanes.len()).map(|li| lw.lane_json(li)).collect();
    let notes = std::mem::take(&mut lw.notes);
    let mut out = json!({
        "version": crate::song::SAVE_VERSION,
        "params": {
            // volume's high nibble is $d418's passband, live whenever the filter voice's cutoff
            // lane is not running
            "volume": ((mode as u16) << 4) | 15,
            "filter": routing, "speed": c.song_speed, "swing": c.song_swing,
            "barlength": 4, "filter_voice": fvoice, "tunestart": 0, "tunelength": 0,
            "tunerestart": 0, "constant": 0,
            "multispeed": 1,
        },
        "instruments": lw.instruments,
        "instr_glide": lw.instr_glide,
        "speeds": lw.speeds,
        "names": lw.instr_names,
        "lanes": pool,
        "instr_lanes": lw.instr_lanes,
        "pool": clips.iter().map(|c| c.iter().flatten().copied().collect::<Vec<i64>>()).collect::<Vec<_>>(),
        "cmds": cmd_lanes.iter().map(|c| c.iter().flatten().copied().collect::<Vec<u8>>()).collect::<Vec<_>>(),
        "arrangement": arr.iter().map(|lane| lane.iter()
            .map(|&(s, t, ci)| json!([s, t, ci, "", 0, 0])).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "ui": Value::Null,
    });
    // A multispeed song (header byte 4) is the Instruments multispeed: SID-Wizard's extra calls
    // (MULPLY) step the instruments' tables and never the sequencer, so `speed` counts frames, as
    // SID-Wizard's own tempo does (DOTRACK runs on the frame call alone). The song's rate is every
    // voice's, and each instrument's scope its lanes' (`instr_rates`, set in `variant`).
    if c.framespd > 1 {
        out["params"]["multispeed_mode"] = json!(1);
        out["params"]["voice_rates"] = json!([c.framespd, c.framespd, c.framespd]);
        out["instr_rates"] = json!(lw.instr_rates);
    }
    Ok((out, notes))
}
