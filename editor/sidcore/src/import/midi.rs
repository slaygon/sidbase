//! A MIDI file as a new song: up to one of its parts a voice, each on an instrument of its own named
//! as its track, its notes on the song's grid at the file's tempo.
//!
//! A part is a track's notes on one channel. A voice plays one note at a time, so a part becomes a
//! line: notes that start on one step are a chord, which gives the line its top note, its lowest, or
//! its lowest with an ARP of the rest -- an arpeggio a chord shape, kept in the chord library. A
//! note struck while another still sounds takes over from it, as a legato player's does. The pitch
//! wheel becomes BND points, fitted as a recorded take's are (`crate::bendfit`). Velocity,
//! controllers and program changes do not come across.

use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use serde_json::Value;

use crate::song::{ClipInst, Song};

/// What a part's chords become: the top note, the lowest, or the lowest with an ARP of the chord.
pub const CHORD_TOP: u8 = 0;
pub const CHORD_LOW: u8 = 1;
pub const CHORD_ARP: u8 = 2;

/// One part of the file, as the import page shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub notes: usize,
    /// whether two of its notes are struck together anywhere, and the most it sounds at once
    pub chords: bool,
    pub most: usize,
    /// its lowest and highest key, in MIDI's numbering
    pub low: u8,
    pub high: u8,
    pub bends: usize,
    /// the semitones its pitch wheel bends, where the file sets them (RPN 0)
    pub range: Option<u8>,
}

/// What the file says about itself before it is imported.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub parts: Vec<Part>,
    /// the tempo it plays at the longest, and how many times it changes
    pub bpm: f64,
    pub tempo_changes: usize,
    pub time_sig: [u8; 2],
}

/// What the import page sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// the part each voice plays, by its place in `Summary::parts`
    pub voices: [Option<usize>; 3],
    /// what each part's chords become (`CHORD_*`); a part past the end takes its top note
    pub chords: Vec<u8>,
    /// each part's arpeggios, a step every n+1 frames; a part past the end a step a frame
    pub arp_speed: Vec<u8>,
    /// steps a quarter note: 2, 4 or 8 for a grid of 1/8, 1/16 or 1/32, and 3, 6 or 12 for their
    /// triplets, three steps in the time of two
    pub quarter: u32,
    /// the semitones the pitch wheel bent at its end where the file was made, for a part the file
    /// does not set them for
    pub bend_range: u8,
    /// whether the song starts at the bar of its first note rather than at the file's start
    pub trim: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { voices: [Some(0), Some(1), Some(2)], chords: Vec::new(), arp_speed: Vec::new(), quarter: 4, bend_range: 2, trim: true }
    }
}

impl Settings {
    /// What the import page starts a file on: its first parts on the voices, and where it has fewer
    /// parts than voices, the rest splitting the part of chords that sounds the most notes at once --
    /// not a line of legato overlaps; a part of chords as arpeggios.
    pub fn for_file(m: &Summary) -> Settings {
        let mut voices = [0, 1, 2].map(|v| (v < m.parts.len()).then_some(v));
        let most = (0..m.parts.len()).filter(|&i| m.parts[i].chords).max_by_key(|&i| m.parts[i].most);
        for v in voices.iter_mut().filter(|v| v.is_none()) {
            *v = most;
        }
        let chords = m.parts.iter().map(|p| if p.chords { CHORD_ARP } else { CHORD_TOP }).collect();
        Settings { voices, chords, ..Settings::default() }
    }
}

/// The file as the import reads it: its parts' notes as (on, off, key) and pitch wheels as (tick,
/// -8192..8191), in MIDI ticks.
struct File {
    ppq: u32,
    parts: Vec<Part>,
    notes: Vec<Vec<(u32, u32, u8)>>,
    wheels: Vec<Vec<(u32, i16)>>,
    bpm: f64,
    tempo_changes: usize,
    time_sig: [u8; 2],
}

