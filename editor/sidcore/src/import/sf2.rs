//! SID Factory II (driver 11) import.
//!
//! The container half reads the block chain, driver tables, orderlists, sequences, used
//! instruments and the tempo program; the table walkers and the lowering follow.
//!
//! Addresses here are the C64 addresses the file's own pointers use, not offsets into `img`;
//! `gb`/`gw` do the one subtraction.

/// Everything the container half decides.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct Container {
    pub driver: u8,
    /// name -> [addr, cols, rows]
    pub tables: std::collections::BTreeMap<String, [u16; 3]>,
    pub track_count: u8,
    pub seq_count: u8,
    pub ol_addr: Vec<u16>,
    pub seq_addr: Vec<u16>,
    /// per track: ([(transpose, sequence)], loop offset)
    pub orderlists: Vec<(Vec<(i16, u8)>, u8)>,
    /// orderlist reference order, not sorted: the dense renumbering downstream is this order
    pub used_seq: Vec<u8>,
    /// keyed by sequence number as a string, as JSON object keys are
    pub seq_events: std::collections::BTreeMap<String, Vec<u8>>,
    /// sorted, and its index is the remapped instrument number
    pub used_instr: Vec<u8>,
    pub song_speed: u32,
    pub song_swing: u32,
    pub tempo_prog: Vec<u32>,
    /// the composer's name for each INSTRUMENTS row, by SF2 instrument number; "" where none
    pub instr_names: Vec<String>,
}

pub struct Reader<'a> {
    img: &'a [u8],
    top: u16,
}

impl<'a> Reader<'a> {
    fn gb(&self, a: u16) -> u8 {
        self.img[(a - self.top) as usize]
    }
    fn gw(&self, a: u16) -> u16 {
        self.gb(a) as u16 | ((self.gb(a + 1) as u16) << 8)
    }
    /// The descriptor strings: 1..=0x1a are letters, everything else is the byte itself.
    fn dstr(&self, mut a: u16) -> (String, u16) {
        let mut s = String::new();
        loop {
            let b = self.gb(a);
            a += 1;
            if b == 0 {
                break;
            }
            s.push(if (1..=0x1a).contains(&b) { (b'A' + b - 1) as char } else { b as char });
        }
        (s, a)
    }
}

pub fn parse(raw: &[u8]) -> Result<Container, String> {
    if raw.len() < 4 {
        return Err("not an SF2 file (too short)".into());
    }
    let top = raw[0] as u16 | ((raw[1] as u16) << 8);
    let r = Reader { img: &raw[2..], top };
    if r.gw(top) != 0x1337 {
        return Err("not an SF2 file ($1337 magic missing)".into());
    }

    let mut blocks: std::collections::BTreeMap<u8, (u16, u8)> = std::collections::BTreeMap::new();
    let mut ba = top + 2;
    while r.gb(ba) != 0xff {
        blocks.insert(r.gb(ba), (ba + 2, r.gb(ba + 1)));
        ba += 2 + r.gb(ba + 1) as u16;
    }
    let block = |n: u8| blocks.get(&n).copied().ok_or(format!("no block {n}"));

    let mut a = block(1)?.0 + 3;
    a = r.dstr(a).1 + 4;
    let driver = r.gb(a);
    if driver != 11 {
        return Err(format!("driver {driver}, only 11 supported"));
    }

    let mut tables = std::collections::BTreeMap::new();
    let mut instr_table_id = None;
    let (body, size) = block(3)?;
    let mut a = body;
    while a < body + size as u16 && r.gb(a) != 0xff {
        let id = r.gb(a + 1);
        a += 3;
        let (nm, na) = r.dstr(a);
        if nm == "INSTRUMENTS" {
            instr_table_id = Some(id);
        }
        a = na + 2 + 3;
        tables.insert(nm, [r.gw(a), r.gw(a + 2), r.gw(a + 4)]);
        a += 7;
    }
    // Column-major: val(row, col) = addr + col * rows + row.
    let cm = |name: &str, row: u16, col: u16| -> u8 {
        let t = tables[name];
        r.gb(t[0] + col * t[2] + row)
    };

    let mut a = block(5)?.0;
    let tc = r.gb(a);
    a += 1;
    let (olp_lo, olp_hi) = (r.gw(a), r.gw(a + 2));
    a += 4;
    let sc = r.gb(a);
    a += 1;
    let (seqp_lo, seqp_hi) = (r.gw(a), r.gw(a + 2));
    let ol_addr: Vec<u16> =
        (0..tc as u16).map(|i| r.gb(olp_lo + i) as u16 | ((r.gb(olp_hi + i) as u16) << 8)).collect();
    let seq_addr: Vec<u16> =
        (0..sc as u16).map(|i| r.gb(seqp_lo + i) as u16 | ((r.gb(seqp_hi + i) as u16) << 8)).collect();

    let decode_ol = |ad: u16| -> (Vec<(i16, u8)>, u8) {
        let (mut entries, mut cur_t, mut i, mut loopoff) = (Vec::new(), 0i16, ad, 0u8);
        loop {
            let v = r.gb(i);
            i += 1;
            if v == 0xff {
                loopoff = r.gb(i);
                break;
            }
            if v == 0xfe {
                break;
            }
            if v >= 0x80 {
                cur_t = (v & 0x7f) as i16 - 0x20;
            } else {
                entries.push((cur_t, v));
            }
        }
        (entries, loopoff)
    };
    let orderlists: Vec<(Vec<(i16, u8)>, u8)> = ol_addr.iter().map(|&ad| decode_ol(ad)).collect();

    let mut used_seq: Vec<u8> = Vec::new();
    for (ents, _) in &orderlists {
        for &(_, s) in ents {
            if !used_seq.contains(&s) {
                used_seq.push(s);
            }
        }
    }

    // The 400-byte bail is a cap, not a terminator: a sequence without its $7f stops here too,
    // one byte past the cap.
    let seq_events = |ad: u16| -> Vec<u8> {
        let (mut b, mut i) = (Vec::new(), ad);
        loop {
            let v = r.gb(i);
            i += 1;
            b.push(v);
            if v == 0x7f || b.len() > 400 {
                break;
            }
        }
        b
    };

    let mut used_instr: Vec<u8> = Vec::new();
    for &s in &used_seq {
        for v in seq_events(seq_addr[s as usize]) {
            if (0xa0..=0xbf).contains(&v) && !used_instr.contains(&(v & 0x1f)) {
                used_instr.push(v & 0x1f);
            }
        }
    }
    used_instr.sort_unstable();

    // The TEMPO table is a program: one entry a tick, value N meaning an N+1 frame tick, $7f the
    // wrap marker. Our base is the minimum over the initial program and every Td-reachable one,
    // so each program is a pure swing word at that shared base.
    let tempo_prog_at = |row: u16| -> Vec<u32> {
        let mut prog = Vec::new();
        for rr in row..64 {
            let v = cm("TEMPO", rr, 0);
            if v == 0x7f {
                break;
            }
            prog.push(v as u32 + 1);
        }
        prog
    };
    let swing_word = |prog: &[u32], base: u32| -> Option<u32> {
        if prog.is_empty() || prog.len() > 4 {
            return None;
        }
        let offs: Vec<i64> = prog.iter().map(|&v| v as i64 - base as i64).collect();
        if offs.iter().any(|&o| !(0..=7).contains(&o)) {
            return None;
        }
        Some(((prog.len() as u32) << 12)
            | offs.iter().enumerate().map(|(i, &o)| (o as u32) << (3 * i)).sum::<u32>())
    };
    let mut td_rows: Vec<u16> = Vec::new();
    for &s in &used_seq {
        for v in seq_events(seq_addr[s as usize]) {
            if (0xc0..=0xff).contains(&v) {
                let c = (v & 0x3f) as u16;
                if cm("COMMANDS", c, 0) & 0x0f == 0x0d {
                    let row = cm("COMMANDS", c, 2) as u16;
                    if !td_rows.contains(&row) {
                        td_rows.push(row);
                    }
                }
            }
        }
    }
    let prog = tempo_prog_at(0);
    let (song_speed, song_swing, tempo_prog) = if prog.is_empty() {
        (6, 0, Vec::new())
    } else {
        let mut cands = vec![prog.clone()];
        cands.extend(td_rows.iter().map(|&row| tempo_prog_at(row)));
        let base = cands.iter().filter(|p| !p.is_empty()).flat_map(|p| p.iter()).copied().min().unwrap();
        match swing_word(&prog, base) {
            Some(w) => (base, w, prog),
            None => {
                // The initial program does not fit at the shared base: fall back to its own
                // minimum, or an average when even that overflows, and let the Td's warn.
                let base = *prog.iter().min().unwrap();
                match swing_word(&prog, base) {
                    Some(w) => (base, if prog.len() == 1 { 0 } else { w }, prog),
                    None => {
                        // banker's rounding: 2.5 -> 2, not 3
                        let (sum, n) = (prog.iter().sum::<u32>() as f64, prog.len() as f64);
                        let avg = bankers_round(sum / n);
                        (avg.max(1), 0, prog)
                    }
                }
            }
        }
    };

    let events: std::collections::BTreeMap<String, Vec<u8>> =
        used_seq.iter().map(|&s| (s.to_string(), seq_events(seq_addr[s as usize]))).collect();

    Ok(Container {
        driver,
        tables,
        track_count: tc,
        seq_count: sc,
        ol_addr,
        seq_addr,
        orderlists,
        seq_events: events,
        used_seq,
        used_instr,
        song_speed,
        song_swing,
        tempo_prog,
        instr_names: instr_table_id.map_or_else(Vec::new, |id| table_text(raw, top, id)),
    })
}

/// One table's row names as SidFactory II's editor shows them (text layer 0), from the auxiliary
/// data it saves past the music and points to from the word at $0ffb: records of a type byte, a
/// version word and a size word, type 4 the table text and type 0 the end. A file without it, or
/// with one that cannot be read to the end, has no names -- a name never fails an import.
fn table_text(raw: &[u8], top: u16, table_id: u8) -> Vec<String> {
    let b = |a: usize| raw.get(a.checked_sub(top as usize)? + 2).copied();
    let w = |a: usize| Some(b(a)? as usize | (b(a + 1)? as usize) << 8);
    let read = || -> Option<Vec<String>> {
        // 0, a file saved without aux data, is below every load address `b` can read
        let mut p = w(0x0ffb)?;
        loop {
            let (kind, ver, size) = (b(p)?, w(p + 1)?, w(p + 3)?);
            p += 5;
            if kind == 0 {
                return None;
            }
            if kind == 4 && (ver == 1 || ver == 2) {
                let mut q = p + 1;
                for _ in 0..b(p)? {
                    let id = w(q)? | w(q + 2)? << 16;
                    q += 4;
                    // version 1 is version 2 with one layer and no layer count
                    let layers = if ver == 1 {
                        1
                    } else {
                        let l = w(q)?;
                        q += 2;
                        l
                    };
                    let mut first = None;
                    for _ in 0..layers {
                        let count = w(q)?;
                        q += 2;
                        let mut names = Vec::new();
                        for _ in 0..count {
                            let len = b(q)? as usize;
                            let s: String = (0..len).map(|i| b(q + 1 + i).map(|c| c as char)).collect::<Option<_>>()?;
                            // a name typed over a longer one keeps the old one's tail behind a NUL
                            names.push(s.split('\0').next().unwrap_or("").trim().to_string());
                            q += 1 + len;
                        }
                        first.get_or_insert(names);
                    }
                    if id == table_id as usize {
                        return first;
                    }
                }
            }
            p += size;
        }
    };
    read().unwrap_or_default()
}

