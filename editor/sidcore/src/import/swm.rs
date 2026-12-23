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
    /// That byte: 0 the normal player, 1 medium, 2 light, 3 extra, 4 bare, 5 demo. Each leaves some of what an
    /// instrument can ask for out (settings.cfg, altplayers.inc).
    #[serde(skip)]
    pub player: u8,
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
    let player = raw[H + 19];
    let calc_slide = !matches!(player, 2 | 4 | 5);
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
    if matches!(player, 2 | 4) {
        orderlists.iter_mut().flat_map(|l| &mut l.0).for_each(|e| e.0 = 0); // TRANSPOSESUPP_ON
    }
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

    // A tempo every track's orderlist opens by setting ($B1-$EF, its own track's alone) is the song's, and the
    // subtune's is never heard.
    let opens = |s: &Vec<u8>| s.iter().take_while(|&&b| (0x80..0xfe).contains(&b)).filter(|&&b| (0xb1..=0xef).contains(&b)).last().copied();
    let tracks = &seqs[3 * subtune..(3 * subtune + 3).min(seqcount as usize)];
    let opening = tracks.first().and_then(opens).filter(|t| tracks.len() == 3 && tracks.iter().all(|s| opens(s) == Some(*t)));

    // song_speed is the minimum tick over the subtune's own tempo and every program a tempo
    // effect can select, so each of them is a pure swing word at that shared base.
    let mut tempo_cands: Vec<Vec<u8>> = vec![opening.map_or_else(|| tempo_prog(funk[subtune].0, funk[subtune].1), |t| vec![t - 0xb0])];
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
    let track_tempos = tracks.iter()
        .map(|s| s.iter().take_while(|&&b| b != 0xfe && b != 0xff).filter(|&&b| (0xb0..=0xef).contains(&b)).count())
        .sum::<usize>() - if opening.is_some() { 3 } else { 0 };

    Ok(Container {
        tag: String::from_utf8_lossy(tag).to_string(),
        framespd, author, seqcount, ptncount, instcount, chordlen, tempolen, subtunes,
        ptn_rows: ptns.iter().map(|p| p.as_ref().map(|p| ptn_rows(&p.data))).collect(),
        funk, tempotab, chordtab, insts, ptns, seqs, orderlists,
        tempo_cands, song_prog, tempo_flat, song_speed, song_swing, calc_slide, player,
        track_tempos, tempo_alone,
    })
}


// ==== the instruments' programs ====
//
// All three tables are 3 bytes per row inside the instrument record and share the same
// `$fe <row>` jump / `$ff` freeze markers. The wave table is played out frame by frame rather than
// translated row by row: its rows hold for counts of their own, under the instrument's arpeggio
// speed and beside a chord that goes on by its own cursor. `folded` then makes lanes of the
// frames. The pulse and the filter tables are sweeps, so theirs are curves, row for row (`table`).
//
// Both loop on the walker's own state, not on the values they give: a sweep that drifts is back at
// its first value only once it has wrapped (a +3-per-frame pulse ramp after 1024 cycles, not 1).

/// The wave table sits at this fixed offset inside an instrument record.
pub const WFTABLEPOS: usize = 0x10;

/// One frame of the wave table: (waveform, pitch, absolute-note flag).
type WaveFrame = (u8, u8, u8);

