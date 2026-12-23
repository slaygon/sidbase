//! A song rendered to audio away from the device, for an export: the machine the editor previews it
//! in, and a chip for each output fed the same writes -- the mix, a voice, the chosen instruments --
//! with the rest muted as the editor's mute does, so each output is what the chip makes of its part
//! with everything that steers it still running.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use crate::audiofile::{Format, Writer};
use crate::edpack3::Preview;
use crate::sidfp::Sid;
use crate::song::{Params, Song};
use crate::{cmds, play_keyed, push_writes, render_writes_keyed, warmup_chip, CLOCK_PAL, PAL_FRAME};

/// What one output plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Output {
    /// The voices it plays (bit v).
    pub voices: u8,
    /// The song instruments it plays (bit i), or None for every one: a voice sounding one outside
    /// the set is muted for as long as it does.
    pub instruments: Option<u64>,
    /// Less what the chip makes with every voice muted: the part of its output no voice owns, which
    /// every output carries once, so a sum of outputs carries it once for each.
    pub minus_chip: bool,
}

impl Output {
    // The voices it mutes on a call whose writes carry `instr`.
    fn muted(&self, instr: [u8; 3]) -> u8 {
        let mut m = !self.voices & 7;
        if let Some(set) = self.instruments {
            for (v, &i) in instr.iter().enumerate() {
                if i >= 64 || set & (1u64 << i) == 0 {
                    m |= 1 << v;
                }
            }
        }
        m
    }
}

/// A render: what plays, for how long, at what pace and rate, and the outputs it makes.
#[derive(Clone, Debug)]
pub struct Spec {
    pub rate: u32,
    /// The chip (`params.sid_model`).
    pub model: u8,
    /// The cycles each call a tick counts lasts, by the tick's index from 0 to `end` -- a frame, or
    /// under the Whole player multispeed a call -- where the song is paced to a BPM of its own
    /// (`pace`). None plays it as a C64 does.
    pub pace: Option<Vec<f64>>,
    /// The tick the render starts at, and the one it ends at: the song plays from one to the other
    /// as the transport plays it, a start past 0 reached by the transport's own seek.
    pub start: u32,
    pub end: u32,
    /// The loop point it goes back to at `end`, and how many more times it plays from there.
    pub repeat: Option<(u32, u32)>,
    /// Seconds the chip runs on after the end, the player stopped.
    pub tail: f64,
    /// Seconds the end fades out over, the tail's included.
    pub fade: f64,
    pub outputs: Vec<Output>,
    /// Ticks to mark, (tick, label): `render` says where in the samples each begins, every time it
    /// does.
    pub cues: Vec<(u32, String)>,
}

/// The ticks of a song's quarter note: a beat of its time signature over the beat's note value.
pub fn quarter_ticks(p: &Params) -> f64 {
    p.beat_ticks as f64 * p.time_sig[1] as f64 / 4.0
}

/// The BPM a song plays at for most of `start` to `end`, its TEMPO and SWING rows walked as the
/// player walks them. Settings' tempo is the one before any row, which an imported song's first tick
/// often carries; and a few ticks of an intro can stand at another tempo than the rest.
pub fn song_bpm(song: &Song, start: u32, end: u32) -> Result<f64, String> {
    Ok(Base::of(song, start, end)?.own)
}

// The BPM of the tick lengths, in calls, that `ticks` holds most. For runs of 1 to 4 ticks -- a swing
// pattern's whole cycle is one of them -- the length most runs of that many share; and of those, the
// one shared by the largest part of its runs, the shortest run where they tie. A run that straddles a
// change of tempo, or a swing cycle cut short, has a length few others share.
fn most_played(ticks: &[u32], p: &Params) -> f64 {
    // (the part of its runs it is, the run's ticks, its calls)
    let mut best: Option<(f64, usize, u32)> = None;
    for n in 1..=ticks.len().min(4) {
        let mut seen: Vec<(u32, u32)> = Vec::new();
        for w in ticks.windows(n) {
            let calls = w.iter().sum::<u32>();
            match seen.iter_mut().find(|s| s.0 == calls) {
                Some(s) => s.1 += 1,
                None => seen.push((calls, 1)),
            }
        }
        let top = seen.iter().fold(None::<(u32, u32)>, |m, &s| if m.is_none_or(|m| s.1 > m.1) { Some(s) } else { m });
        if let Some((calls, count)) = top {
            let part = count as f64 / (ticks.len() + 1 - n) as f64;
            if best.is_none_or(|b| part > b.0 + 1e-9) {
                best = Some((part, n, calls));
            }
        }
    }
    let (_, n, calls) = best.unwrap_or((1.0, 1, p.speed as u32));
    60.0 * crate::tempo::frame_hz() * p.tempo_calls() as f64 / (calls as f64 / n as f64 * quarter_ticks(p))
}