/// Round half to even, where Rust's `f64::round` is half away from zero. A 2-entry groove
/// averaging exactly x.5 is the case that separates them.
fn bankers_round(x: f64) -> u32 {
    let lo = x.floor();
    let frac = x - lo;
    let n = if frac > 0.5 {
        lo + 1.0
    } else if frac < 0.5 {
        lo
    } else if (lo as i64) % 2 == 0 {
        lo
    } else {
        lo + 1.0
    };
    n as u32
}

// ==== the four table walkers ====
//
// The traps all live here: a $7f jump is followed (routinely out of the program's own rows), a
// self-jump stops the walker rather than looping, falling through into rows already emitted is a
// loop back to where they started, and the pulse/filter row index is the driver's Y and wraps at
// 256.
//
// Reads past a table's last row are not clamped, on purpose: `cm` is address arithmetic, so WAVE
// row 260 reads PULSE's first bytes.

/// One row of a pulse/cutoff curve, in the editor's `CurveRow` JSON shape.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug, Clone)]
pub enum CurveRow {
    Set(u16),
    Ramp { d: i32, n: u32 },
}

impl CurveRow {
    fn ramp(&self) -> Option<(i32, u32)> {
        match self {
            CurveRow::Ramp { d, n } => Some((*d, *n)),
            CurveRow::Set(_) => None,
        }
    }
}

/// SF2's 12-bit pulse width / cutoff as our 8-bit lane value.
///
/// $7f is the packed flat table's loop marker, so it is nudged to $7e here rather than on the way
/// out of the packer: leaving it would have the editor pool keep $7f while the export carries
/// $7e, and the two walks would disagree by one step.
pub fn to_native_8(v12: u16) -> u8 {
    let v = ((v12 >> 4) & 0xff) as u8;
    if v == 0x7f { 0x7e } else { v }
}

/// An SF2 wave-table note column as (our pitch-lane value, absolute-note flag).
///
/// Driver 11 branches at $153e exactly three ways and the boundaries are the disassembly's:
/// `>= $81` is absolute, `$01-$80` relative, 0 keeps the voice's own frequency. $80 is therefore
/// relative, and the `AND #$7f` makes it an offset of 0 rather than 128. Returns the clamp flag
/// separately so the caller counts it rather than assuming it away.
pub fn map_note(nt: u8) -> (u8, u8, bool) {
    if nt >= 0x81 {
        let v = nt as u16 - 0x80 + NOTE_OFFSET;
        if v > 127 { (127, 1, true) } else { (v as u8, 1, false) }
    } else {
        (nt & 0x7f, 0, false)
    }
}

/// SF2's note index 0 is C-0; ours is one semitone below C-0, so C-0 is our index 1.
const NOTE_OFFSET: u16 = 1;

impl Container {
    fn cm(&self, r: &Reader, name: &str, row: u16, col: u16) -> u8 {
        let t = self.tables[name];
        r.gb(t[0] + col * t[2] + row)
    }
}

/// The WAVE walker: from row `widx`, following the $7f jump. Returns the rows actually played and
/// the index within them that a loop returns to, so a per-instrument lane can hold it
/// self-contained.
pub fn extract_wave_program(cm: &dyn Fn(&str, u16, u16) -> u8, widx: u16) -> (Vec<(u8, u8)>, usize) {
    let mut rows: Vec<(u8, u8)> = Vec::new();
    let mut seen: std::collections::HashMap<u16, usize> = std::collections::HashMap::new();
    let (mut r, mut hops) = (widx, 0);
    while rows.len() < 64 && hops < 64 {
        let wf = cm("WAVE", r, 0);
        let nt = cm("WAVE", r, 1);
        if wf == 0x7f {
            hops += 1;
            // A destination equal to the marker's own index makes the driver re-read $7f and
            // write it as a control byte; nothing authors that, so hold the last row.
            if nt as u16 == r {
                return (rows.clone(), rows.len().saturating_sub(1));
            }
            if let Some(&i) = seen.get(&(nt as u16)) {
                return (rows, i);
            }
            r = nt as u16;
            continue;
        }
        if let Some(&i) = seen.get(&r) {
            return (rows, i); // fell through into rows already emitted
        }
        seen.insert(r, rows.len());
        rows.push((wf, nt));
        r += 1;
    }
    (rows, 0)
}

/// The ARP walker: offsets from row `a`, and the row a `7X` jump returns to, relative to the
/// program's own start ($14b4-$14ba).
pub fn extract_arp(cm: &dyn Fn(&str, u16, u16) -> u8, a: u16) -> (Vec<u8>, usize) {
    let mut offs: Vec<u8> = Vec::new();
    let mut r = a;
    let mut rel = 0usize;
    while offs.len() < 32 {
        let v = cm("ARP", r, 0);
        if (0x70..=0x7f).contains(&v) {
            rel = (v & 0x0f) as usize;
            break;
        }
        offs.push(v);
        r += 1;
    }
    let plen = offs.len().max(1);
    if rel >= plen {
        rel = plen - 1;
    }
    (offs, rel)
}

/// The PULSE / FILTER walker, kept as the polyline the table already is.
///
/// An `0X` row adds its delta every frame for byte2+1 frames -- a linear ramp, not one step held
/// ($14ef-$1526 pulse, $1628-$1641 filter). An `8X` row latches once; PULSE's then dwells byte2
/// more frames, FILTER's packs resonance/routing into byte 2 and is one frame.
///
/// Returns (rows, repeat row, ctls, routing). For FILTER ctls is `(resonance << 4) | passband`
/// per row and routing the OR of the program's channel bits; for PULSE both are absent.
pub fn extract_curve(
    cm: &dyn Fn(&str, u16, u16) -> u8,
    table: &str,
    pidx: u16,
) -> (Vec<CurveRow>, usize, Option<Vec<u8>>, u8) {
    let (rows, rep, ctls, routing, _) = curve_walk(cm, table, pidx);
    (rows, rep, ctls, routing)
}

/// `extract_curve`, and how many of a filter program's rows came before its first set row and
/// took that row's control, which the import notes.
fn curve_walk(
    cm: &dyn Fn(&str, u16, u16) -> u8,
    table: &str,
    pidx: u16,
) -> (Vec<CurveRow>, usize, Option<Vec<u8>>, u8, u32) {
    let is_filter = table == "FILTER";
    let mut rows: Vec<CurveRow> = Vec::new();
    let mut ctls: Vec<Option<u8>> = Vec::new();
    let mut row_start: std::collections::HashMap<u16, usize> = std::collections::HashMap::new();
    let (mut r, mut hops, mut routing) = (pidx, 0, 0u8);
    let mut ctl: Option<u8> = None;
    // `None` = not yet decided, `Some(None)` = the self-jump's hold-last, `Some(Some(i))` = row i.
    let mut rep_row: Option<Option<usize>> = None;
    while rows.len() < 4096 && hops < 64 {
        let b0 = cm(table, r, 0);
        if b0 == 0x7f {
            hops += 1;
            let dest = cm(table, r, 2) as u16;
            if dest == r {
                rep_row = Some(None); // self-jump: the program stops
                break;
            }
            if let Some(&i) = row_start.get(&dest) {
                rep_row = Some(Some(i));
                break;
            }
            r = dest;
            continue;
        }
        if let Some(&i) = row_start.get(&r) {
            rep_row = Some(Some(i)); // fell into rows already emitted
            break;
        }
        let b1 = cm(table, r, 1);
        let b2 = cm(table, r, 2);
        row_start.insert(r, rows.len());
        let v12 = (((b0 & 0x0f) as u16) << 8) | b1 as u16;
        if b0 & 0x80 != 0 {
            if is_filter {
                let c = (b2 & 0xf0) | ((b0 >> 4) & 7);
                ctl = Some(c);
                routing |= b2 & 0x0f;
                rows.push(CurveRow::Set(v12));
                ctls.push(ctl);
            } else {
                rows.push(CurveRow::Set(v12));
                ctls.push(None);
                if b2 != 0 {
                    // the rest of its dwell, held
                    rows.push(CurveRow::Ramp { d: 0, n: b2 as u32 });
                    ctls.push(None);
                }
            }
        } else {
            // SF2 adds mod 4096; as a signed delta that is the same arithmetic. A cutoff delta is
            // scaled to the packer's 16-bit accumulator (its high byte is $d416).
            let mut d = if v12 >= 0x800 { v12 as i32 - 0x1000 } else { v12 as i32 };
            if is_filter {
                d <<= 4;
            }
            let mut n = b2 as u32 + 1;
            while n > 0 {
                let take = n.min(255); // a row's count is a byte
                rows.push(CurveRow::Ramp { d, n: take });
                ctls.push(ctl);
                n -= take;
            }
        }
        r = (r + 1) & 0xff;
    }
    if rows.is_empty() {
        rows.push(CurveRow::Set(0));
        ctls.push(None);
    }
    if rep_row == Some(None) {
        // A self-jump stops the walker and the value holds, so repeating the last row would keep
        // a ramp running for ever -- the stop is a zero ramp, which the packer parks.
        if let Some((d, _)) = rows.last().unwrap().ramp() {
            if d != 0 {
                rows.push(CurveRow::Ramp { d: 0, n: 1 });
                ctls.push(*ctls.last().unwrap());
            }
        }
    }
    let mut rep = match rep_row {
        Some(Some(i)) => i,
        _ => rows.len() - 1,
    };

    // Merge same-delta neighbours. The repeat row keeps its own row: it is the one destination a
    // jump lands on inside the emitted program, and the walk ends at the first jump back.
    let (mut mrows, mut mctls): (Vec<CurveRow>, Vec<Option<u8>>) = (Vec::new(), Vec::new());
    let mut remap = vec![0usize; rows.len()];
    for (i, (row, c)) in rows.iter().zip(ctls.iter()).enumerate() {
        remap[i] = mrows.len();
        let merged = match (row.ramp(), mrows.last().and_then(|l| l.ramp())) {
            (Some((d, n)), Some((ld, ln))) if i != rep && d == ld && *mctls.last().unwrap() == *c && ln + n <= 255 => {
                *mrows.last_mut().unwrap() = CurveRow::Ramp { d: ld, n: ln + n };
                remap[i] = mrows.len() - 1;
                true
            }
            _ => false,
        };
        if !merged {
            mrows.push(row.clone());
            mctls.push(*c);
        }
    }
    rep = remap[rep];

    if !is_filter {
        return (mrows, rep, None, 0, 0);
    }
    if mctls.iter().all(|c| c.is_none()) {
        // A program with no set row only moves the cutoff: the resonance, passband and channel
        // bits keep whatever ran before, which a lane says by carrying no ctl. Giving these 0
        // would switch the filter off.
        return (mrows, rep, Some(Vec::new()), routing, 0);
    }
    let first = mctls.iter().flatten().copied().next().unwrap_or(0);
    let unknown = mctls.iter().filter(|c| c.is_none()).count() as u32;
    let out = mctls.iter().map(|c| c.unwrap_or(first)).collect();
    (mrows, rep, Some(out), routing, unknown)
}