fn parse(raw: &[u8]) -> Result<File, String> {
    let smf = Smf::parse(raw).map_err(|e| format!("not a MIDI file SIDbase reads: {e}"))?;
    let Timing::Metrical(ppq) = smf.header.timing else {
        return Err("a MIDI file timed in frames of film rather than in beats".into());
    };
    let ppq = ppq.as_int().max(1) as u32;
    // (track, channel) -> its notes, its wheel, its bend range
    let mut by: std::collections::BTreeMap<(usize, u8), (Vec<(u32, u32, u8)>, Vec<(u32, i16)>, Option<u8>)> = Default::default();
    let mut names: Vec<String> = Vec::new();
    let (mut tempo, mut time_sig, mut last) = (Vec::new(), None, 0u32);
    for (k, track) in smf.tracks.iter().enumerate() {
        let mut t = 0u32;
        let mut name = String::new();
        // a key struck again before it ends is ended in the order it was struck
        let mut open: std::collections::HashMap<(u8, u8), Vec<u32>> = Default::default();
        // each channel's registered parameter, as controllers 101 and 100 select it
        let mut rpn: std::collections::HashMap<u8, (u8, u8)> = Default::default();
        for e in track {
            t = t.saturating_add(e.delta.as_int());
            match e.kind {
                TrackEventKind::Meta(MetaMessage::TrackName(n)) if name.is_empty() => name = String::from_utf8_lossy(n).trim().to_string(),
                TrackEventKind::Meta(MetaMessage::Tempo(us)) => tempo.push((t, us.as_int().max(1))),
                TrackEventKind::Meta(MetaMessage::TimeSignature(n, d, ..)) if time_sig.is_none() => {
                    time_sig = Some([n.max(1), 1u8.checked_shl(d as u32).unwrap_or(4)]);
                }
                TrackEventKind::Midi { channel, message } => {
                    let ch = channel.as_int();
                    let part = by.entry((k, ch)).or_default();
                    match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => open.entry((ch, key.as_int())).or_default().push(t),
                        MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                            if let Some(on) = open.get_mut(&(ch, key.as_int())).filter(|o| !o.is_empty()).map(|o| o.remove(0)) {
                                part.0.push((on, t, key.as_int()));
                            }
                        }
                        MidiMessage::PitchBend { bend } => part.1.push((t, bend.as_int())),
                        MidiMessage::Controller { controller, value } => match controller.as_int() {
                            101 => rpn.entry(ch).or_insert((127, 127)).0 = value.as_int(),
                            100 => rpn.entry(ch).or_insert((127, 127)).1 = value.as_int(),
                            6 if rpn.get(&ch) == Some(&(0, 0)) => part.2 = Some(value.as_int().max(1)),
                            _ => {}
                        },
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        // a note the track never ends, at the track's end
        for ((ch, key), ons) in open {
            by.entry((k, ch)).or_default().0.extend(ons.into_iter().map(|on| (on, t, key)));
        }
        last = last.max(t);
        names.push(name);
    }
    by.retain(|_, p| !p.0.is_empty());
    let channels = |k: usize| by.keys().filter(|key| key.0 == k).count();
    let mut f = File { ppq, parts: Vec::new(), notes: Vec::new(), wheels: Vec::new(), bpm: 120.0, tempo_changes: 0,
                       time_sig: time_sig.unwrap_or([4, 4]) };
    for (&(k, ch), (notes, wheel, range)) in &by {
        let mut notes = notes.clone();
        notes.sort();
        let base = if names[k].is_empty() { format!("Track {}", k + 1) } else { names[k].clone() };
        let name = if channels(k) > 1 { format!("{base} (channel {})", ch + 1) } else { base };
        f.parts.push(Part {
            name,
            notes: notes.len(),
            chords: notes.windows(2).any(|w| w[1].0 - w[0].0 <= ppq / 16),
            most: {
                let mut ev: Vec<(u32, i32)> = notes.iter().flat_map(|n| [(n.0, 1), (n.1, -1)]).collect();
                ev.sort();
                ev.iter().scan(0i32, |at, e| { *at += e.1; Some(*at) }).max().unwrap_or(0).max(0) as usize
            },
            low: notes.iter().map(|n| n.2).min().unwrap_or(0),
            high: notes.iter().map(|n| n.2).max().unwrap_or(0),
            bends: wheel.len(),
            range: *range,
        });
        f.notes.push(notes);
        f.wheels.push(wheel.clone());
    }
    // the tempo held longest, its stretches weighed by their ticks
    tempo.sort();
    tempo.dedup_by(|b, a| b.1 == a.1);
    if let Some(&(_, first)) = tempo.first() {
        let mut held: Vec<(u32, u64)> = Vec::new();
        for (i, &(t, us)) in tempo.iter().enumerate() {
            let next = tempo.get(i + 1).map_or(last.max(t), |n| n.0);
            match held.iter_mut().find(|h| h.0 == us) {
                Some(h) => h.1 += (next - t) as u64,
                None => held.push((us, (next - t) as u64)),
            }
        }
        let us = held.iter().max_by_key(|h| h.1).map_or(first, |h| h.0);
        f.bpm = 60e6 / us as f64;
        f.tempo_changes = tempo.len() - 1;
    }
    Ok(f)
}

/// What the file holds, for the import page.
pub fn peek(raw: &[u8]) -> Result<Summary, String> {
    let f = parse(raw)?;
    if f.parts.is_empty() {
        return Err("the file holds no notes".into());
    }
    Ok(Summary { parts: f.parts, bpm: f.bpm, tempo_changes: f.tempo_changes, time_sig: f.time_sig })
}

// A part's notes as a voice plays them, on steps: (on, off, key, the chord's offsets from the key,
// empty where it is one note). `at` is where a tick falls, in steps from the song's start. Notes
// struck within a quarter of a step of each other are a chord, the line taking `mode`'s note of it
// and holding it while any of its notes sounds; as an arpeggio, a chord is every note sounding where
// it is struck, so a voice moving under held notes changes the chord they make. A note the grid puts
// on a step an earlier one took goes on the next where that is free, else is left out -- moving it
// further would move every note after it. A note struck while the last still sounds takes over.
fn line(notes: &[(u32, u32, u8)], at: &dyn Fn(u32) -> f64, mode: u8, lost: &mut u32) -> Vec<(i64, i64, u8, Vec<i8>)> {
    // (where the chord was struck, its step, its notes as (key, end))
    let mut chords: Vec<(f64, i64, Vec<(u8, i64)>)> = Vec::new();
    for (i, &(on, off, key)) in notes.iter().enumerate() {
        let (x, b) = (at(on), at(off).round() as i64);
        let mut a = x.round() as i64;
        match chords.last_mut() {
            Some(c) if x - c.0 <= 0.25 => {
                c.2.push((key, b.max(c.1 + 1)));
                continue;
            }
            Some(c) if a <= c.1 => {
                let next = notes[i + 1..].iter().map(|n| at(n.0).round() as i64).find(|&s| s > c.1);
                if next.is_some_and(|s| s <= c.1 + 1) {
                    *lost += 1;
                    continue;
                }
                a = c.1 + 1;
            }
            _ => {}
        }
        chords.push((x, a, vec![(key, b.max(a + 1))]));
    }
    let mut out: Vec<(i64, i64, u8, Vec<i8>)> = Vec::new();
    let mut held: Vec<(u8, i64)> = Vec::new();
    for (_, a, struck) in chords {
        held.retain(|h| h.1 > a);
        let mut keys: Vec<u8> = struck.iter().map(|n| n.0).collect();
        let mut b = struck.iter().map(|n| n.1).max().unwrap_or(a + 1);
        if mode == CHORD_ARP {
            keys.extend(held.iter().map(|h| h.0));
            b = b.max(held.iter().map(|h| h.1).max().unwrap_or(b));
        }
        held.extend(&struck);
        keys.sort_unstable();
        keys.dedup();
        let low = keys[0];
        let (key, offs) = match mode {
            CHORD_ARP if keys.len() > 1 => (low, keys.iter().map(|&k| (k - low).min(63) as i8).collect()),
            CHORD_LOW => (low, Vec::new()),
            _ => (*keys.last().unwrap_or(&low), Vec::new()),
        };
        if offs.is_empty() {
            *lost += keys.len() as u32 - 1;
        }
        if let Some(prev) = out.last_mut() {
            prev.1 = prev.1.min(a);
        }
        out.push((a, b.max(a + 1), key, offs));
    }
    out
}

// A part's notes over `k` voices, its top line on the first and its bottom on the last: each
// voice's notes, as `line` takes them. Notes struck together go to the voices free there -- a voice
// is free from a quarter of a step before its note ends, so a legato line stays on its voice. A note
// takes the voice its place among everything then sounding says, the top one the first and the
// bottom the last, an octave dearer each voice away; and of those, the one whose last note lies
// nearest -- a voice that has rested that much farther, a semitone a step up to an octave's worth,
// so a moving line keeps its voice rather than passing to one whose last note, bars back, lay
// nearer. A voice yet to play stands at its share of the part's notes. A chord of more notes than
// the voices free keeps its outer notes, the top and then the bottom and inwards, since the melody
// and the bass carry a piece; the rest join the voice nearest them as its chord where `arp`, or are
// left out.
fn split(notes: &[(u32, u32, u8)], k: usize, at: &dyn Fn(u32) -> f64, arp: bool, lost: &mut u32) -> Vec<Vec<(u32, u32, u8)>> {
    let mut out: Vec<Vec<(u32, u32, u8)>> = vec![Vec::new(); k];
    if k == 0 || notes.is_empty() {
        return out;
    }
    // each voice's last key, and the step its note sounds to; one with none at the middle of its
    // share of the part's notes, top down
    let mut by_key: Vec<u8> = notes.iter().map(|n| n.2).collect();
    by_key.sort_unstable_by(|a, b| b.cmp(a));
    let mut last: Vec<f64> = (0..k).map(|v| by_key[((2 * v + 1) * by_key.len() / (2 * k)).min(by_key.len() - 1)] as f64).collect();
    let mut until = vec![f64::NEG_INFINITY; k];
    let mut i = 0;
    while i < notes.len() {
        let x = at(notes[i].0);
        let j = (i..notes.len()).find(|&j| at(notes[j].0) - x > 0.25).unwrap_or(notes.len());
        let mut chord: Vec<(u32, u32, u8)> = notes[i..j].to_vec();
        chord.sort_by_key(|n| std::cmp::Reverse(n.2));
        i = j;
        let free: Vec<usize> = (0..k).filter(|&v| until[v] <= x + 0.25).collect();
        // the outer notes first: top, bottom, then inwards
        let mut order: Vec<usize> = Vec::new();
        let (mut a, mut b) = (0usize, chord.len());
        while a < b {
            order.push(a);
            a += 1;
            if a < b {
                b -= 1;
                order.push(b);
            }
        }
        let mut kept: Vec<usize> = order.iter().copied().take(free.len()).collect();
        kept.sort_unstable();
        // the kept notes, top down, onto the free voices: of every way that keeps them in the voices'
        // order, the one moving the voices least
        let mut best: Option<(f64, Vec<usize>)> = None;
        let mut pick = vec![0usize; kept.len()];
        fn choose(at: usize, from: usize, free: &[usize], pick: &mut Vec<usize>, eval: &mut dyn FnMut(&[usize])) {
            if at == pick.len() {
                eval(pick);
                return;
            }
            for f in from..free.len() {
                pick[at] = free[f];
                choose(at + 1, f + 1, free, pick, eval);
            }
        }
        // where each kept note stands among everything sounding, as the voice it would take
        let mut sounding: Vec<f64> = (0..k).filter(|v| !free.contains(v)).map(|v| last[v]).collect();
        sounding.extend(kept.iter().map(|&n| chord[n].2 as f64));
        sounding.sort_by(|a, b| b.total_cmp(a));
        let place = |key: u8| -> Option<f64> {
            let r = sounding.iter().position(|&s| s == key as f64)?;
            (sounding.len() > 1).then(|| (r * (k - 1)) as f64 / (sounding.len() - 1) as f64)
        };
        choose(0, 0, &free, &mut pick, &mut |p: &[usize]| {
            let rest = |v: usize| if until[v].is_finite() { (x - until[v]).clamp(0.0, 8.0) } else { 0.0 };
            let cost: f64 = p.iter().zip(&kept).map(|(&v, &n)| {
                let key = chord[n].2;
                (key as f64 - last[v]).abs() + rest(v) + place(key).map_or(0.0, |w| 12.0 * (v as f64 - w).abs())
            }).sum();
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, p.to_vec()));
            }
        });
        let Some((_, voices)) = best else { continue };
        for (&v, &n) in voices.iter().zip(&kept) {
            out[v].push(chord[n]);
            last[v] = chord[n].2 as f64;
            until[v] = at(chord[n].1);
        }
        for (_, note) in chord.iter().enumerate().filter(|(n, _)| !kept.contains(n)) {
            match voices.iter().min_by_key(|&&v| (last[v] as i32 - note.2 as i32).abs()).filter(|_| arp) {
                Some(&v) => {
                    out[v].push(*note);
                    until[v] = until[v].max(at(note.1));
                }
                None => *lost += 1,
            }
        }
    }
    for v in &mut out {
        v.sort();
    }
    // The voices in the order of their lines, the highest first and a voice left empty last: a
    // line's voice is decided as it is struck, and held notes struck before the line above them
    // take the upper voices first. The voices play one instrument, so which is which is free.
    let mean = |v: &Vec<(u32, u32, u8)>| v.iter().map(|n| n.2 as f64).sum::<f64>() / v.len().max(1) as f64;
    out.sort_by(|a, b| b.is_empty().cmp(&a.is_empty()).reverse().then(mean(b).total_cmp(&mean(a))));
    out
}

