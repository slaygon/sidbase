//! GoatTracker 2 instrument files (`.ins`). An `.ins` is one instrument and
//! the parts of its song's four tables it walks, as GoatTracker's `saveinstrument` writes them
//! (gsong.c): each table from the instrument's pointer through the first `$ff` row, the speed table
//! as its one row. It is read by building the one-note GoatTracker song the instrument plays in and
//! importing that (`gt::import`), so every decision the song importer takes for an instrument --
//! curve or table, the pulse and filter programs, the vibrato's values -- it takes here too, and the
//! two cannot drift apart.

use crate::song::{InstrData, SaveFile, Song};

const PTBL: usize = 1;

/// The instrument an `.ins` holds, named as GoatTracker saved it.
pub fn read(raw: &[u8]) -> Result<InstrData, String> {
    let (sng, name) = to_song(raw)?;
    let mut d = played(&sng)?;
    d.name = name;
    Ok(d)
}

/// Instrument `i` of a GoatTracker song, imported from the song's own whole tables and playing the
/// one note `read` plays it on: what `read` must make of the `.ins` GoatTracker saves of it
/// (`ins_from_song`), wherever its programs stay inside what that file holds.
pub fn read_in_song(raw: &[u8], i: usize) -> Result<InstrData, String> {
    let c = super::gt::parse(raw, 0, None)?;
    let ins = c.instr.get(i).filter(|_| i > 0).ok_or_else(|| format!("no instrument {i}"))?;
    let tables: Vec<(Vec<u8>, Vec<u8>)> = c.ltable.iter().cloned().zip(c.rtable.iter().cloned()).collect();
    let rec = [ins.ad, ins.sr, ins.wtbl, ins.ptbl, ins.ftbl, ins.stbl, ins.vibdelay, ins.gatetimer, ins.firstwave];
    let mut d = played(&one_note_song(rec, &latin1_bytes(&ins.name), &tables))?;
    d.name = ins.name.clone();
    Ok(d)
}

/// GoatTracker's `saveinstrument` (gsong.c, with `gettablepartlen` from gtable.c): instrument `i`
/// of a GoatTracker song as the GTI5 `.ins` GoatTracker saves of it. The editor writes none; it
/// is here so that `read` can be checked against `read_in_song`.
pub fn ins_from_song(raw: &[u8], i: usize) -> Result<Vec<u8>, String> {
    let c = super::gt::parse(raw, 0, None)?;
    let ins = c.instr.get(i).filter(|_| i > 0).ok_or_else(|| format!("no instrument {i}"))?;
    let mut s = b"GTI5".to_vec();
    s.extend([ins.ad, ins.sr, ins.wtbl, ins.ptbl, ins.ftbl, ins.stbl, ins.vibdelay, ins.gatetimer, ins.firstwave]);
    s.extend(latin1_bytes(&ins.name));
    for (t, ptr) in [ins.wtbl, ins.ptbl, ins.ftbl, ins.stbl].into_iter().enumerate() {
        if ptr == 0 {
            s.push(0);
            continue;
        }
        // GoatTracker's tables are 255 rows in memory, zero past what the song saved
        let (l, r) = (&c.ltable[t], &c.rtable[t]);
        let row = |v: &Vec<u8>, k: usize| v.get(k).copied().unwrap_or(0);
        let pos = ptr as usize - 1;
        let len = if t == 3 { 1 } else { (pos..255).position(|k| row(l, k) == 0xff).map_or(255 - pos, |k| k + 1) };
        s.push(len as u8);
        s.extend((pos..pos + len).map(|k| row(l, k)));
        s.extend((pos..pos + len).map(|k| row(r, k)));
    }
    Ok(s)
}

// A name as the 16 zero-padded bytes GoatTracker stores (`latin1` reads them back).
fn latin1_bytes(name: &str) -> Vec<u8> {
    let mut b: Vec<u8> = name.chars().map(|c| c as u32 as u8).take(16).collect();
    b.resize(16, 0);
    b
}

// The instrument a one-note song's note plays, through the song importer, whatever number the
// importer gave it.
fn played(sng: &[u8]) -> Result<InstrData, String> {
    let (v, _) = super::gt::import(sng, 0, None, false).map_err(|e| format!("the GoatTracker import refused it: {e}"))?;
    let save: SaveFile = serde_json::from_value(v).map_err(|e| format!("the GoatTracker import wrote no song: {e}"))?;
    let song = Song::from_save(save);
    let i = song.arrangement[0].iter()
        .filter_map(|c| song.pool.get(c.seq as usize))
        .flat_map(|p| p.chunks_exact(4))
        .find(|s| s[0] != 0 && s[0] != 0x60)
        .map(|s| s[2] as usize)
        .ok_or("the GoatTracker import played no note")?;
    song.instr_data(i).ok_or_else(|| "the GoatTracker import made no instrument".into())
}