/// Everything the four walkers decide, over every row of every table, as one dump.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct WalkDump {
    pub wave: Vec<(Vec<(u8, u8)>, usize)>,
    pub arp: Vec<(Vec<u8>, usize)>,
    pub pulse: Vec<(Vec<CurveRow>, usize, Option<Vec<u8>>, u8)>,
    pub filter: Vec<(Vec<CurveRow>, usize, Option<Vec<u8>>, u8)>,
}

pub fn walk_all(raw: &[u8]) -> Result<WalkDump, String> {
    let c = parse(raw)?;
    let top = raw[0] as u16 | ((raw[1] as u16) << 8);
    let r = Reader { img: &raw[2..], top };
    let cm = |name: &str, row: u16, col: u16| c.cm(&r, name, row, col);
    Ok(WalkDump {
        wave: (0..256).map(|i| extract_wave_program(&cm, i)).collect(),
        arp: (0..256).map(|i| extract_arp(&cm, i)).collect(),
        pulse: (0..256).map(|i| extract_curve(&cm, "PULSE", i)).collect(),
        filter: (0..256).map(|i| extract_curve(&cm, "FILTER", i)).collect(),
    })
}

// ==== the lowering: command variants over independent lanes ====
//
// Each distinct (instrument, arp, vibrato, glide, pulse program, filter program, wave program)
// combination actually used becomes its own instrument slot, with pitch / waveform / pulse /
// cutoff wired to four independent lanes -- separate cursors, lengths and rates, which is what
// SF2's own tables do.

const NUM_INSTRUMENTS: usize = 64;
const CMD_VOLUME: u8 = crate::cmds::VOLUME;
const CMD_SWING: u8 = crate::cmds::SWING;
const CMD_ADSR: u8 = crate::cmds::ADSR;
const CMD_FX: u8 = crate::cmds::FX;
const CMD_RPT: u8 = crate::cmds::RPT;
const CMD_VIBSET: u8 = crate::cmds::VIBSET;
/// The rows that fill the voice's one effect slot (SF2's `$17aa,X`).
fn is_fx_row(t: u8) -> bool {
    t == CMD_FX || t == CMD_VIBSET
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
enum TableKind {
    Arp,
    Wave,
    Pulse,
    Filt,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
enum LaneKey {
    Table { kind: TableKind, start: usize, end: usize, repeat: usize, speed: u8 },
    /// A curve lane names its source program; its rows live in `curves`.
    Curve { filter: bool, idx: u16 },
}

/// The one effect a voice can be running. SF2 keeps one (`$17aa,X`), so each ends the others.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
enum Eff {
    Arp(u8, u8),
    Vib(u8, u8),
    Gld(u8),
}

/// The per-voice state a sequence is entered with. SF2 keeps all of it per voice, so a sequence
/// plays on in whatever state the one before it left -- clips are not containers.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug, Default)]
struct SeqState {
    si: u8,
    eff: Option<Eff>,
    isel: bool,
    adsr: Option<(u8, u8)>,
    adsr_hold: u8,
    prev_note: Option<u8>,
    fxv_on: bool,
    slide_on: bool,
    /// the sounding note's arpeggio is an ARP on its step, not its record's own
    arp_cmd: bool,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
struct VariantKey {
    si: u8,
    arp: Option<(u8, u8)>,
    /// played under an arpeggio an ARP gives it: the record walks the pulse through the window as
    /// under its own, and carries no program
    walk: bool,
    vib: Option<(u8, u8)>,
    gld: u8,
    pidx: Option<u8>,
    fidx: Option<u8>,
    widx: u8,
}

type CurveData = (Vec<CurveRow>, usize, Option<Vec<u8>>, u8);

/// The steps the tables the lanes are cut from hold between them. Each lane takes its own with it.
const STAGE: usize = 4096;

/// Everything the lowering accumulates.
pub struct Lowering<'a> {
    raw: &'a [u8],
    c: Container,
    // the four flat tables the wave/arp lanes carve windows out of, and their parallels
    arp_t: Vec<u8>,
    wave_t: Vec<u8>,
    pulse_t: Vec<u8>,
    filt_t: Vec<u8>,
    fixed_t: Vec<u8>,
    fctl_t: Vec<u8>,
    wt_cur: usize,
    lanes: Vec<LaneKey>,
    dummy: usize,
    curves: std::collections::HashMap<(bool, u16), CurveData>,
    wave_cache: std::collections::HashMap<(u8, bool), (usize, usize)>,
    wave_content: std::collections::HashMap<(Vec<(u8, u8)>, usize), (usize, usize)>,
    pitch_content: std::collections::HashMap<(Vec<(u8, u8)>, usize, u8), usize>,
    arp_cache: std::collections::HashMap<(u8, u8), usize>,
    arp_content: std::collections::HashMap<(Vec<u8>, usize, u8), usize>,
    pulse_cache: std::collections::HashMap<u8, usize>,
    filt_cache: std::collections::HashMap<u8, usize>,
    // the instrument slots
    variants: Vec<VariantKey>,
    variant_at: std::collections::HashMap<VariantKey, usize>,
    instruments: Vec<u8>,
    instr_lanes: Vec<Vec<usize>>,
    instr_glide: Vec<u8>,
    instr_vibrato: Vec<[u8; 3]>,
    instr_fidx: Vec<Option<u8>>,
    instr_fw: Vec<u8>,
    instr_gt: Vec<u8>,
    instr_names: Vec<String>,
    slot_si: Vec<u8>,
    cmd_rows: Vec<(u8, u8, u8)>,
    speeds: Vec<[u8; 2]>,
    speed_at: std::collections::HashMap<(u8, u8), usize>,
    pub n_repoint: usize,
    notes: super::Notes,
}

// What does not come across as it plays in SID Factory II, in its composer's terms (the import
// page lists them, `super::Notes`), counted per sequence as it is re-encoded from each state it
// is entered in.
const N_ADSR_LOST: &str = "T8/T9 on a step that has another command: SIDbase keeps one command a step, and the \
                           other one wins";
const N_SLIDE_LOST: &str = "slides SID Factory II ends on a tie or a new effect, on a step that already has a \
                            command: the slide runs on";
const N_TWO_CMDS: &str = "commands that met another on one step: SIDbase keeps one command a step, the last";
const N_TD: &str = "Td tempo programs SIDbase's swing cannot hold (more than 4 steps, or a step more than 7 \
                    frames over the song's base)";
const N_TB_CAP: &str = "Tb on a row without a note past SIDbase's 64 instruments";
const N_CAP: &str = "Tb past SIDbase's 64 instruments: those notes play their instrument's own wave program";
const N_FX_NOROW: &str = "T2/T3 on a row without a note: SID Factory II starts the effect on the note sounding, \
                          SIDbase on the next note";
const N_ARP_NOROW: &str = "T3 on a tie or a row without a note: the arpeggio starts on the note sounding, its first \
                           step a frame longer than in SID Factory II";
const N_TIE_VIB: &str = "tied notes opening a sequence under a vibrato: the note they tie from is another \
                         sequence's, so the vibrato is taken as ended";
const N_LEG_CLAMP: &str = "T1 vibratos with a leg past 127 frames play at 127, SIDbase's longest";
const N_NOTE_CLAMP: &str = "wave table rows with note column $ff: played at 127, the top of SIDbase's note range";
const N_CTL: &str = "filter program rows that move the cutoff before the program's first set row: given that \
                     row's resonance and pass band";

impl<'a> Lowering<'a> {
    fn reader(&self) -> Reader<'a> {
        let top = self.raw[0] as u16 | ((self.raw[1] as u16) << 8);
        Reader { img: &self.raw[2..], top }
    }
    fn cm(&self, name: &str, row: u16, col: u16) -> u8 {
        let t = self.c.tables[name];
        self.reader().gb(t[0] + col * t[2] + row)
    }
    fn ins(&self, si: u8, col: u16) -> u8 {
        self.cm("INSTRUMENTS", si as u16, col)
    }
    fn lane(&mut self, key: LaneKey) -> usize {
        match self.lanes.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                self.lanes.push(key);
                self.lanes.len() - 1
            }
        }
    }
    /// Room for a lane of `n` steps, and where it is.
    fn stage(&mut self, n: usize) -> Result<usize, String> {
        let rs = self.wt_cur;
        if rs + n + 1 > STAGE {
            return Err(format!("its wave and arpeggio programs take more than {STAGE} steps together"));
        }
        self.wt_cur = rs + n + 1;
        Ok(rs)
    }
    fn cmd_ref(&mut self, row: (u8, u8, u8)) -> Result<u8, String> {
        if let Some(i) = self.cmd_rows.iter().position(|r| *r == row) {
            return Ok(0xc0 + i as u8);
        }
        if self.cmd_rows.len() == 64 {
            return Err("more than 64 distinct commands (the $C0-$FF row index)".into());
        }
        self.cmd_rows.push(row);
        Ok(0xc0 + (self.cmd_rows.len() - 1) as u8)
    }
    /// The ARP playing a T3's (speed, row) arpeggio, or the empty ARP for None, as a step's
    /// command byte. None where it cannot be had -- its lane past the byte that names it, or the 64
    /// command rows full -- and the arpeggio then stays in the record (`VariantKey::arp`).
    fn arp_ref(&mut self, k: Option<(u8, u8)>) -> Result<Option<u8>, String> {
        let lane = match k {
            Some(k) => self.build_arp(k)?,
            None => 0,
        };
        let row = (crate::cmds::ARP, lane as u8, 0);
        if lane > 255 || (!self.cmd_rows.contains(&row) && self.cmd_rows.len() == 64) {
            return Ok(None);
        }
        self.cmd_ref(row).map(Some)
    }
    fn spd_ref(&mut self, hi: u8, lo: u8) -> u8 {
        if let Some(&i) = self.speed_at.get(&(hi, lo)) {
            return i as u8;
        }
        self.speeds.push([hi, lo]);
        self.speed_at.insert((hi, lo), self.speeds.len());
        self.speeds.len() as u8
    }

    /// SF2's T1 as the Vibrato's values: the leg L = xx + 1 (always following the note), the
    /// shift written as 120 - 8s, and no delay. Read out of the driver, not the docs: the depth
    /// is the low nibble ($12b1), the half swing is xx+1 frames so the full period is 2*(xx+1)
    /// ($12ba), and the phase starts mid-swing ($12bd).
    fn vib_entry(&mut self, vv: (u8, u8)) -> [u8; 3] {
        let (xx, yy) = vv;
        let mut leg = xx as u16 + 1;
        if leg > 127 {
            self.notes.changed(N_LEG_CLAMP, 0);
            leg = 127;
        }
        [leg as u8 | 0x80, 120u8.wrapping_sub(8 * (yy & 0x0f)), 0]
    }
}