/// What the smaller players leave out of what an instrument and an orderlist can ask for (altplayers.inc): the light
/// and the bare have no arpeggio speed and no row that holds, nor a transpose in the orderlist; they and the demo's no
/// chords and no octave shift; the bare one no row without a pitch. And the first waveform is the instrument's own in the
/// normal and the extra player alone.
impl Container {
    fn speeds(&self) -> bool { !matches!(self.player, 2 | 4) } // ARPSPEEDSUPP_ON, TRANSPOSESUPP_ON
    fn chords(&self) -> bool { !matches!(self.player, 2 | 4 | 5) } // CHORDSUPPORT_ON, OCTAVESHIFT_ON
    fn rests(&self) -> bool { self.player != 4 } // WFARP_NOP_SUPP_ON
    fn starts(&self) -> bool { matches!(self.player, 0 | 3) } // FRAME1SWITCH_ON
}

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
    /// The third column of the pulse or the filter table whose offset is at `at`: how far what a row sets
    /// follows the note (PKBDTRK, CKBDTRK).
    fn tracking(&self, si: u8, at: usize) -> impl Iterator<Item = u8> + '_ {
        (self.cell(si, at) as usize..).step_by(3).take_while(move |&p| self.cell(si, p) < 0xfe)
            .filter_map(move |p| self.rec(si).get(p + 2).copied())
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

    /// The WF/ARP walker (player.asm WFARPTB) from wave-table row `wf_row`: what each frame has, the frame
    /// it comes back to, and how many detune rows it walked past, which the import notes.
    ///
    /// The first frame is the instrument's own, not the table's: SID-Wizard's trigger frame
    /// writes the frame-1 waveform (byte $0f, $09 by default -- SETWFR1) and the played note's
    /// frequency, and the table only starts on the next frame. Without it, an instrument whose
    /// row 0 carries an absolute note would sound that note on the trigger frame instead of the
    /// played one.
    fn wave_walk(&self, si: u8, wf_row: u8, chord: u8, arpspd: i32) -> (Vec<WaveFrame>, usize, u32) {
        use std::collections::hash_map::{Entry, HashMap};
        let d = self.rec(si);
        let at = |p: usize| d.get(p).copied().unwrap_or(0xff);
        let mut detuned = std::collections::HashSet::new();
        // SW sets ARPSCNT to $ff at note start, which underflows on the first pass -- so the arp
        // speed delays row 1 onward, never row 0.
        let (mut pos, mut cnt) = (WFTABLEPOS + wf_row as usize * 3, 0i32);
        let cbase = self.chord_base(chord);
        let mut cpos = cbase;
        // A first waveform of 0 is from before the byte was one, and SID-Wizard loads it as $09 (packdepack.inc).
        let mut wf = match (self.cell(si, 0) & 0x08 != 0, self.cell(si, 0x0f)) {
            _ if !self.starts() => 0x09,
            (true, 0) => 0x09,
            (true, wf) => wf,
            (false, _) => 0x01,
        };
        let (mut pitch, mut fix) = (0u8, 0u8);
        let mut frames: Vec<WaveFrame> = vec![(wf, 0, 0)];
        // What stands is state too: a loop can come in holding a waveform its later laps do not.
        let mut seen: HashMap<(usize, i32, usize, WaveFrame), usize> = HashMap::new();
        loop {
            match seen.entry((pos, cnt, cpos, (wf, pitch, fix))) {
                Entry::Occupied(e) => return (frames, *e.get(), detuned.len() as u32),
                Entry::Vacant(e) => e.insert(frames.len()),
            };
            cnt -= 1;
            if cnt < 0 {
                cnt = if self.speeds() { arpspd } else { 0 };
                // A chord that ends ($7e) has the row after it run in the same frame (RDWFROW). A table of
                // nothing but such chords would never leave it, and hangs SID-Wizard.
                for _ in 0..d.len() {
                    let jumps = at(pos) == 0xfe;
                    let row = if jumps { at(pos + 1) as usize } else { pos };
                    if at(pos) == 0xff || (jumps && row >= 0x80) {
                        break; // the table's end, and a jump past its last row: all of it stands
                    }
                    pos = row;
                    // $00-$0f is how long the row holds, and the waveform stays -- except on a row that is
                    // jumped to, whose first column is taken for a waveform whatever it is (WFAJUMP)
                    match at(row) {
                        v if jumps || v >= 0x10 || !self.speeds() => wf = v,
                        v => cnt = v as i32,
                    }
                    let a = d.get(row + 1).copied().unwrap_or(0x80);
                    if a != 0x7f || !self.chords() {
                        // the row's third byte detunes the note, which has no destination here
                        if !matches!(d.get(row + 2), None | Some(0) | Some(0xff)) {
                            detuned.insert(row);
                        }
                        match a {
                            0x80 if self.rests() => {} // NOP: keep the running pitch
                            0x80..=0xdf => (pitch, fix) = ((a & 0x7f).max(1), 1),
                            _ => (pitch, fix) = (offset(a), 0),
                        }
                        pos += 3;
                        break;
                    }
                    // a chord: the row stays, and the chord goes on by a note
                    let note = |p: usize| self.chordtab.get(p).copied();
                    if note(cpos) == Some(0x7e) {
                        cpos = cbase;
                        pos += 3;
                        continue;
                    }
                    if matches!(note(cpos), None | Some(0x7f)) {
                        cpos = cbase;
                    }
                    (pitch, fix) = (offset(note(cpos).unwrap_or(0)), 0);
                    cpos += 1;
                    break;
                }
            }
            frames.push((wf, pitch, fix));
        }
    }

    /// The pulse (`at` $0a) or the filter ($0b) table from row `row`, as its player goes through it (SETPWID,
    /// FilterProgram): its rows in turn, each with the filter control and the routing that stand as it runs, and the
    /// one it comes back to. A row that sets a value has a frame. One that sweeps adds its step on as many as it
    /// counts and holds for one more, and a jump to one holds for a frame first, as a sweep of none does:
    /// `[0, 0, 0]`. A table that has ended is one of those for good.
    fn table(&self, si: u8, at: usize, row: u8) -> (Vec<([u8; 3], (u8, u8))>, usize) {
        let cell = |p: usize| self.cell(si, p);
        // the players with no cutoff that follows the note read no third column (FILTKBTRACK_ON)
        let (filter, third) = (at == 0x0b, !matches!(self.player, 2 | 4 | 5));
        let (mut pos, mut stand) = (cell(at) as usize + row as usize * 3, (0u8, 0u8));
        let mut rows = Vec::new();
        let mut seen: std::collections::HashMap<(usize, u8, u8), usize> = Default::default();
        loop {
            let (v, to) = (cell(pos), cell(pos + 1) as usize);
            if v == 0xff || (v == 0xfe && (to == pos || cell(to) >= 0xfe)) {
                rows.push(([0; 3], stand));
                let end = rows.len() - 1;
                return (rows, end);
            }
            if v == 0xfe {
                pos = to;
                if cell(pos) < 0x80 {
                    rows.push(([0; 3], stand));
                }
                continue;
            }
            // (what stood before a row that sets the filter control is no matter to it)
            let now = (pos, if v < 0x80 { stand.0 } else { 0 }, stand.1);
            if let Some(&lap) = seen.get(&now) {
                return (rows, lap);
            }
            seen.insert(now, rows.len());
            let mut after = stand;
            if filter && v >= 0x80 {
                after.0 = (v << 4) | (v >> 4 & 7);
            }
            if filter && third && (0x80..=0x8f).contains(&cell(pos + 2)) {
                after.1 = cell(pos + 2);
            }
            // (a row that sweeps has its third column read as it is over)
            stand = if v >= 0x80 { after } else { stand };
            rows.push(([v, cell(pos + 1), cell(pos + 2)], stand));
            stand = after;
            pos += 3;
        }
    }

    /// The same table as a curve.
    fn curve(&self, si: u8, at: usize, row: u8) -> Curve {
        let filter = at == 0x0b;
        let (table, lap) = self.table(si, at, row);
        // A width is 12 bits, and so is a curve's value. A cutoff is the top eight of a curve's 16, and its step an
        // eighth of one, or by the players without the fine sweep (FINEFILTSWEEP_ON) a whole one.
        let unit = match self.player {
            _ if !filter => 1,
            2 | 4 => 256,
            _ => 32,
        };
        let mut rows: Vec<(CurveRow, (u8, u8))> = Vec::new();
        let mut rep = 0;
        for (i, &([v, b, _], stand)) in table.iter().enumerate() {
            if i == lap {
                rep = rows.len();
            }
            if v >= 0x80 {
                rows.push((CurveRow::Set(if filter { (b as u16) << 4 } else { u16::from_be_bytes([v & 0x0f, b]) }), stand));
                continue;
            }
            let (step, mut hold) = ((b as i8) as i32 * unit, v as u32 + 1);
            if v > 0 && step != 0 {
                rows.push((CurveRow::Ramp { d: step, n: v as u32 }, stand));
                hold = 1;
            }
            // frames that add nothing are one row, short of the one the loop comes back to
            let joins = rows.len() > rep;
            match rows.last_mut() {
                Some((CurveRow::Ramp { d: 0, n }, s)) if joins && *s == stand && *n + hold <= 255 => *n += hold,
                _ => rows.push((CurveRow::Ramp { d: 0, n: hold }, stand)),
            }
        }
        // A table that has ended stays as its last row left it: a row that sets or holds is the end itself.
        if lap + 1 == table.len() && table[lap].0[0] == 0 && rep > 0
            && rows[rep - 1].1 == rows[rep].1 && matches!(rows[rep - 1].0, CurveRow::Set(_) | CurveRow::Ramp { d: 0, .. })
        {
            rows.truncate(rep);
            rep -= 1;
        }
        // A table that has set no filter control yet has its first one: a row of a curve has one, or none has.
        let first = rows.iter().position(|r| matches!(r.0, CurveRow::Set(_)));
        let ctl = match first {
            Some(f) if filter => (0..rows.len()).map(|i| rows[i.max(f)].1.0).collect(),
            _ => Vec::new(),
        };
        let routes = rows.iter().map(|r| r.1.1).collect();
        Curve { filter, rows: rows.into_iter().map(|r| r.0).collect(), rep, ctl, routes }
    }
}

/// An offset in semitones as a lane has it, from a byte SID-Wizard adds to the note modulo 128 (RELPTCH): $FE is
/// two down, and so is a chord's $7E.
fn offset(v: u8) -> u8 {
    if v & 0x40 != 0 { v | 0x80 } else { v & 0x7f }
}

