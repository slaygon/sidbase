//! The still signal path: one instrument's own run, with no song playing.
//!
//! The live capture answers "what did the chip just do". This answers "what does this instrument
//! do to the chip", which is the question while a sound is being designed, and the audition key
//! cannot answer it: `live_note` enters at `chan_tick.plain` and has no hard-restart window at
//! all (`edpack3::Preview::live_note`), so the two frames that decide the onset are exactly the
//! ones a played key never shows.
//!
//! So the run goes through the sequencer. A one-note song is built from the open one -- same
//! params, same instruments, same lanes, same origin, one clip holding one note -- packed by
//! `pack3`, played from `init` by the same `Preview` the audio callback drives, and traced by the
//! same replay chip the live capture is drawn from (`crate::diag_trace_frame`). Nothing here
//! re-implements the player, the packer or the chip, so what the run draws is what the song would
//! write on that note.
//!
//! Everything the run reports is measured off it, because deriving any of it would be a second
//! implementation of a player rule:
//!
//!   * the note's frame, from `Preview::tick()` -- which counts tick frames that have run, so
//!     the step sounding is `tick - 1`;
//!   * the gate and its fall, from the trace's control byte: under SidFactory2's rules a gate
//!     lands a tick past the step that set it, and an instrument can drop its own gate long
//!     before the hold runs out;
//!   * the auto hold, from every lane having come round (`Walkers`, per lane) and the envelope
//!     having arrived -- the second clause is what stops a 3-frame wave program cutting a
//!     half-second attack off at the knees.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::edpack3::Preview;
use crate::pack3::Opts;
use crate::song::{ClipInst, Song};
use crate::{ScopeFrame, TraceFrame, TracePoint};

/// Ticks of lead before the note, so the hard-restart window has somewhere to stand. Two, not
/// one: the window is `GATETIMER` frames long and a song at speed 2 has only two frames in a
/// tick, so one tick of lead can be shorter than the window it is there to show.
pub const LEAD_TICKS: u32 = 2;
/// The longest hold the auto rule will ask for, and the ceiling on an authored one.
pub const HOLD_TICKS_MAX: u32 = 64;
/// The whole run's ceiling. 2400 frames is 48 s: the longest release the chip can make (release
/// $f, 24 s) with the longest hold in front of it (64 ticks, 512 frames at speed 8).
const CAP_FRAMES: usize = 2400;
/// Frames to keep after the envelope reaches zero: the release tail is over, but the player is
/// still writing, and a window that ends ON the last sounding frame reads as if it were cut off.
const TAIL_FRAMES: usize = 4;
/// The clip is a fixed 255 steps -- the packed step count is a byte, and `Song::lower` splits
/// anything longer.
const CLIP_STEPS: usize = 255;
/// Authored step bytes: a plain note is 1..=$5f, $60 is gate-off, 0 is a hold.
const STEP_GATE_OFF: u8 = 0x60;
/// The replay chip's sample rate: the preview's, so the `filtered` row is what the speaker got.
pub const OUT_RATE: u32 = 44100;
/// Cycles one sample of the output spans (22.3): where a pixel spans fewer, the row is a line.
pub const OUT_SAMPLE_CYCLES: f32 = crate::CLOCK_PAL as f32 / OUT_RATE as f32;
/// Samples the replay chip's output runs BEHIND its clock at `OUT_RATE`: the two sinc passes of
/// reSIDfp's RESAMPLE each delay by half their FIR, 0.84 ms together, the same on both models.
/// Dropped from the front of the capture so `out[j]` sounds at cycle `j * CLOCK_PAL / OUT_RATE`;
/// uncorrected, the `filtered` row lands ~40 px behind the gate at one frame across. Measured
/// with a volume step through `diag_trace_frame`.
const OUT_LAG: usize = 37;
/// Samples per min/max block of the output, so a zoomed-out pixel reads a few blocks rather than
/// every sample under it (a whole 1812-frame run across 1000 px is ~1600 samples a pixel).
const OUT_BLOCK: usize = 64;

