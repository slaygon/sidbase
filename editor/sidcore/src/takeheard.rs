//! When a take's events are heard, live and played back, for one instrument on one voice: what a take
//! places each event by, so that played back it is heard where it was heard while it was played
//! (`take_resolve`). Live, a key's post lands on the machine and the chip inside the frame under way,
//! where the callback's drain puts it, and is heard as the instrument and the frame left make it; played
//! back, a step's event is heard as the player and the chip make it after the step's anchor. Both are
//! walked off the images themselves (`onsets::probe_walk`), on a thread of their own.

use crate::onsets::{self, At, Kind, LiveEv, Probe, Timed};
use crate::pack3::{self, image::Image3, Opts};
use crate::song::{ClipInst, Song};
use crate::{cmds, metro, CLOCK_PAL, CYCLES_PER_FRAME};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

/// When a take's events by one instrument on one voice are heard, ms of chip time: live, after the
/// post's landing, for each eighth of a frame left before the next frame's writes (`live[row][k]`, k
/// eighths left); played back, after the step's anchor. The rows are a note's, a tie's, a key-up's,
/// the vibrato stick's and the wheel's (`HEARD_*`). A key-up is timed by its gate going down, which
/// the player can drop a gate lead before the step, so its playback time can be below 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HeardMs {
    pub live: [[f32; 9]; 5],
    pub play: [f32; 5],
}
pub const HEARD_NOTE: usize = 0;
pub const HEARD_TIE: usize = 1;
pub const HEARD_OFF: usize = 2;
pub const HEARD_STICK: usize = 3;
pub const HEARD_BEND: usize = 4;

const FR: u32 = CYCLES_PER_FRAME;
// the walks run the song from its start, and the live events land from this frame on
const FROM: u64 = 120;
const REPS: usize = 3;

// The cycle into a frame where k eighths of it are left.
fn left_at(k: u32) -> u32 {
    FR - k * FR / 8
}

fn ms(cycles: f64) -> f32 {
    (cycles * 1000.0 / CLOCK_PAL) as f32
}

fn median(v: &[f32]) -> f32 {
    let mut x: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    x.sort_by(f32::total_cmp);
    if x.is_empty() { f32::NAN } else { x[x.len() / 2] }
}

// The lower quartile: a note the chip starts at once, where one the rate counter's wrap holds back is
// the later cluster.
fn lower_quartile(v: &[f32]) -> f32 {
    let mut x: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    x.sort_by(f32::total_cmp);
    if x.is_empty() { f32::NAN } else { x[x.len() / 4] }
}

// The first frequency write at or after cycle `from` where walk `b` gave voice `v` another value than
// walk `a`, ms after `from`: the frequency in effect at a cycle is the last write at or before it.
fn first_change(a: &Timed, b: &Timed, v: usize, from: u64) -> Option<f32> {
    let at = |w: &[(u64, u16)], t: u64| w.iter().rev().find(|x| x.0 <= t).map(|x| x.1);
    let (fa, fb) = (&a.voice_freqs[v], &b.voice_freqs[v]);
    let mut ts: Vec<u64> = fa.iter().chain(fb.iter()).map(|x| x.0).filter(|&t| t >= from).collect();
    ts.sort_unstable();
    ts.dedup();
    ts.into_iter().find(|&t| at(fa, t) != at(fb, t)).map(|t| ms((t - from) as f64))
}

// The notes voice `v` strikes on [a, b) as (instrument, note).
fn struck_in(song: &Song, v: usize, a: u32, b: u32) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    for g in song.segments(v) {
        let c = &song.arrangement[v][g.clip];
        let Some(p) = song.pool.get(c.seq as usize) else { continue };
        for t in g.start.max(a)..(g.start + g.len).min(b) {
            let r = (g.offset + t - g.start) as usize * 4;
            let Some(st) = p.get(r..r + 4) else { break };
            if (1..0x60).contains(&st[0]) && st[1] & 0x90 == 0 {
                out.push((st[2], (st[0] as i32 + c.transpose as i8 as i32).clamp(1, 0x5f) as u8));
            }
        }
    }
    out
}