use super::folded;
pub use super::sf2::CurveRow;

/// A pulse or a filter program: its rows, the one its loop comes back to, each row's filter control, where the
/// program has any, and the voices it puts through the filter as its third column has them ($80-$8f, 0 where it
/// leaves them as they are).
#[derive(Clone, PartialEq, Debug)]
struct Curve {
    filter: bool,
    rows: Vec<CurveRow>,
    rep: usize,
    ctl: Vec<u8>,
    routes: Vec<u8>,
}

impl Curve {
    /// The bytes a pulse program packs to (`pack3::curve::encode_curve`).
    fn packed(&self) -> usize {
        self.rows.iter().map(|r| match r { CurveRow::Set(_) => 2, CurveRow::Ramp { n, .. } => 3 * n.div_ceil(0x7e) as usize }).sum::<usize>() + 2
    }

    /// The same program with no frame of rest between two sweeps, three bytes each: the first goes on over it, to
    /// where it stood or as near as a whole step a frame comes, and the next makes up the difference.
    fn run_on(&mut self) {
        let (rows, to) = (std::mem::take(&mut self.rows), self.rep);
        let (mut owed, mut i) = (0i32, 0);
        while i < rows.len() {
            if i == to {
                self.rep = self.rows.len();
            }
            match rows[i..] {
                [CurveRow::Ramp { d, n }, CurveRow::Ramp { d: 0, n: 1 }, _, ..] if d != 0 && i + 1 != to => {
                    let (far, long) = (d * n as i32 + owed, n as i32 + 1);
                    let step = (far as f64 / long as f64).round() as i32;
                    owed = far - step * long;
                    self.rows.push(CurveRow::Ramp { d: step, n: n + 1 });
                    i += 2;
                }
                _ => {
                    if matches!(rows[i], CurveRow::Set(_)) {
                        owed = 0;
                    }
                    self.rows.push(rows[i].clone());
                    i += 1;
                }
            }
        }
    }
}

/// A lane of the song's pool. The first is the empty one, which an instrument has where it has no program.
#[derive(Clone, PartialEq, Debug)]
enum Lane {
    Steps { data: Vec<u8>, fixed: Vec<u8>, rep: usize, speed: u8 },
    Curve(Curve),
}

/// The pool's pulse programs.
fn pulses(lanes: &mut [Lane]) -> impl Iterator<Item = &mut Curve> {
    lanes.iter_mut().filter_map(|l| match l {
        Lane::Curve(c) if !c.filter => Some(c),
        _ => None,
    })
}

impl Lane {
    fn json(&self) -> Value {
        match self {
            Lane::Curve(c) => {
                // A curve lane is its rows: `data` cannot describe one, and `repeat` is a row index.
                let mut d = json!({"start":0, "end": c.rows.len() - 1, "repeat": c.rep, "speed":0, "len": c.rows.len(),
                                   "data": [], "rows": c.rows});
                if !c.ctl.is_empty() {
                    d["ctl"] = json!(c.ctl);
                }
                // one routing for the program, its last row's, and a row's own where they differ
                let voices: Vec<u8> = c.routes.iter().map(|r| r & 7).collect();
                if let Some(&v) = voices.last().filter(|_| voices.iter().any(|&v| v != 0)) {
                    d["routing"] = json!(v);
                    if voices.iter().any(|&x| x != v) {
                        d["routes"] = json!(voices);
                    }
                }
                d
            }
            Lane::Steps { data, fixed, rep, speed } => {
                let mut d = json!({"start":0, "end": data.len().saturating_sub(1), "repeat": rep, "speed": speed, "len": data.len(),
                                   "data": data});
                if fixed.iter().any(|&x| x != 0) {
                    d["fixed"] = json!(fixed);
                }
                d
            }
        }
    }
}

// ==== the lowering ====
//
// One instrument slot per distinct (instrument, chord, arp speed, vibrato, wave row, pulse row,
// filter row) actually played -- SID-Wizard expresses all of those as pattern effects and our
// record holds one of each. Tone-portamento does not widen the key: the packed stream carries a
// per-step glide rate, so a slide rides on the note instead of costing a slot.

use serde_json::{json, Value};

const NUM_INSTRUMENTS: usize = 64;
const CMD_TEMPO: u8 = crate::cmds::TEMPO;
const CMD_VOLUME: u8 = crate::cmds::VOLUME;
const CMD_SWING: u8 = crate::cmds::SWING;
const CMD_ADSR: u8 = crate::cmds::ADSR;
const CMD_FX: u8 = crate::cmds::FX;
/// player.asm NPORTAM: the speed a note-column $78 sets.
const DEFAULT_PORTA: u8 = 110;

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

/// The following depth of the Vibrato (`player3.s` vibstep: the note's semitone >> (15 - d/8), x (8 + d%8)/8)
/// nearest the step SID-Wizard calculates for each amplitude, over the notes of seven octaves.
fn vib_depths() -> [u8; 16] {
    let (lo, hi, _) = crate::pack3::new_freq_table(0);
    let freq = |n: usize| u16::from_be_bytes([hi[n], lo[n]]);
    std::array::from_fn(|amp| {
        let off = |d: u8| -> f64 {
            (12..=95).map(|n| {
                let base = (freq(n + 1) - freq(n)) >> (15 - (d >> 3));
                let ours = base + (0..3).filter(|b| d >> b & 1 != 0).map(|b| base >> (3 - b)).sum::<u16>();
                let want = slide_rate(amp as u8 * 8, n as u8, true).map_or(0, |(h, l)| u16::from_be_bytes([h, l]));
                (f64::from(ours) - f64::from(want)).abs() / f64::from(want.max(1))
            }).sum()
        };
        (0..=127).min_by(|&a, &b| off(a).total_cmp(&off(b))).unwrap_or(0)
    })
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
    glide: Option<(u8, u8)>, // the next note slides to its pitch, at this rate a frame
    note: Option<u8>,   // last pitch played, which a slide's speed goes by
    di: Option<usize>,  // the copy of its instrument the voice's last note names
    tr: i16,            // the placement's transpose, which DPITCH includes (CLEGATO)
}

/// An instrument's filter role (player.asm SETFLTP / STOPFLT).
#[derive(PartialEq, Clone, Copy, Debug)]
enum Role { None_, Routed, Drives }

/// What a note does as it starts with the programs its voice has running, in `cmds::NST`'s switches: the
/// ones it goes by, and of those the programs it leaves running. Nothing on a step no note starts on.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Default, Debug)]
struct Start { by: u8, on: u8 }

/// The clips a song lowers to -- each one's steps, commands and note starts -- and where the voices play
/// them: (tick, transpose, clip).
type Lowered = (Vec<Vec<[i64; 4]>>, Vec<Vec<[u8; 3]>>, Vec<Vec<Start>>, Vec<Vec<(usize, u8, usize)>>);

