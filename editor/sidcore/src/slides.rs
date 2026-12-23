//! The slides a song plays: every portamento (`CMD_FX` 1/2), tone portamento (`CMD_FX` 3) and
//! glide, measured frame by frame off the emulated player, so the clip editor can draw them as the
//! bend lines they are, beside the ones `pack3::bend::view` works out from `CMD_BND` dots. A
//! composer sees one kind of pitch movement, whatever mechanism carries it.
//!
//! Measured, not modelled, because which frames run an effect is a long list the player keeps:
//! not a tick's own frame under `RT_SKIP 1`, not the voice's fetch frame before every event it
//! decodes, not a frame a wave row sets the frequency on, none once a hard-restart fetch has
//! cleared the slot, and the first one late under `FX_LATE`. A drum whose wave rows hold its
//! pitch can slide on 2 frames of a tick pair where a frame count gives 5. One pass over a song
//! costs ~5 us a frame in the debug build.
//!
//! A slide is drawn as the slide alone: its line counts only the frames on which the effect moved
//! the frequency by its own rate, so a note's opening wave rows, a pitch program running under it
//! and a tie's snap bend nothing -- the roll draws no arpeggio and no vibrato either.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::edpack3::Preview;
use crate::pack3::Opts;
use crate::song::Song;

/// What moved the pitch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `CMD_FX` 1: portamento up, until something takes the slot.
    Up,
    /// `CMD_FX` 2: portamento down.
    Down,
    /// `CMD_FX` 3: tone portamento, toward the note sounding.
    Porta,
    /// A gliding note (`$10` without a tie's `$80`): from the pitch before it to its own.
    Glide,
}

/// One slide, as the player played it the first time through the song.
#[derive(Clone, Debug)]
pub struct Slide {
    /// The tick of the step that armed it: the command's, the gliding note's, or a tie's that the
    /// slide carried on through (a tie cuts a line in the roll, so what follows is a slide of its own).
    pub tick: u32,
    pub kind: Kind,
    /// What armed it -- the step's `[flags & $b0, glide byte, command, p1, p2]`, or `[0, 0, type,
    /// p1, p2]` for an automation seat's -- so a run taken before an edit can tell whether it
    /// still describes the step it is asked about (`Slides::at`).
    pub key: [u8; 5],
    pub seat: bool,
    /// `(ticks since tick, semitones from where the slide started)` from `(0, 0)`, a vertex each
    /// frame the slide moved on and one on the frame before it first did. A frame stands at its
    /// tick plus how far into the tick it is.
    pub line: Vec<(f64, f32)>,
    /// Tone portamento and glide: where the slide started, in semitones from the note it slides to,
    /// so its line lands on 0 there. 0 for the portamentos, which are drawn from where the line is.
    pub from_note: f32,
    /// Tone portamento and glide: the frame it reached its note on, in ticks since `tick`.
    pub landed: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Slides {
    /// Per voice, in tick order.
    pub voices: [Vec<Slide>; 3],
    /// Every portamento's dots, planned off the same pass (`to_points`).
    pub plans: Plans,
    /// Every frame of the same pass, at its place on the time line (its tick plus how far into the
    /// tick it is, as `Slide::line` counts), with each voice's envelope level at its end
    /// (`envelope::levels`): what the clip editor fades an open note's tail by.
    pub env: Vec<(f64, [u8; 3])>,
}

impl Slides {
    /// The slide armed at `tick` on voice `v` by a step whose key is `key` -- `None` where the run
    /// has none, or has one armed by something else there: a run is taken after an edit lands and
    /// arrives a moment later, and until it does, the one in hand must not draw a slide the song
    /// no longer has, or one at a place it has moved from.
    pub fn at(&self, v: usize, tick: u32, key: [u8; 5]) -> Option<&Slide> {
        self.armed(v, tick).find(|x| !x.seat && x.key == key)
    }

    /// The slide an automation seat event `[type, p1, p2]` armed at `tick` on voice `v`.
    pub fn at_seat(&self, v: usize, tick: u32, ev: [u8; 3]) -> Option<&Slide> {
        self.armed(v, tick).find(|x| x.seat && x.key[2..] == ev)
    }

    fn armed(&self, v: usize, tick: u32) -> impl Iterator<Item = &Slide> {
        let s = self.voices.get(v).map_or(&[][..], |s| &s[..]);
        s[s.partition_point(|x| x.tick < tick)..].iter().take_while(move |x| x.tick == tick)
    }
}

/// A step's key, as `Slide::key` records it: the flags a slide depends on (tie, glide and its
/// index form), the glide byte, and the command.
pub fn step_key(step: &[u8], cmd: &[u8]) -> [u8; 5] {
    let g = |s: &[u8], i: usize| s.get(i).copied().unwrap_or(0);
    [g(step, 1) & 0xb0, g(step, 3), g(cmd, 0), g(cmd, 1), g(cmd, 2)]
}

/// The run's ceiling: 20 minutes of a single-speed song.
const CAP_FRAMES: usize = 60_000;

/// A pass of an inited machine over the song, frame by frame from its first tick up to tick `end` or the song's wrap:
/// each frame's tick, and each voice's frequency (`v_freqlo/hi`) and effect slot (`v_fx`). `None`
/// for an image with no effect code. Shared by the drawing here and `pack3::image`'s measure of
/// the bend lines, so the two read the player the same way.
pub(crate) struct Pass {
    pub tick_of: Vec<u32>,
    pub freq: Vec<[u32; 3]>,
    pub slot: Vec<[u8; 3]>,
    /// Each frame's writes to the voices' control, AD and SR registers, as `envelope::levels` takes
    /// them -- kept only when asked for, since the bend measure runs this pass on an edit.
    pub env: Vec<Vec<(u32, u8, u8)>>,
}

impl Pass {
    pub(crate) fn run(m: &mut Preview, end: u32, env: bool) -> Option<Pass> {
        Pass::run_until(m, end, env, &AtomicBool::new(false))
    }