// The fewest calls a tick takes, the packer's floor, and the most, which the player's tick counter holds.
const CALLS: std::ops::RangeInclusive<u32> = 2..=128;
// How near a call may come to the next, against the song's own spacing: nearer, its work might not be
// done before the next is due. Farther is only the tick's instruments played slower: a tick longer than
// 128 calls, or swung further than its swing word's 7 extra calls hold.
const NEAREST: f64 = 0.5;

// The song with every tick length scaled by `k` to the nearest whole calls: Settings' Tempo and
// Swing and every TEMPO and SWING row, the automation lanes' among them. A swing word's extra calls
// are taken against Settings' Tempo and held to the 0-7 the word stores.
fn scaled(song: &Song, k: f64) -> Song {
    let len = |t: u32| ((t as f64 * k).round() as u32).clamp(*CALLS.start(), *CALLS.end());
    let speed = |sp: u8| len(sp as u32) as u8;
    let sp0 = song.params.speed;
    let swing = |w: u16| -> u16 {
        if w == 0 {
            return 0;
        }
        let base = len(sp0 as u32) as i32;
        (0..((w >> 12) as usize).clamp(1, 4)).fold(w & 0xf000, |out, i| {
            let e = ((w >> (3 * i)) & 7) as u32;
            out | ((len(sp0 as u32 + e) as i32 - base).clamp(0, 7) as u16) << (3 * i)
        })
    };
    let mut s = song.clone();
    s.params.speed = speed(sp0);
    s.params.swing = swing(song.params.swing);
    let row = |op: u8, p: &mut [u8]| match op {
        cmds::TEMPO => p[0] = speed(p[0]),
        cmds::SWING => {
            let w = swing(p[0] as u16 | (p[1] as u16) << 8);
            (p[0], p[1]) = (w as u8, (w >> 8) as u8);
        }
        _ => {}
    };
    for c in s.cmds.iter_mut().flat_map(|l| l.chunks_exact_mut(3)) {
        row(c[0], &mut c[1..]);
    }
    for e in s.automation.iter_mut().flatten() {
        row(e[2], &mut e[3..]);
    }
    s
}

// What pacing a song from `start` to `end` stands on: the BPM it plays at (`song_bpm`), and the calls
// each tick 0..=`end` takes at its own pace.
struct Base {
    own: f64,
    ticks: Vec<u32>,
    start: u32,
    end: u32,
}

// The song's machine for the tick map alone, which its bend lines' measurement does not move.
fn scratch(song: &Song) -> Result<Preview, String> {
    let mut o = crate::pack3::Opts::for_song(song, "");
    o.exact_bends = false;
    Preview::for_song(song, &o)
}

fn tick_lengths(m: &mut Preview, end: u32) -> Vec<u32> {
    m.tick_calls(end + 1).windows(2).map(|w| w[1] - w[0]).collect()
}

impl Base {
    fn of(song: &Song, start: u32, end: u32) -> Result<Base, String> {
        let ticks = tick_lengths(&mut scratch(song)?, end);
        let own = most_played(&ticks[start.min(end) as usize..end as usize], &song.params);
        Ok(Base { own, ticks, start, end })
    }

    // The ticks a render plays: the one the seek's lead-in stands in, then `start` to `end`.
    fn played(&self) -> std::ops::Range<usize> {
        self.start.saturating_sub(1) as usize..self.end as usize
    }

