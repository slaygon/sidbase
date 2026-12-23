//! The song as a Standard MIDI File, for a DAW: a track for each instrument its notes play, named
//! as the instrument and set to a piano, with the notes' lengths and bends at the song's tempo.
//!
//! The notes are the song's steps, walked a voice at a time through clip edges and gaps as the
//! player walks them. The bends are the pitch lines the clip editor draws (`pack3::bend::view`):
//! the BND lines, and the portamentos, tone portamentos and glides as the emulated player played
//! them (`crate::slides`). An instrument's own programs -- its arpeggio, vibrato and pitch steps --
//! are its sound, and are not in the file.
//!
//! The tempo is the player's own tick map, a tempo for each beat, so the file keeps time with an
//! audio export of the song, and a swing inside the beat moves the notes off the grid, as a DAW
//! swings them. A bend belongs to a channel, not a note: where one instrument sounds on two voices
//! at once, the line of the note struck last bends both.

use std::collections::HashMap;

use midly::num::{u15, u24, u28, u4, u7};
use midly::{Format, Header, MetaMessage, MidiMessage, PitchBend, Smf, Timing, TrackEvent, TrackEventKind};

use crate::song::Song;

// General MIDI's drum channel plays a kit whatever its program, so no track is put on it.
const DRUMS: u8 = 9;
const VELOCITY: u8 = 100;
// MIDI ticks a step at most: a step's halves, thirds, quarters and fifths land on whole ticks.
const PER_STEP: u32 = 120;
// The bend range every synth assumes; a track bending further sets its own with RPN 0, up to the
// widest most synths take. A line past that is held there: four octaves down, a dive is below the
// pitch most notes can sound.
const RANGE: f32 = 2.0;
const WIDEST: f32 = 48.0;

fn is_note(b: u8) -> bool {
    (1..=0x5f).contains(&b)
}

// SIDbase's note 1, C-0, is MIDI's key 12.
fn key(note: u8) -> u8 {
    (note as u32 + 11).min(127) as u8
}

/// What the file holds of a song: the song to its last clip, or where the song exports its loop,
/// from its start point to its end point -- once, as the audio export plays it with no passes.
pub fn span(song: &Song) -> (u32, u32) {
    song.export_range().map_or((0, song.clips_end()), |(a, _, b)| (a, b))
}

/// An arpeggio as its note is written, its steps a note each, or its notes as a chord
/// (`song::MidiExport::arps`).
pub const ARPS_WRITTEN: u8 = 0;
pub const ARPS_STEPS: u8 = 1;
pub const ARPS_CHORDS: u8 = 2;

/// A voice's note: `note` (its key in MIDI's numbering) on `instr`'s track, sounding from `on` to
/// `off` in song ticks (a late note's delay in the fraction), against the pitch line drawn from step
/// `line` of its voice; `struck` where the note starts its instrument's programs.
#[derive(Clone, Debug, PartialEq)]
struct Note {
    voice: usize,
    instr: usize,
    note: u8,
    key: u8,
    on: f64,
    off: f64,
    line: usize,
    struck: bool,
}

/// A note the file writes, of the voice's note `of`: a note of its chord, or of its arpeggio's steps,
/// or the note itself.
struct Part {
    of: usize,
    key: u8,
    on: f64,
    off: f64,
    vel: u8,
}

// A voice's steps from tick 0 to `end` as one stream through its clips and the gaps between them --
// [note][flags][instr][glide] beside the command lane's [type][p1][p2] -- each note at its clip's
// transpose unless the step opts out ($40), and kept as it is where the transpose would take it out
// of the notes.
fn stream(song: &Song, v: usize, end: u32) -> (Vec<u8>, Vec<u8>) {
    let n = end as usize;
    let (mut st, mut cl) = (vec![0u8; n * 4], vec![0u8; n * 3]);
    for g in song.segments(v) {
        let Some(c) = song.arrangement[v].get(g.clip) else { continue };
        let (Some(pat), Some(cmd)) = (song.pool.get(c.seq as usize), song.cmds.get(c.seq as usize)) else { continue };
        for k in 0..g.len as usize {
            let (t, p) = (g.start as usize + k, g.offset as usize + k);
            if t >= n {
                break;
            }
            if let Some(s) = pat.get(4 * p..4 * p + 4) {
                st[4 * t..4 * t + 4].copy_from_slice(s);
                let up = s[0].wrapping_add(c.transpose);
                if is_note(s[0]) && s[1] & 0x40 == 0 && is_note(up) {
                    st[4 * t] = up;
                }
            }
            if let Some(x) = cmd.get(3 * p..3 * p + 3) {
                cl[3 * t..3 * t + 3].copy_from_slice(x);
            }
        }
    }
    (st, cl)
}