/// One still run: the same two streams the live capture keeps, over a span that starts at frame
/// 0 (the player's first frame after `init`) instead of somewhere in a song.
pub struct Still {
    hist: Vec<ScopeFrame>,
    trace: Vec<TraceFrame>,
    /// per frame, where the run voice's programs stood (`FrameInfo`)
    info: Vec<FrameInfo>,
    /// The replay chip's own output, filter included, at `OUT_RATE` from frame 0 with `OUT_LAG`
    /// taken off. The still run is the only voice sounding, so this IS the voice through the
    /// filter -- or past it, where the player does not route that voice.
    out: Vec<i16>,
    /// (min, max) of each `OUT_BLOCK` samples of `out`.
    out_blocks: Vec<(i16, i16)>,
    /// Which instrument was run, and on what note -- carried so a stale capture can be told from
    /// a fresh one without the caller keeping a parallel record of what it asked for.
    pub instr: u8,
    pub note: u8,
    /// The voice the note was placed on: the play-along voice the caller asked for. It decides
    /// whether the filter reaches the note at all -- the song's routing and its filter voice
    /// are per voice -- and that is left to the player to answer.
    pub voice: usize,
    /// The hold as the run actually played it, in ticks, and whether it was derived or authored.
    pub hold_ticks: u32,
    pub auto_hold: bool,
    /// The frame the note's tick lands on: the run's anchor, and the frame the hard-restart
    /// window stands in front of. Measured off the machine's own tick, not counted off the clip.
    pub note_frame: u64,
    /// The frame the gate goes up, and the frame it falls again, both read off the trace. The
    /// first is an Option because a gate is not guaranteed: an instrument whose first frame has
    /// no gate bit (`$40`, `$10`, `$08`, `$00`) is written to carry on a note already sounding,
    /// and played alone it rightly raises none. The run is still worth drawing, so the absence
    /// is reported rather than refused.
    ///
    /// This is not GoatTracker's `$fe` keep: the importers resolve GT's carry masks to a
    /// concrete byte before writing `instr_fw` (`import/gt.rs` clamps to `1..=0xfd`).
    pub gate_frame: Option<u64>,
    pub off_frame: Option<u64>,
}

impl Still {
    /// The span held, as (first, count). Always starts at 0 -- the run is its own timeline.
    pub fn window(&self) -> (u64, usize) {
        (0, self.trace.len())
    }

    /// `frames` frames of voice `v`'s trace from `first`, oldest first, every `stride`th point.
    /// Short where the request runs past the end, exactly as `diag_trace` is.
    pub fn trace(&self, first: u64, frames: usize, v: usize, stride: usize) -> Vec<TracePoint> {
        if v > 2 {
            return Vec::new();
        }
        let stride = stride.max(1);
        let start = first as usize;
        let mut out = Vec::with_capacity(frames * crate::TRACE_SUBS.div_ceil(stride));
        for i in 0..frames {
            let Some(f) = self.trace.get(start + i) else { break };
            out.extend(f.pts[v].iter().step_by(stride).copied());
        }
        out
    }

    /// Every SID write in that span, as (cycles from the span's start, register, value).
    pub fn writes(&self, first: u64, frames: usize) -> Vec<(u32, u8, u8)> {
        let start = first as usize;
        let mut out = Vec::new();
        for i in 0..frames {
            let Some(f) = self.hist.get(start + i) else { break };
            for w in 0..f.nwrites as usize {
                out.push((
                    i as u32 * crate::CYCLES_PER_FRAME + f.cycles[w] as u32,
                    f.writes[2 * w],
                    f.writes[2 * w + 1],
                ));
            }
        }
        out
    }

    /// The register file a frame ended on -- the filter and volume bytes, which the per-voice
    /// trace does not carry.
    pub fn frame_regs(&self, frame: u64) -> Option<[u8; 25]> {
        self.hist.get(frame as usize).map(|f| f.regs)
    }