/// The note voice `v` plays instrument `instr` on most in `song`, or C-4.
pub fn usual_note(song: &Song, v: usize, instr: u8) -> u8 {
    let mut count: std::collections::BTreeMap<u8, u32> = Default::default();
    for (i, n) in struck_in(song, v, 0, song.clips_end().min(4000)) {
        if i == instr {
            *count.entry(n).or_default() += 1;
        }
    }
    count.into_iter().max_by_key(|x| x.1).map_or(0x31, |x| x.0)
}

/// `song` with voice `v` playing `ev` instead of its own clips -- (step, what, late frames), what 0 a
/// note, 1 a tie onto the note before at `note + 2`, 2 a release -- and the commands `cmds` (step,
/// [op, p1, p2]) beside them, in clips of 255 steps from tick 0.
pub fn with_events(song: &Song, v: usize, ev: &[(u32, u8, u8)], cmds: &[(u32, [u8; 3])], note: u8, instr: u8) -> Song {
    let mut c = song.clone();
    let end = ev.iter().map(|n| n.0).chain(cmds.iter().map(|x| x.0)).max().unwrap_or(0) + 16;
    c.arrangement[v].clear();
    for k in 0..end.div_ceil(255) {
        let mut pat = vec![0u8; 255 * 4];
        let mut cmd = vec![0u8; 255 * 3];
        for &(t, what, late) in ev.iter().filter(|e| e.0 / 255 == k) {
            let o = (t % 255) as usize * 4;
            let row = match what {
                0 => [note, late.min(7) << 1, instr, 0],
                1 => [note + 2, 0x80 | late.min(7) << 1, instr, 0],
                _ => [0x60, 0, 0, 0],
            };
            pat[o..o + 4].copy_from_slice(&row);
        }
        for &(t, x) in cmds.iter().filter(|e| e.0 / 255 == k) {
            let o = (t % 255) as usize * 3;
            cmd[o..o + 3].copy_from_slice(&x);
        }
        let seq = c.pool.len() as u8;
        c.pool.push(pat);
        c.cmds.push(cmd);
        c.arrangement[v].push(ClipInst { start: k * 255, transpose: 0, seq, name: String::new(), offset: 0, len: 0 });
    }
    c
}