// A voice's notes, struck as the player strikes them: only a plain note selects its instrument and
// strikes; a tie or a glide takes the sounding note to its pitch with neither -- the glide sliding
// there -- and sounds where the gate is up or the tie raises it ($01); a gate-off ends the note; and
// a key-on on a hold ($80) strikes the sounding note again where the gate is down. `late(t, frames)`
// is how far into tick t a note that many frames late starts.
fn walk(st: &[u8], v: usize, late: &dyn Fn(usize, u8) -> f64, out: &mut Vec<Note>) {
    let n = st.len() / 4;
    let strike = |out: &mut Vec<Note>, open: &mut Option<usize>, at: f64, (note, instr, line): (u8, usize, usize), struck: bool| {
        if let Some(i) = open.take() {
            out[i].off = at;
        }
        out.push(Note { voice: v, instr, note, key: key(note), on: at, off: n as f64, line, struck });
        *open = Some(out.len() - 1);
    };
    let mut gate = false;
    let mut open: Option<usize> = None;
    // the voice's note, its instrument, and the step its pitch line is drawn from
    let mut sounding: Option<(u8, usize, usize)> = None;
    for t in 0..n {
        let (nt, fl, ins) = (st[4 * t], st[4 * t + 1], st[4 * t + 2] as usize);
        let at = t as f64 + if is_note(nt) { late(t, fl >> 1 & 7) } else { 0.0 };
        if is_note(nt) && fl & 0x90 != 0 {
            let instr = sounding.map_or(ins, |s| s.1);
            sounding = Some((nt, instr, t));
            if gate || fl & 0x81 == 0x81 {
                gate = true;
                strike(out, &mut open, at, (nt, instr, t), false);
            }
        } else if is_note(nt) {
            gate = true;
            sounding = Some((nt, ins, t));
            strike(out, &mut open, at, (nt, ins, t), true);
        } else if nt == 0x60 {
            if let Some(i) = open.take() {
                out[i].off = t as f64;
            }
            gate = false;
        } else if nt == 0 && fl & 0x80 != 0 && !gate {
            if let Some(s) = sounding {
                gate = true;
                strike(out, &mut open, t as f64, s, false);
            }
        }
    }
}

// Where the Arp program a voice's notes play changes, as (step, the pool lane holding it, None
// for its instrument's own), from step 0's own: a plain note starts from its instrument's own, but
// under Sticky ARP; an ARP selects its program from its step on, the note struck there included,
// and an empty one hands the note back to its instrument's.
fn arp_changes(st: &[u8], cl: &[u8], sticky: bool) -> Vec<(usize, Option<usize>)> {
    let mut out = vec![(0, None)];
    for t in 0..st.len() / 4 {
        let mut sel = out.last().map_or(None, |c| c.1);
        if is_note(st[4 * t]) && st[4 * t + 1] & 0x90 == 0 && !sticky {
            sel = None;
        }
        if cl.get(3 * t) == Some(&crate::cmds::ARP) {
            sel = Some(cl[3 * t + 1] as usize).filter(|&l| l != 0);
        }
        if out.last().map(|c| c.1) != Some(sel) {
            out.push((t, sel));
        }
    }
    out
}

// The offsets a program steps a note through, where it is an arpeggio: two or more apart in what it
// loops on, its fixed notes left out, since those shape the sound rather than play notes. Before
// the loop is the sound's attack. An offset is the 7 bits the player adds to the note and masks
// the sum to, so $7e is two down.
fn chord_of(cells: &[(u8, bool)]) -> Vec<i8> {
    let signed = |v: u8| ((v & 0x7f) as i8) << 1 >> 1;
    let mut offs: Vec<i8> = cells.iter().filter(|c| !c.1 && c.0 != crate::song::LANE_MARKER).map(|c| signed(c.0)).collect();
    offs.sort_unstable();
    offs.dedup();
    if offs.len() < 2 { Vec::new() } else { offs }
}