    /// What a frame read back: the tick, the gate, and where the voice's programs stood.
    pub fn frame(&self, frame: u64) -> Option<&FrameInfo> {
        self.info.get(frame as usize)
    }

    /// The chip's output over cycles `c0..c1` of the run, as (min, max) in i16 full scale. A
    /// span narrower than one sample reads the sample it falls in. None past the capture.
    pub fn out_band(&self, c0: u64, c1: u64) -> Option<(i16, i16)> {
        let at = |c: u64| (c as f64 * OUT_RATE as f64 / crate::CLOCK_PAL) as usize;
        let (a, b) = (at(c0), at(c1).max(at(c0) + 1).min(self.out.len()));
        if a >= b {
            return None;
        }
        let mut band = (i16::MAX, i16::MIN);
        let mut take = |lo: i16, hi: i16| band = (band.0.min(lo), band.1.max(hi));
        let mut i = a;
        while i < b {
            if i % OUT_BLOCK == 0 && i + OUT_BLOCK <= b {
                let (lo, hi) = self.out_blocks[i / OUT_BLOCK];
                take(lo, hi);
                i += OUT_BLOCK;
            } else {
                take(self.out[i], self.out[i]);
                i += 1;
            }
        }
        Some(band)
    }

    /// The window the view opens on: from a few frames ahead of the note (the hard-restart
    /// window and the frame before it) to the end of the capture. In FRAMES, which is the unit
    /// the zoom is in.
    pub fn fit(&self) -> (u64, f32) {
        let first = self.note_frame.saturating_sub(3);
        let n = (self.trace.len() as u64).saturating_sub(first).max(1);
        (first, n as f32)
    }
}

/// What one frame of a run says about where the instrument has got to. Every field is read back
/// from the machine or the replay chip; none of it is derived from the song's bytes.
#[derive(Clone, Copy, Debug)]
pub struct FrameInfo {
    /// `Preview::tick()` after the frame: tick frames that have run, so it steps on a tick's frame
    pub tick: u32,
    pub gate: bool,
    /// the run voice's readback and the cutoff walker's, as `Preview::read` gave them after the
    /// frame: the state the frame sounded under, so on the note's first frame the note's own
    /// programs have not started yet
    pub voice: crate::edpack3::VoiceRead,
    pub filt: Option<crate::edpack3::Playhead>,
}

/// Build the one-note song: the open song with its arrangement replaced by a single clip on
/// voice `voice` holding one note of `instr` at `note`, held for `hold` ticks.
///
/// Everything else is kept, because everything else is what the instrument sounds through: the
/// params (tempo, swing, hard restart, filter routing, the packing levers), the instrument
/// records, the lane pool and the speed table. The packer emits only what a played note names,
/// so the other instruments cost the image nothing.
fn one_note_song(song: &Song, instr: u8, note: u8, hold: u32, voice: usize) -> Song {
    let mut s = song.clone();
    // The still run draws the instrument, frame by frame from the note's first: Buffered writes
    // would only put the whole stream one frame later than the frames it is anchored on.
    s.params.buffered_writes = 0;
    let mut clip = vec![0u8; CLIP_STEPS * 4];
    let at = LEAD_TICKS as usize;
    clip[at * 4] = note;
    clip[at * 4 + 2] = instr;
    let off = at + hold.max(1) as usize;
    if off < CLIP_STEPS {
        clip[off * 4] = STEP_GATE_OFF;
    }
    // Hold clips after it, enough of them to outlast the frame cap. An orderlist that runs out
    // wraps -- that is what makes a song play round -- so one 255-step clip retriggers the note
    // every 255 ticks, which at speed 2 is 510 frames: well inside a long release, where it reads
    // as an envelope that never falls. A hold never touches the gate, so the release rings out
    // through them (the same trick `stage_image` uses to silence a voice for a take).
    let clips = CAP_FRAMES.div_ceil(CLIP_STEPS) + 1;
    s.pool = vec![clip, vec![0u8; CLIP_STEPS * 4]];
    s.cmds = vec![vec![0u8; CLIP_STEPS * 3]; 2];
    s.arrangement = [Vec::new(), Vec::new(), Vec::new()];
    s.arrangement[voice] = (0..clips)
        .map(|k| ClipInst {
            start: (k * CLIP_STEPS) as u32,
            transpose: 0,
            seq: u8::from(k > 0),
            name: String::new(),
            offset: 0,
            len: 0,
        })
        .collect();
    // The song's own automation is addressed in absolute song ticks and would land in the middle
    // of the note, so the seats are emptied.
    s.automation = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    s.loop_on = false;
    s
}