// The one-note GoatTracker song an instrument plays in: voice 1 plays C-4 on it and rests for ever
// after, voices 2 and 3 rest, and all three loop on the rest. A note with no restart after the loop
// point runs "for ever" to the importer (`gt` `reach_caps`), so no program is cut short to what one
// note length would reach.
fn one_note_song(rec: [u8; 9], name: &[u8], tables: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut s = b"GTS5".to_vec();
    s.extend([0u8; 96]); // song name, author, copyright
    s.push(1); // one subtune
    s.extend([3, 0, 1, 0xff, 1]); // voice 1: the note's pattern, then the rest's, looping on the rest
    for _ in 0..2 {
        s.extend([3, 1, 1, 0xff, 1]); // voices 2 and 3 rest
    }
    s.push(1); // one instrument
    s.extend(rec);
    s.extend(name);
    for (l, r) in tables {
        s.push(l.len() as u8);
        s.extend(l);
        s.extend(r);
    }
    s.push(2); // patterns, rows counting the end mark
    s.extend([2, 0x90, 1, 0, 0, 0xff, 0, 0, 0]); // C-4 on instrument 1
    s.extend([2, 0xbd, 0, 0, 0, 0xff, 0, 0, 0]); // a rest
    s
}

/// The one-note song an `.ins` plays in, and the instrument's name: its parts placed at row 1 of
/// each table, and GoatTracker's `loadinstrument` conversions made.
fn to_song(raw: &[u8]) -> Result<(Vec<u8>, String), String> {
    let short = || "a truncated GoatTracker instrument".to_string();
    let ver = match raw.get(..4) {
        Some(b"GTI5") => 5,
        Some(b"GTI4") => 4,
        Some(b"GTI3") => 3,
        Some(b"GTI2") => 2,
        Some(b"GTI!") => return Err("a GoatTracker 1 instrument (GTI!); GoatTracker 2's (GTI2 to GTI5) are read".into()),
        _ => return Err("not a GoatTracker instrument".into()),
    };
    let h = raw.get(4..29).ok_or_else(short)?;
    // GTI2 keeps the vibrato as a parameter after its delay, and three tables; GTI3 on point the
    // vibrato at a speed table row, before the delay
    let (optr, vibdelay, vibparam) = if ver >= 3 { ([h[2], h[3], h[4], h[5]], h[6], 0) } else { ([h[2], h[3], h[4], 0], h[5], h[6]) };
    let (ad, sr, mut gatetimer, mut firstwave, name) = (h[0], h[1], h[7], h[8], &h[9..25]);
    let mut tables: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut at = 29;
    for _ in 0..if ver >= 3 { 4 } else { 3 } {
        let n = *raw.get(at).ok_or_else(short)? as usize;
        let l = raw.get(at + 1..at + 1 + n).ok_or_else(short)?.to_vec();
        let r = raw.get(at + 1 + n..at + 1 + 2 * n).ok_or_else(short)?.to_vec();
        at += 1 + 2 * n;
        tables.push((l, r));
    }
    // `loadinstrument`: a jump moves from the saved song's row to the row its part lands on, here
    // row 1. One landing outside the part pointed at a row the file does not hold.
    for (t, kind) in ["wave", "pulse", "filter"].iter().enumerate() {
        let (l, r) = &mut tables[t];
        for d in 0..l.len() {
            if l[d] == 0xff && r[d] != 0 {
                let to = r[d] as i32 - optr[t] as i32 + 1;
                if !(1..=l.len() as i32).contains(&to) {
                    return Err(format!("its {kind} table jumps to a row the file does not hold"));
                }
                r[d] = to as u8;
            }
        }
    }
    // GTI2's vibrato parameter as `makespeedtable` makes a speed table row of it, under the fine
    // vibrato GoatTracker runs by default (MST_FINEVIB)
    if ver == 2 {
        tables.push(if vibparam == 0 {
            (Vec::new(), Vec::new())
        } else {
            (vec![(vibparam & 0x70) >> 4], vec![((vibparam & 0x0f) << 4) | ((vibparam & 0x80) >> 4)])
        });
    }
    // and the conversions it makes after loading: below v2.4 a pulse speed is doubled, below v2.5
    // a first wave's bit 7 is the no-hard-restart switch and a first wave of 0 the legato one
    if ver < 4 {
        let (l, r) = &mut tables[PTBL];
        for d in 0..l.len() {
            if l[d] < 0x80 && r[d] != 0 {
                r[d] = ((r[d] as i8 as i32) << 1).clamp(-128, 127) as i8 as u8;
            }
        }
    }
    if ver < 5 {
        if firstwave >= 0x80 {
            firstwave &= 0x7f;
            gatetimer |= 0x80;
        }
        if firstwave == 0 {
            gatetimer |= 0x40;
        }
    }
    let ptr = |t: usize| u8::from(!tables[t].0.is_empty());
    let rec = [ad, sr, ptr(0), ptr(1), ptr(2), ptr(3), vibdelay, gatetimer, firstwave];
    let end = name.iter().rposition(|&c| c != 0).map_or(0, |i| i + 1);
    Ok((one_note_song(rec, name, &tables), name[..end].iter().map(|&c| c as char).collect()))
}