// An instrument's Pitch program as an arpeggio, as the lane walks it frame by frame; none where it
// accumulates, which climbs rather than repeats.
fn pitch_chord(song: &Song, instr: usize) -> Vec<i8> {
    let Some(lane) = song.instr_lanes.get(instr).and_then(|l| song.lanes.get(l[0] as usize).filter(|_| l[0] != 0)) else { return Vec::new() };
    let Ok((_, lp)) = crate::pack3::wave::pitch_values(Some(lane)) else { return Vec::new() };
    let offs = chord_of(&lp.iter().map(|&(v, fixed)| (v, fixed & 1 != 0)).collect::<Vec<_>>());
    let accumulates = song.instruments[instr * 19 + 3] & 1 == 0;
    if accumulates { Vec::new() } else { offs }
}

// The Arp program in pool lane `lane` as an arpeggio: what it loops on.
fn arp_chord(song: &Song, lane: usize) -> Vec<i8> {
    let (Some((cells, _, rp, _)), Some(l)) = (song.arp_key(lane), song.lanes.get(lane)) else { return Vec::new() };
    let lo = (l.start as usize).min(l.repeat as usize);
    chord_of(&cells.iter().enumerate().skip(rp).map(|(k, &c)| (c, l.step_fixed(lo + k))).collect::<Vec<_>>())
}

// What the player played, frame by frame from the first tick: each frame's place on the time line (its
// tick plus how far into the tick it is), and each voice's frequency and envelope level at its end.
struct Played {
    at: Vec<f64>,
    freq: Vec<[u16; 3]>,
    level: Vec<[u8; 3]>,
}

fn play(song: &Song, end: u32) -> Result<Played, String> {
    let mut m = crate::edpack3::Preview::for_song(song, &crate::pack3::Opts::for_song(song, ""))?;
    let (lo_at, hi_at) = match (m.img.sym("v_freqlo"), m.img.sym("v_freqhi")) {
        (Some(l), Some(h)) => (l as usize, h as usize),
        _ => return Err("the player has no frequency to read".into()),
    };
    let (mut tick_of, mut freq, mut writes) = (Vec::new(), Vec::new(), Vec::new());
    m.to_tick();
    // as `slides::Pass` stops: at the song's wrap, the end, or 20 minutes of a single-speed song
    while tick_of.len() < 60_000 {
        m.play_frame();
        let t = m.tick().saturating_sub(1);
        if tick_of.last().is_some_and(|&q| t < q) || t >= end {
            break;
        }
        let ram = &m.bus.ram;
        tick_of.push(t);
        freq.push([0usize, 7, 14].map(|o| ram[lo_at + o] as u16 | (ram[hi_at + o] as u16) << 8));
        let base = m.frame_base();
        writes.push(m.bus.writes.iter().filter(|w| w.1 < 0x15 && w.1 % 7 >= 4).map(|&(c, r, v)| ((c - base) as u32, r, v)).collect());
    }
    let mut at = vec![0f64; tick_of.len()];
    let mut k = 0;
    while k < tick_of.len() {
        let e = (k..tick_of.len()).find(|&j| tick_of[j] != tick_of[k]).unwrap_or(tick_of.len());
        for (j, a) in at.iter_mut().enumerate().take(e).skip(k) {
            *a = tick_of[k] as f64 + (j - k) as f64 / (e - k) as f64;
        }
        k = e;
    }
    Ok(Played { at, freq, level: crate::envelope::levels(&writes) })
}

// The value of a drawn pitch line at `x`, between its vertices; after a jump, the value it jumps to.
fn line_at(line: &[(f64, f32)], x: f64) -> f32 {
    let k = line.iter().rposition(|v| v.0 <= x).unwrap_or(0);
    match (line.get(k), line.get(k + 1)) {
        (Some(a), Some(b)) if b.0 > a.0 && x > a.0 => a.1 + (b.1 - a.1) * ((x - a.0) / (b.0 - a.0)) as f32,
        (Some(a), _) => a.1,
        _ => 0.0,
    }
}

// Song ticks as MIDI ticks: a beat of `beat` steps is `beat * per_step` MIDI ticks, and a place
// inside it lies as far into those as it lies into the beat's time -- on the grid where the beat's
// steps are even, off it by the swing where they are not.
struct Grid {
    start: u32,
    beat: u32,
    per_step: u32,
    // seconds at the start of each tick, from tick 0
    secs: Vec<f64>,
}