/// Where a run stops.
enum Until {
    /// The programs have come round and the envelope has arrived: the auto hold's measurement.
    Settled,
    /// The envelope has been at zero for `TAIL_FRAMES` since the gate-off: the run is over.
    Silent,
}

/// One capture's streams: the register history, the trace, the chip's output, the per-frame
/// readback, and the frames the note and the gate landed on.
type Capture = (Vec<ScopeFrame>, Vec<TraceFrame>, Vec<i16>, Vec<FrameInfo>, Option<u64>, Option<u64>);

/// The replay chip's sample buffer: `diag_thread`'s size, which `warmup_chip` assumes.
const BUF: usize = 4096;

/// The replay chip, set up exactly as `diag_thread` sets its own up -- same model, same leakage,
/// same warm-up -- and the largest clock a `BUF` can take.
fn replay_chip(model: u8) -> (crate::sidfp::Sid, u32) {
    let mut sid = crate::sidfp::Sid::new();
    sid.set_sampling(crate::CLOCK_PAL, OUT_RATE);
    sid.set_model(model);
    let max_cycles = ((BUF as u64 - 2) * crate::CLOCK_PAL as u64 / OUT_RATE as u64) as u32;
    crate::warmup_chip(&mut sid, max_cycles);
    (sid, max_cycles)
}