/// SF2 T2: a 16-bit speed, of which $8000 exactly disables a running portamento. Our glide rate
/// is one 8-bit per-frame step, so the high byte is the closest same-direction analog.
fn conv_glide(speed16: u16) -> u8 {
    if speed16 == 0x8000 { 0 } else { (speed16 >> 8) as u8 }
}

impl<'a> Lowering<'a> {
    /// A wave-table index -> (waveform lane, the note column's pitch lane).
    fn build_wave(&mut self, widx: u8, osc_reset: bool) -> Result<(usize, usize), String> {
        if let Some(&v) = self.wave_cache.get(&(widx, osc_reset)) {
            return Ok(v);
        }
        let cm = |n: &str, r: u16, c: u16| self.cm(n, r, c);
        let (mut rows, mut rrep) = extract_wave_program(&cm, widx as u16);
        // SF2's trigger frame writes a waveform-less control byte at the note's own frequency and
        // runs row 0 on the next frame, so our row 0 is the trigger frame and SF2's rows sit one
        // down. A program holding the gate low from row 0 sounds for exactly the one frame SF2
        // gives it.
        rows.insert(0, (if osc_reset { 0x09 } else { 0x01 }, 0x00));
        rrep += 1; // every row shifted; the trigger frame is never looped back to
        let key = (rows.clone(), rrep);
        if !self.wave_content.contains_key(&key) {
            // Each column a lane of its own, as long as it has to be at a Speed of its own.
            let (wave, rep, speed) = folded(&rows.iter().map(|r| r.0).collect::<Vec<_>>(), rrep);
            let rs = self.stage(wave.len())?;
            self.wave_t[rs..rs + wave.len()].copy_from_slice(&wave);
            let wl = self.lane(LaneKey::Table {
                kind: TableKind::Wave, start: rs, end: rs + wave.len(), repeat: rs + rep, speed,
            });
            let notes: Vec<(u8, u8)> = rows.iter().map(|&(_, nt)| {
                let (v, fixed, clamped) = map_note(nt);
                if clamped {
                    self.notes.changed(N_NOTE_CLAMP, 1);
                }
                (v, fixed)
            }).collect();
            // An arp program that never transposes and never pins an absolute note does nothing:
            // the player walks it every frame to add zero.
            let inert = notes.iter().all(|&(v, f)| v == 0 && f == 0);
            let mut pl = self.dummy;
            if !inert {
                // The pitch lane is cached on its own content: two programs differing only in the
                // waveform column share a note column.
                let pk = folded(&notes, rrep);
                pl = match self.pitch_content.get(&pk) {
                    Some(&i) => i,
                    None => {
                        let rs = self.stage(pk.0.len())?;
                        for (k, &(v, fixed)) in pk.0.iter().enumerate() {
                            self.arp_t[rs + k] = v;
                            self.fixed_t[rs + k] = fixed;
                        }
                        let i = self.lane(LaneKey::Table {
                            kind: TableKind::Arp, start: rs, end: rs + pk.0.len(), repeat: rs + pk.1, speed: pk.2,
                        });
                        self.pitch_content.insert(pk, i);
                        i
                    }
                };
            }
            self.wave_content.insert(key.clone(), (wl, pl));
        }
        let v = self.wave_content[&key];
        self.wave_cache.insert((widx, osc_reset), v);
        Ok(v)
    }

    /// A T3 (speed, table row) -> a pitch lane on its own cursor and rate.
    fn build_arp(&mut self, key: (u8, u8)) -> Result<usize, String> {
        if let Some(&v) = self.arp_cache.get(&key) {
            return Ok(v);
        }
        let (xx, a) = key;
        let cm = |n: &str, r: u16, c: u16| self.cm(n, r, c);
        let (offs, rel) = extract_arp(&cm, a as u16);
        let plen = offs.len().max(1);
        let ck = (offs.clone(), rel, xx.min(15));
        if !self.arp_content.contains_key(&ck) {
            let rs = self.stage(plen)?;
            for (k, &o) in offs.iter().enumerate() {
                self.arp_t[rs + k] = o;
            }
            // The lane speed byte's high nibble is extra frames per row, so p1 maps straight on:
            // both mean "hold this row p1+1 frames" -- every row but the first, which driver 11
            // counts from p1 alone: 1st Frame Arp's SidFactory2 rule, an import's by its origin.
            let i = self.lane(LaneKey::Table {
                kind: TableKind::Arp, start: rs, end: rs + plen, repeat: rs + rel,
                speed: xx.min(15) << 4,
            });
            self.arp_content.insert(ck.clone(), i);
        }
        let v = self.arp_content[&ck];
        self.arp_cache.insert(key, v);
        Ok(v)
    }

    fn build_curve(&mut self, filter: bool, idx: u8) -> usize {
        let cache = if filter { &self.filt_cache } else { &self.pulse_cache };
        if let Some(&v) = cache.get(&idx) {
            return v;
        }
        let cm = |n: &str, r: u16, c: u16| self.cm(n, r, c);
        let (rows, rep, ctl, routing, unknown) = curve_walk(&cm, if filter { "FILTER" } else { "PULSE" }, idx as u16);
        if unknown > 0 {
            self.notes.changed(N_CTL, unknown);
        }
        self.curves.insert((filter, idx as u16), (rows, rep, ctl, routing));
        let i = self.lane(LaneKey::Curve { filter, idx: idx as u16 });
        if filter { self.filt_cache.insert(idx, i); } else { self.pulse_cache.insert(idx, i); }
        i
    }

    /// "Bass" for an SF2 instrument playing its own defaults, "Bass+flt09" for a slot that exists
    /// only because a command overrode one, and "i05" where the composer gave instrument 5 no name.
    /// The editor shows these, so an import with many slots stays readable as its sounds plus
    /// their command variants.
    fn variant_name(&self, k: &VariantKey) -> String {
        let mut tags: Vec<String> = Vec::new();
        if let Some((sp, row)) = k.arp {
            tags.push(format!("arp{row:02x}.{sp}"));
        } else if k.walk {
            tags.push("arp".into());
        }
        if k.vib.is_some() {
            tags.push("vib".into());
        }
        if k.gld != 0 {
            tags.push("gld".into());
        }
        if k.pidx != Some(self.ins(k.si, 4)) {
            tags.push(format!("pul{:02x}", k.pidx.unwrap_or(0)));
        }
        let base_f = if self.ins(k.si, 2) & 0x40 != 0 { Some(self.ins(k.si, 3)) } else { None };
        if k.fidx != base_f {
            tags.push(format!("flt{:02x}", k.fidx.unwrap_or(0)));
        }
        if k.widx != self.ins(k.si, 5) {
            tags.push(format!("wav{:02x}", k.widx));
        }
        let base = match self.c.instr_names.get(k.si as usize) {
            Some(nm) if !nm.is_empty() => nm.clone(),
            _ => format!("i{:02}", k.si),
        };
        if tags.is_empty() { base } else { format!("{base}+{}", tags.join("+")) }
    }

    fn variant(&mut self, k: VariantKey) -> Result<usize, String> {
        if let Some(&i) = self.variant_at.get(&k) {
            return Ok(i);
        }
        let di = self.variants.len();
        if di >= NUM_INSTRUMENTS {
            // Cap reached. The Tb wave-program override is the cheapest to shed: fold back onto
            // the base combination, which usually already exists. Only a genuine excess of base
            // combinations still fails loudly.
            let base_widx = self.ins(k.si, 5);
            if k.widx != base_widx {
                self.notes.changed(N_CAP, 1);
                return self.variant(VariantKey { widx: base_widx, ..k });
            }
            return Err(format!(
                "too many distinct (instrument,arp,vibrato,glide,pulse,filter) base combinations \
                 in use ({} > {NUM_INSTRUMENTS} instrument slots)", di + 1));
        }
        self.variants.push(k);
        self.variant_at.insert(k, di);
        let (wl, wpl) = self.build_wave(k.widx, self.ins(k.si, 2) & 0x10 != 0)?;
        // Driver 11 runs both pitch programs and neither replaces the other: the wave table's note
        // column wins on every row it has one, and the T3 arpeggio speaks on the rows where col1
        // is 0. So the note column keeps slot 0 and the arpeggio takes a slot of its own.
        let pitch = wpl;
        let arp = match k.arp { Some(a) => self.build_arp(a)?, None => self.dummy };
        let pl = match k.pidx { Some(p) => self.build_curve(false, p), None => self.dummy };
        let fl = match k.fidx { Some(f) => self.build_curve(true, f), None => self.dummy };
        let p = di * 19;
        self.instruments[p + 3] = 0x01;
        self.instruments[p + 4] = self.ins(k.si, 0);
        self.instruments[p + 5] = self.ins(k.si, 1);
        self.instruments[p + 8] = 0x08;
        let f = self.ins(k.si, 2);
        // bit4/bit5 switch on the pulse/cutoff lane reads; bit6 is our disable-hard-restart, the
        // inverse of SF2's $80; bit7 is "the instrument routes the filter" (SF2's $20, applied at
        // every note init on the sticky nibble); bit2 says a T3 arpeggio runs on this variant --
        // its own, or an ARP's on the note's step -- and driver 11 then walks the pulse through the
        // next note's gate-off window.
        self.instruments[p + 15] = (if k.pidx.is_some() { 0x10 } else { 0 })
            | (if k.fidx.is_some() { 0x20 } else { 0 })
            | (if f & 0x80 != 0 { 0 } else { 0x40 })
            | (if f & 0x20 != 0 { 0x80 } else { 0 })
            | (if k.arp.is_some() || k.walk { 0x04 } else { 0 });
        if let Some(vv) = k.vib {
            self.instr_vibrato[di] = self.vib_entry(vv);
        }
        self.instr_glide[di] = k.gld;
        self.instr_fidx[di] = k.fidx;
        self.instr_fw[di] = if f & 0x10 != 0 { 0x09 } else { 0x01 }; // = the wave lane's row 0
        self.instr_gt[di] = 2;
        self.slot_si.push(k.si);
        self.instr_lanes[di] = vec![pitch, wl, pl, fl, self.dummy, arp];
        let nm = self.variant_name(&k);
        self.instr_names.push(nm);
        Ok(di)
    }
}

/// Driver 11 dispatches a T1 on a row without a note onto the sounding note, which the Vibrato
/// command reproduces.
const DELAYED_VIB_FX: bool = true;

impl<'a> Lowering<'a> {
    fn reset_overrides(&self, si: u8) -> (Option<u8>, Option<u8>, u8) {
        (Some(self.ins(si, 4)),
         if self.ins(si, 2) & 0x40 != 0 { Some(self.ins(si, 3)) } else { None },
         self.ins(si, 5))
    }