impl Grid {
    fn time(&self, x: f64) -> f64 {
        let last = self.secs.len().saturating_sub(2);
        let t = (x.max(0.0).floor() as usize).min(last);
        let f = (x - t as f64).clamp(0.0, 1.0);
        self.secs[t] + f * (self.secs[t + 1] - self.secs[t])
    }

    fn beat_of(&self, x: f64) -> f64 {
        ((x - self.start as f64) / self.beat as f64).floor().max(0.0)
    }

    // The beat's seconds, from its start to the next beat's.
    fn beat_span(&self, b: f64) -> (f64, f64) {
        let b0 = self.start as f64 + b * self.beat as f64;
        (self.time(b0), self.time(b0 + self.beat as f64))
    }

    fn tick(&self, x: f64) -> u32 {
        let b = self.beat_of(x);
        let (s0, s1) = self.beat_span(b);
        let into = if s1 > s0 {
            ((self.time(x) - s0) / (s1 - s0)).clamp(0.0, 1.0)
        } else {
            (x - self.start as f64) / self.beat as f64 - b
        };
        ((b + into) * (self.beat * self.per_step) as f64).round() as u32
    }
}

fn meta(tick: u32, m: MetaMessage<'_>) -> (u32, TrackEventKind<'_>) {
    (tick, TrackEventKind::Meta(m))
}

fn midi<'a>(tick: u32, channel: u8, message: MidiMessage) -> (u32, TrackEventKind<'a>) {
    (tick, TrackEventKind::Midi { channel: u4::new(channel), message })
}

fn cc<'a>(channel: u8, controller: u8, value: u8) -> (u32, TrackEventKind<'a>) {
    midi(0, channel, MidiMessage::Controller { controller: u7::new(controller), value: u7::new(value) })
}