    fn pace(&self, song: &Song, bpm: f64) -> Result<(Song, Vec<f64>), String> {
        let k = self.own / bpm;
        let paced = scaled(song, k);
        let calls = tick_lengths(&mut scratch(&paced)?, self.end);
        let own_call = PAL_FRAME as f64 / song.params.tempo_calls() as f64;
        let pace: Vec<f64> = self.ticks.iter().zip(&calls).map(|(&c, &n)| c as f64 * own_call * k / n as f64).collect();
        if let Some(t) = self.played().find(|&t| !(pace[t] / own_call >= NEAREST)) {
            return Err(format!("at {bpm:.3} BPM the player's calls on tick {t} would come {:.1} times as often as the song has them, \
                                too close together to play", own_call / pace[t]));
        }
        Ok((paced, pace))
    }
}

/// The song paced to `bpm`, for a render from `start` to `end`: the song with every tick as many
/// whole calls as come nearest its length at that BPM, and `Spec::pace` for it. Each tick then lasts
/// exactly what the BPM gives it -- the tempo the song plays at most (`song_bpm`) going to `bpm`, and
/// the other tempos its TEMPO and SWING rows set keeping their ratios to it -- and its calls share it
/// evenly, so the instruments' programs, which walk a row a call, keep near the speed they have in
/// the song, where calls spaced by the whole ratio would not. The packer lowers the paced song
/// afresh, so what it derives from a tick's calls -- bend lines, gate leads, late notes' room -- is
/// derived for the new ones.
pub fn pace(song: &Song, start: u32, end: u32, bpm: f64) -> Result<(Song, Vec<f64>), String> {
    Base::of(song, start, end)?.pace(song, bpm)
}

/// The BPMs a song can be paced to for a render from `start` to `end`, inside `within`: (the BPM it
/// plays at, `song_bpm`; the slowest; the fastest). Faster, a tick's calls come nearer each other, down
/// to 2 of them, each `NEAREST` its own spacing: the fastest is there, or drawn in by halving towards the
/// song's own BPM, which always paces, where the packer refuses the song sooner -- a refusal only ever
/// comes sooner as the ticks shorten, a late note's room among them, so the halving finds its edge.
/// Slower, nothing is refused: the slowest is `within`'s.
pub fn pace_range(song: &Song, start: u32, end: u32, within: std::ops::RangeInclusive<f64>) -> Result<(f64, f64, f64), String> {
    let b = Base::of(song, start, end)?;
    let short = b.ticks[b.played()].iter().min().copied().unwrap_or(1);
    let fast = (b.own * short as f64 / (*CALLS.start() as f64 * NEAREST)).clamp(b.own.min(*within.end()), *within.end());
    if b.pace(song, fast).is_ok() {
        return Ok((b.own, *within.start(), fast));
    }
    let (mut good, mut bad) = (b.own, fast);
    while bad - good > 0.01 {
        let mid = (good + bad) / 2.0;
        if b.pace(song, mid).is_ok() { good = mid } else { bad = mid }
    }
    Ok((b.own, *within.start(), good))
}

/// `song` with the voices that end where it does playing empty steps on to `to`, as the preview plays
/// a loop reaching past the song's last clip: the song plays on there in silence, what was sounding
/// ringing on, rather than starting over.
pub fn run_on(song: &Song, to: u32) -> Song {
    crate::preview_song(song, 0, to).map_or_else(|| song.clone(), |c| c.0)
}