    /// `run`, cut short where `stop` is raised.
    fn run_until(m: &mut Preview, end: u32, env: bool, stop: &AtomicBool) -> Option<Pass> {
        let (fx_at, lo_at, hi_at) = (m.img.sym("v_fx")?, m.img.sym("v_freqlo")?, m.img.sym("v_freqhi")?);
        let mut p = Pass { tick_of: Vec::new(), freq: Vec::new(), slot: Vec::new(), env: Vec::new() };
        m.to_tick();
        while p.tick_of.len() < CAP_FRAMES && !stop.load(Ordering::Relaxed) {
            m.play_frame();
            let t = m.tick().saturating_sub(1);
            if p.tick_of.last().is_some_and(|&q| t < q) || t >= end {
                break;
            }
            let ram = &m.bus.ram;
            p.tick_of.push(t);
            p.freq.push([0u16, 7, 14].map(|o| ram[(lo_at + o) as usize] as u32 | (ram[(hi_at + o) as usize] as u32) << 8));
            p.slot.push([0u16, 7, 14].map(|o| ram[(fx_at + o) as usize]));
            if !env {
                continue;
            }
            let base = m.frame_base();
            p.env.push(m.bus.writes.iter()
                .filter(|w| w.1 < 0x15 && w.1 % 7 >= 4)
                .map(|&(c, r, v)| ((c - base) as u32, r, v))
                .collect());
        }
        Some(p)
    }