/// The live half of a heard table, off `img`, the image a take plays: walked from tick 0 on a fresh
/// chip of `model`, and for each k = 0..8 eighths of a frame left a note of record `rec` landed there
/// and let go 7 frames on at the same point, a note held and tied onto 5 frames on there, and the
/// stick's preset row run on a held note there -- three times over, each time's median. A note and a
/// tie are timed by `onsets::Def::NewSound`, a key-up by its gate's write, the stick by the first
/// frequency it changes against the same walk without it. A tie only where the image has one, and a
/// chord changed under an arpeggio, which rides no tie, is timed as the stick is where it has none; the
/// stick only where the image has its rows.
pub fn take_live(img: &Image3, model: u8, v: usize, rec: u8, note: u8, stop: &dyn Fn() -> bool) -> Result<[[f32; 9]; 5], String> {
    let tie = img.sym.contains_key("chan_tick.tie");
    let rows = img.packed.live_rows;
    let mut probes = Vec::new();
    // the probe each live time is (row, k), and the stick's moves with the frame they land in
    let mut what: Vec<(usize, usize)> = Vec::new();
    let mut sticks: Vec<(usize, usize)> = Vec::new();
    let mut f = FROM;
    let land = |frame: u64, cycle: u32, ev: LiveEv, kind: Kind| Probe { voice: v, kind, at: At::Land { frame, cycle, ev } };
    if let Some((vib, back)) = rows {
        for _ in 0..REPS {
            for k in 0..=8u32 {
                probes.push(land(f, FR / 2, LiveEv::Note { note, rec }, Kind::Note));
                what.push((usize::MAX, 0));
                probes.push(land(f + 6, left_at(k), LiveEv::Cmd { row: vib }, Kind::Cmd));
                sticks.push((probes.len() - 1, k as usize));
                what.push((usize::MAX, 0));
                probes.push(land(f + 12, FR / 2, LiveEv::Cmd { row: back }, Kind::Cmd));
                what.push((usize::MAX, 0));
                probes.push(land(f + 14, FR / 2, LiveEv::Off, Kind::Off));
                what.push((usize::MAX, 0));
                f += 20;
            }
        }
    }
    let stick_end = f;
    for _ in 0..REPS {
        for k in 0..=8u32 {
            probes.push(land(f, left_at(k), LiveEv::Note { note, rec }, Kind::Note));
            what.push((HEARD_NOTE, k as usize));
            probes.push(land(f + 7, left_at(k), LiveEv::Off, Kind::Off));
            what.push((HEARD_OFF, k as usize));
            f += 16;
            if tie {
                probes.push(land(f, FR / 2, LiveEv::Note { note, rec }, Kind::Note));
                what.push((usize::MAX, 0));
                probes.push(land(f + 5, left_at(k), LiveEv::Tie { note: note + 2 }, Kind::Tie));
                what.push((HEARD_TIE, k as usize));
                probes.push(land(f + 11, FR / 2, LiveEv::Off, Kind::Off));
                what.push((usize::MAX, 0));
                f += 20;
            }
        }
    }
    let walked = onsets::probe_walk(img.clone(), model, &probes, f + 20, stop)?;
    let mut raw: [Vec<Vec<f32>>; 5] = std::array::from_fn(|_| vec![Vec::new(); 9]);
    for (i, &(row, k)) in what.iter().enumerate() {
        if let (Some(x), true) = (walked.at[i], row < 5) {
            raw[row][k].push(x);
        }
    }
    if !sticks.is_empty() {
        // the same walk with the stick's rows left out, as far as the stick's notes go
        let plain: Vec<Probe> = probes.iter().copied().filter(|p| !matches!(p.at, At::Land { ev: LiveEv::Cmd { .. }, .. })).collect();
        let without = onsets::probe_walk(img.clone(), model, &plain, stick_end + 20, stop)?;
        for &(i, k) in &sticks {
            if let Some(x) = walked.anchors[i].and_then(|at| first_change(&without, &walked, v, at)) {
                raw[HEARD_STICK][k].push(x);
            }
        }
    }
    let mut live: [[f32; 9]; 5] = std::array::from_fn(|r| std::array::from_fn(|k| median(&raw[r][k])));
    if !tie {
        live[HEARD_TIE] = live[HEARD_STICK];
    }
    live[HEARD_BEND] = [0.0; 9];
    Ok(live)
}

/// The song a take's events are timed on as it plays them back: `song` with voice `v` playing
/// instrument `instr`'s `note` -- held, with the stick's Vibrato (`vib`) two steps in, and held with a
/// bend dot of a semitone two steps in, four of each; then struck a beat, two and four beats apart, each
/// let go a quarter and half of the way to the next, four of each and every other one `late` frames late
/// where that is above 0; then held, tied a beat on and let go a beat after. The same song without the
/// two commands beside it, and what each probe of the first times.
pub fn take_play_song(song: &Song, v: usize, instr: u8, note: u8, vib: [u8; 2], late: u8) -> (Song, Song, Vec<Probe>, Vec<PlayEv>) {
    let p = &song.params;
    let bt = p.beat_ticks.max(2) as u32;
    let on_beat = |t: u32| metro::beat_at(t, p.beat_ticks, p.time_sig[0]).is_some();
    let mut ev: Vec<(u32, u8, u8)> = Vec::new();
    let mut cmd: Vec<(u32, [u8; 3])> = Vec::new();
    let mut probes = Vec::new();
    let mut what = Vec::new();
    let step = |tick: u32, late: u8, kind: Kind| Probe { voice: v, kind, at: At::Step { tick, late } };
    let mut t = 16;
    let next_beat = |t: &mut u32| {
        while !on_beat(*t) {
            *t += 1;
        }
    };
    for c in [[cmds::VIBSET, vib[0], vib[1]], [cmds::BND, 1, 0]] {
        for _ in 0..4 {
            next_beat(&mut t);
            ev.push((t, 0, 0));
            ev.push((t + 2 * bt, 2, 0));
            cmd.push((t + 2, c));
            probes.push(step(t + 2, 0, Kind::Cmd));
            what.push(if c[0] == cmds::VIBSET { PlayEv::Stick } else { PlayEv::Bend });
            t += 4 * bt;
        }
    }
    for gap in [bt, 2 * bt, 4 * bt] {
        for hold in [(gap / 4).max(1), (gap / 2).max(1)] {
            for k in 0..4 {
                next_beat(&mut t);
                let l = if late > 0 && k % 2 == 1 { late } else { 0 };
                ev.push((t, 0, l));
                probes.push(step(t, l, Kind::Note));
                what.push(if l > 0 { PlayEv::Late } else { PlayEv::Note });
                ev.push((t + hold, 2, 0));
                probes.push(step(t + hold, 0, Kind::Off));
                what.push(PlayEv::Off(probes.len() - 2));
                t += gap;
            }
        }
    }
    for _ in 0..4 {
        next_beat(&mut t);
        ev.push((t, 0, 0));
        probes.push(step(t, 0, Kind::Note));
        what.push(PlayEv::Held);
        ev.push((t + bt, 1, 0));
        probes.push(step(t + bt, 0, Kind::Tie));
        what.push(PlayEv::Tie);
        ev.push((t + 2 * bt, 2, 0));
        probes.push(step(t + 2 * bt, 0, Kind::Off));
        what.push(PlayEv::Off(probes.len() - 3));
        t += 4 * bt;
    }
    (with_events(song, v, &ev, &cmd, note, instr), with_events(song, v, &ev, &[], note, instr), probes, what)
}