struct Low<'a> {
    c: &'a Container,
    lanes: Vec<Lane>,
    /// the empty lane
    dummy: usize,
    wave_cache: std::collections::HashMap<(u8, u8, u8, i32), (usize, usize)>,
    variants: Vec<VKey>,
    variant_at: std::collections::HashMap<VKey, usize>,
    instruments: Vec<u8>,
    instr_lanes: Vec<Vec<usize>>,
    instr_vibrato: Vec<[u8; 3]>,
    instr_gt: Vec<u8>,
    /// the Vibrato's following depth for each amplitude a calculated vibrato has (`vib_depths`)
    depths: [u8; 16],
    instr_names: Vec<String>,
    instr_role: Vec<Option<Role>>,
    /// a multispeed song's lane rates per record (`Song::instr_rates`), from its instrument's scope
    instr_rates: Vec<[u8; 5]>,
    speeds: Vec<[u8; 2]>,
    speed_at: std::collections::HashMap<(u8, u8), usize>,
    notes: super::Notes,
    /// the instruments whose control byte has been noted, once each
    flagged: std::collections::HashSet<u8>,
}

// What does not come across as it plays in SID-Wizard, in its composer's terms (the import page
// lists them, `super::Notes`).
const N_DETUNE: &str = "wave table detune rows: SIDbase has nowhere to put them";
const N_CTL2: &str = "instruments with the staccato hard restart (control bit 2): SIDbase has one hard restart";
const N_TRACKP: &str = "instruments whose pulse width follows the note (the pulse table's third column): SIDbase plays \
                        the same widths on every note";
const N_TRACKF: &str = "instruments whose cutoff follows the note (the filter table's third column): SIDbase plays the \
                        same cutoffs on every note";
const N_VIB0: &str = "vibratos of the ramp-in type (type 0): played at full depth from the start";
const N_VIB2: &str = "one-sided vibrato types (2 and 3): played centred";
const N_VIBDEPTH: &str = "vibratos deeper than SIDbase's Vibrato reaches: played at the widest swing it has";
const N_TEMPO_OUT: &str = "tempo effects outside what SIDbase's swing holds beside the song's groove (its base and \
                           up to 7 frames over)";
const N_PORTA0: &str = "portamento effects ($01/$02) before the voice's first note";
const N_CHORD: &str = "chord and arpeggio speed effects ($7x, $Cx, $07, $0C) on a note already sounding";
const N_POSITION: &str = "table positions ($09-$0B) on a row that starts no note: the programs playing go on as they were";
const N_OCTAVE: &str = "notes an instrument's octave shift pushes out of range: clamped into it";
const N_SYNCRING: &str = "note-column sync/ring toggles";
const N_RUNON: &str = "The pulse programs together take more room than SIDbase has for them, so each sweep goes on over the \
                       frame it rests for in SID-Wizard before the next";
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