    /// The first frame of each tick the pass reached.
    pub(crate) fn first(&self) -> HashMap<u32, usize> {
        let mut first = HashMap::new();
        for (f, &t) in self.tick_of.iter().enumerate().rev() {
            first.insert(t, f);
        }
        first
    }
}

/// A speed-table entry's rate on `note`: a 16-bit rate, or with bit 7 of the first byte GoatTracker's
/// note-relative one, the note's semitone step shifted right (the player's `calcspeed`, which
/// shifts a 16-bit value one bit a turn, so a shift of 16 or more leaves nothing).
fn rate_of(e: [u8; 2], note: u8, word: &dyn Fn(u8) -> u32) -> u32 {
    if e[0] & 0x80 != 0 {
        (word(note.wrapping_add(1)).saturating_sub(word(note)) & 0xffff).checked_shr(e[1] as u32).filter(|_| e[1] < 16).unwrap_or(0)
    } else {
        u16::from_be_bytes(e) as u32
    }
}

/// Play `song`'s first pass on the preview machine and measure every slide in it.
pub fn run(song: &Song) -> Result<Slides, String> {
    run_until(song, &AtomicBool::new(false))
}

/// `run`, ending with Err(`still::STOPPED`) once `stop` is raised: the editor raises it when an
/// edit has made the answer stale.
pub fn run_until(song: &Song, stop: &AtomicBool) -> Result<Slides, String> {
    let mut m = Preview::for_song(song, &Opts::for_song(song, ""))?;
    // VIB_OFFSET (the compat axes): the effect runs on a frame a wave row sets the frequency on, too
    let row_runs_effect = m.img.packed.axes.compat;
    // The effect numbers of the three slides. Nothing else reads as one at a frame's end: the bend
    // line's slot is 8, 10 or 16, and FX_LATE's number + 8 is taken back in the frame that set it
    // (an SF2 CMD_FX reads its own number at the end of the tick it arms, on a note's step too).
    let slide_slot = |c: u8| matches!(c, 2 | 3 | 6);
    let words: Vec<u32> = m.img.packed.freq_lo.iter().zip(&m.img.packed.freq_hi).map(|(&l, &h)| l as u32 | (h as u32) << 8).collect();
    let word = |n: u8| words.get(n as usize & 127).copied().unwrap_or(0);
    // a Whole player multispeed frame runs the effect once a call; an Instruments one, once
    let calls = song.params.tempo_calls() as u32;
    let end = (0..3).flat_map(|v| song.segments(v)).map(|g| g.start + g.len).max().unwrap_or(0);

    // The first pass, frame by frame: its tick, and each voice's frequency and effect slot. An image
    // with no effect code plays no slide.
    let Some(pass) = Pass::run_until(&mut m, end, true, stop) else {
        return Ok(Slides::default());
    };
    if stop.load(Ordering::Relaxed) {
        return Err(crate::still::STOPPED.to_string());
    }
    let first = pass.first();
    let plans = plan_from(song, &first, &pass.freq);
    let Pass { tick_of, freq, slot, env } = pass;
    let n = tick_of.len();
    // A frame's place on the time line: its tick plus how far into the tick it is.
    let mut at = vec![0f64; n];
    let mut k = 0;
    while k < n {
        let e = (k..n).find(|&j| tick_of[j] != tick_of[k]).unwrap_or(n);
        for (j, a) in at.iter_mut().enumerate().take(e).skip(k) {
            *a = tick_of[k] as f64 + (j - k) as f64 / (e - k) as f64;
        }
        k = e;
    }

    let mut out = Slides { plans, env: at.iter().copied().zip(crate::envelope::levels(&env)).collect(), ..Slides::default() };
    for v in 0..3 {
        // The voice's played steps and seat events, by tick.
        let mut steps: BTreeMap<u32, ([u8; 4], [u8; 3], u8)> = BTreeMap::new();
        for g in song.segments(v) {
            let c = &song.arrangement[v][g.clip];
            let (pat, cl) = (&song.pool[c.seq as usize], &song.cmds[c.seq as usize]);
            for j in 0..g.len {
                let r = (g.offset + j) as usize;
                let b = pat.get(4 * r..4 * r + 4).map_or([0; 4], |s| [s[0], s[1], s[2], s[3]]);
                let k3 = cl.get(3 * r..3 * r + 3).map_or([0; 3], |s| [s[0], s[1], s[2]]);
                steps.insert(g.start + j, (b, k3, c.transpose));
            }
        }
        let seat: BTreeMap<u32, [u8; 3]> = song.automation[v].iter()
            .map(|e| (e[0] as u32 | (e[1] as u32) << 8, [e[2], e[3], e[4]])).collect();
        let struck = |b: &[u8; 4]| (1..=0x5f).contains(&b[0]);
        let takes_slot = |c: u8| matches!(c, crate::cmds::FX | crate::cmds::VIBSET | crate::cmds::BND | crate::cmds::VIBRATO);
        // What ends a slide armed before `t`: a note struck or tied there, or a command on the step
        // or the seat that takes the effect slot.
        let stops = |t: u32| -> bool {
            steps.get(&t).is_some_and(|(b, k3, _)| struck(b) || takes_slot(k3[0])) || seat.get(&t).is_some_and(|e| takes_slot(e[0]))
        };
        let arm = |c: [u8; 3]| -> Option<Kind> {
            if c[0] != crate::cmds::FX {
                return None;
            }
            match c[1] { 1 => Some(Kind::Up), 2 => Some(Kind::Down), 3 => Some(Kind::Porta), _ => None }
        };

        // The slide armed at tick `t`: its frames run from the tick's first while the slot holds a
        // slide, and no further than the next tick that ends it. `snap` is the pitch a tie it
        // carries on through put the voice on: under effects on tick 0 the slide moves in the
        // tie's own frame too, so the frame before the tie is not where it starts from.
        let measure = |t: u32, kind: Kind, rate: u32, note: u8, key: [u8; 5], seated: bool, snap: Option<u32>| -> Option<Slide> {
            let &f0 = first.get(&t)?;
            let stop = (t + 1..end).find(|&u| stops(u)).and_then(|u| first.get(&u).copied()).unwrap_or(n);
            let target = matches!(kind, Kind::Porta | Kind::Glide).then(|| word(note));
            let mut base = snap.unwrap_or(freq[f0.saturating_sub(1)][v]);
            let (mut acc, mut moving, mut landed) = (0u32, false, None);
            let mut line = vec![(0.0f64, 0.0f32)];
            let pos = |f: usize| at[f] - t as f64;
            let mut before = base;
            let mut f = f0;
            while f < stop {
                let (p, q) = (before, freq[f][v]);
                before = q;
                let now = |acc: u32, base: u32| -> u32 {
                    match (kind, target) {
                        (Kind::Up, _) => base.saturating_add(acc).min(0xffff),
                        (Kind::Down, _) => base.saturating_sub(acc).max(1),
                        (_, Some(g)) if g >= base => base + acc.min(g - base),
                        (_, Some(g)) => base - acc.min(base - g),
                        _ => base,
                    }
                };
                let dir_up = match (kind, target) {
                    (Kind::Up, _) => true,
                    (Kind::Down, _) => false,
                    (_, Some(g)) => g >= base,
                    _ => true,
                };
                let d = q as i64 - p as i64;
                let step = d.unsigned_abs() as u32;
                let toward = (d > 0) == dir_up && d != 0;
                let own = rate != 0 && toward && step % rate == 0 && step / rate <= calls;
                // from either side: a pitch program can take the voice past the note and then set it
                let lands = target.is_some_and(|g| q == g && p != g && landed.is_none());
                if own || lands {
                    if !moving && f > f0 {
                        line.push((pos(f - 1), 0.0));
                    }
                    moving = true;
                    acc = if lands { target.unwrap().abs_diff(base) } else { acc + step };
                    let y = 12.0 * (now(acc, base) as f64 / base.max(1) as f64).log2();
                    line.push((pos(f), y as f32));
                    if lands {
                        landed = Some(pos(f));
                    }
                } else if !moving && d != 0 {
                    // Before it moves, the note's own wave rows are still putting the pitch where it
                    // starts from. A row sets a word of the frequency table, and where the effect runs
                    // on that frame as well, a pitch one step of the slide off such a word is the row's
                    // pitch plus the slide's first step.
                    let row = if dir_up { q.checked_sub(rate) } else { q.checked_add(rate) };
                    match row.filter(|r| row_runs_effect && rate != 0 && words.contains(r)) {
                        Some(r) => {
                            base = r;
                            acc = rate;
                            moving = true;
                            if f > f0 {
                                line.push((pos(f - 1), 0.0));
                            }
                            line.push((pos(f), (12.0 * (now(acc, base) as f64 / base.max(1) as f64).log2()) as f32));
                        }
                        None => base = q,
                    }
                }
                if !slide_slot(slot[f][v]) && f > f0 {
                    break;
                }
                if !slide_slot(slot[f][v]) && f == f0 {
                    return None;
                }
                f += 1;
            }
            let from_note = target.map_or(0.0, |g| (12.0 * (base.max(1) as f64 / g.max(1) as f64).log2()) as f32);
            Some(Slide { tick: t, kind, key, seat: seated, line, from_note, landed })
        };

        let mut cur: Option<u8> = None;
        let mut ins = 0u8;
        // a slide still running, which a tie it slides on through carries: its kind and rate
        let mut carry: Option<(Kind, u32)> = None;
        for (&t, &(b, k3, tr)) in steps.iter() {
            let hit = struck(&b);
            let tie = hit && b[1] & 0x80 != 0;
            let glide = hit && b[1] & 0x90 == 0x10;
            let prev = cur;
            if hit {
                cur = Some(if b[1] & 0x40 != 0 { b[0] } else { b[0].wrapping_add(tr) });
                if b[2] != 0 && !glide {
                    ins = b[2];
                }
            }
            let key = step_key(&b, &k3);
            let speed = |i: u8, note: u8| song.speeds.get(i.wrapping_sub(1) as usize).map_or(0, |&e| rate_of(e, note, &word));
            // A command on the step runs after the note's own set-up, so it is what arms the slot.
            let armed: Option<(Kind, u32, [u8; 5], bool, Option<u32>)> = if let (Some(kind), Some(nt)) = (arm(k3), cur) {
                Some((kind, speed(k3[2], nt), key, false, None))
            } else if let (Some(e), Some(nt)) = (seat.get(&t).filter(|e| arm(**e).is_some()), cur) {
                Some((arm(*e).unwrap(), speed(e[2], nt), [0, 0, e[0], e[1], e[2]], true, None))
            } else if glide && prev.is_some() {
                let nt = cur.unwrap();
                let rate = if b[1] & 0x20 != 0 { speed(b[3], nt) } else if b[3] != 0 { b[3] as u32 } else { song.instr_glide[ins as usize] as u32 };
                Some((Kind::Glide, rate, key, false, None))
            } else if tie && first.get(&t).is_some_and(|&f| slide_slot(slot[f][v])) {
                carry.map(|(kind, rate)| (kind, rate, key, false, Some(word(cur.unwrap()))))
            } else {
                None
            };
            match armed {
                Some((kind, rate, key, seated, snap)) => {
                    carry = None;
                    if let Some(s) = measure(t, kind, rate, cur.unwrap(), key, seated, snap) {
                        carry = Some((kind, rate));
                        out.voices[v].push(s);
                    }
                }
                None if stops(t) => carry = None,
                None => {}
            }
        }
    }
    Ok(out)
}

/// What `to_points` did with a portamento it was asked about, the first place the song plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct Converted {
    pub v: usize,
    pub tick: u32,
    pub kind: Kind,
    /// The tick of its end point, or why it was left as it was.
    pub end: Result<u32, &'static str>,
}