/// What a probe of `take_play_song` times: a note on its step, one late, a held note under a tie, a tie,
/// a key-up of the note probe it names, the stick's Vibrato, a bend dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayEv {
    Note,
    Late,
    Held,
    Tie,
    Off(usize),
    Stick,
    Bend,
}

/// The images a take's playback is timed on: `take_play_song`'s two songs, as the song plays a take back.
pub fn play_images(with: &Song, without: &Song) -> Result<(Image3, Image3), String> {
    let build = |s: &Song| {
        let mut o = Opts::for_song(s, "");
        o.exact_bends = false;
        pack3::image::build_caps(s, &o, crate::PREVIEW_PLAYER_ADDR, &mut None)
    };
    Ok((build(with)?, build(without)?))
}

/// The playback half of a heard table, walked from tick 0 on `img` and `plain` (`play_images`) on a
/// fresh chip of `model`: a note by the lower quartile of its `onsets::Def::NewSound` after its step's
/// anchor, a tie by the median; a key-up by its gate going down after its note's first frame, timed from
/// its own step's anchor; the stick's Vibrato and a bend dot by the first frequency they change against
/// the walk without them.
pub fn take_play(img: Image3, plain: Image3, model: u8, probes: &[Probe], what: &[PlayEv], stop: &dyn Fn() -> bool) -> Result<[f32; 5], String> {
    let last = probes.iter().map(|p| if let At::Step { tick, .. } = p.at { tick } else { 0 }).max().unwrap_or(0);
    let frames = (last as u64 + 8) * 64;
    let a = onsets::probe_walk(img, model, probes, frames, stop)?;
    // the commands' notes come first, so the walk without them goes no further than they do
    let cmd_end = what.iter().rposition(|w| matches!(w, PlayEv::Stick | PlayEv::Bend));
    let b = match cmd_end {
        Some(i) => {
            let to = a.anchors[i].map_or(frames, |c| c / FR as u64 + 64);
            Some(onsets::probe_walk(plain, model, &probes[..=i], to, stop)?)
        }
        None => None,
    };
    let (mut note, mut tie, mut off, mut stick, mut bend) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, w) in what.iter().enumerate() {
        match *w {
            PlayEv::Note => note.extend(a.at[i]),
            PlayEv::Tie => tie.extend(a.at[i]),
            PlayEv::Off(n) => {
                // the gate going down after the note's first frame, and no later than a few frames past
                // its own step
                let (Some(own), Some(from)) = (a.anchors[i], a.anchors[n]) else { continue };
                let late = if let At::Step { late, .. } = probes[n].at { late as u64 } else { 0 };
                let after = (from / FR as u64 + 1 + late) * FR as u64;
                let ctl = &a.voice_ctls[probes[i].voice];
                let mut up = ctl.iter().rev().find(|x| x.0 < after).is_some_and(|x| x.1 & 1 != 0);
                for &(c, x) in ctl.iter().filter(|x| x.0 >= after && x.0 < own + 3 * FR as u64) {
                    if up && x & 1 == 0 {
                        off.push(ms(c as f64 - own as f64));
                        break;
                    }
                    up = x & 1 != 0;
                }
            }
            PlayEv::Stick | PlayEv::Bend => {
                let (Some(b), Some(at)) = (b.as_ref(), a.anchors[i]) else { continue };
                if let Some(x) = first_change(b, &a, probes[i].voice, at) {
                    if *w == PlayEv::Stick { stick.push(x) } else { bend.push(x) }
                }
            }
            PlayEv::Late | PlayEv::Held => {}
        }
    }
    Ok([lower_quartile(&note), median(&tie), median(&off), median(&stick), median(&bend)])
}