// Events at absolute ticks as a track: in time order, those on one tick in the order they were made,
// and the end of the track at `end` or after its last event.
fn track(mut evs: Vec<(u32, TrackEventKind<'_>)>, end: u32) -> Vec<TrackEvent<'_>> {
    evs.sort_by_key(|e| e.0);
    let last = evs.last().map_or(0, |e| e.0).max(end);
    let mut out = Vec::with_capacity(evs.len() + 1);
    let mut at = 0;
    for (tick, kind) in evs {
        out.push(TrackEvent { delta: u28::new(tick - at), kind });
        at = tick;
    }
    out.push(TrackEvent { delta: u28::new(last - at), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) });
    out
}

/// The song from tick `start` to `end` as a format 1 .mid, as `o` has it: a first track holding the
/// tempo and the time signature, named `title` where the song's export title is empty, then a track
/// an instrument. Refused where the song does not play, since its tempo and slides are the player's.
pub fn export(song: &Song, start: u32, end: u32, title: &str, o: &crate::song::MidiExport) -> Result<Vec<u8>, String> {
    if end <= start {
        return Err("the song has no steps to export".into());
    }
    let song = crate::render::run_on(song, end);
    let p = &song.params;
    let sig = o.time_sig.unwrap_or(p.time_sig);
    let beat = o.beat_ticks.unwrap_or(p.beat_ticks).max(1) as u32;
    let den = if sig[1].is_power_of_two() { sig[1] as u32 } else { 4 };
    // a quarter note is beat * den / 4 steps, and its MIDI ticks must be a whole number the
    // header's 15 bits hold
    let per_step = (4..=PER_STEP).rev().find(|&k| k * beat * den % 4 == 0 && k * beat * den / 4 <= 0x7fff).unwrap_or(4);
    let ppq = per_step * beat * den / 4;

    // The player's tick map, to the end of the beat the export ends in.
    let last = start + (end - start).div_ceil(beat) * beat;
    let mut m = crate::edpack3::Preview::for_song(&song, &crate::pack3::Opts::for_song(&song, ""))?;
    let calls = m.tick_calls(last + 1);
    let call = crate::PAL_FRAME as f64 / crate::CLOCK_PAL / p.tempo_calls() as f64;
    let grid = Grid { start, beat, per_step, secs: calls.iter().map(|&c| c as f64 * call).collect() };
    let tick_len = |t: usize| calls.get(t + 1).zip(calls.get(t)).map_or(1, |(b, a)| (b - a).max(1));
    let late = |t: usize, frames: u8| (frames as f64 * p.tempo_calls() as f64 / tick_len(t) as f64).min(0.99);

    // The notes and the pitch lines they follow, a voice at a time.
    let slides = crate::slides::run(&song)?;
    let (lo, hi, top) = crate::pack3::freq_table_for(p);
    let ftab: Vec<u32> = lo.iter().zip(&hi).map(|(&l, &h)| l as u32 | (h as u32) << 8).collect();
    let pitch = p.bend_rule == 1 && p.pitch_layer == 0;
    let mut notes: Vec<Note> = Vec::new();
    // per voice: the step a line is drawn from -> (the step it runs to, the line)
    let mut lines: Vec<HashMap<usize, (usize, Vec<(f64, f32)>)>> = Vec::new();
    // per voice, where the Arp program in force changes; none where the song plays no Arp program
    let arp_on = crate::pack3::arp_lane_for_song(&song);
    let mut arps: Vec<Vec<(usize, Option<usize>)>> = Vec::new();
    for v in 0..song.arrangement.len() {
        let (st, cl) = stream(&song, v, end);
        arps.push(if arp_on { arp_changes(&st, &cl, p.arp_sticky == 1) } else { Vec::new() });
        let mut seats: HashMap<u32, [u8; 3]> = HashMap::new();
        for e in song.automation.get(v).map_or(&[][..], |a| &a[..]) {
            seats.entry(u16::from_le_bytes([e[0], e[1]]) as u32).or_insert([e[2], e[3], e[4]]);
        }
        let measured = |j: usize| -> Option<&crate::slides::Slide> {
            let t = j as u32;
            slides.at(v, t, crate::slides::step_key(st.get(4 * j..)?, cl.get(3 * j..)?))
                .or_else(|| seats.get(&t).and_then(|&e| slides.at_seat(v, t, e)))
        };
        let view = crate::pack3::bend::view(&st, &cl, &ftab, top as usize, &|_| None, &measured, pitch);
        lines.push(view.into_iter().map(|s| (s.from, (s.to, s.line))).collect());
        walk(&st, v, &late, &mut notes);
    }
    notes.retain(|n| n.off > start as f64 && n.on < end as f64);
    for n in &mut notes {
        n.on = n.on.max(start as f64);
        n.off = n.off.min(end as f64);
    }

    // What the file writes of each note: the note, or the notes of its arpeggio -- what the
    // instrument's Pitch program loops on, and the Arp program in force over the note until `until`,
    // a part from where each takes over.
    let own_arp = |instr: usize| song.instr_lanes.get(instr).map_or(0, |l| l[crate::song::ARP_SLOT] as usize);
    let chord = |n: &Note, sel: Option<usize>| -> Vec<i8> {
        let mut c = pitch_chord(&song, n.instr);
        if arp_on {
            c.extend(arp_chord(&song, sel.unwrap_or(own_arp(n.instr))));
        }
        c.sort_unstable();
        c.dedup();
        c
    };
    let programs = |n: &Note, until: f64| -> Vec<(f64, Option<usize>)> {
        let ch = &arps[n.voice];
        let first = ch.iter().rev().find(|c| c.0 <= n.on.floor() as usize).and_then(|c| c.1);
        let mut out = vec![(n.on, first)];
        out.extend(ch.iter().filter(|c| c.0 as f64 > n.on && (c.0 as f64) < until).map(|c| (c.0 as f64, c.1)));
        out
    };
    let key_at = |n: &Note, off: i8| (n.note as i32 + off as i32 + 11).clamp(0, 127) as u8;
    // a frequency word the note table holds, as the note it is
    let notes_of_word: HashMap<u16, u8> = (1..=0x5fusize).rev().map(|i| (lo[i] as u16 | (hi[i] as u16) << 8, i as u8)).collect();
    let heard = if o.arps == ARPS_STEPS { Some(play(&song, end)?) } else { None };
    let mut parts: Vec<Part> = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        let next = notes.get(i + 1).filter(|m| m.voice == n.voice).map_or(end as f64, |m| m.on);
        let written = Part { of: i, key: n.key, on: n.on, off: n.off, vel: VELOCITY };
        match (o.arps, &heard) {
            // a chord for as long as the note sounds, changing where an ARP changes its program
            (ARPS_CHORDS, _) => {
                let ps = programs(n, n.off);
                for (k, &(a, sel)) in ps.iter().enumerate() {
                    let b = ps.get(k + 1).map_or(n.off, |x| x.0);
                    match chord(n, sel) {
                        offs if offs.is_empty() => parts.push(Part { on: a, off: b, ..written }),
                        offs => parts.extend(offs.iter().map(|&off| Part { of: i, key: key_at(n, off), on: a, off: b, vel: VELOCITY })),
                    }
                }
            }
            // A note each step, when the player stepped -- a frame whose frequency is that offset's
            // note -- on into the release as the chip plays it, until the next note: as loud as the
            // note while the gate is up, then as the envelope falls from where the gate left it. A
            // frame on any other pitch -- a fixed note, the attack, a bend -- leaves the step as it was.
            (ARPS_STEPS, Some(h)) => {
                let mut offs: Vec<i8> = programs(n, next).iter().flat_map(|&(_, sel)| chord(n, sel)).collect();
                offs.sort_unstable();
                offs.dedup();
                let (f0, f1) = (h.at.partition_point(|&x| x < n.on), h.at.partition_point(|&x| x < next));
                let fall = h.at.partition_point(|&x| x < n.off);
                let left = h.level.get(fall).map_or(0, |l| l[n.voice]) as f64;
                let mut steps: Vec<(f64, i8, u8)> = Vec::new();
                for f in f0..f1 {
                    let Some(&w) = notes_of_word.get(&h.freq[f][n.voice]) else { continue };
                    let off = w as i32 - n.note as i32;
                    if !offs.iter().any(|&o| o as i32 == off) || steps.last().is_some_and(|s| s.1 as i32 == off) {
                        continue;
                    }
                    let vel = if f < fall { VELOCITY as f64 } else if left > 0.0 { VELOCITY as f64 * h.level[f][n.voice] as f64 / left } else { 0.0 };
                    if vel < 0.5 {
                        break;
                    }
                    steps.push((h.at[f], off as i8, (vel.round() as u8).min(127)));
                }
                if steps.is_empty() {
                    parts.push(written);
                    continue;
                }
                steps[0].0 = n.on;
                let quiet = if n.off < next { (fall..f1).find(|&f| h.level[f][n.voice] == 0).map_or(next, |f| h.at[f]) } else { next };
                for (k, &(a, off, vel)) in steps.iter().enumerate() {
                    let b = steps.get(k + 1).map_or(quiet.max(a), |s| s.0);
                    parts.push(Part { of: i, key: key_at(n, off), on: a, off: b, vel });
                }
            }
            _ => parts.push(written),
        }
    }
    parts.retain(|q| q.off > q.on);

    // The instruments the notes play, a track each, in the song's order.
    let mut instrs: Vec<usize> = notes.iter().map(|n| n.instr).collect();
    instrs.sort_unstable();
    instrs.dedup();
    let names: Vec<String> = instrs.iter().map(|&i| match song.names.get(i).filter(|n| !n.is_empty()) {
        Some(n) => n.clone(),
        None => format!("Instrument {i:02X}"),
    }).collect();
    let title = if song.export.title.is_empty() { title.to_string() } else { song.export.title.clone() };
    let end_tick = grid.tick(end as f64);

    let mut conductor = vec![
        meta(0, MetaMessage::TrackName(title.as_bytes())),
        meta(0, MetaMessage::TimeSignature(sig[0].max(1), den.trailing_zeros() as u8, (96 / den).max(1) as u8, 8)),
    ];
    let mut tempo = None;
    let beats = (end - start).div_ceil(beat);
    for b in 0..beats {
        let (s0, s1) = grid.beat_span(b as f64);
        let us = ((s1 - s0) * 1e6 * den as f64 / 4.0).round().clamp(1.0, 0xff_ffff as f64) as u32;
        if tempo != Some(us) {
            conductor.push(meta(b * beat * per_step, MetaMessage::Tempo(u24::new(us))));
            tempo = Some(us);
        }
    }
    let mut tracks = vec![track(conductor, end_tick)];

    let channels: Vec<u8> = (0..16).filter(|&c| c != DRUMS).collect();
    for (k, (&instr, name)) in instrs.iter().zip(&names).enumerate() {
        let ch = channels[k % channels.len()];
        // (tick, order, the voice's note, what) -- order: a note ends, then one starts, then bends
        let mut evs: Vec<(u32, u8, usize, Mark)> = Vec::new();
        let mut widest = 0f32;
        for q in parts.iter().filter(|q| notes[q.of].instr == instr) {
            let n = &notes[q.of];
            let (on, off) = (grid.tick(q.on), grid.tick(q.off));
            evs.push((off.max(on + 1), 0, q.of, Mark::Off(q.key)));
            let first = lines[n.voice].get(&n.line).map_or(0.0, |l| line_at(&l.1, q.on));
            widest = widest.max(first.abs());
            evs.push((on, 1, q.of, Mark::On(q.key, first, q.vel)));
        }
        // a voice's note bends the channel once, whatever notes the file writes of it
        let mut bent: Vec<usize> = parts.iter().filter(|q| notes[q.of].instr == instr).map(|q| q.of).collect();
        bent.dedup();
        for id in bent {
            let n = &notes[id];
            let Some((to, line)) = lines[n.voice].get(&n.line) else { continue };
            // a call at a time, from the note's start to where its line last moves
            let moves = (1..line.len()).rev().find(|&i| line[i].1 != line[i - 1].1).map_or(f64::NEG_INFINITY, |i| line[i].0);
            let stop = moves.min(*to as f64).min(end as f64);
            let mut t = n.on.floor() as usize;
            while (t as f64) <= stop {
                let len = tick_len(t);
                for i in 0..len {
                    let x = t as f64 + i as f64 / len as f64;
                    if x > n.on && x <= stop {
                        let y = line_at(line, x);
                        widest = widest.max(y.abs());
                        evs.push((grid.tick(x), 2, id, Mark::Bend(y)));
                    }
                }
                t += 1;
            }
            if moves > n.on && moves <= stop {
                evs.push((grid.tick(moves), 2, id, Mark::Bend(line_at(line, moves))));
            }
        }
        // a line's end measured off the note table lands a hair either side of its semitones: a cent
        // over is the semitone, not the next one up
        let range = (widest - 0.01).ceil().clamp(RANGE, WIDEST);
        let bend = |y: f32| PitchBend::from_int((y / range * 8192.0).round().clamp(-8192.0, 8191.0) as i16);
        let mut out = vec![
            meta(0, MetaMessage::TrackName(name.as_bytes())),
            meta(0, MetaMessage::InstrumentName(name.as_bytes())),
            midi(0, ch, MidiMessage::ProgramChange { program: u7::new(0) }),
        ];
        if range > RANGE {
            out.extend([cc(ch, 101, 0), cc(ch, 100, 0), cc(ch, 6, range as u8), cc(ch, 38, 0), cc(ch, 101, 127), cc(ch, 100, 127)]);
        }
        // A key struck again while it sounds on another voice is struck again, and ends with the last
        // of them: a second note-on of a key already sounding leaves a synth holding the first. Two
        // voices striking it on one tick are one note. A line bends the channel only while its note
        // is the one struck last.
        evs.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        let (mut held, mut struck, mut owner, mut now) = ([0u16; 128], [u32::MAX; 128], None, PitchBend::from_int(0));
        for (tick, _, id, mark) in evs {
            match mark {
                Mark::Off(k) => {
                    held[k as usize] = held[k as usize].saturating_sub(1);
                    if held[k as usize] == 0 {
                        out.push(midi(tick, ch, MidiMessage::NoteOff { key: u7::new(k), vel: u7::new(64) }));
                    }
                }
                Mark::On(k, y, vel) => {
                    owner = Some(id);
                    if bend(y) != now {
                        now = bend(y);
                        out.push(midi(tick, ch, MidiMessage::PitchBend { bend: now }));
                    }
                    if struck[k as usize] != tick || held[k as usize] == 0 {
                        if held[k as usize] > 0 {
                            out.push(midi(tick, ch, MidiMessage::NoteOff { key: u7::new(k), vel: u7::new(64) }));
                        }
                        out.push(midi(tick, ch, MidiMessage::NoteOn { key: u7::new(k), vel: u7::new(vel) }));
                        struck[k as usize] = tick;
                    }
                    held[k as usize] += 1;
                }
                Mark::Bend(y) if owner == Some(id) && bend(y) != now => {
                    now = bend(y);
                    out.push(midi(tick, ch, MidiMessage::PitchBend { bend: now }));
                }
                Mark::Bend(_) => {}
            }
        }
        tracks.push(track(out, end_tick));
    }

    let smf = Smf { header: Header::new(Format::Parallel, Timing::Metrical(u15::new(ppq as u16))), tracks };
    let mut bytes = Vec::new();
    smf.write_std(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

// What happens to a track's note at a MIDI tick.
#[derive(Clone, Copy, Debug)]
enum Mark {
    Off(u8),
    // the key, the line's value it starts on, and its velocity
    On(u8, f32, u8),
    Bend(f32),
}