    /// A row without a note: an active Ta/Tb/Tc override is a re-point on that step, one command
    /// per step (the dispatch runs last, so a select on the same row keeps it pending).
    fn flush_repoint(
        &mut self, ovr: &Ovr, si: u8, pidx: Option<u8>, fidx: Option<u8>, widx: u8,
        arp: Option<(u8, u8)>, walk: bool, vib: Option<(u8, u8)>, gld: u8,
    ) -> Result<Vec<u8>, String> {
        let mut rows: Vec<(u8, u8, u8)> = Vec::new();
        if ovr.filt {
            let l = match fidx { Some(f) => self.build_curve(true, f), None => self.dummy };
            rows.push((CMD_RPT, 3, l as u8));
        }
        if ovr.pulse {
            let l = match pidx { Some(p) => self.build_curve(false, p), None => self.dummy };
            rows.push((CMD_RPT, 2, l as u8));
        }
        if ovr.wave {
            // A record must carry the wave lane (pack3 places a re-point's wave program through
            // the record that names it); at the 64-slot cap the variant folds back to the base
            // program and the re-point has no lane to name -- dropped, counted.
            let di = self.variant(VariantKey { si, arp, walk, vib, gld, pidx, fidx, widx })?;
            let wl = self.build_wave(widx, self.ins(si, 2) & 0x10 != 0)?.0;
            if self.instr_lanes[di][1] == wl {
                rows.push((CMD_RPT, 1, wl as u8));
            } else {
                self.notes.lost(N_TB_CAP, 1);
            }
        }
        if rows.len() > 1 {
            self.notes.lost(N_TWO_CMDS, rows.len() as u32 - 1);
        }
        self.n_repoint += rows.len();
        match rows.last() {
            Some(&r) => Ok(vec![self.cmd_ref(r)?]),
            None => Ok(Vec::new()),
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Ovr {
    pulse: bool,
    filt: bool,
    wave: bool,
}

impl<'a> Lowering<'a> {
    /// One sequence re-encoded from the state the placement before it left. Returns the byte
    /// stream and the state for the next placement.
    ///
    /// `base_only` is a seeding pass that reserves a slot for every note's base (no-command-
    /// override) combination before any override does, so overrides can only fill leftover slots
    /// and never starve a base variant -- the fold-back at the cap needs the base to exist.
    fn reenc(&mut self, bb: &[u8], base_only: bool, st0: SeqState) -> Result<(Vec<u8>, SeqState), String> {
        let mut out: Vec<u8> = Vec::new();
        let mut si = st0.si;
        let mut last: Option<usize> = None;
        // SF2 runs one effect per voice (`$17aa,X`), so each of T0-T3 ends whichever was running.
        let mut eff = st0.eff;
        let mut eff_row: Option<&'static str> = None; // a T1-T3 on this row: it runs after the trigger
        let mut isel = st0.isel; // an instrument byte since the last trigger ($1795 bit 7)
        let mut legato = false;  // this row's duration byte carries SF2's tie flag ($90-$9f)
        let mut prev_note = st0.prev_note;
        let mut fxv_on = st0.fxv_on;
        let mut slide_on = st0.slide_on;
        let mut arp_cmd = st0.arp_cmd;
        let mut step_fx: Option<(u8, u8, u8)> = None;
        let mut adsr = st0.adsr;
        let mut adsr_hold = st0.adsr_hold;
        let mut row_adsr: Option<(u8, u8, u8)> = None;
        let mut pend_global: Vec<(u8, u8, u8)> = Vec::new();
        // Ta/Tb/Tc are one-shot cursor writes at the row they sit on; the next note's trigger
        // re-seats the instrument's own indices.
        let (mut pidx, mut fidx, mut widx) = self.reset_overrides(si);
        let mut ovr = Ovr::default();

        for &v in bb {
            if v == 0x7f {
                break;
            }
            if (0xc0..=0xff).contains(&v) {
                let c = (v & 0x3f) as u16;
                let t = self.cm("COMMANDS", c, 0) & 0x0f;
                let p1 = self.cm("COMMANDS", c, 1);
                let p2 = self.cm("COMMANDS", c, 2);
                if t == 0x00 {
                    // T0 slide: it runs from this row, so it is parked with the globals and lands
                    // on this step's command seat. CALCSPEED's bit 7 must stay clear.
                    let raw = ((p1 as u32) << 8) | p2 as u32;
                    let sl = if raw >= 0x8000 { raw as i32 - 0x10000 } else { raw as i32 };
                    let mag = sl.unsigned_abs().min(0x7fff);
                    if mag == 0 {
                        pend_global.push((CMD_FX, 0, 0)); // the running slide stops -- GT's `000`
                    } else {
                        let s = self.spd_ref((mag >> 8) as u8, (mag & 0xff) as u8);
                        pend_global.push((CMD_FX, if sl > 0 { 1 } else { 2 }, s));
                    }
                    eff = None; // the slide is type 1: it ends the other three
                    fxv_on = false;
                }
                if t == 0x03 {
                    // a negative speed byte is the driver's "effect off" ($1285 BMI -> $133d)
                    eff = if p1 & 0x80 != 0 { None } else { Some(Eff::Arp(p1, p2)) };
                    eff_row = Some("T3");
                }
                if t == 0x01 {
                    eff = Some(Eff::Vib(p1, p2));
                    eff_row = Some("T1");
                }
                if t == 0x02 {
                    let g = conv_glide(((p1 as u16) << 8) | p2 as u16);
                    eff = if g != 0 { Some(Eff::Gld(g)) } else { None };
                    eff_row = Some("T2");
                }
                if t == 0x0c { pidx = Some(p2); ovr.pulse = true; }
                if t == 0x0a { fidx = Some(p2); ovr.filt = true; }
                if t == 0x0b { widx = p2; ovr.wave = true; }
                if t == 0x08 { row_adsr = Some((8, p1, p2)); }
                if t == 0x09 { row_adsr = Some((9, p1, p2)); }
                // Globals act where the driver reads them, so they are parked here and flushed
                // before the next event byte -- note, rest or tie alike.
                if t == 0x0e { pend_global.push((CMD_VOLUME, p2 & 0x0f, 0)); }
                if t == 0x0d {
                    let prog = self.tempo_prog_at(p2 as u16);
                    match swing_word_of(&prog, self.c.song_speed) {
                        Some(w) => pend_global.push((CMD_SWING, (w & 0xff) as u8, (w >> 8) as u8)),
                        None if !base_only => self.notes.lost(N_TD, 1), // the swing word cannot hold it
                        None => {}
                    }
                }
                continue;
            }
            if (0xa0..=0xbf).contains(&v) {
                si = v & 0x1f;
                isel = true;
                // instrument-level defaults: pulse auto-starts from byte 4 unconditionally, filter
                // from byte 3 only behind flag $40, wave is byte 5. A live Tc/Ta/Tb still wins.
                if !ovr.pulse { pidx = Some(self.ins(si, 4)); }
                if !ovr.filt {
                    fidx = if self.ins(si, 2) & 0x40 != 0 { Some(self.ins(si, 3)) } else { None };
                }
                if !ovr.wave { widx = self.ins(si, 5); }
                continue;
            }
            if (0x80..=0x9f).contains(&v) {
                legato = v >= 0x90;
                out.push(v);
                continue;
            }
            let fx = |e: Option<Eff>| -> (Option<(u8, u8)>, Option<(u8, u8)>, u8) {
                match e {
                    Some(Eff::Arp(a, b)) => (Some((a, b)), None, 0),
                    Some(Eff::Vib(a, b)) => (None, Some((a, b)), 0),
                    Some(Eff::Gld(g)) => (None, None, g),
                    None => (None, None, 0),
                }
            };
            if v == 0x00 || v == 0x7e {
                // The effect runs on: the driver dispatches this row's command without touching
                // the type, so one that starts here starts on the sounding note. A vibrato is written
                // as the Vibrato command on this step and an arpeggio as an ARP; a portamento has
                // no such form (it is the instrument's), so it is counted, and it ends a running one.
                if eff_row == Some("T1") && DELAYED_VIB_FX {
                    let e = fx(eff).1.unwrap();
                    let r = self.vib_cmd(e);
                    pend_global.push(r);
                    fxv_on = true;
                } else if eff_row.is_some() {
                    if fxv_on {
                        pend_global.push((CMD_FX, 0, 0));
                        fxv_on = false;
                    }
                    if slide_on && pend_global.is_empty() && row_adsr.is_none() {
                        pend_global.push((CMD_FX, 0, 0)); // the new type ends a running slide
                    } else if slide_on && !base_only && (row_adsr.is_some() || !pend_global.iter().any(|r| is_fx_row(r.0))) {
                        self.notes.lost(N_SLIDE_LOST, 1); // the command already on the step wins
                    }
                }
                let a = match row_adsr {
                    Some(av) => self.adsr_now(av, &mut adsr, &mut adsr_hold, base_only)?,
                    None => Vec::new(),
                };
                if !base_only {
                    let mut g = self.flush_global(&mut pend_global, &mut slide_on, &mut step_fx)?;
                    let (ka, kv, kg) = fx(eff);
                    let walk = arp_cmd && ka.is_some();
                    let rp = self.flush_repoint(&ovr, si, pidx, fidx, widx, if walk { None } else { ka }, walk, kv, kg)?;
                    if !g.is_empty() && !rp.is_empty() {
                        self.notes.lost(N_TWO_CMDS, 1);
                    }
                    g.extend(rp);
                    if !a.is_empty() && !g.is_empty() {
                        self.notes.lost(N_ADSR_LOST, 1); // the later command wins the step
                    }
                    // A T3 here gives the sounding note its arpeggio as an ARP on this step, and a T3
                    // off, a T1 or a T2 takes off one an ARP gave it. A step with a command already
                    // keeps that one, and the arpeggio changes with the next note.
                    let want = match eff_row {
                        Some("T3") => match ka {
                            Some(k) => Some(Some(k)),
                            None if arp_cmd => Some(None),
                            None => None,
                        },
                        Some(_) if arp_cmd => Some(None),
                        _ => None,
                    };
                    let placed = match want {
                        Some(k) if a.is_empty() && g.is_empty() => self.arp_ref(k)?.map(|c| (c, k.is_some())),
                        _ => None,
                    };
                    if let Some((c, on)) = placed {
                        g.push(c);
                        arp_cmd = on;
                    }
                    let arp_here = eff_row == Some("T3") && placed.is_some();
                    if arp_here && ka.is_some() {
                        self.notes.changed(N_ARP_NOROW, 1);
                    } else if eff_row.is_some() && !arp_here && !(eff_row == Some("T1") && DELAYED_VIB_FX) {
                        self.notes.changed(N_FX_NOROW, 1);
                    }
                    out.extend(a);
                    out.extend(g);
                }
                eff_row = None;
                legato = false;
                row_adsr = None;
                step_fx = None;
                out.push(v);
                (pidx, fidx, widx) = self.reset_overrides(si);
                ovr = Ovr::default();
                continue;
            }
            // The trigger clears the effect before this row's command runs: always under a pending
            // select, otherwise unless it is a portamento or an arpeggio. A tied note does not
            // trigger, and drops a vibrato only if its pitch moved ($15b7-$15c2).
            if eff_row.is_none() {
                if legato {
                    if slide_on && Some(v) != prev_note {
                        if pend_global.is_empty() && row_adsr.is_none() {
                            pend_global.push((CMD_FX, 0, 0)); // $15a3-$15c2 clears a running slide too
                        } else if !base_only && (row_adsr.is_some() || !pend_global.iter().any(|r| is_fx_row(r.0))) {
                            self.notes.lost(N_SLIDE_LOST, 1);
                        }
                    }
                    if matches!(eff, Some(Eff::Vib(..))) && Some(v) != prev_note {
                        eff = None;
                        if prev_note.is_none() && !base_only {
                            self.notes.changed(N_TIE_VIB, 1);
                        }
                        // a tie does not re-init the voice, so a running command has to be told
                        if fxv_on {
                            pend_global.push((CMD_FX, 0, 0));
                            fxv_on = false;
                        }
                    }
                } else if isel || matches!(eff, Some(Eff::Vib(..))) {
                    eff = None;
                }
            }
            if matches!(eff_row, Some("T2") | Some("T3"))
                && legato && fxv_on && pend_global.is_empty() && row_adsr.is_none()
            {
                pend_global.push((CMD_FX, 0, 0));
                fxv_on = false;
            }
            if eff_row.is_some() && legato && slide_on && pend_global.is_empty() && row_adsr.is_none() {
                // A T1 ends a slide by starting the vibrato: driver 11 seeds the phase on the
                // command, a fresh start, where `000` would resume the instrument's.
                if eff_row == Some("T1") {
                    let e = fx(eff).1.unwrap();
                    let r = self.vib_cmd(e);
                    pend_global.push(r);
                    fxv_on = true;
                } else {
                    pend_global.push((CMD_FX, 0, 0));
                }
            } else if eff_row.is_some() && legato && slide_on && !base_only
                && (row_adsr.is_some() || !pend_global.iter().any(|r| is_fx_row(r.0)))
            {
                self.notes.lost(N_SLIDE_LOST, 1);
            }
            let a;
            if legato {
                a = match row_adsr {
                    Some(av) => self.adsr_now(av, &mut adsr, &mut adsr_hold, base_only)?,
                    None => Vec::new(),
                };
            } else {
                if isel && adsr_hold == 9 {
                    adsr = None;
                    adsr_hold = 0; // the select reloads the base
                }
                if let Some(ra) = row_adsr {
                    if ra.0 == 9 {
                        adsr = Some((ra.1, ra.2));
                        adsr_hold = 9;
                    }
                }
                // CMD_ADSR applies to one trigger, so it is re-emitted per note. An override
                // restating the instrument's own AD/SR is a no-op and would still spend the byte.
                let na = match row_adsr { Some(ra) => Some((ra.1, ra.2)), None => adsr };
                a = match na {
                    Some(p) if !base_only && p != (self.ins(si, 0), self.ins(si, 1)) => {
                        vec![self.cmd_ref((CMD_ADSR, p.0, p.1))?]
                    }
                    _ => Vec::new(),
                };
            }
            let (ka, kv, kg) = fx(eff);
            if base_only {
                // an arpeggio plays from an ARP on the note's step, so the slot to seed is the record
                // without one
                let bw = self.ins(si, 5);
                self.variant(VariantKey { si, arp: None, walk: ka.is_some(), vib: kv, gld: kg, pidx, fidx, widx: bw })?;
            } else {
                let mut g = self.flush_global(&mut pend_global, &mut slide_on, &mut step_fx)?;
                // An arpeggio is an ARP on the step of the note it plays on: a note that triggers
                // under one gets its own, whether this row's T3 started it or it runs on, and a tie
                // -- which runs no note init -- one where this row's T3 changes it or takes it off,
                // or a T1 or T2 takes off one an ARP gave. A step with a command already keeps the
                // arpeggio in the record.
                let want = if !legato {
                    ka.map(Some)
                } else {
                    match eff_row {
                        Some("T3") => match ka {
                            Some(k) => Some(Some(k)),
                            None if arp_cmd => Some(None),
                            None => None,
                        },
                        Some(_) if arp_cmd => Some(None),
                        _ => None,
                    }
                };
                let placed = match want {
                    Some(k) if a.is_empty() && g.is_empty() => self.arp_ref(k)?.map(|c| (c, k.is_some())),
                    _ => None,
                };
                let by_cmd = match placed {
                    Some((_, on)) => on,
                    None => legato && arp_cmd && ka.is_some(),
                };
                if legato && eff_row == Some("T3") && ka.is_some() && placed.is_some() {
                    self.notes.changed(N_ARP_NOROW, 1);
                }
                let var = self.variant(VariantKey {
                    si, arp: if by_cmd { None } else { ka }, walk: by_cmd, vib: kv, gld: kg, pidx, fidx, widx,
                })?;
                if Some(var) != last {
                    if var < 16 {
                        out.push(0xa0 + var as u8);
                    } else {
                        out.push(0xb0);
                        out.push(var as u8);
                    }
                    last = Some(var);
                }
                if let Some((c, _)) = placed {
                    g.push(c);
                }
                if !a.is_empty() && !g.is_empty() {
                    self.notes.lost(N_ADSR_LOST, 1); // the later command wins the step
                }
                out.extend(a);
                out.extend(g);
                arp_cmd = by_cmd;
            }
            out.push(v + NOTE_OFFSET as u8);
            (pidx, fidx, widx) = self.reset_overrides(si); // Ta/Tb/Tc were this note's alone
            ovr = Ovr::default();
            if !legato {
                // the note init reloads ins_fx; this step's command runs after
                slide_on = matches!(step_fx, Some((CMD_FX, 1, _)) | Some((CMD_FX, 2, _)));
                isel = false; // the trigger consumed the select ($11a1)
                fxv_on = false;
            }
            prev_note = Some(v);
            eff_row = None;
            legato = false;
            row_adsr = None;
            step_fx = None;
        }
        out.push(0x7f);
        Ok((out, SeqState { si, eff, isel, adsr, adsr_hold, prev_note, fxv_on, slide_on, arp_cmd }))
    }

    fn vib_cmd(&mut self, vv: (u8, u8)) -> (u8, u8, u8) {
        let v = self.vib_entry(vv);
        (CMD_VIBSET, v[0], v[1])
    }

    /// A row that does not trigger: a CMD_ADSR on this step, which player3 dispatches on the tick
    /// frame of a hold, a gate-off or a tie, and the next note's init restores.
    fn adsr_now(
        &mut self, av: (u8, u8, u8), adsr: &mut Option<(u8, u8)>, adsr_hold: &mut u8, base_only: bool,
    ) -> Result<Vec<u8>, String> {
        if av.0 == 9 {
            *adsr = Some((av.1, av.2));
            *adsr_hold = 9;
        }
        if base_only {
            return Ok(Vec::new());
        }
        Ok(vec![self.cmd_ref((CMD_ADSR, av.1, av.2))?])
    }

    /// One command byte per step is all the lane holds; a step carrying two globals keeps the
    /// last, where the driver would run both.
    fn flush_global(
        &mut self, pend: &mut Vec<(u8, u8, u8)>, slide_on: &mut bool,
        step_fx: &mut Option<(u8, u8, u8)>,
    ) -> Result<Vec<u8>, String> {
        if pend.is_empty() {
            return Ok(Vec::new());
        }
        let row = *pend.last().unwrap();
        if is_fx_row(row.0) {
            *slide_on = row.0 == CMD_FX && (row.1 == 1 || row.1 == 2);
            *step_fx = Some(row);
        }
        // a copy of the one kept is not lost: a tie can end a slide and a vibrato with one reset
        let lost = pend[..pend.len() - 1].iter().filter(|&&r| r != row).count() as u32;
        if lost > 0 {
            self.notes.lost(N_TWO_CMDS, lost);
        }
        pend.clear();
        Ok(vec![self.cmd_ref(row)?])
    }

    fn tempo_prog_at(&self, row: u16) -> Vec<u32> {
        let mut prog = Vec::new();
        for rr in row..64 {
            let v = self.cm("TEMPO", rr, 0);
            if v == 0x7f {
                break;
            }
            prog.push(v as u32 + 1);
        }
        prog
    }
}

/// The packed swing word for `prog` at `base`, or None if it does not fit.
fn swing_word_of(prog: &[u32], base: u32) -> Option<u32> {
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

type EncMap = std::collections::HashMap<(u8, SeqState), (Vec<u8>, SeqState)>;

impl<'a> Lowering<'a> {
    /// Each voice's orderlist walked in order, every placement re-encoded from the state the one
    /// before it left. A sequence entered from two different states is two encodings; identical
    /// encodings share one sequence.
    fn walk(&mut self, base_only: bool) -> Result<(EncMap, Vec<Vec<(u8, SeqState)>>), String> {
        let mut enc: EncMap = std::collections::HashMap::new();
        let mut place: Vec<Vec<(u8, SeqState)>> = Vec::new();
        let orderlists = self.c.orderlists.clone();
        let seq_addr = self.c.seq_addr.clone();
        for (ents, _) in &orderlists {
            let mut st = SeqState::default();
            let mut row = Vec::new();
            for &(_, s) in ents {
                let key = (s, st);
                if !enc.contains_key(&key) {
                    let bb = self.seq_events(seq_addr[s as usize]);
                    let got = self.reenc(&bb, base_only, st)?;
                    enc.insert(key, got);
                }
                st = enc[&key].1;
                row.push(key);
            }
            place.push(row);
        }
        Ok((enc, place))
    }

    fn seq_events(&self, ad: u16) -> Vec<u8> {
        let r = self.reader();
        let (mut b, mut i) = (Vec::new(), ad);
        loop {
            let v = r.gb(i);
            i += 1;
            b.push(v);
            if v == 0x7f || b.len() > 400 {
                break;
            }
        }
        b
    }

    /// Two variant keys can lower to the same slot -- distinct pulse indices whose rows happen to
    /// match, an arp restating the wave program's note column. The key cannot see that; the
    /// lowered record can. Merging keeps the instrument list as short as the timbre actually is.
    fn merge_slots(&mut self, seqs: &mut [Vec<u8>]) -> usize {
        let nvar = self.variants.len();
        let mut sig: std::collections::HashMap<(Vec<u8>, Vec<usize>, u8, [u8; 3]), usize> =
            std::collections::HashMap::new();
        let mut remap = vec![0usize; nvar];
        for di in 0..nvar {
            let k = (self.instruments[di * 19..(di + 1) * 19].to_vec(), self.instr_lanes[di].clone(),
                     self.instr_glide[di], self.instr_vibrato[di]);
            let n = sig.len();
            remap[di] = *sig.entry(k).or_insert(n);
        }
        if sig.len() == nvar {
            return self.instr_names.len();
        }
        let n_new = sig.len();
        let mut new_i = vec![0u8; NUM_INSTRUMENTS * 19];
        // The default row is four entries, not six: a slot no variant lands on keeps it, which is
        // why the emitted `instr_lanes` is ragged.
        let mut new_l = vec![vec![0usize; 4]; NUM_INSTRUMENTS];
        let mut new_g = vec![0u8; NUM_INSTRUMENTS];
        let mut new_v = vec![[0u8; 3]; NUM_INSTRUMENTS];
        let mut new_fw = vec![0u8; NUM_INSTRUMENTS];
        let mut new_gt = vec![0u8; NUM_INSTRUMENTS];
        let mut new_f: Vec<Option<u8>> = vec![None; NUM_INSTRUMENTS];
        let mut new_n: Vec<Option<String>> = vec![None; n_new];
        let mut new_si: Vec<Option<u8>> = vec![None; n_new];
        for di in 0..nvar {
            let ni = remap[di];
            new_i[ni * 19..(ni + 1) * 19].copy_from_slice(&self.instruments[di * 19..(di + 1) * 19]);
            new_l[ni] = self.instr_lanes[di].clone();
            new_g[ni] = self.instr_glide[di];
            new_v[ni] = self.instr_vibrato[di];
            new_fw[ni] = self.instr_fw[di];
            new_gt[ni] = self.instr_gt[di];
            if new_si[ni].is_none() {
                new_si[ni] = Some(self.slot_si[di]);
            }
            // merged slots share a filter lane by construction, so either source fidx votes alike
            if new_n[ni].is_none() {
                new_n[ni] = Some(self.instr_names[di].clone());
                new_f[ni] = self.instr_fidx[di];
            }
        }
        self.instruments = new_i;
        self.instr_lanes = new_l;
        self.instr_glide = new_g;
        self.instr_vibrato = new_v;
        self.instr_fw = new_fw;
        self.instr_gt = new_gt;
        self.instr_fidx = new_f;
        self.instr_names = new_n.into_iter().map(|n| n.unwrap()).collect();
        self.slot_si = new_si.into_iter().map(|n| n.unwrap()).collect();
        for s in seqs.iter_mut() {
            *s = remap_seq(s, &remap);
        }
        self.instr_names.len()
    }
}

/// Rewrite a sequence's instrument selects through the merge's remap, dropping a select the merge
/// has made redundant.
fn remap_seq(s: &[u8], remap: &[usize]) -> Vec<u8> {
    let (mut o, mut i, mut last): (Vec<u8>, usize, Option<usize>) = (Vec::new(), 0, None);
    while i < s.len() {
        let v = s[i];
        i += 1;
        let nv = if v == 0xb0 {
            let n = remap[s[i] as usize];
            i += 1;
            n
        } else if (0xa0..=0xaf).contains(&v) {
            remap[(v - 0xa0) as usize]
        } else {
            o.push(v);
            continue;
        };
        if Some(nv) == last {
            continue; // the merge can make a select redundant
        }
        if nv < 16 {
            o.push(0xa0 + nv as u8);
        } else {
            o.push(0xb0);
            o.push(nv as u8);
        }
        last = Some(nv);
    }
    o
}

use super::folded;
use serde_json::{json, Value};

impl<'a> Lowering<'a> {
    fn lane_json(&self, li: usize) -> Value {
        if li == self.dummy {
            // no program in this slot -> the empty lane the editor shows a "+" on
            return json!({"start":0,"end":0,"repeat":0,"speed":0,"len":0,"data":[]});
        }
        match self.lanes[li] {
            LaneKey::Curve { filter, idx } => {
                // A curve lane is its rows -- `data` cannot describe one (one byte a step has
                // neither the 12 bits nor the room), so it stays empty and `repeat` is a row index.
                let (rows, rep_row, ctls, routing) = &self.curves[&(filter, idx)];
                let mut d = json!({"start":0, "end": rows.len().saturating_sub(1),
                                   "repeat": rep_row, "speed":0, "len": rows.len(),
                                   "data": [], "rows": rows});
                if let Some(c) = ctls {
                    if !c.is_empty() {
                        d["ctl"] = json!(c);
                    }
                }
                if *routing != 0 {
                    d["routing"] = json!(routing);
                }
                d
            }
            LaneKey::Table { kind, start, end, repeat, speed } => {
                // A pool Lane owns its data, so trim the flat table to the lane's own reachable
                // rows and rebase the window. `end` is the editor's inclusive last-played column.
                let src = match kind {
                    TableKind::Arp => &self.arp_t,
                    TableKind::Wave => &self.wave_t,
                    TableKind::Pulse => &self.pulse_t,
                    TableKind::Filt => &self.filt_t,
                };
                let hi = end - 1;
                let lo = start.min(repeat);
                let mut d = json!({"start": start - lo, "end": hi - lo, "repeat": repeat - lo,
                                   "speed": speed, "len": hi - lo + 1,
                                   "data": &src[lo..=hi]});
                if kind == TableKind::Arp {
                    let fx = &self.fixed_t[lo..=hi];
                    if fx.iter().any(|&x| x != 0) {
                        d["fixed"] = json!(fx); // absolute-note rows (SF2's drum idiom)
                    }
                }
                if kind == TableKind::Filt {
                    let fc = &self.fctl_t[lo..=hi];
                    if fc.iter().any(|&x| x != 0) {
                        d["ctl"] = json!(fc);
                    }
                }
                d
            }
        }
    }

    /// Our re-encoded stream -> explicit editor steps plus the parallel command lane. Duration is
    /// persistent in SF2: a $8X byte sets the length for every following note until the next one.
    fn unpack(&self, bb: &[u8]) -> (Vec<[i64; 4]>, Vec<[u8; 3]>) {
        let mut steps: Vec<[i64; 4]> = Vec::new();
        let mut cmds: Vec<[u8; 3]> = Vec::new();
        let (mut ci, mut dur, mut tie, mut i) = (0u8, 1usize, false, 0usize);
        let mut pend: Option<(u8, u8, u8)> = None;
        let mut prevn: Option<u8> = None;
        while i < bb.len() {
            let v = bb[i];
            i += 1;
            if v == 0x7f {
                break;
            }
            if v >= 0xc0 {
                pend = Some(self.cmd_rows[(v - 0xc0) as usize]); // applies to the step it precedes
                continue;
            }
            if v == 0xb0 {
                ci = bb[i];
                i += 1;
                continue;
            }
            if (0xa0..=0xaf).contains(&v) {
                ci = v - 0xa0;
                continue;
            }
            if (0x80..=0x9f).contains(&v) {
                dur = (v & 0x0f) as usize + 1;
                tie = v & 0x10 != 0;
                continue;
            }
            if v == 0x00 {
                steps.push([0x60, 0, 0, 0]); // note off -> gate off
            } else if v == 0x7e {
                // the driver raises the gate mask and triggers nothing -- the key-on step
                steps.push([0, 0x80, 0, 0]);
            } else {
                // A tie to a different note also raises the gate; the same note leaves the mask
                // alone. At a sequence's first note the previous one is unknown and the bit is
                // set, which differs from SF2 only on a same-note tie over a closed gate.
                //
                // No glide flag ($10) although the instrument is a glide variant: a T2 on a
                // triggering note still triggers in driver 11, where player3's $10 is a legato
                // glide with no re-attack.
                let keyon = if tie && Some(v) != prevn { 0x01 } else { 0 };
                steps.push([v as i64, (if tie { 0x80 } else { 0 }) | keyon, ci as i64, 0]);
                prevn = Some(v);
            }
            cmds.push(match pend { Some(p) => [p.0, p.1, p.2], None => [0, 0, 0] });
            pend = None;
            // The tie bit belongs to the one event after it: the driver counts it in when the
            // duration byte is read and clears it after the row executes.
            tie = false;
            for _ in 1..dur {
                steps.push([0, 0, 0, 0]);
                cmds.push([0, 0, 0]);
            }
        }
        if steps.is_empty() {
            (vec![[0, 0, 0, 0]], vec![[0, 0, 0]])
        } else {
            (steps, cmds)
        }
    }

    /// A program's opening set row = (passband, res/routing).
    fn first_set_row(&self, fidx: u8) -> Option<(u8, u8)> {
        let mut r = fidx as u16;
        while r - (fidx as u16) < 64 {
            let b0 = self.cm("FILTER", r, 0);
            if b0 == 0x7f {
                break;
            }
            if b0 & 0x80 != 0 {
                return Some(((b0 >> 4) & 7, self.cm("FILTER", r, 2)));
            }
            r += 1;
        }
        None
    }
}

impl<'a> Lowering<'a> {
    fn lanes_data_of(&self, li: usize) -> Vec<u8> {
        if li == self.dummy {
            return Vec::new();
        }
        match self.lanes[li] {
            LaneKey::Curve { .. } => Vec::new(), // a curve has no flat-table bytes to scan
            LaneKey::Table { kind, start, end, repeat, .. } => {
                let src = match kind {
                    TableKind::Arp => &self.arp_t,
                    TableKind::Wave => &self.wave_t,
                    TableKind::Pulse => &self.pulse_t,
                    TableKind::Filt => &self.filt_t,
                };
                src[start.min(repeat)..end].to_vec()
            }
        }
    }

    /// Walk WAVE from row 0 the way an untriggered voice does. The driver clears every voice's
    /// wave cursor to 0 and the walker free-runs whether or not a note triggers, so a voice that
    /// has not entered sits on whatever that program settles to: gate shut, but a live oscillator
    /// at the program's last note. Composers lean on it.
    fn park_state(&self) -> Option<(u8, u8)> {
        let mut seen: std::collections::HashSet<u16> = std::collections::HashSet::new();
        let (mut r, mut hops) = (0u16, 0);
        let mut last = None;
        while hops < 64 && seen.len() < 64 {
            let w = self.cm("WAVE", r, 0);
            let n = self.cm("WAVE", r, 1);
            if w == 0x7f {
                hops += 1;
                if n as u16 == r || seen.contains(&(n as u16)) {
                    break;
                }
                r = n as u16;
                continue;
            }
            if seen.contains(&r) {
                break;
            }
            seen.insert(r);
            last = Some((w, n));
            r += 1;
        }
        last
    }
}

/// Import a driver-11 SidFactory2 file as a v3 editor SaveFile, and what did not come across as
/// it plays in SID Factory II.
pub fn import(raw: &[u8]) -> Result<(Value, super::Notes), String> {
    let c = parse(raw)?;
    let mut lw = Lowering {
        raw, c,
        arp_t: vec![0; STAGE], wave_t: vec![0; STAGE], pulse_t: vec![0; STAGE], filt_t: vec![0; STAGE],
        fixed_t: vec![0; STAGE], fctl_t: vec![0; STAGE],
        wt_cur: 1,
        lanes: Vec::new(), dummy: 0,
        curves: Default::default(),
        wave_cache: Default::default(), wave_content: Default::default(),
        pitch_content: Default::default(), arp_cache: Default::default(),
        arp_content: Default::default(), pulse_cache: Default::default(),
        filt_cache: Default::default(),
        variants: Vec::new(), variant_at: Default::default(),
        instruments: vec![0; NUM_INSTRUMENTS * 19],
        instr_lanes: vec![Vec::new(); NUM_INSTRUMENTS],
        instr_glide: vec![0; NUM_INSTRUMENTS],
        instr_vibrato: vec![[0u8; 3]; NUM_INSTRUMENTS],
        instr_fidx: vec![None; NUM_INSTRUMENTS],
        instr_fw: vec![0; NUM_INSTRUMENTS],
        instr_gt: vec![0; NUM_INSTRUMENTS],
        instr_names: Vec::new(), slot_si: Vec::new(),
        cmd_rows: Vec::new(), speeds: Vec::new(), speed_at: Default::default(),
        n_repoint: 0, notes: Default::default(),
    };
    // what holds for the whole song, first
    if lw.c.orderlists.iter().any(|(_, lp)| *lp != 0) {
        lw.notes.changed("An orderlist loops back to a point past its start, which SIDbase's locator loop point does not \
                          follow here: the song loops to its start", 0);
    }
    if lw.c.tempo_prog.len() > 1 && lw.c.song_swing == 0 {
        let what = format!("The tempo is a {}-step groove SIDbase's swing cannot hold (up to 4 steps, each up to 7 \
                            frames over the slowest): averaged to {} frames a tick", lw.c.tempo_prog.len(), lw.c.song_speed);
        lw.notes.changed(&what, 0);
    }
    // Lane 0 is the dummy -- "no program in this slot" -- and must be minted first.
    lw.dummy = lw.lane(LaneKey::Table {
        kind: TableKind::Pulse, start: 0, end: 1, repeat: 0, speed: 0,
    });
    for i in 0..NUM_INSTRUMENTS {
        lw.instr_lanes[i] = vec![lw.dummy; 6];
    }

    lw.walk(true)?; // seed the base slots first
    let (enc, place) = lw.walk(false)?;
    let mut seqs: Vec<Vec<u8>> = Vec::new();
    let mut seq_id: std::collections::HashMap<Vec<u8>, usize> = Default::default();
    let mut place_seq: Vec<Vec<usize>> = Vec::new();
    for row in &place {
        let mut ids = Vec::new();
        for key in row {
            let body = enc[key].0.clone();
            let id = *seq_id.entry(body.clone()).or_insert_with(|| {
                seqs.push(body);
                seqs.len() - 1
            });
            ids.push(id);
        }
        place_seq.push(ids);
    }
    let mut n_slots = lw.merge_slots(&mut seqs);

    let unpacked: Vec<(Vec<[i64; 4]>, Vec<[u8; 3]>)> = seqs.iter().map(|s| lw.unpack(s)).collect();
    let mut clips: Vec<Vec<[i64; 4]>> = unpacked.iter().map(|u| u.0.clone()).collect();
    let mut cmd_lanes: Vec<Vec<u8>> =
        unpacked.iter().map(|u| u.1.iter().flatten().copied().collect()).collect();

    // SF2 takes $d418's passband and $d417's resonance/routing from whichever filter program is
    // currently running. Both are global and static for us, so the song collapses to one setting
    // -- and the passband is part of the instrument's timbre, not a song-wide choice. The vote is
    // therefore weighted by how many notes play through each program, not by how many rows it
    // has: counting rows can pick a passband the song's notes mostly do not play through.
    let mut notes_per_slot: Vec<(usize, usize)> = Vec::new(); // insertion order, for the tie below
    for cl in &clips {
        for st in cl {
            if st[0] != 0 && st[0] != 0x60 {
                let di = st[2] as usize;
                match notes_per_slot.iter_mut().find(|(k, _)| *k == di) {
                    Some((_, n)) => *n += 1,
                    None => notes_per_slot.push((di, 1)),
                }
            }
        }
    }
    let mut fset: Vec<((u8, u8), usize)> = Vec::new();
    for &(di, n) in &notes_per_slot {
        let fidx = match lw.instr_fidx.get(di).copied().flatten() { Some(f) => f, None => continue };
        if let Some(row) = lw.first_set_row(fidx) {
            match fset.iter_mut().find(|(k, _)| *k == row) {
                Some((_, w)) => *w += n,
                None => fset.push((row, n)),
            }
        }
    }
    // The earliest-inserted wins a tie: the fold only replaces on a strictly higher count.
    let (mode, rb, fvoice) = match fset.iter().copied().reduce(|a, b| if b.1 > a.1 { b } else { a }) {
        Some(((m, r), _)) => (m, r, match r & 7 { 1 => 1, 2 => 2, 4 => 3, _ => 1 }),
        None => (0, 0, 1),
    };

    let tc = lw.c.track_count.min(3) as usize;
    let mut arr: Vec<Vec<Value>> = vec![Vec::new(), Vec::new(), Vec::new()];
    let mut arr_di: Vec<Vec<usize>> = vec![Vec::new(), Vec::new(), Vec::new()];
    let mut arr_tick: Vec<Vec<usize>> = vec![Vec::new(), Vec::new(), Vec::new()];
    let mut arr_t: Vec<Vec<u8>> = vec![Vec::new(), Vec::new(), Vec::new()];
    for v in 0..tc {
        let mut start = 0usize;
        for (&(t, _), &di) in lw.c.orderlists[v].0.iter().zip(place_seq[v].iter()) {
            arr_tick[v].push(start);
            arr_t[v].push((t & 0xff) as u8);
            arr_di[v].push(di);
            start += clips[di].len();
        }
    }

    // ---- SF2's init park: an untriggered voice is not silent over there ----
    // Reproduced as data, not by copying the free-running cursor: our pre-trigger masking is a
    // deliberate decision worth more than this, and a gate-less park note at tick 0 leaves the
    // oscillator exactly where SF2's init leaves it with nothing else changed.
    let ring_slots: std::collections::HashSet<usize> = (0..n_slots)
        .filter(|&i| lw.lanes_data_of(*lw.instr_lanes[i].get(1).unwrap_or(&0)).iter().any(|d| d & 0x06 != 0))
        .collect();
    let mut first_note: [Option<usize>; 3] = [None; 3];
    let mut first_ring: [Option<usize>; 3] = [None; 3];
    for v in 0..tc {
        for (pi, &di) in arr_di[v].iter().enumerate() {
            let st_tick = arr_tick[v][pi];
            for (k, stp) in clips[di].iter().enumerate() {
                if stp[0] == 0 || stp[0] == 0x60 {
                    continue;
                }
                if first_note[v].is_none() {
                    first_note[v] = Some(st_tick + k);
                }
                if ring_slots.contains(&(stp[2] as usize)) && first_ring[v].is_none() {
                    first_ring[v] = Some(st_tick + k);
                }
            }
        }
    }
    let park = lw.park_state();
    for v in 0..tc {
        let src = (v + 2) % 3; // voice v's ring/sync source is voice v-1, wrapping
        let (fr, pk) = match (first_ring[v], park) { (Some(a), Some(b)) => (a, b), _ => continue };
        if arr_di[src].is_empty() {
            continue;
        }
        if first_note[src].is_some_and(|f| f <= fr) {
            continue;
        }
        let no_room = format!("Voice {}'s ring/sync source, voice {}, can't be parked on the note SID Factory II \
                               starts it on (no room left): it sits at note 0 until it plays", v + 1, src + 1);
        if n_slots >= NUM_INSTRUMENTS {
            lw.notes.lost(&no_room, 0);
            break; // no slot left; the source sits at note 0
        }
        let (wf, nt) = pk;
        // An untriggered SF2 voice has note 0 in its register, so an offset row parks at
        // freq[offset]. Park it as a fixed note regardless: a relative 0 would land on step note
        // 0, which means "no trigger" and parks nothing. The classification is `map_note`'s.
        let pv = map_note(nt).0 + if nt >= 0x81 { 0 } else { NOTE_OFFSET as u8 };
        let rs = lw.wt_cur;
        if rs + 2 > lw.wave_t.len() {
            lw.notes.lost(&no_room, 0);
            break;
        }
        lw.wave_t[rs] = wf;
        lw.arp_t[rs] = pv;
        lw.fixed_t[rs] = 1;
        lw.wt_cur = rs + 2;
        let di = n_slots;
        n_slots += 1;
        lw.instruments[di * 19 + 15] = 0x40; // flags: HR off -- no window on a silent note
        let al = lw.lane(LaneKey::Table { kind: TableKind::Arp, start: rs, end: rs + 1, repeat: rs, speed: 0 });
        let wl = lw.lane(LaneKey::Table { kind: TableKind::Wave, start: rs, end: rs + 1, repeat: rs, speed: 0 });
        // Five entries, not six: the park row is short, and the emitted JSON is ragged.
        lw.instr_lanes[di] = vec![al, wl, lw.dummy, lw.dummy, lw.dummy];
        lw.instr_names.push("init-park".into());
        // Fork the voice's opening clip: it is shared, and only this placement gets the note.
        let old = arr_di[src][0];
        let mut fork = clips[old].clone();
        fork[0] = [pv as i64, 0, di as i64, 0]; // a gate-less wave row means it never sounds
        let mut fork_cmd = cmd_lanes[old].clone(); // the fork keeps the original's commands
        fork_cmd[0..3].copy_from_slice(&[0, 0, 0]);
        clips.push(fork);
        cmd_lanes.push(fork_cmd);
        arr_di[src][0] = clips.len() - 1;
    }

    for v in 0..tc {
        for pi in 0..arr_di[v].len() {
            arr[v].push(json!([arr_tick[v][pi], arr_t[v][pi], arr_di[v][pi], "", 0, 0]));
        }
    }

    // The filter's voice mask is the instrument flag's (INS_ROUTE), so the header's nibble is 0:
    // nothing is enabled before the first select.
    let routing = 0u8;
    let pool: Vec<Value> = (0..lw.lanes.len()).map(|li| lw.lane_json(li)).collect();
    let notes = std::mem::take(&mut lw.notes);
    Ok((json!({
        "version": crate::song::SAVE_VERSION,
        "params": {
            "volume": ((mode as u16) << 4) | 15,
            "filter": (rb & 0xf0) | routing,
            "speed": lw.c.song_speed, "swing": lw.c.song_swing, "barlength": 4,
            "filter_voice": fvoice, "tunestart": 0, "tunelength": 0, "tunerestart": 0,
            "constant": 0,
            // SF2's hard restart only AND-masks the gate; its wave/pulse/filter walkers run
            // through the window. Without HR_RUN, an instrument whose whole sound is one frame --
            // a snare, say -- comes out many times too quiet.
            "hr_window": 1,
            // SF2 writes the instrument's SR before the gate, so the ADSR delay bug fires on
            // purpose and instruments get authored around it.
            "adsr_sf2": 1,
            "origin": 3, "filter_law": 2, "cutoff_seed": 3,
            "freq_table": 1, "arp_lane": 2
        },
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
        "cmds": cmd_lanes,
        "arrangement": arr,
        "ui": Value::Null,
    }), notes))
}