// Where nothing could time a row: a note heard a frame's writes after its landing and the click's
// delay after its step, as a take places one with no table at all; a tie, which strikes nothing, the
// stick and a bend heard with the step's own writes.
fn fill(h: &mut HeardMs, click_ms: f32) {
    let base: [f32; 9] = std::array::from_fn(|k| ms(k as f64 * FR as f64 / 8.0) + 0.6);
    for (r, row) in h.live.iter_mut().enumerate() {
        if row.iter().all(|x| !x.is_finite()) {
            *row = if r == HEARD_BEND { [0.0; 9] } else { base };
        }
        for k in 0..9 {
            if !row[k].is_finite() {
                // the nearest eighth timed
                let near = (0..9).filter(|&j| row[j].is_finite()).min_by_key(|&j| (j as i32 - k as i32).abs());
                row[k] = near.map_or(base[k], |j| row[j]);
            }
        }
    }
    for (r, p) in h.play.iter_mut().enumerate() {
        if !p.is_finite() {
            *p = match r {
                HEARD_TIE | HEARD_BEND | HEARD_STICK => 0.6,
                HEARD_OFF => 0.0,
                _ => click_ms,
            };
        }
    }
}

// The tables measured, newest first: (voice, song instrument, chip, the live image's RAM and the
// playback image's, hashed), the newest image generation each was found for, the song it was found
// for (`SONG_EPOCH`), and the table.
struct Table {
    key: (u8, u8, u8, u64, u64),
    gen: u32,
    epoch: u32,
    h: HeardMs,
}
static TABLES: Mutex<Vec<Table>> = Mutex::new(Vec::new());
const KEEP: usize = 8;
// What the takes want tables for, (voice, instrument); and the image generation and wants the worker
// last finished, which it is not started again for.
static WANT: Mutex<Vec<(usize, u8)>> = Mutex::new(Vec::new());
static DONE: Mutex<(u32, Vec<(usize, u8)>)> = Mutex::new((u32::MAX, Vec::new()));
static WORKING: AtomicBool = AtomicBool::new(false);
// The songs put in the live song's place, counted (`forget_song`): a table found for one times nothing
// of the next, whose voice and instrument numbers name other sounds.
static SONG_EPOCH: AtomicU32 = AtomicU32::new(0);

/// The heard table for instrument `instr` on voice `v`: with `current`, one found for the images staged
/// now; else the newest found under any image of the live song.
pub fn table(v: usize, instr: u8, current: bool) -> Option<HeardMs> {
    let gen = crate::IMAGE_GEN.load(Ordering::Acquire);
    let epoch = SONG_EPOCH.load(Ordering::Acquire);
    TABLES.lock().unwrap().iter()
        .find(|t| t.key.0 as usize == v && t.key.1 == instr && if current { t.gen == gen } else { t.epoch == epoch })
        .map(|t| t.h)
}

/// A song put in the live song's place: the tables found for the one before it place none of its takes.
pub(crate) fn forget_song() {
    SONG_EPOCH.fetch_add(1, Ordering::AcqRel);
}