/// Its end falls on a step the song also plays where this portamento does not arrive, and a point
/// stored there would bend every one of them.
pub const END_SHARED: &str = "its end falls on a step the song also plays where it does not arrive";
/// Its end falls on a step holding a command a point cannot share, a step holding one, which the
/// voice's automation lane cannot run in its place there -- and the step ahead can take no point
/// either.
pub const END_BUSY: &str = "the step it ends on holds another command";
/// Nothing ends it before the song does, so there is no step for its end point.
pub const SONG_ENDS: &str = "it is still sliding when the song ends";
/// A tie snaps the pitch and keeps the slot, so the portamento runs on past it -- or an effect on the
/// tie's step stops it there, which a point cannot share, and the step ahead can take no point.
pub const RUNS_INTO_TIE: &str = "runs into a tie";
/// A Vibrato takes the slot from it, and the step ahead of the Vibrato can take no point.
pub const RUNS_INTO_VIBRATO: &str = "runs into a Vibrato command";
/// The voice's automation lane takes the slot from it on a step its line runs through, with a bend
/// point of its own or a Vibrato curve -- or with an effect, and the step ahead can take no point.
pub const LANE_STOPS: &str = "its voice's automation lane stops it";

/// Why a portamento stays as it was, and where, for the editor to say: the clip, and exactly what
/// stops it.
#[derive(Clone, Debug, PartialEq)]
pub struct Left {
    pub why: &'static str,
    /// The step it is about -- its pattern and row, and the voice and tick it plays at here -- where
    /// a step stops it: the one its end falls on, or the tie it runs into.
    pub at: Option<(u8, u32, usize, u32)>,
    /// `END_SHARED`, and `END_BUSY` where that step is shared too: the other places the song plays
    /// it, `(voice, tick)`, which the portamento does not arrive at.
    pub others: Vec<(usize, u32)>,
}

impl Left {
    fn new(why: &'static str) -> Left {
        Left { why, at: None, others: Vec::new() }
    }
}

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.why)
    }
}

/// A clip step as a voice plays it: where it is stored, its tick, and its placement's transpose.
struct Played {
    seq: u8,
    row: u32,
    t: u32,
    b: [u8; 4],
    k: [u8; 3],
    tr: u8,
}

/// Every step voice `v` plays, in time order.
fn played(song: &Song, v: usize) -> Vec<Played> {
    let mut out = Vec::new();
    for g in song.segments(v) {
        let c = &song.arrangement[v][g.clip];
        let (pat, cl) = (&song.pool[c.seq as usize], &song.cmds[c.seq as usize]);
        for k in 0..g.len {
            let row = g.offset + k;
            let b = pat.get(4 * row as usize..4 * row as usize + 4).map_or([0; 4], |x| [x[0], x[1], x[2], x[3]]);
            let k3 = cl.get(3 * row as usize..3 * row as usize + 3).map_or([0; 3], |x| [x[0], x[1], x[2]]);
            out.push(Played { seq: c.seq, row, t: g.start + k, b, k: k3, tr: c.transpose });
        }
    }
    out
}

/// One place a slide's points were planned at: the start point, which on the note's own step only
/// starts the line (an end point the portamento before wrote there aims that one and stays), the end
/// point, the slide it runs into, and the glide its note slid in on, which goes with it.
#[derive(Clone, Debug, PartialEq)]
struct Plan {
    /// `None` for a glide, whose line leaves its note's step by itself once a point stands after it
    /// (`pack3::bend`). A tone portamento already on its note has `[0, 0, 0]`, soft: only its
    /// command goes.
    start: Option<[u8; 3]>,
    soft: bool,
    /// `None` for a slide that goes nowhere.
    end: Option<((u8, u32), [u8; 3])>,
    end_t: u32,
    next: Option<(u8, u32)>,
    /// the glide whose note it slides on: the first point after a glide replaces it, so the glide
    /// becomes points with it, or its own slide would end where this one starts
    lead: Option<(u8, u32)>,
    /// the command its end point takes the step from, moved to the voice's automation lane -- the
    /// step's second command -- at every `(voice, tick)` the song plays that step
    moves: Vec<(usize, u32, [u8; 3])>,
}

/// Each plan's points written into `s`: every soft start first, then the rest -- a soft start, on a
/// note's own step, loses to a chained end landing there -- and the commands its end points take
/// steps from, on the voice's automation lane.
fn write_points(s: &mut Song, plans: &[((u8, u32), &Plan)]) {
    let put = |s: &mut Song, (seq, row): (u8, u32), c: [u8; 3]| {
        if let Some(x) = s.cmds.get_mut(seq as usize).and_then(|cl| cl.get_mut(3 * row as usize..3 * row as usize + 3)) {
            x.copy_from_slice(&c);
        }
    };
    for soft in [true, false] {
        for &(k, p) in plans {
            if let Some(c) = p.start.filter(|_| p.soft == soft) {
                put(s, k, c);
            }
            if let Some(e) = p.end.filter(|_| !soft) {
                put(s, e.0, e.1);
            }
        }
    }
    let tick = |e: &[u8; 5]| u16::from_le_bytes([e[0], e[1]]) as u32;
    for &(_, p) in plans {
        for &(v, t, c) in &p.moves {
            let lane = &mut s.automation[v];
            let at = lane.partition_point(|e| tick(e) < t);
            lane.insert(at, [t as u8, (t >> 8) as u8, c[0], c[1], c[2]]);
        }
    }
}