/// The file as a new song, as `s` sets it: as an editor SaveFile, with what did not come across.
pub fn import(raw: &[u8], s: &Settings) -> Result<(Value, super::Notes), String> {
    let f = parse(raw)?;
    let mut notes = super::Notes::default();
    let mut song = Song::new_project();
    let q = s.quarter.clamp(1, 16);
    // the song's beat is a whole number of steps: a 1/8 triplet grid gives a beat of 6/8 one and a
    // half, and a 1/8 grid one of 7/16 a half
    if (q * 4) % f.time_sig[1].max(1) as u32 != 0 {
        return Err(format!("a beat of the file's {}/{} falls between two steps of this grid: pick a finer one", f.time_sig[0], f.time_sig[1]));
    }
    let beat = (q * 4 / f.time_sig[1].max(1) as u32).clamp(1, 64);
    song.params.time_sig = f.time_sig;
    song.params.beat_ticks = beat as u8;
    let tempo = crate::tempo::plan(f.bpm, q, beat, 1);
    (song.params.speed, song.params.swing) = (tempo.speed, tempo.swing);
    if f.tempo_changes > 0 {
        notes.changed(&format!("The file changes its tempo {} times; the song plays at its {:.2} BPM throughout", f.tempo_changes, f.bpm), 0);
    }
    let picked: Vec<(usize, usize)> = s.voices.iter().enumerate().filter_map(|(v, p)| p.filter(|&p| p < f.parts.len()).map(|p| (v, p))).collect();
    if picked.is_empty() {
        return Err("no voice has a part to play".into());
    }

    // MIDI ticks as steps: to the nearest, from the bar of the first note where the song starts there
    let ppq = f.ppq as f64;
    let at = |tick: u32| tick as f64 * q as f64 / ppq;
    let bar = (f.time_sig[0].max(1) as u32 * beat) as i64;
    let first = picked.iter().flat_map(|&(_, p)| f.notes[p].first().map(|n| n.0)).min().unwrap_or(0);
    let shift = if s.trim { (at(first).round() as i64).div_euclid(bar) * bar } else { 0 };
    let place = |tick: u32| at(tick) - shift as f64;
    let off_grid: usize = picked.iter().map(|&(_, p)| f.notes[p].iter().filter(|n| (at(n.0) - at(n.0).round()).abs() > 1e-6).count()).sum();
    if off_grid > 0 {
        notes.changed("note moved onto the grid's nearest step", off_grid as u32);
    }

    // the voices' lines, and the song's end: the bar the last note ends in
    let mut lines = Vec::new();
    let (mut under, mut folded) = (0u32, 0u32);
    let mut parts: Vec<usize> = picked.iter().map(|&(_, p)| p).collect();
    parts.sort_unstable();
    parts.dedup();
    for &p in &parts {
        let mode = s.chords.get(p).copied().unwrap_or(CHORD_TOP);
        let voices: Vec<usize> = picked.iter().filter(|x| x.1 == p).map(|x| x.0).collect();
        if voices.len() == 1 {
            lines.push((voices[0], p, line(&f.notes[p], &place, mode, &mut under)));
            continue;
        }
        // a part given several voices is split over them; a voice's chord, of notes past the voices,
        // is an arpeggio or is left out
        let arp = mode == CHORD_ARP;
        for (v, notes) in voices.iter().zip(split(&f.notes[p], voices.len(), &place, arp, &mut under)) {
            lines.push((*v, p, line(&notes, &place, if arp { CHORD_ARP } else { CHORD_TOP }, &mut under)));
        }
    }
    if under > 0 {
        notes.lost("note of a chord, under the note its voice plays, or on a step another note took", under);
    }
    let end = lines.iter().flat_map(|l| l.2.last().map(|n| n.1)).max().unwrap_or(bar).max(1);
    let end = (end + bar - 1).div_euclid(bar) * bar;
    if end > 0xffff {
        return Err(format!("the song would be {end} steps long, more than a song holds"));
    }

    song.pool.clear();
    song.cmds.clear();
    song.arrangement = Default::default();
    // a chord shape's arpeggio at a speed, one pool lane each, named by its offsets from its lowest note
    let mut arps: Vec<(Vec<i8>, u8, usize)> = Vec::new();
    let mut dropped = 0u32;
    let mut instr_of: Vec<(usize, usize)> = Vec::new();
    for (v, p, l) in &lines {
        // an instrument a part, its voices sharing it
        let instr = match instr_of.iter().find(|x| x.0 == *p) {
            Some(x) => x.1,
            None => {
                let i = if instr_of.is_empty() { 0 } else { song.add_instrument() };
                if let Some(name) = song.names.get_mut(i) {
                    *name = f.parts[*p].name.clone();
                }
                instr_of.push((*p, i));
                i
            }
        };

        let len = end as usize;
        let (mut st, mut cl) = (vec![0u8; len * 4], vec![0u8; len * 3]);
        // the wheel, in semitones over the steps: at rest until the file first moves it, where a
        // take's starts where the wheel stood
        let range = f.parts[*p].range.unwrap_or(s.bend_range).max(1) as f32;
        let mut wheel: Vec<(f64, f32)> = Vec::new();
        if !f.wheels[*p].is_empty() {
            wheel.push((-1.0, 0.0));
            wheel.extend(f.wheels[*p].iter().map(|&(t, b)| (at(t) - shift as f64, b as f32 / 8192.0 * range)));
        }
        for (i, (a, b, key, offs)) in l.iter().enumerate() {
            if *a < 0 || *a as usize >= len {
                continue;
            }
            let mut note = *key as i32 - 11 + crate::bendfit::sounding(&wheel, *a as u32);
            if !(1..=0x5f).contains(&note) {
                folded += 1;
                while note < 1 {
                    note += 12;
                }
                while note > 0x5f {
                    note -= 12;
                }
            }
            st[*a as usize * 4..*a as usize * 4 + 4].copy_from_slice(&[note as u8, 0, instr as u8, 0]);
            // an ARP names its arpeggio's lane in one byte
            let speed = s.arp_speed.get(*p).copied().unwrap_or(0);
            let have = arps.iter().find(|x| &x.0 == offs && x.1 == speed).map(|x| x.2);
            if !offs.is_empty() && (have.is_some() || song.lanes.len() <= 0xff) {
                let lane = match have {
                    Some(li) => li,
                    None => {
                        let name = offs[1..].iter().map(|o| o.to_string()).collect::<Vec<_>>().join("-");
                        song.lanes.push(crate::song::Lane { data: offs.iter().map(|&o| o as u8).collect(), start: 0, repeat: 0,
                                                            end: (offs.len() - 1) as u8, len: offs.len() as u8, speed: speed << 4, ..Default::default() });
                        let li = song.lanes.len() - 1;
                        song.name_arp(li, name);
                        arps.push((offs.clone(), speed, li));
                        li
                    }
                };
                cl[*a as usize * 3..*a as usize * 3 + 3].copy_from_slice(&[crate::cmds::ARP, lane as u8, 0]);
            }
            // the note's end, where the next does not take over there
            let next = l.get(i + 1).map_or(i64::MAX, |n| n.0);
            if *b < next && (*b as usize) < len {
                st[*b as usize * 4] = 0x60;
            }
        }
        // the wheel's points, where they fall on a step no ARP holds
        if !wheel.is_empty() {
            let resets: Vec<u32> = (0..len).filter(|&r| (1..0x60).contains(&st[r * 4])).map(|r| r as u32).collect();
            for (r, val) in crate::bendfit::fit_pattern(&wheel, &resets, len as u32, crate::bendfit::TOLERANCE) {
                let o = r as usize * 3;
                if cl[o] != 0 {
                    dropped += 1;
                    continue;
                }
                let q = (val.clamp(-128.0, 127.99) * 256.0).round() as i32;
                cl[o..o + 3].copy_from_slice(&[crate::cmds::BND, q.div_euclid(256) as i8 as u8, q.rem_euclid(256) as u8]);
            }
        }
        // in clips of four bars, or as many bars, else beats, as a clip holds; a shape played again
        // its pattern again
        let clip = if 4 * bar <= 255 { 4 * bar } else if bar <= 255 { 255 / bar * bar } else { (255 / beat as i64 * beat as i64).max(1) } as usize;
        for a in (0..len).step_by(clip) {
            let b = (a + clip).min(len);
            let (pat, cmd) = (st[a * 4..b * 4].to_vec(), cl[a * 3..b * 3].to_vec());
            if pat.iter().chain(&cmd).all(|&x| x == 0) {
                continue;
            }
            let seq = match song.pool.iter().zip(&song.cmds).position(|(p, c)| *p == pat && *c == cmd) {
                Some(seq) => seq,
                None if song.pool.len() < 256 => {
                    song.pool.push(pat);
                    song.cmds.push(cmd);
                    song.pool.len() - 1
                }
                None => return Err("the song would need more than the 256 patterns a song holds".into()),
            };
            song.arrangement[*v].push(ClipInst { start: a as u32, transpose: 0, seq: seq as u8, name: String::new(), offset: 0, len: 0 });
        }
    }
    if folded > 0 {
        notes.changed("note outside the chip's range, moved by octaves into it", folded);
    }
    if dropped > 0 {
        notes.lost("pitch-wheel point on a step an ARP holds", dropped);
    }
    notes.lost("Velocity", 0);
    let unpicked = f.parts.len().saturating_sub(parts.len());
    if unpicked > 0 {
        notes.lost("part given no voice", unpicked as u32);
    }
    (song.loop_a, song.loop_r, song.loop_b, song.loop_on) = (0, 0, end as u32, false);
    let save = serde_json::to_value(song.to_save()).map_err(|e| e.to_string())?;
    Ok((save, notes))
}