/// One capture.
fn capture(
    song: &Song,
    name: &str,
    instr: u8,
    note: u8,
    hold: u32,
    voice: usize,
    until: Until,
    stop: &AtomicBool,
) -> Result<Capture, String> {
    let synth = one_note_song(song, instr, note, hold, voice);
    let o = Opts::for_song(&synth, name);
    let mut m = Preview::for_song(&synth, &o)?;
    m.init();

    // Starting from a real `init` there is nothing to seed the chip with: the player writes
    // every register it uses on its first frame.
    let (mut sid, max_cycles) = replay_chip(song.params.sid_model);
    let mut buf = [0i16; BUF];
    let mut regs = [0u8; 25];

    let v = voice;
    let mut hist: Vec<ScopeFrame> = Vec::new();
    let mut out: Vec<i16> = Vec::new();
    let mut trace: Vec<TraceFrame> = Vec::new();
    let mut info: Vec<FrameInfo> = Vec::new();
    let mut walk = Walkers::default();
    let mut gate_frame: Option<u64> = None;
    let mut note_frame: Option<u64> = None;
    let mut silent = 0usize;

    for f in 0..CAP_FRAMES {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_string());
        }
        m.play_frame();
        let sf = crate::scope_frame(&m.regs(), &[], &m.bus.writes, m.frame_base(), 0);
        let tf = crate::diag_trace_frame(&mut sid, &mut regs, &sf, &mut buf, max_cycles, Some(&mut out));
        let last = tf.pts[v][crate::TRACE_SUBS - 1];
        let gate_now = tf.pts[v].iter().any(|p| p.ctl & 1 != 0);
        let rd = m.read();
        let settled = walk.saw(&rd, v);
        info.push(FrameInfo { tick: m.tick(), gate: gate_now, voice: rd.voices[v], filt: rd.filt });
        hist.push(sf);
        trace.push(tf);
        // The note's own frame, from the machine's tick rather than from the gate: an
        // instrument that raises no gate still has a note, and the run is anchored on it.
        //
        // `tick()` counts tick frames that have run, so the step the player is sounding is
        // `tick - 1` and the note at step LEAD_TICKS is the frame tick reaches LEAD_TICKS + 1.
        // Off by one it anchors two frames early, which puts the hard-restart window outside the
        // fitted view and reports every instrument as having none.
        if note_frame.is_none() && m.tick() > LEAD_TICKS {
            note_frame = Some(f as u64);
            // The walkers start HERE, not at the run's start: the lead ticks stand every one of
            // them on the row the previous note left, and a set carried across them calls the
            // first row of this note's own program a revisit. Anchored on the note rather than
            // on the gate so an instrument that raises none is measured the same way.
            walk = Walkers::default();
        }
        if gate_frame.is_none() && gate_now {
            gate_frame = Some(f as u64);
        }
        let Some(g) = note_frame else { continue };
        match until {
            Until::Settled => {
                // "The note has got where it is going" has three outcomes and the obvious clause
                // covers one: decay-sustain having arrived (`env <= sustain`), the envelope at
                // zero (a sustain of 0, where decay-sustain arrives at zero), and the instrument
                // having released itself -- a percussion program whose wave row drops the gate.
                // Without the last two the chip sits in release, `state == 1` never comes back,
                // and such an instrument runs to the frame cap.
                let arrived = (last.state == 1 && last.env <= last.sustain) || last.env == 0 || !gate_now;
                // An instrument that releases itself has ended its own note, and no hold can make
                // it longer: a percussion program whose wave row drops the gate is done at that
                // frame whatever its other lanes go on doing. Without this the derivation waits
                // for those lanes and asks for a hold tens of ticks past a sound that stopped.
                if gate_frame.is_some_and(|g| f as u64 > g) && !gate_now {
                    return Ok((hist, trace, out, info, note_frame, gate_frame));
                }
                if f as u64 > g && settled && arrived {
                    return Ok((hist, trace, out, info, note_frame, gate_frame));
                }
            }
            Until::Silent => {
                // Not before the gate-off has been fetched. An instrument that raises no gate at
                // all is silent from its first frame, and a run that stopped there would show
                // four frames of a note the composer asked to see the whole of.
                let done = m.tick() > LEAD_TICKS + hold;
                silent = if done && last.env == 0 && !gate_now { silent + 1 } else { 0 };
                if silent >= TAIL_FRAMES {
                    return Ok((hist, trace, out, info, note_frame, gate_frame));
                }
            }
        }
    }
    Ok((hist, trace, out, info, note_frame, gate_frame))
}

/// Which of the voice's walkers have come round, one lane at a time.
///
/// Per lane, not as one tuple of all of them: a joint state repeats only at the least common
/// multiple of the lanes' periods, so an instrument whose pulse cycles every 20 frames beside a
/// vibrato of 7 and a wave of 5 never repeats inside the frame cap at all, and would ask for the
/// maximum hold.
///
/// A lane's state is its cursor and the frames still to run on the row it is on, because the row
/// is not the state: a row that lasts five frames reports the same cursor five times over, and a
/// bare row test calls that "come round" on the note's second frame, deriving a one-tick hold.
/// With the counter in it, a row held forever repeats at once (it is as settled as a lane gets),
/// a row counting down repeats when its program reloads it, and a lane the instrument does not
/// carry is `None`, which is what the readback reports for a walker that is parked or was never
/// started (`publish_lanes`: `run` is `is_some`).
#[derive(Default)]
struct Walkers {
    seen: [HashSet<(u8, u8)>; 5],
}