/// A point a conversion would write: where it is stored, the command, and the stored step of the
/// portamento it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct Dot {
    pub seq: u8,
    pub row: u32,
    pub cmd: [u8; 3],
    pub slide: (u8, u32),
}

/// The slides a song plays, turned into the dots that draw them, so an imported slide can be edited
/// as the bend line it is -- planned once, off one pass of the player, and applied to the ones a
/// gesture takes hold of (`apply`). Each `CMD_FX` 1/2 on a stored step becomes a point where it
/// starts, at the pitch the voice is on, and one where it ends, at the pitch it reached: on the
/// next note's step and against that note where the note cut it, so it lands where the composer
/// intended it to land, in place of the `CMD_FX` 0 that stopped it, or shared with the portamento
/// it ran into. Where that step holds another command, the voice's automation lane takes the
/// command over on the step's tick, which runs it on the same event; and where the lane cannot, or
/// where a point cannot share the step with what stopped the slide -- a tie whose own effect stops
/// it, a Vibrato, what the lane runs there -- the end point stands a step ahead, at the pitch the
/// slide reached, which the line then reaches a step early. A tone portamento (`CMD_FX` 3) does the
/// same, and where it reaches its note first ends there, on the nearer step, since a point stands
/// on a step and the slide stopped inside one; one already on its note only goes. A glide a slide
/// leaves from on its note goes with it, ending where it lands or where the slide takes it over,
/// so the series converts as it sounds. The packer plays a line as the portamento it was wherever
/// one lands on its end point (`pack3::bend`), so a conversion nobody has edited plays as the
/// import did, but for a landing moved to a step or a step ahead. A stored step converts only
/// where every place the song plays it reads the same points, and only where every place the song
/// plays its end's step is one it arrives at, since a point stored there plays in all of them; and
/// slides running into each other convert together.
#[derive(Clone, Debug, Default)]
pub struct Plans {
    /// per stored step, each place it plays: the voice, the tick, what it is, and its plan there
    places: BTreeMap<(u8, u32), Vec<(usize, u32, Kind, Result<Plan, Left>)>>,
    ok: BTreeMap<(u8, u32), Result<(), Left>>,
    /// (stored step, the step its end falls on) -> the places the song plays the second which the
    /// first's portamento does not arrive at
    stray: BTreeMap<((u8, u32), (u8, u32)), Vec<(usize, u32)>>,
}

impl Plans {
    /// The plan of the portamento on stored step `k`, where it converts.
    fn converts(&self, k: (u8, u32)) -> Option<&Plan> {
        self.ok.get(&k)?.as_ref().ok()?;
        self.places.get(&k)?.first()?.3.as_ref().ok()
    }

    /// `song` with the slides on the stored steps `want(seq, row)` names converted, and every one
    /// they run into or leave from, and what became of each.
    pub fn apply(&self, song: &Song, want: &dyn Fn(u8, u32) -> bool) -> (Song, Vec<Converted>) {
        let mut chosen: std::collections::BTreeSet<(u8, u32)> = self.places.keys().filter(|k| want(k.0, k.1)).copied().collect();
        let mut todo: Vec<(u8, u32)> = chosen.iter().copied().collect();
        while let Some(k) = todo.pop() {
            for n in self.converts(k).map_or([None, None], |p| [p.next, p.lead]).into_iter().flatten() {
                if chosen.insert(n) {
                    todo.push(n);
                }
            }
        }
        let mut out = song.clone();
        let plans: Vec<((u8, u32), &Plan)> = chosen.iter().filter_map(|&k| Some((k, self.converts(k)?))).collect();
        write_points(&mut out, &plans);
        let done = chosen
            .iter()
            .filter_map(|k| {
                let (v, tick, kind, _) = self.places.get(k)?.first()?;
                Some(Converted { v: *v, tick: *tick, kind: *kind, end: self.ok[k].as_ref().map(|()| self.converts(*k).map_or(0, |p| p.end_t)).map_err(|l| l.why) })
            })
            .collect();
        (out, done)
    }

    /// `song` with the portamentos on the stored steps `want` names converted as one place plays
    /// them -- the clip a gesture is in, `want(seq, row)` the tick voice `v` plays that step at there
    /// -- and every one they run into on that voice; or why one of them cannot become points. A step
    /// the song plays in more than one pitch context converts as this place plays it, and its other
    /// places then play the same points (a point added to a note converts its slides as this place
    /// plays them) -- but not a place it never arrives at, where its end's step plays too.
    pub fn apply_at(&self, song: &Song, v: usize, want: &dyn Fn(u8, u32) -> Option<u32>) -> Result<Song, Left> {
        let mut todo: Vec<((u8, u32), u32)> = self.places.keys().filter_map(|&k| Some((k, want(k.0, k.1)?))).collect();
        let mut seen: std::collections::BTreeSet<((u8, u32), u32)> = std::collections::BTreeSet::new();
        let mut plans: Vec<((u8, u32), &Plan)> = Vec::new();
        while let Some((k, t)) = todo.pop() {
            if !seen.insert((k, t)) {
                continue;
            }
            let place = self.places.get(&k).and_then(|ps| ps.iter().find(|p| p.0 == v && p.1 == t))
                .ok_or(Left::new("it was not measured where this clip plays it"))?;
            let plan = place.3.as_ref().map_err(Left::clone)?;
            if let Some(e) = plan.end {
                if let Some(others) = self.stray.get(&(k, e.0)).filter(|o| !o.is_empty()) {
                    return Err(Left { why: END_SHARED, at: Some((e.0 .0, e.0 .1, v, plan.end_t)), others: others.clone() });
                }
            }
            if let Some(n) = plan.next {
                todo.push((n, plan.end_t));
            }
            // the glide it leaves from, as this place plays it: the last one before it on the voice
            if let Some(g) = plan.lead {
                if let Some(p) = self.places.get(&g).and_then(|ps| ps.iter().filter(|p| p.0 == v && p.1 < t).max_by_key(|p| p.1)) {
                    todo.push((g, p.1));
                }
            }
            plans.push((k, plan));
        }
        plans.sort_by_key(|p| p.0);
        let mut out = song.clone();
        write_points(&mut out, &plans);
        Ok(out)
    }