/// Whether instrument `instr` on voice `v` has its heard table for the images staged now.
pub fn take_heard_ready(v: usize, instr: u8) -> bool {
    table(v, instr, true).is_some()
}

/// Keeps the heard tables for `want`, (voice, song instrument) -- the voices a take records with their
/// instruments, and those an event of it still waits on -- measured off the images staged now. Called
/// every pass while a voice is armed; the tables are measured off this thread (`spawn`), and an image
/// staged while one is measured stops that walk, for the newest to be measured next.
pub fn take_follow(want: &[(usize, u8)]) {
    let mut w: Vec<(usize, u8)> = want.iter().copied().filter(|x| x.0 < 3).collect();
    w.sort_unstable();
    w.dedup();
    let gen = crate::IMAGE_GEN.load(Ordering::Acquire);
    let missing = w.iter().any(|&(v, i)| !take_heard_ready(v, i));
    let done = { *DONE.lock().unwrap() == (gen, w.clone()) };
    *WANT.lock().unwrap() = w;
    if missing && !done && !WORKING.swap(true, Ordering::AcqRel) {
        spawn();
    }
}

fn ram_key(img: &Image3) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    img.ram.hash(&mut h);
    h.finish()
}

fn spawn() {
    std::thread::spawn(|| {
        loop {
            // an image staged a frame at a time by a gesture settles before it is measured
            std::thread::sleep(std::time::Duration::from_millis(200));
            // the song before the generation: a load stages the new song's image and then counts it,
            // so an image read under the old count may be the new song's, never the other way round
            let epoch = SONG_EPOCH.load(Ordering::Acquire);
            let gen = crate::IMAGE_GEN.load(Ordering::Acquire);
            let want = WANT.lock().unwrap().clone();
            let img = crate::TIME_IMAGE.lock().ok().and_then(|g| g.clone());
            let song = crate::SONG.lock().unwrap().clone();
            let stop = || crate::IMAGE_GEN.load(Ordering::Acquire) != gen;
            if let (Some(img), Some(song)) = (img, song) {
                for &(v, instr) in &want {
                    if stop() {
                        break;
                    }
                    let _ = measure(&img, &song, v, instr, (gen, epoch), &stop);
                }
            }
            if !stop() {
                *DONE.lock().unwrap() = (gen, want);
                break;
            }
        }
        WORKING.store(false, Ordering::Release);
    });
}

// One table for image generation `gen` of song `epoch`: an instrument with no record in the live image
// has none.
fn measure(img: &Image3, song: &Song, v: usize, instr: u8, (gen, epoch): (u32, u32), stop: &dyn Fn() -> bool) -> Result<(), String> {
    let Some(rec) = img.packed.places.recs.iter().position(|p| p.instr == instr) else { return Ok(()) };
    let model = song.params.sid_model;
    let note = usual_note(song, v, instr);
    // late notes beside the others where the live image has room for them, and none where the song
    // played back has not
    let probe = |late: u8| {
        let (with, without, probes, what) = take_play_song(song, v, instr, note, crate::stick_vib(), late);
        play_images(&with, &without).map(|(a, b)| (a, b, probes, what))
    };
    let (pimg, plain, probes, what) = match probe((img.packed.ndl_room > 0) as u8) {
        Err(_) if img.packed.ndl_room > 0 => probe(0)?,
        r => r?,
    };
    let key = (v as u8, instr, model, ram_key(img), ram_key(&pimg));
    {
        let mut g = TABLES.lock().unwrap();
        if let Some(t) = g.iter_mut().find(|t| t.key == key) {
            (t.gen, t.epoch) = (gen, epoch);
            return Ok(());
        }
    }
    let live = take_live(img, model, v, rec as u8, note, stop)?;
    let play = take_play(pimg, plain, model, &probes, &what, stop)?;
    if stop() {
        return Err("stopped".into());
    }
    let mut h = HeardMs { live, play };
    fill(&mut h, crate::settings_ms(&song.params));
    let mut g = TABLES.lock().unwrap();
    g.retain(|t| t.key != key);
    g.insert(0, Table { key, gen, epoch, h });
    g.truncate(KEEP);
    Ok(())
}