impl Walkers {
    /// Record this frame and answer whether every lane has come round as of it. Asked fresh each
    /// frame rather than latched per lane: the readback is the state the frame sounded under, so
    /// at the gate frame itself every lane is still `None` -- the note has not been initialised
    /// yet -- and a latch set there would report the whole instrument as settled one frame into
    /// the note.
    fn saw(&mut self, rd: &crate::edpack3::Read, v: usize) -> bool {
        let r = &rd.voices[v];
        let rows = [
            r.wave.map(|w| (w.raw, w.time)),
            r.pulse.map(|p| (p.raw, p.left)),
            r.vib.map(|p| (p.raw, p.left)),
            r.arp.map(|p| (p.raw, p.left)),
            rd.filt.map(|p| (p.raw, p.left)),
        ];
        let mut all = true;
        for (k, row) in rows.iter().enumerate() {
            all &= match row {
                None => true,
                Some(x) => !self.seen[k].insert(*x),
            };
        }
        all
    }
}

/// Run `instr` on `note`, held for `hold` ticks or for as long as the instrument takes to settle.
///
/// `name` is the song's name, which rides into the image as a label; `hold` is `None` for the
/// derived hold. Errors are the packer's own refusal text -- a song the packer will not take is
/// a song this cannot run, which is the same rule the preview and the export live under.
///
/// `voice` is the voice the note is placed on (0-2): the play-along voice, so the filter reaches
/// the run exactly where it would reach a note played on it.
pub fn run(song: &Song, name: &str, instr: u8, note: u8, hold: Option<u32>, voice: usize) -> Result<Still, String> {
    run_until(song, name, instr, note, hold, voice, &AtomicBool::new(false))
}

/// The error of a run ended by its `stop`.
pub const STOPPED: &str = "the run was stopped";

/// `run`, ending at the next frame with Err(STOPPED) once `stop` is raised: the editor raises it
/// when the run's answer is no longer wanted, which a fast arpeggio or a knob turning can ask for
/// faster than a run takes.
pub fn run_until(song: &Song, name: &str, instr: u8, note: u8, hold: Option<u32>, voice: usize, stop: &AtomicBool) -> Result<Still, String> {
    let voice = voice.min(2);
    let auto = hold.is_none();
    let hold = match hold {
        Some(h) => h.clamp(1, HOLD_TICKS_MAX),
        None => {
            // Measured, in a run of its own: hold the note for the maximum, watch for the point
            // where the programs have come round and the envelope has arrived, and turn the
            // frame that happened on into the tick the player would fetch on.
            let (_, _, _, info, at, _) = capture(song, name, instr, note, HOLD_TICKS_MAX, voice, Until::Settled, stop)?;
            match (at, info.last()) {
                (Some(g), Some(end)) => {
                    let t0 = info[g as usize].tick;
                    (end.tick.saturating_sub(t0) + 1).clamp(1, HOLD_TICKS_MAX)
                }
                _ => 1,
            }
        }
    };
    let (hist, trace, mut out, info, at, gate_frame) = capture(song, name, instr, note, hold, voice, Until::Silent, stop)?;
    out.drain(..OUT_LAG.min(out.len()));
    let out_blocks = out
        .chunks(OUT_BLOCK)
        .map(|b| (*b.iter().min().unwrap(), *b.iter().max().unwrap()))
        .collect();
    let note_frame = at.ok_or_else(|| {
        format!("instrument ${instr:02X}: the note's tick never came round inside {CAP_FRAMES} frames")
    })?;
    // The gate-off frame is read off the trace rather than counted off the clip: under
    // SidFactory2's rules (`GATE_TICK`) the mask a tick sets lands on the next tick's reload
    // frame, so the frame the clip names and the frame the gate actually falls on are not the
    // same one.
    let off_frame = gate_frame.and_then(|g| {
        info.iter().enumerate().skip(g as usize + 1).find(|(_, i)| !i.gate).map(|(f, _)| f as u64)
    });
    Ok(Still {
        hist,
        trace,
        info,
        out,
        out_blocks,
        instr,
        note,
        voice,
        hold_ticks: hold,
        auto_hold: auto,
        note_frame,
        gate_frame,
        off_frame,
    })
}