/// `spec`, which plays from the start point to the end point in the song's ticks, in the ticks
/// of the song's .sid image (`Preview::for_export`). Under Last clip wins with the loop on that image
/// is the loop's own (`Song::export_cut`): its tick 0 is the start point, and where the loop point lies
/// before the start, the loop point to the end follows the end, so the image's first pass has been
/// round the loop once already.
pub fn for_export(song: &Song, mut spec: Spec) -> Spec {
    let Some((a, r, b)) = song.export_range() else { return spec };
    let first = b - a;
    let (end, repeat) = match spec.repeat {
        Some((_, n)) if r < a => (first + b - r, (n > 1).then_some((first, n - 1))),
        Some((_, n)) => (first, Some((r - a, n))),
        None => (first, None),
    };
    let song_tick = |t: u32| if t < first { a + t } else if t < end { r + t - first } else { b };
    spec.pace = spec.pace.map(|p| (0..=end).map(|t| p[song_tick(t) as usize]).collect());
    // a tick of the song where the image plays it: in its first pass, and again in the loop that
    // follows it where the loop point lies before the start
    spec.cues = spec.cues.iter().flat_map(|(t, l)| {
        let first_pass = (a..b).contains(t).then(|| (t - a, l.clone()));
        let after = (r < a && (r..b).contains(t)).then(|| (first + t - r, l.clone()));
        first_pass.into_iter().chain(after)
    }).collect();
    (spec.start, spec.end, spec.repeat) = (0, end, repeat);
    spec
}

/// The error a render stopped by its `progress` ends with, which a caller tells from a failure by.
pub const CANCELLED: &str = "the render was cancelled";
// Four hours at PAL's pace: a song that has not reached its end by then never will.
const MOST_FRAMES: u32 = 4 * 3600 * 50;