    /// The points every slide that converts would write, for the clip editor to draw where one can be
    /// taken hold of: its end point, and its start point where that stands mid-note -- on a note's own
    /// step the line leaves the note by itself. One per stored step, the end first where one slide
    /// ends where the next starts. A glide's are left to the slide it leads, which starts where the
    /// glide ends, and to the dot the lane draws where a glide lands (`pack3::bend::view`).
    pub fn dots(&self) -> Vec<Dot> {
        let mut out: Vec<Dot> = Vec::new();
        for pass in [true, false] {
            for (&k, ps) in &self.places {
                let Some(p) = self.converts(k).filter(|_| ps[0].2 != Kind::Glide) else { continue };
                let (at, cmd) = match (pass, p.end, p.start) {
                    (true, Some(e), _) => e,
                    (false, _, Some(c)) if !p.soft => (k, c),
                    _ => continue,
                };
                if !out.iter().any(|d| (d.seq, d.row) == at) {
                    out.push(Dot { seq: at.0, row: at.1, cmd, slide: k });
                }
            }
        }
        out
    }
}

/// `plan` then `apply`: the portamentos on the stored steps `want(seq, row)` names converted, off a
/// pass of the song's own.
pub fn to_points(song: &Song, want: &dyn Fn(u8, u32) -> bool) -> Result<(Song, Vec<Converted>), String> {
    Ok(plan(song)?.apply(song, want))
}

/// Plan every portamento `song` plays, off a pass of its own.
pub fn plan(song: &Song) -> Result<Plans, String> {
    let mut m = Preview::for_song(song, &Opts::for_song(song, ""))?;
    let end = (0..3).flat_map(|v| song.segments(v)).map(|g| g.start + g.len).max().unwrap_or(0);
    let pass = Pass::run(&mut m, end, false).ok_or("the song's image has no effect code")?;
    Ok(plan_from(song, &pass.first(), &pass.freq))
}