impl<'a> Low<'a> {
    fn spd_ref(&mut self, hi: u8, lo: u8) -> u8 {
        // with bit 15 set an entry would be read as a rate worked out from the note
        let (hi, lo) = if hi & 0x80 != 0 { (0x7f, 0xff) } else { (hi, lo) };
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
    /// What a note started on this row does with the programs (player.asm STRTSND): they start over where
    /// the row selects an instrument (TABLRST), sets the program's position ($0A, $0B) or plays an
    /// instrument that does not ask for anything else (control bits 6 and 7), and run on otherwise.
    fn start(&self, si: u8, selects: bool, fx: Option<u8>) -> Start {
        // the light and the bare player start them over whatever the instrument says (PWRESETSW_ON, FILTRESETSW_ON)
        let ctl = if selects || matches!(self.c.player, 2 | 4) || self.c.rec(si).is_empty() { 0 } else { self.c.cell(si, 0) };
        let mut s = Start::default();
        // An instrument without a pulse program still stops the one before it as it is selected. One without a
        // filter program leaves the filter as it is, whatever the switch.
        for (switch, by, runs) in [(crate::cmds::NST_PULSE, self.has_pulse(si) || selects, ctl & 0x40 != 0 && fx != Some(0x0a)),
                                   (crate::cmds::NST_CUTOFF, self.filt_role(si) == Role::Drives, ctl & 0x80 != 0 && fx != Some(0x0b))] {
            if by {
                s.by |= switch;
                if runs {
                    s.on |= switch;
                }
            }
        }
        s
    }

    /// A wave program as its two lanes, waveform and pitch. Instruments that play the same one share both: the
    /// pair and not the waveform alone, for gt.rs `build_wave`'s reasons -- a wave re-point finds its pitch
    /// half through the instrument carrying the waveform lane.
    fn build_wave(&mut self, si: u8, wf_row: u8, chord: u8, arpspd: i32) -> Result<(usize, usize), String> {
        let ck = (si, wf_row, chord, arpspd);
        if let Some(&v) = self.wave_cache.get(&ck) { return Ok(v); }
        let (frames, lap, detunes) = self.c.wave_walk(si, wf_row, chord, arpspd);
        if detunes > 0 {
            self.notes.lost(N_DETUNE, detunes);
        }
        let (data, rep, speed) = folded(&frames.iter().map(|f| f.0).collect::<Vec<_>>(), lap);
        let wave = Lane::Steps { data, fixed: Vec::new(), rep, speed };
        let (pitch, rep, speed) = folded(&frames.iter().map(|f| (f.1, f.2)).collect::<Vec<_>>(), lap);
        let (data, fixed): (Vec<u8>, Vec<u8>) = pitch.into_iter().unzip();
        // a pitch lane that moves nothing is none
        let still = data.iter().chain(&fixed).all(|&x| x == 0);
        let pitch = if still { self.lanes[self.dummy].clone() } else { Lane::Steps { data, fixed, rep, speed } };
        for (what, lane) in [("waveform", &wave), ("pitch", &pitch)] {
            let Lane::Steps { data, .. } = lane else { continue };
            if data.len() > 255 {
                return Err(format!("instrument {si}'s {what} program takes {} steps, and a lane holds 255", data.len()));
            }
        }
        let pair = match self.wave_cache.values().find(|&&(w, p)| self.lanes[w] == wave && self.lanes[p] == pitch) {
            Some(&pair) => pair,
            None => {
                self.lanes.push(wave);
                let w = self.lanes.len() - 1;
                if !still {
                    self.lanes.push(pitch);
                }
                (w, if still { self.dummy } else { w + 1 })
            }
        };
        self.wave_cache.insert(ck, pair);
        Ok(pair)
    }

    /// The pulse (`at` $0a) or the filter ($0b) program from row `row`, one lane for all the instruments that play it.
    fn build_curve(&mut self, si: u8, at: usize, row: u8) -> usize {
        let lane = Lane::Curve(self.c.curve(si, at, row));
        match self.lanes.iter().position(|l| *l == lane) {
            Some(i) => i,
            None => { self.lanes.push(lane); self.lanes.len() - 1 }
        }
    }

    /// A slide to a note moves by its rate and the carry its compare left, so one more (PORTAUP, PORTADN).
    fn glide_rate(&self, vc: &Voice, par: u8) -> (u8, u8) {
        let note = (vc.note.unwrap_or(0) as i16 + vc.tr) as u8;
        let (hi, lo) = slide_rate(par, note, self.c.calc_slide).unwrap_or((0, 0));
        let [hi, lo] = (u16::from_be_bytes([hi, lo]) + 1).to_be_bytes();
        (hi, lo)
    }

    /// The Vibrato's rate and depth, as `Song::instr_vibrato` has them, for SID-Wizard's byte 5. `SETVIBR` makes a
    /// leg its low nibble's frames, and its step the slide rate of 8 x the high one at the note -- as deep in
    /// semitones wherever it plays, in the players that calculate it, and one step for every note in the
    /// others.
    fn vibrato(&mut self, b5: u8) -> [u8; 2] {
        let (amp, leg) = (b5 >> 4, (b5 & 0x0f).max(2));
        if amp == 0 {
            return [0; 2];
        }
        if self.c.calc_slide {
            return [leg | 0x80, self.depths[amp as usize]];
        }
        let (hi, lo) = slide_rate(amp * 8, 0, false).unwrap_or((0, 0));
        if hi != 0 {
            self.notes.changed(N_VIBDEPTH, 1);
        }
        [leg, if hi != 0 { 255 } else { lo }]
    }

    /// The Vibrato's delay for byte 6: `NORMVIB` counts it past 0 on every frame after the note's first, and ours
    /// on those where the wave table sets no pitch. The ramp-in type (0) has none.
    fn vib_delay(&self, k: &VKey, vibtype: u8) -> u8 {
        if vibtype == 0 {
            return 0;
        }
        let (fr, rep, _) = self.c.wave_walk(k.si, k.wrow, k.chord, k.arpspd);
        let pitch = |f: usize| {
            let (_, p, fixed) = fr[if f < fr.len() { f } else { rep + (f - rep) % (fr.len() - rep) }];
            (p, fixed)
        };
        (1..=(k.vib.1 & 0x7f) as usize + 1).filter(|&f| f > 1 && pitch(f) == pitch(f - 1)).count().min(127) as u8
    }

    fn variant(&mut self, k: VKey) -> Result<usize, String> {
        if let Some(&i) = self.variant_at.get(&k) { return Ok(i); }
        if self.c.rec(k.si).is_empty() { return Ok(0); }
        // properties of the instrument, not of the note: noted once per source instrument
        if self.flagged.insert(k.si) {
            // PWKEYBTRACK_ON, FILTKBTRACK_ON; $80-$8F in the filter's is its routing
            let pulse = !matches!(self.c.player, 1 | 2 | 4 | 5) && self.c.tracking(k.si, 0x0a).any(|t| t != 0);
            let filter = !matches!(self.c.player, 2 | 4 | 5) && self.c.tracking(k.si, 0x0b).any(|t| !matches!(t, 0 | 0x80..=0x8f));
            for (has, what) in [(self.c.cell(k.si, 0) & 0x04 != 0, N_CTL2), (pulse, N_TRACKP), (filter, N_TRACKF)] {
                if has {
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
        let pu = if self.has_pulse(k.si) { self.build_curve(k.si, 0x0a, k.prow) } else { self.dummy };
        let role = self.filt_role(k.si);
        let fl = if role == Role::Drives { self.build_curve(k.si, 0x0b, k.frow) } else { self.dummy };
        let p = di * 19;
        self.instruments[p + 3] = 0x01;  // bit0: arp offsets are from the base note, not stacked
        self.instruments[p + 4] = self.c.cell(k.si, 3);
        self.instruments[p + 5] = self.c.cell(k.si, 4);
        // No pulse width: SID-Wizard writes one only from a pulse table, and an instrument without one plays at
        // the width its voice has.
        // bit4/bit5 switch on the pulse/cutoff lane reads, bit1 takes the gate-off before a note away.
        //
        // SID-Wizard's control bits 0-1 are the frames its hard restart comes on, a mask over the two
        // before the note (HARDRST carries 2 on TICK_0 and 1 on TICK_1, and ISHARDR ANDs that with the
        // byte of the upcoming instrument): bit 1 two frames ahead, our Gate lead's default; bit 0 alone
        // one, a lead of its own; neither, and the gate never falls for the note. The players without
        // the types (HARDRESTYPES_ON, the normal's and the extra's) restart every note on both.
        let restart = if matches!(self.c.player, 0 | 3) { self.c.cell(k.si, 0) & 3 } else { 2 };
        if restart == 1 {
            self.instr_gt[di] = 1;
        }
        // Bit 7 puts the voice through the filter, as SID-Wizard's note start switches it (SWONFLT): on for an
        // instrument whose filter table runs, and for one whose table opens on $00, filtered and no more.
        self.instruments[p + 15] = (if pu != self.dummy { 0x10 } else { 0 })
            | (if fl != self.dummy { 0x20 } else { 0 })
            | (if restart == 0 { crate::song::INSTR_NO_GOFF } else { 0 })
            | (if role != Role::None_ { 0x80 } else { 0 });
        let vibtype = (self.c.cell(k.si, 0) >> 4) & 3;
        if k.vib.0 >= 0x10 {
            let [leg, depth] = self.vibrato(k.vib.0);
            self.instr_vibrato[di] = [leg, depth, self.vib_delay(&k, vibtype)];
            // Type 0 feeds byte 6 to INCVIBR as a per-frame depth increment, which has no
            // destination here; types 2 and 3 seed the phase to swing the note one way.
            for (has, what) in [(vibtype == 0, N_VIB0), (vibtype >= 2, N_VIB2)] {
                if has {
                    self.notes.changed(what, 1);
                }
            }
        }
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
        let mut tags: Vec<String> = Vec::new();
        let mut own = Voice { si: k.si, ..Default::default() };
        self.strike(&mut own);
        if k.chord != own.chord { tags.push(format!("ch{:02x}", k.chord)); }
        if k.arpspd != own.arpspd { tags.push(format!("as{:x}", k.arpspd)); }
        if k.vib != own.vib { tags.push("vib".into()); }
        if k.wrow != 0 { tags.push(format!("w{:x}", k.wrow)); }
        if k.prow != 0 { tags.push(format!("p{:x}", k.prow)); }
        if k.frow != 0 { tags.push(format!("f{:x}", k.frow)); }
        // an instrument's eight characters, filled out with dots, or its number where it has no name
        let name = self.c.insts[k.si as usize].as_ref().map_or("", |i| i.name.trim_end_matches(['\0', '.', ' ']).trim());
        let base = if name.is_empty() { format!("i{:02}", k.si) } else { name.to_string() };
        self.instr_names.push(if tags.is_empty() { base } else { format!("{base}+{}", tags.join("+")) });
        Ok(di)
    }
}

impl<'a> Low<'a> {
    /// What a note starts with, all of it its instrument's (player.asm STRTSND): whatever effects did to the
    /// voice before it is over.
    fn strike(&self, vc: &mut Voice) {
        let si = vc.si;
        vc.chord = if self.c.chords() { self.c.cell(si, 8).max(1) } else { 1 };
        vc.arpspd = if self.c.speeds() { (self.c.cell(si, 7) & 0x3f) as i32 } else { 0 };
        vc.vib = (self.c.cell(si, 5), self.c.cell(si, 6));
        vc.wrow = 0; vc.prow = 0; vc.frow = 0;
        vc.ad = self.c.cell(si, 3);
        vc.sr = self.c.cell(si, 4);
    }

    /// A small effect: high nibble picks the target, low nibble is the value. Returns the command that has it
    /// act here: on a struck note's row most are the note's own start instead (`struck`).
    fn apply_small(&mut self, vc: &mut Voice, fx: u8, struck: bool) -> Option<(u8, u8, u8)> {
        let (t, n) = (fx & 0xf0, fx & 0x0f);
        // a nibble goes into the instrument's byte, and only in the extra player into the register's
        let own = |s: &Self, at: usize, now: u8| if s.c.player == 3 { now } else { s.c.cell(vc.si, at) };
        match t {
            0x20 => vc.ad = (n << 4) | (own(self, 3, vc.ad) & 0x0f),
            0x30 => vc.ad = (own(self, 3, vc.ad) & 0xf0) | n,
            0x50 => vc.sr = (n << 4) | (own(self, 4, vc.sr) & 0x0f),
            0x60 => vc.sr = (own(self, 4, vc.sr) & 0xf0) | n,
            0x70 if !self.c.chords() => return None,
            0xc0 if !self.c.speeds() => return None,
            0x70 if struck => vc.chord = n.max(1),
            0x80 => vc.vib = ((n << 4) | (self.c.cell(vc.si, 5) & 0x0f), vc.vib.1),
            0x90 => vc.vib = ((vc.vib.0 & 0xf0) | n, vc.vib.1),
            0xc0 if struck => vc.arpspd = n as i32,
            0xa0 => return Some((CMD_VOLUME, n, 0)),
            _ => {
                // $4x waveform, $bx passband, $dx detune, $ex wave reg, $fx resonance, and $7x / $Cx on the
                // note sounding
                let what = if matches!(t, 0x70 | 0xc0) { Some(N_CHORD) } else { small_lost(t) };
                if let Some(what) = what {
                    self.notes.lost(what, 1);
                }
                return None;
            }
        }
        if struck { None } else { self.act(vc, t) }
    }

    /// The command that has the sounding note take what an effect of kind `t` just set.
    fn act(&mut self, vc: &Voice, t: u8) -> Option<(u8, u8, u8)> {
        match t {
            0x20 | 0x30 => Some((crate::cmds::AD, vc.ad, 0)),
            0x50 | 0x60 => Some((crate::cmds::SR, vc.sr, 0)),
            0x80 | 0x90 => {
                vc.note?;
                // (amplitude 0: one that moves nothing, where an empty effect command gives the note its
                // instrument's back)
                let [leg, depth] = self.vibrato(vc.vib.0);
                Some((crate::cmds::VIBSET, leg.max(2), depth))
            }
            _ => None,
        }
    }

    /// A big effect and its parameter byte. Returns a command, as `apply_small` does.
    fn apply_big(&mut self, vc: &mut Voice, fx: u8, par: u8, struck: bool) -> Option<(u8, u8, u8)> {
        match fx {
            0x03 => {
                vc.glide = Some(self.glide_rate(vc, par));
                None
            }
            0x05 => { vc.ad = par; if struck { None } else { self.act(vc, 0x20) } }
            0x06 => { vc.sr = par; if struck { None } else { self.act(vc, 0x50) } }
            0x07 if !self.c.chords() => None,
            0x0c if !self.c.speeds() => None,
            0x07 if struck => { vc.chord = par.max(1); None }
            0x08 => { vc.vib = (par, vc.vib.1); if struck { None } else { self.act(vc, 0x80) } }
            0x09 => { vc.wrow = par; None }  // BIGFX09/0A/0B take a row index (x3)
            0x0a => { vc.prow = par; None }
            0x0b => { vc.frow = par; None }
            0x0c if struck => { vc.arpspd = (par & 0x3f) as i32; None }
            0x07 | 0x0c => {
                self.notes.lost(N_CHORD, 1);
                None
            }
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
                    self.notes.lost(N_TEMPO_OUT, 1);
                    return None;
                };
                Some((CMD_SWING, (w & 0xff) as u8, (w >> 8) as u8))
            }
            0x01 | 0x02 => {
                // The pitch slide, at the rate the player computes from this row's note. A
                // parameter of 0 writes no slide in SID-Wizard, which is our reset.
                let Some(note) = vc.note else {
                    self.notes.lost(N_PORTA0, 1);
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
                if let Some(what) = big_lost(fx) {
                    self.notes.lost(what, 1);
                }
                None
            }
        }
    }

    /// One pattern -> (steps, cmds, note starts). `tr` is the placement's transpose: it is not applied
    /// to the steps -- the clip instance carries it -- but the slide rate depends on it, because
    /// DPITCH is the note after the transpose.
    fn lower_pattern(&mut self, n: u8, vc: &mut Voice, tr: i16)
        -> Result<(Vec<[i64; 4]>, Vec<[u8; 3]>, Vec<Start>), String>
    {
        let mut steps: Vec<[i64; 4]> = Vec::new();
        let mut cmds: Vec<[u8; 3]> = Vec::new();
        let mut starts: Vec<Start> = Vec::new();
        vc.tr = tr;
        let rows = ptn_rows(&self.c.ptns[n as usize].as_ref().unwrap().data);
        for (note, instr, fx, par) in rows {
            let mut glob: Option<(u8, u8, u8)> = None;
            let mut tie = false;
            // The player skips a number past its instruments, and the voice keeps the one it has.
            let selects = instr.is_some_and(|iv| (1..=0x3e).contains(&iv) && iv <= self.c.instcount);
            if let Some(iv) = instr {
                if selects {
                    vc.si = iv;
                } else if iv == 0x3f {
                    tie = true; // legato: new pitch, no re-trigger
                }
            }
            // A struck note starts from its instrument, and its row's effects are its own: the next one starts
            // over (STRTSND). On any other row an effect is the sounding note's.
            let noted = (1..=0x5f).contains(&note);
            let struck = noted && !tie && fx != Some(0x03) && vc.glide.is_none();
            if struck {
                self.strike(vc);
            }
            // The row's note is set before its effect runs, as SID-Wizard stores DPITCH (CLEGATO)
            // first: a slide on this row is rated from this note, not from the one before it.
            // The instrument's octave shift is added to the played note before the sequence
            // transpose (CLEGATO), so it folds into the step's pitch for free.
            let pitch = noted.then(|| {
                let o = if self.c.chords() { self.c.cell(vc.si, 9) } else { 0 };
                let oct = if o & 0x80 != 0 { o as i32 - 256 } else { o as i32 };
                ((note as i32 + oct) & 0xff).clamp(0, 255) as u8
            });
            let pitch = pitch.map(|p| {
                if (1..=0x5f).contains(&p) {
                    return p;
                }
                self.notes.changed(N_OCTAVE, 1);
                p.clamp(1, 0x5f)
            });
            if pitch.is_some() {
                vc.note = pitch;
            }
            if let Some(f) = instr.filter(|&iv| iv >= 0x40) {
                glob = self.apply_small(vc, f, struck).or(glob);
            }
            if let Some(f) = fx {
                let g = match f {
                    // a slide to the note, on a row without one: the next row's note is no slide for it
                    0x03 if !noted => None,
                    0x09..=0x0b if !struck => {
                        self.notes.lost(N_POSITION, 1);
                        None
                    }
                    0x00..=0x1f => self.apply_big(vc, f, par.unwrap_or(0), struck),
                    _ => self.apply_small(vc, f, struck),
                };
                glob = g.or(glob);
            }
            let mut step = [0i64; 4];
            let mut start = Start::default();
            if note == 0 {
                // no new note: hold
            } else if let Some(pitch) = pitch {
                // a note that strikes nothing plays on under the sounding one's copy of its instrument, or
                // names the instrument its row selects for the notes after it
                let di = match vc.di.filter(|_| !struck && !selects) {
                    Some(di) => di,
                    None => {
                        let mut as_is = vc.clone();
                        let of = if struck { &*vc } else { self.strike(&mut as_is); &as_is };
                        let key = VKey { si: of.si, chord: of.chord, arpspd: of.arpspd, vib: of.vib, wrow: of.wrow, prow: of.prow, frow: of.frow };
                        self.variant(key)?
                    }
                };
                vc.di = Some(di);
                // a slide's rate is a row of the speed table (both glide bits), a legato note over it
                let (flags, rate) = match vc.glide.take() {
                    _ if tie => (0x80, 0),
                    Some((hi, lo)) => (0x30, self.spd_ref(hi, lo)),
                    None => (0, 0),
                };
                step = [pitch as i64, flags, di as i64, rate as i64];
                if struck {
                    start = self.start(vc.si, selects, fx);
                    if (vc.ad, vc.sr) != (self.c.cell(vc.si, 3), self.c.cell(vc.si, 4)) {
                        glob = Some((CMD_ADSR, vc.ad, vc.sr));
                    }
                }
            } else if (0x60..=0x6f).contains(&note) {
                glob = self.apply_small(vc, 0x80 | (note & 0x0f), false).or(glob);
            } else if note == 0x78 {
                // makes the next note a slide, at the rate of the note it leaves
                vc.glide = Some(self.glide_rate(vc, DEFAULT_PORTA));
            } else if (0x79..=0x7c).contains(&note) {
                // note-column sync/ring toggle: no destination here
                self.notes.lost(N_SYNCRING, 1);
            } else if note == 0x7d {
                step = [0, 0x80, 0, 0]; // the gate on again, and nothing else
            } else if note == 0x7e {
                step = [0x60, 0, 0, 0]; // gate off
                // player.asm NGATEOF: nonzero gate-off pointers send the instrument's tables to a
                // release program, which our lanes never reach
                if !self.c.rec(vc.si).is_empty() && (0x0c..=0x0e).any(|o| self.c.cell(vc.si, o) != 0) {
                    self.notes.lost(N_GOFF, 1);
                }
            }
            steps.push(step);
            cmds.push(match glob { Some(g) => [g.0, g.1, g.2], None => [0, 0, 0] });
            starts.push(start);
        }
        Ok((steps, cmds, starts))
    }

    /// Lower each voice's own chain of patterns: the running state survives across a pattern
    /// boundary in SW, so a pattern must be lowered in the order its voice plays it. A pattern
    /// used by two voices with different incoming state lowers twice -- correctness over sharing.
    fn lower_song(&mut self) -> Result<Lowered, String> {
        let mut clips: Vec<Vec<[i64; 4]>> = Vec::new();
        let mut cmd_lanes: Vec<Vec<[u8; 3]>> = Vec::new();
        let mut starts: Vec<Vec<Start>> = Vec::new();
        let mut clip_of: std::collections::HashMap<(Vec<[i64; 4]>, Vec<[u8; 3]>, Vec<Start>), usize> = Default::default();
        let mut arr: Vec<Vec<(usize, u8, usize)>> = vec![Vec::new(), Vec::new(), Vec::new()];
        let ols = self.c.orderlists.clone();
        for v in 0..3 {
            let mut vc = Voice { chord: 1, ..Default::default() };
            let mut start = 0usize;
            for &(tr, n, vol) in &ols[v].0 {
                let (st, mut cd, sa) = self.lower_pattern(n, &mut vc, tr)?;
                if let Some(vl) = vol {
                    if !st.is_empty() { cd[0] = [CMD_VOLUME, vl, 0]; }
                }
                let key = (st.clone(), cd.clone(), sa.clone());
                let ci = *clip_of.entry(key).or_insert_with(|| {
                    clips.push(st.clone());
                    cmd_lanes.push(cd.clone());
                    starts.push(sa);
                    clips.len() - 1
                });
                arr[v].push((start, (tr & 0xff) as u8, ci));
                start += clips[ci].len();
            }
        }
        Ok((clips, cmd_lanes, starts, arr))
    }
}

/// The Note start commands (`cmds::NST`) that have every note start the programs as `starts` says, put on the
/// clips' steps; the ones a clip has no room for are returned, as events for the voices' automation lanes. A
/// clip puts the switches back before it ends, so it plays the same wherever it is moved. One that ends on such
/// a note cannot, and the clip after it sets them by its first note.
fn note_starts(clips: &[Vec<[i64; 4]>], cmds: &mut [Vec<[u8; 3]>], starts: &[Vec<Start>],
               arr: &[Vec<(usize, u8, usize)>]) -> Vec<Vec<[usize; 5]>> {
    use crate::cmds::NST;
    let used = starts.iter().flatten().fold(0, |u, s| u | s.on);
    let goes_by = |s: &Start| s.by & used != 0;
    // What each clip leaves running, and the step it can put that back on: one past its last note that goes by
    // the switches, with no command, and with an event if there is one, since a command alone begins one.
    let ends: Vec<(u8, Option<usize>)> = (0..clips.len()).map(|c| {
        let from = starts[c].iter().rposition(goes_by).map_or(0, |k| k + 1);
        let free = || (from..clips[c].len()).rev().filter(|&k| cmds[c][k][0] == 0);
        (starts[c].iter().fold(0, |on, s| on & !s.by | s.on), free().find(|&k| clips[c][k][0] != 0).or_else(|| free().next()))
    }).collect();
    // The clips that can come after one that does not, the song going round.
    let mut after = vec![false; clips.len()];
    for lane in arr {
        let mut on = false;
        for &(_, _, c) in lane.iter().chain(lane) {
            after[c] |= on;
            if starts[c].iter().any(goes_by) {
                on = ends[c].0 != 0 && ends[c].1.is_none();
            }
        }
    }
    let mut lanes: Vec<Vec<[usize; 5]>> = vec![Vec::new(); 4];
    for c in 0..clips.len() {
        // the programs left running, and the step after the last note that goes by the switches
        let (mut on, mut from) = (0, 0);
        for (k, s) in starts[c].iter().enumerate().filter(|(_, s)| goes_by(s)) {
            let to = on & !s.by | s.on;
            if to != on || (after[c] && from == 0) {
                let cmd = [NST, used, used & !to];
                // ahead of the note's own step where that has a command
                match (from..k + 1).rev().find(|&k| cmds[c][k][0] == 0) {
                    Some(k) => cmds[c][k] = cmd,
                    None => for (lane, at) in lanes.iter_mut().zip(arr) {
                        lane.extend(at.iter().filter(|p| p.2 == c).map(|p| p.0 + k)
                            .map(|t| [t & 0xff, t >> 8, cmd[0] as usize, cmd[1] as usize, cmd[2] as usize]));
                    },
                }
                on = to;
            }
            from = k + 1;
        }
        if let (true, Some(k)) = (on != 0, ends[c].1) {
            cmds[c][k] = [NST, used, used];
        }
    }
    for lane in &mut lanes {
        lane.sort_unstable_by_key(|e| e[0] | e[1] << 8);
    }
    lanes
}

/// Clips with the same steps and commands become one, numbered as the voices first play them.
fn share(clips: &mut Vec<Vec<[i64; 4]>>, cmds: &mut Vec<Vec<[u8; 3]>>, arr: &mut [Vec<(usize, u8, usize)>]) {
    let mut at: std::collections::HashMap<(Vec<[i64; 4]>, Vec<[u8; 3]>), usize> = Default::default();
    let to: Vec<usize> = std::mem::take(clips).into_iter().zip(std::mem::take(cmds)).map(|k| {
        *at.entry(k.clone()).or_insert_with(|| {
            clips.push(k.0);
            cmds.push(k.1);
            clips.len() - 1
        })
    }).collect();
    for p in arr.iter_mut().flatten() {
        p.2 = to[p.2];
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
        lanes: vec![Lane::Steps { data: Vec::new(), fixed: Vec::new(), rep: 0, speed: 0 }], dummy: 0,
        wave_cache: Default::default(),
        variants: Vec::new(), variant_at: Default::default(),
        instruments: vec![0; NUM_INSTRUMENTS * 19],
        instr_lanes: vec![Vec::new(); NUM_INSTRUMENTS],
        instr_vibrato: vec![[0; 3]; NUM_INSTRUMENTS],
        instr_gt: vec![0; NUM_INSTRUMENTS],
        depths: vib_depths(),
        instr_names: Vec::new(),
        instr_role: vec![None; NUM_INSTRUMENTS],
        instr_rates: vec![[0; 5]; NUM_INSTRUMENTS],
        speeds: Vec::new(), speed_at: Default::default(),
        notes: Default::default(), flagged: Default::default(),
    };
    // what holds for the whole song, first
    // (from $80 it is a subtune to go on in, which takes SUBTUNEJUMP_ON: the others loop to the start)
    if matches!(c.player, 0 | 3) && c.orderlists.iter().any(|(_, lp)| *lp >= 0x80) {
        lw.notes.changed("The orderlists go on in another subtune ($FF, then $80 and up), which is a song of its own \
                          in SIDbase: this one loops to its start", 0);
    }
    if c.orderlists.iter().any(|(_, lp)| (1..0x80).contains(lp)) {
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
    for i in 0..NUM_INSTRUMENTS {
        lw.instr_lanes[i] = vec![lw.dummy; 5];
    }
    let (mut clips, mut cmd_lanes, starts, mut arr) = lw.lower_song()?;
    if clips.is_empty() {
        return Err("no patterns are referenced by any sequence".into());
    }

    // a step and a command name a speed by a byte, from 1
    if lw.speeds.len() > 255 {
        return Err(format!("its slides move at {} different speeds, and a song holds 255", lw.speeds.len()));
    }

    // The Filter voice, which the owner voice's filter rule alone reads: the one with the most filtered notes.
    // Under SID-Wizard's own rule each instrument routes its voice and each program sets its pass band and its
    // resonance, so the song's are SID-Wizard's at the start, none.
    let filtered = |v: usize| {
        arr[v].iter().flat_map(|p| &clips[p.2])
            .filter(|st| !matches!(st[0], 0 | 0x60) && matches!(lw.instr_role.get(st[2] as usize), Some(Some(Role::Drives | Role::Routed))))
            .count()
    };
    let fvoice = (0..3).rev().max_by_key(|&v| filtered(v)).map_or(1, |v| v + 1);

    // SID-Wizard puts a voice through the filter by its instrument, and a filter table can set all three over it.
    // A song where every one does has them by its programs alone, as GoatTracker's do.
    let by_program = lw.lanes.iter().any(|l| matches!(l, Lane::Curve(c) if c.filter))
        && lw.lanes.iter().all(|l| !matches!(l, Lane::Curve(c) if c.filter && c.routes.iter().any(|&r| r == 0)))
        && !lw.instr_role.contains(&Some(Role::Routed));
    if by_program {
        (0..NUM_INSTRUMENTS).for_each(|i| lw.instruments[i * 19 + 15] &= 0x7f);
    }

    let automation = note_starts(&clips, &mut cmd_lanes, &starts, &arr);
    share(&mut clips, &mut cmd_lanes, &mut arr);

    if pulses(&mut lw.lanes).map(|c| c.packed()).sum::<usize>() > crate::pack3::CAP_POOL {
        pulses(&mut lw.lanes).for_each(Curve::run_on);
        lw.notes.changed(N_RUNON, 0);
    }
    let pool: Vec<Value> = lw.lanes.iter().map(Lane::json).collect();
    let notes = std::mem::take(&mut lw.notes);
    let mut out = json!({
        "version": crate::song::SAVE_VERSION,
        "params": {
            "origin": crate::song::ORIGIN_SW,
            // the origin's own window, the gate off and the pulse waiting for the note, but in the extra player
            // the pulse runs through it (PULSEALWAYS_ON)
            "hr_window": if c.player == 3 { 3 } else { 1 },
            "volume": 15, "filter": 0, "speed": c.song_speed, "swing": c.song_swing,
            "barlength": 4, "filter_voice": fvoice, "tunestart": 0, "tunelength": 0,
            "tunerestart": 0, "constant": 0,
            "multispeed": 1,
        },
        "instruments": lw.instruments,
        "instr_vibrato": lw.instr_vibrato,
        "instr_gt": lw.instr_gt,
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
    if by_program {
        out["params"]["filter_law"] = json!(3);
    }
    if automation.iter().any(|lane| !lane.is_empty()) {
        out["automation"] = json!(automation);
    }
    Ok((out, notes))
}