/// Renders `m` -- a machine fresh from `init`, as `preview_for` makes one -- by `spec`, handing each
/// output's samples to `sink` as they are made, with the output's index in `spec.outputs`.
/// `progress` is told how far the song has got, 0 to 1, and stops the render by answering false.
/// Answers each pass of a tick of `spec.cues` as (the sample it begins on, its label), in the order
/// played.
pub fn render(
    m: &mut Preview,
    spec: &Spec,
    sink: &mut dyn FnMut(usize, &[i16]) -> Result<(), String>,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<Vec<(u64, String)>, String> {
    if spec.start >= spec.end {
        return Err("the render has no ticks to play".into());
    }
    if spec.repeat.is_some_and(|(back, _)| back >= spec.end) {
        return Err("the locator loop point is not before the locator end point".into());
    }
    // A paced Whole player song's ticks begin on any call of a frame, so each call is timed on its
    // own; elsewhere the call a tick counts is a frame's first, the Instruments multispeed's passes
    // on its grid.
    let one = spec.pace.is_some() && m.img.packed.tempo_calls() > 1;
    if let Some(p) = &spec.pace {
        let own = PAL_FRAME as f64 / m.img.packed.tempo_calls() as f64;
        if p.len() <= spec.end as usize {
            return Err(format!("a pace of {} ticks for a render to tick {}", p.len(), spec.end));
        }
        // in the ticks played -- the lead-in's, then the start's to the end's
        let played = &p[spec.start.saturating_sub(1) as usize..spec.end as usize];
        if let Some(f) = played.iter().find(|&&f| !(f / own >= NEAREST)) {
            return Err(format!("calls {:.1} times as often as the song's are too close together to play", own / f));
        }
    }
    m.set_one_call(one);
    let outs = &spec.outputs;
    // the chip with every voice muted, after the outputs, where one is taken less it
    let chip = outs.iter().any(|o| o.minus_chip).then_some(outs.len());
    let n = outs.len() + chip.is_some() as usize;
    let mut tmp = [0i16; 4096];
    let max_cycles = ((tmp.len() as u64 - 2) * CLOCK_PAL as u64 / spec.rate as u64) as u32;
    let mut shadow = vec![[0u8; 25]; n];
    let mut sids: Vec<Sid> = Vec::with_capacity(n);
    for s in shadow.iter_mut() {
        let mut sid = Sid::new();
        sid.set_model(spec.model);
        sid.set_sampling(CLOCK_PAL, spec.rate);
        warmup_chip(&mut sid, max_cycles);
        push_writes(&mut sid, &m.bus.writes, s); // init's, which hold the volume
        sids.push(sid);
    }
    let (mut keys, mut masks) = (Vec::new(), Vec::new());
    if spec.start > 0 {
        // the seek's writes land between frames, each output's muted voices kept muted
        m.seek(spec.start)?;
        let instr = m.writes_instr();
        for (c, sid) in sids.iter_mut().enumerate() {
            let muted = outs.get(c).map_or(7, |o| o.muted(instr));
            render_writes_keyed(sid, &m.bus.writes, 0, 0, &mut tmp, max_cycles, &[(u64::MAX, muted)], &mut shadow[c], |_| {});
        }
    }
    let (back, mut left) = spec.repeat.unwrap_or((0, 0));
    m.set_loop(Some((back, spec.end)));
    m.set_loop_stop(left == 0);
    let multi = if one { 1 } else { m.img.packed.multi.max(1) as u64 };
    let ticks = (spec.end - spec.start) as f64 + left as f64 * (spec.end - back) as f64;
    let fade = (spec.fade * spec.rate as f64).round() as usize;
    let mut held: Vec<VecDeque<i16>> = vec![VecDeque::new(); outs.len()];
    let mut bufs: Vec<Vec<i16>> = vec![Vec::new(); n];
    // where the next frame begins, unrounded, and what has been clocked
    let (mut due, mut clocked) = (0f64, 0u64);
    // the ticks of the passes played, the tick this pass began on, the tick the last frame left
    let (mut played, mut from, mut last) = (0f64, spec.start, spec.start);
    // the tail's cycles still to run, once the song has ended
    let mut tail: Option<u64> = None;
    // A seek stands where playing to the start stood, a few frames before it begins -- its notes'
    // hard restart among them -- and so does a song at its top (`START_LEAD`). A render begins on its beat:
    // the chips clock those frames, and their samples go.
    let mut lead = !m.ticks_next();
    let mut frames = 0u32;
    // the cues met, and the samples of an output made so far
    let (mut cues, mut made) = (Vec::new(), 0u64);
    loop {
        // the samples at the front of this frame that are not the render's, as a share of it
        let mut drop = 0f64;
        // the ticks of `spec.cues` this frame began, each by the cycle of the frame it began on
        let mut cued: Vec<(u64, u32)> = Vec::new();
        let len = if let Some(rest) = tail.as_mut() {
            if *rest == 0 {
                break;
            }
            let len = (*rest).min(PAL_FRAME as u64) as u32;
            *rest -= len as u64;
            for (c, sid) in sids.iter_mut().enumerate() {
                bufs[c].clear();
                let buf = &mut bufs[c];
                render_writes_keyed(sid, &[], 0, len, &mut tmp, max_cycles, &[], &mut shadow[c], |s| buf.extend_from_slice(s));
            }
            len
        } else {
            due += match &spec.pace {
                // the call next belongs to the tick it starts, or to the one playing
                Some(p) => p[(if m.ticks_next() { m.tick() } else { m.tick().saturating_sub(1) } as usize).min(p.len() - 1)],
                None => PAL_FRAME as f64,
            };
            let full = (due.round() as u64 - clocked) as u32;
            m.set_frame_period(full);
            play_keyed(m, &mut keys, |_| {});
            cued.extend(m.begun().iter().filter(|b| spec.cues.iter().any(|c| c.0 == b.1))
                .map(|&(call, t)| (call as u64 * (full as u64 / multi), t)));
            let t = m.tick();
            if t < last {
                // the loop went back, and the pass from it is the last there is to play: stop at its end
                played += (spec.end - from) as f64;
                from = back;
                left -= 1;
                if left == 0 {
                    m.set_loop_stop(true);
                }
            }
            last = t;
            if lead {
                // the call that begins the start, on its grid, or none of the frame yet
                drop = m.begun().iter().find(|b| b.1 == spec.start)
                    .map_or(1.0, |&(call, _)| (call as u64 * (full as u64 / multi)) as f64 / full as f64);
                lead = drop == 1.0;
            }
            let len = if m.ended() {
                // The end, where the next tick's call would have run: the calls this frame made
                // before it, on their grid, and the tail from there.
                tail = Some((spec.tail * CLOCK_PAL).round() as u64);
                (m.frame_calls() as u64 * (full as u64 / multi)) as u32
            } else {
                full
            };
            for (c, sid) in sids.iter_mut().enumerate() {
                let out = outs.get(c);
                masks.clear();
                masks.extend(keys.iter().map(|&(cyc, i)| (cyc, out.map_or(7, |o| o.muted(i)))));
                bufs[c].clear();
                let buf = &mut bufs[c];
                render_writes_keyed(sid, &m.bus.writes, m.frame_base(), len, &mut tmp, max_cycles, &masks,
                                    &mut shadow[c], |s| buf.extend_from_slice(s));
            }
            len
        };
        clocked += len as u64;
        if let Some(c) = chip {
            let (outs_bufs, rest) = bufs.split_at_mut(c);
            for (o, buf) in outs_bufs.iter_mut().enumerate() {
                if outs[o].minus_chip {
                    for (x, &y) in buf.iter_mut().zip(rest[0].iter()) {
                        *x = x.saturating_sub(y);
                    }
                }
            }
        }
        // every output's frame is as long, and so its cues; none in the samples that go
        let (n0, kept0) = (bufs[0].len(), (drop * bufs[0].len() as f64).round() as usize);
        for &(cyc, t) in &cued {
            let i = (cyc as f64 / len.max(1) as f64 * n0 as f64).round() as usize;
            if drop < 1.0 && i >= kept0 {
                cues.extend(spec.cues.iter().filter(|c| c.0 == t).map(|c| (made + (i - kept0) as u64, c.1.clone())));
            }
        }
        made += (n0 - kept0) as u64;
        for (o, buf) in bufs.iter().take(outs.len()).enumerate() {
            let buf = &buf[(drop * buf.len() as f64).round() as usize..];
            if fade == 0 {
                sink(o, buf)?;
                continue;
            }
            // the last `fade` samples are held back, to fade once the end is known
            held[o].extend(buf.iter().copied());
            let over = held[o].len().saturating_sub(fade);
            if over > 0 {
                let early: Vec<i16> = held[o].drain(..over).collect();
                sink(o, &early)?;
            }
        }
        frames += 1;
        if frames > MOST_FRAMES {
            return Err("the song did not reach its end in four hours".into());
        }
        if frames % 32 == 0 && !progress(((played + last.saturating_sub(from) as f64) / ticks).min(1.0) as f32) {
            return Err(CANCELLED.into());
        }
    }
    for (o, h) in held.iter().enumerate() {
        let n = h.len();
        let faded: Vec<i16> = h.iter().enumerate().map(|(k, &x)| (x as f64 * (n - k) as f64 / n as f64).round() as i16).collect();
        sink(o, &faded)?;
    }
    progress(1.0);
    Ok(cues)
}

/// `render` to a file for each output, `paths` in the outputs' order. Each is written beside its
/// name as `.part` and takes the name once the render is through, so a render that stops early, by
/// an error or by `progress`, leaves what was there before and nothing of its own.
pub fn render_to_files(
    m: &mut Preview,
    spec: &Spec,
    paths: &[PathBuf],
    format: Format,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<(), String> {
    if paths.len() != spec.outputs.len() {
        return Err(format!("{} files for {} outputs", paths.len(), spec.outputs.len()));
    }
    let parts: Vec<PathBuf> = paths.iter().map(|p| part_of(p)).collect();
    let r = write_parts(m, spec, &parts, format, progress).and_then(|_| {
        for (part, path) in parts.iter().zip(paths) {
            std::fs::rename(part, path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    });
    if r.is_err() {
        for part in &parts {
            let _ = std::fs::remove_file(part);
        }
    }
    r
}

fn part_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

fn write_parts(
    m: &mut Preview,
    spec: &Spec,
    parts: &[PathBuf],
    format: Format,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<(), String> {
    let mut writers = Vec::with_capacity(parts.len());
    for p in parts {
        writers.push(Writer::create(p, format, spec.rate)?);
    }
    let cues = render(m, spec, &mut |o, s| writers[o].push(s).map_err(|e| format!("{}: {e}", parts[o].display())), progress)?;
    for (mut w, p) in writers.into_iter().zip(parts) {
        w.cue(&cues);
        w.finish().map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