/// Plan every slide `song` plays, off a pass already taken: the first frame of each tick, and each
/// voice's frequency every frame.
fn plan_from(song: &Song, first: &HashMap<u32, usize>, freq: &[[u32; 3]]) -> Plans {
    use crate::cmds::{BND, FX, VIBSET};
    use crate::pack3::bend::target;
    let (lo, hi, top) = crate::pack3::freq_table_for(&song.params);
    let ftab: Vec<u32> = lo.iter().zip(&hi).map(|(&l, &h)| l as u32 | (h as u32) << 8).collect();
    let top = top as usize;
    // The point on `note` nearest frequency `f` -- the nearer 0 of two as near.
    let invert = |note: u8, f: u32| -> i32 {
        let base = ftab[note as usize & 127].max(1) as f64;
        let est = (3072.0 * (f.max(1) as f64 / base).log2()).round() as i32;
        (est - 400..=est + 400)
            .min_by_key(|&val| ((target(&ftab, top, note, val) as i64 - f as i64).unsigned_abs(), val.unsigned_abs()))
            .unwrap_or(est)
    };
    let bnd = |val: i32| [BND, val.div_euclid(256) as i8 as u8, val.rem_euclid(256) as u8];
    // where voice `v` is at the end of the frame before tick `t`
    let before = |v: usize, t: u32| first.get(&t).and_then(|&f| f.checked_sub(1)).and_then(|f| freq.get(f)).map(|q| q[v]);
    // The tick voice `v` reaches frequency `goal` by, between ticks `a` and `b`: the nearer of the
    // two around the frame it first stands there on, and after `a`. A point stands on a step, and a
    // slide that stops inside one ends on the nearer.
    let lands = |v: usize, a: u32, b: u32, goal: u32| -> Option<u32> {
        (a..b).find_map(|t| {
            let f0 = *first.get(&t)?;
            let f1 = first.get(&(t + 1)).copied().unwrap_or(freq.len());
            let f = (f0..f1).find(|&f| freq.get(f).is_some_and(|q| q[v] == goal))?;
            let late = 2 * (f + 1 - f0) > f1 - f0;
            Some((t + late as u32).max(a + 1))
        })
    };
    let struck = |b: &[u8; 4]| (1..=0x5f).contains(&b[0]);
    type Places = Vec<(usize, u32, Kind, Result<Plan, Left>)>;
    let mut plans: BTreeMap<(u8, u32), Places> = BTreeMap::new();
    let voices = [played(song, 0), played(song, 1), played(song, 2)];
    // every place the song plays each stored step: a point stored there plays in all of them
    let mut plays: HashMap<(u8, u32), Vec<(usize, u32)>> = HashMap::new();
    for (v, steps) in voices.iter().enumerate() {
        for x in steps {
            plays.entry((x.seq, x.row)).or_default().push((v, x.t));
        }
    }
    let lane_free = |seat: usize, t: u32| t <= u16::MAX as u32 && !song.automation[seat].iter().any(|e| u16::from_le_bytes([e[0], e[1]]) as u32 == t);
    // What an end point on step `z` takes the step from: nothing, where it holds nothing; or its
    // command, onto the voice's automation lane at every place the song plays it, which runs it on
    // the same event -- a command a lane can run that takes no effect slot, on a tick where the lane
    // and the song's global lane hold nothing (a global goes to a voice with a command to spare).
    // None where the step cannot take a point.
    let seat = |z: &Played| -> Option<Vec<(usize, u32, [u8; 3])>> {
        if z.k[0] == 0 {
            return Some(Vec::new());
        }
        if !crate::cmds::voice_lane(z.k[0]) || matches!(z.k[0], FX | VIBSET) {
            return None;
        }
        plays.get(&(z.seq, z.row))?.iter().map(|&(pv, pt)| (lane_free(pv, pt) && lane_free(3, pt)).then_some((pv, pt, z.k))).collect()
    };
    for (v, steps) in voices.iter().enumerate() {
        let abs = |x: &Played| if x.b[1] & 0x40 != 0 { x.b[0] } else { x.b[0].wrapping_add(x.tr) };
        let at = |y: &Played| Some((y.seq, y.row, v, y.t));
        // the ticks the voice's automation lane runs something that takes the slot on
        let lane_takes: std::collections::BTreeSet<u32> = song.automation[v].iter()
            .filter(|e| matches!(e[2], FX | VIBSET | BND | crate::cmds::VIBRATO))
            .map(|e| u16::from_le_bytes([e[0], e[1]]) as u32)
            .collect();
        // the note sounding, and the pitch the voice is on as a point against it -- or why that is
        // not known: after a glide note no slide leaves from, whose first point after it would
        // replace the glide with a line from its step (`pack3::bend`), until a point does; after a
        // slide left as it was. And the glide on that note that slides go with, planned.
        let (mut cur, mut val): (Option<u8>, Result<i32, &'static str>) = (None, Err("no note before it"));
        let mut glide: Option<(u8, u32)> = None;
        // the ticks a point stands on, planned ones included, and the note struck last
        let (mut pointed, mut strike): (std::collections::BTreeSet<u32>, Option<u32>) = (Default::default(), None);
        for i in 0..steps.len() {
            let x = &steps[i];
            let (was_cur, was_val, was_strike) = (cur, val, strike);
            if struck(&x.b) {
                strike = Some(x.t);
            }
            if x.k[0] == BND {
                pointed.insert(x.t);
            }
            let gliding = struck(&x.b) && x.b[1] & 0x90 == 0x10;
            if struck(&x.b) {
                cur = Some(abs(x));
                val = if gliding { Err("it follows a glide on its note, which a point after it would replace") } else { Ok(0) };
                glide = None;
            } else if x.k[0] == BND {
                // a line lands on a point and holds it
                val = Ok((x.k[1] as i8 as i32) * 256 + x.k[2] as i32);
            }
            // A glide goes with the slides its note slides on to, before a point makes it a line.
            let leads = || {
                for y in &steps[i + 1..] {
                    if struck(&y.b) || y.k[0] == BND {
                        return false;
                    }
                    if y.k[0] == FX && (1..=3).contains(&y.k[1]) {
                        return true;
                    }
                }
                false
            };
            let kind = match x.k {
                [FX, 1, _] => Kind::Up,
                [FX, 2, _] => Kind::Down,
                [FX, 3, _] => Kind::Porta,
                [c, ..] if gliding && c != FX && leads() => Kind::Glide,
                _ => continue,
            };
            let plan = (|| -> Result<(Plan, i32), Left> {
                let n = cur.ok_or(Left::new("no note before it"))?;
                let on_note = struck(&x.b) && kind != Kind::Glide;
                if on_note && x.b[1] & 0x90 != 0 {
                    return Err(Left::new("on a tied or gliding note's step"));
                }
                let goal = ftab[n as usize & 127];
                let left = if on_note { Some(goal) } else { before(v, x.t) };
                let lead = glide.filter(|_| kind != Kind::Glide);
                // A tone portamento already on its note slides nowhere, and only its command goes; a
                // glide onto the pitch the voice is on is no slide either.
                if left == Some(goal) && matches!(kind, Kind::Porta | Kind::Glide) {
                    let start = (kind == Kind::Porta).then_some([0, 0, 0]);
                    return Ok((Plan { start, soft: true, end: None, end_t: x.t, next: None, lead, moves: Vec::new() }, 0));
                }
                // On through every step the voice plays after it, whatever clip holds it and over a
                // gap: a clip edge is not an event. Whether its end can be stored
                // where it falls is asked once every place is planned (below). What stops it on a
                // step no point can share ends it a step ahead (`ahead`): what the lane runs on its
                // tick, which runs before the clip's step and would compete with a point there (an
                // FX. 0 stopping a glide, for one), a Vibrato, or a tie whose own effect stops it --
                // but for an FX. 0 on the tie's step, whose place the point takes as it does anywhere.
                let (mut j, mut ahead) = (None, None);
                for (d, y) in steps.iter().enumerate().skip(i + 1) {
                    let stop = if lane_takes.contains(&y.t) {
                        Some((LANE_STOPS, true))
                    } else if struck(&y.b) && y.b[1] & 0x80 != 0 && y.k[..2] != [FX, 0] {
                        Some((RUNS_INTO_TIE, matches!(y.k[0], FX | VIBSET)))
                    } else if y.k[0] == VIBSET {
                        Some((RUNS_INTO_VIBRATO, true))
                    } else {
                        None
                    };
                    match stop {
                        Some((why, false)) => return Err(Left { why, at: at(y), others: Vec::new() }),
                        Some((why, true)) => {
                            (j, ahead) = (Some(d), Some(why));
                            break;
                        }
                        None if struck(&y.b) || y.k[0] == FX => {
                            j = Some(d);
                            break;
                        }
                        None => {}
                    }
                }
                let j = j.ok_or(Left::new(SONG_ENDS))?;
                let y = &steps[j];
                let from = if on_note || kind == Kind::Glide { 0 } else { val.map_err(Left::new)? };
                // A tone portamento or a glide that reaches its note before anything stops it ends
                // there, on the step a point can stand on.
                let landed = matches!(kind, Kind::Porta | Kind::Glide)
                    .then(|| lands(v, x.t, y.t, goal)).flatten()
                    .and_then(|t| (i + 1..j).find(|&d| steps[d].t >= t));
                // Its end point stands where it ends: in place of the FX. stopping it or shared with
                // the portamento it runs into, or on a step that can take one (`seat`) -- else a step
                // ahead, on the tick before (a gap holds no step), where that step is not its own
                // and can take one.
                let e = landed.unwrap_or(j);
                let here = match (landed, ahead) {
                    (None, Some(_)) => None,
                    (None, None) if y.k[0] == FX && y.k[1] <= 3 => Some(Vec::new()),
                    _ => seat(&steps[e]),
                };
                let before_it = (e > i + 1 && steps[e - 1].t + 1 == steps[e].t).then(|| seat(&steps[e - 1]).map(|m| (e - 1, m))).flatten();
                let (d, moves) = match here.map(|m| (e, m)).or(before_it) {
                    Some(p) => p,
                    None => return Err(Left { why: ahead.filter(|_| landed.is_none()).unwrap_or(END_BUSY), at: at(&steps[e]), others: Vec::new() }),
                };
                let z = &steps[d];
                let reached = if landed.is_some() { Some(goal) } else { before(v, y.t) };
                let reached = reached.ok_or(Left::new("it ends past the song's first pass"))?;
                if left == Some(reached) {
                    return Err(Left::new("it does not move"));
                }
                // the register wraps under a portamento, and a point names a pitch within it, which a
                // line reaches only from within half the register (`pack3::bend`)
                if matches!(kind, Kind::Up | Kind::Down) && left.is_some_and(|l| if kind == Kind::Up { reached < l } else { reached > l }) {
                    return Err(Left::new("it wraps the frequency register"));
                }
                if left.is_some_and(|l| (reached as i64 - l as i64).abs() >= 0x7f00) {
                    return Err(Left::new("it slides across half the frequency register"));
                }
                let ender_note = d == j && struck(&y.b);
                let to = invert(if ender_note { abs(y) } else { n }, reached);
                let next = (d == j && y.k[0] == FX && y.k[1] != 0).then_some((y.seq, y.row));
                // On its note's own step a start point only aims a line arriving there -- the line
                // out leaves the note -- and a point since the note before draws one into it: it
                // stands where the voice is before the note, so that line is flat and plays nothing.
                let joined = was_strike.is_some_and(|p| pointed.range(p..x.t).next().is_some());
                let held = match (was_cur, was_val) {
                    (Some(p), Ok(w)) if joined => Some(w + 256 * (p as i32 - n as i32)).filter(|h| (-128..128).contains(&h.div_euclid(256))),
                    _ => None,
                };
                let start = (kind != Kind::Glide).then(|| bnd(if on_note { held.unwrap_or(0) } else { from }));
                let plan = Plan { start, soft: on_note, end: Some(((z.seq, z.row), bnd(to))), end_t: z.t, next, lead, moves };
                Ok((plan, if ender_note { 0 } else { to }))
            })();
            val = match &plan {
                Ok(p) => Ok(p.1),
                Err(_) if kind == Kind::Glide => Err("it follows a glide that is left as it was"),
                Err(_) => Err("it follows a portamento that is left as it was"),
            };
            if kind == Kind::Glide {
                glide = Some((x.seq, x.row));
            }
            if let Ok((p, _)) = &plan {
                if p.start.is_some_and(|c| c[0] == BND) {
                    pointed.insert(x.t);
                }
                if p.end.is_some() {
                    pointed.insert(p.end_t);
                }
            }
            plans.entry((x.seq, x.row)).or_default().push((v, x.t, kind, plan.map(|p| p.0)));
        }
    }

    // Where each stored step's portamento ends, against every place the song plays that step: a
    // point stored there plays in all of them, so one the portamento does not arrive at is a place
    // the point would bend that nothing bent before -- the next clip's pattern placed again after
    // another, or a window that leaves the portamento's own step out.
    let mut stray: BTreeMap<((u8, u32), (u8, u32)), Vec<(usize, u32)>> = BTreeMap::new();
    for (&k, ps) in &plans {
        let mut ends: BTreeMap<(u8, u32), Vec<(usize, u32)>> = BTreeMap::new();
        for (v, _, _, p) in ps {
            let end = match p {
                Ok(plan) => plan.end.map(|e| (e.0, plan.end_t)),
                Err(l) if l.why == END_BUSY => l.at.map(|(q, r, _, t)| ((q, r), t)),
                Err(_) => None,
            };
            if let Some((e, t)) = end {
                ends.entry(e).or_default().push((*v, t));
            }
        }
        for (e, arrive) in ends {
            let others = plays.get(&e).map_or(Vec::new(), |p| p.iter().filter(|q| !arrive.contains(q)).copied().collect());
            stray.insert((k, e), others);
        }
    }
    for (k, ps) in plans.iter_mut() {
        for p in ps {
            if let Err(l) = &mut p.3 {
                if let (END_BUSY, Some((q, r, ..))) = (l.why, l.at) {
                    l.others = stray.get(&(*k, (q, r))).cloned().unwrap_or_default();
                }
            }
        }
    }

    // A stored step converts where every place it plays planned the same points (its end's tick is
    // the place's own) and arrives at every place its end's step plays, and where the portamento it
    // runs into converts too.
    let same = |a: &Plan, b: &Plan| a.start == b.start && a.soft == b.soft && a.end == b.end && a.next == b.next && a.lead == b.lead;
    let mut ok: BTreeMap<(u8, u32), Result<(), Left>> = plans
        .iter()
        .map(|(&k, ps)| {
            let r = match ps.iter().find_map(|p| p.3.as_ref().err()) {
                Some(l) => Err(l.clone()),
                None => {
                    let p0 = ps[0].3.as_ref().unwrap();
                    let e0 = p0.end.map(|e| e.0);
                    let o = e0.and_then(|e| stray.get(&(k, e))).filter(|o| !o.is_empty());
                    if ps.iter().any(|p| p.3.as_ref().unwrap().end.map(|e| e.0) != e0) {
                        Err(Left::new("it ends on different steps where the song plays it"))
                    } else if !ps.iter().all(|p| same(p.3.as_ref().unwrap(), p0)) {
                        Err(Left::new("its clip plays it in more than one pitch context"))
                    } else if let (Some(o), Some(e)) = (o, e0) {
                        Err(Left { why: END_SHARED, at: Some((e.0, e.1, ps[0].0, p0.end_t)), others: o.clone() })
                    } else {
                        Ok(())
                    }
                }
            };
            (k, r)
        })
        .collect();
    // ...nor where the glide it leaves from is left: its first point would make the glide a line.
    loop {
        let left: Vec<((u8, u32), &'static str)> = plans
            .iter()
            .filter(|(k, _)| ok[*k].is_ok())
            .filter_map(|(&k, ps)| {
                let p = ps[0].3.as_ref().ok()?;
                let stays = |n: Option<(u8, u32)>| n.is_some_and(|n| !ok.get(&n).is_some_and(|r| r.is_ok()));
                if stays(p.next) {
                    Some((k, "it runs into a portamento that is left"))
                } else if stays(p.lead) {
                    Some((k, "it follows a glide that is left as it was"))
                } else {
                    None
                }
            })
            .collect();
        if left.is_empty() {
            break;
        }
        for (k, why) in left {
            ok.insert(k, Err(Left::new(why)));
        }
    }
    Plans { places: plans, ok, stray }
}

