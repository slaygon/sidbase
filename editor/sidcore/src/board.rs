//! The USBSID-Pico as the song's chip. The board's clock paces the engine: a buffer is made whenever
//! less than the lead is queued on the board, and its chip's writes go to the board on the cycles they
//! landed on, through the main chip's tap (`sidfp::Tap`). The computer's own audio -- the metronome, a
//! file the file window plays, and the emulated chip when it is asked for -- follows the board on a
//! stream of its own, held back to be heard with it (`Follow`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::DeviceTrait;
use cpal::{FromSample, SizedSample};

use crate::sidfp::{Tap, TapEvent};
use crate::usbsid::{self, Board, Chip, Packer, Packet, Tracker};

// The board's SID the song plays on, from 1; 0 for the emulated chip alone.
static BOARD_SID: AtomicU8 = AtomicU8::new(0);
static HEAR_EMULATION: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<State> = Mutex::new(State::Off);
// The output asks at which the board last refused or went: not tried again until they move.
static REFUSED_AT: AtomicU32 = AtomicU32::new(u32::MAX);
// While the board plays, a stream the audio thread opens is the follower's (`build_stream`).
static FOLLOWING: Mutex<Option<Arc<Follow>>> = Mutex::new(None);
/// Off while the board plays and the emulated chip is not asked for: the computer's audio keeps the
/// metronome and the file window and leaves the chip out.
pub(crate) static COMPUTER_PLAYS_CHIP: AtomicBool = AtomicBool::new(true);
// Asked to let the board go before the program ends (`close_board`), and its answer.
static CLOSING: AtomicBool = AtomicBool::new(false);
static CLOSED: AtomicBool = AtomicBool::new(true);

// No packet plays longer than this many cycles (2 ms), so the few the board holds stand for a short
// stretch of time whatever the song writes.
const SPAN: u64 = 2000;
// The least the board is kept ahead of what it plays, and under Low latency. The board itself holds
// up to some 20 ms of packets; the rest is what the engine has made and the system not yet sent.
const LEAD: f64 = 0.030;
const LEAD_SMALL: f64 = 0.020;
// The engine's buffer, and what the computer's audio is given beyond its own queue.
const FRAMES: usize = 256;
const MARGIN: f64 = 0.004;
// More packets in flight than some half a second of them is a board that has stopped taking them.
const MOST_PENDING: usize = 400;
// The follower's ring holds no more than this, so a device that stopped asking cannot fill memory.
const MOST_QUEUED: f64 = 0.5;

/// What the board output is doing, for the Settings page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The emulated chip plays.
    Off,
    /// The board plays the song on SID `sid` (from 1) of `sids`.
    Playing { product: String, sids: Vec<Chip>, sid: u8 },
    /// The board was asked for and does not play, and why: until it is asked for again.
    Failed(usbsid::Error),
}

/// Play the song on the board's SID `n` (from 1), or on the emulated chip alone (None). The output
/// opens again, which stops the song, as a new audio device does. Asked again after a failure, the
/// board is tried again.
pub fn set_board_sid(n: Option<u8>) {
    let n = n.unwrap_or(0);
    let failed = matches!(*STATE.lock().unwrap(), State::Failed(_));
    if BOARD_SID.swap(n, Ordering::AcqRel) == n && !failed {
        return;
    }
    if n == 0 {
        *STATE.lock().unwrap() = State::Off;
    }
    super::OUTPUT_ASKS.fetch_add(1, Ordering::Release);
    if let Some(t) = super::AUDIO_THREAD.get() {
        super::stop();
        t.unpark();
    }
}

/// The board's SID the song is to play on, from 1, or None for the emulated chip.
pub fn board_sid() -> Option<u8> {
    Some(BOARD_SID.load(Ordering::Relaxed)).filter(|&n| n > 0)
}

/// While the board plays: hear the emulated chip on the computer's audio, the board's voices silenced
/// but kept running, or the board.
pub fn set_hear_emulation(on: bool) {
    HEAR_EMULATION.store(on, Ordering::Relaxed);
}

pub fn hear_emulation() -> bool {
    HEAR_EMULATION.load(Ordering::Relaxed)
}

pub fn board_state() -> State {
    STATE.lock().unwrap().clone()
}

/// The board plugged in and its SIDs, read without taking it or changing anything on it. A run that
/// opens no audio device (`set_no_device`) looks at no board either.
pub fn look_board() -> Result<(String, Vec<Chip>), usbsid::Error> {
    if let State::Playing { product, sids, .. } = board_state() {
        return Ok((product, sids));
    }
    if super::NO_DEVICE.load(Ordering::Relaxed) {
        return Err(usbsid::Error::NotFound);
    }
    Board::look()
}

/// Before the program ends: stop the board, its chips reset, so no note is left sounding on it. Waits
/// a moment for the audio thread to do it.
pub fn close_board() {
    if CLOSED.load(Ordering::Acquire) {
        return;
    }
    CLOSING.store(true, Ordering::Release);
    if let Some(t) = super::AUDIO_THREAD.get() {
        t.unpark();
    }
    let t0 = Instant::now();
    while !CLOSED.load(Ordering::Acquire) && t0.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(5));
    }
}

// Whether the audio thread is to try the board at these output asks.
pub(crate) fn wanted(asks: u32) -> bool {
    board_sid().is_some() && REFUSED_AT.load(Ordering::Relaxed) != asks && !CLOSING.load(Ordering::Acquire)
}

// A stream the audio thread opens while the board plays plays the follower's ring.
pub(crate) fn following() -> Option<Arc<Follow>> {
    FOLLOWING.lock().unwrap().clone()
}

/// The computer's audio while the board plays: the engine's buffers, queued as the pacer makes them,
/// each with the moment its first frame is to be heard -- when the board plays the same stretch -- and
/// played as the device asks, lined up by those moments (`Ring::play`). Where a device takes its
/// buffers whole, the fill between two of them says nothing of when a frame is heard, and only the
/// callback knows that: when its first frame is heard and how many it takes.
pub(crate) struct Follow {
    ring: Mutex<Ring>,
    queue: AtomicU32,
    period: AtomicU32,
    epoch: Instant,
}

impl Follow {
    fn new() -> Self {
        Follow {
            ring: Mutex::new(Ring::default()),
            queue: AtomicU32::new(0.02f32.to_bits()),
            period: AtomicU32::new(0),
            epoch: Instant::now(),
        }
    }

    // The device's queue ahead of its callback, as the callback last saw it.
    fn device_queue(&self) -> f64 {
        f32::from_bits(self.queue.load(Ordering::Relaxed)) as f64
    }

    // The frames the device took at its last callback; 0 before the first.
    fn period(&self) -> u32 {
        self.period.load(Ordering::Relaxed)
    }

    fn secs(&self, t: Instant) -> f64 {
        t.duration_since(self.epoch).as_secs_f64()
    }

    // A buffer of the engine's, its first frame to be heard at `at`.
    fn push(&self, buf: &[f32], channels: usize, at: Instant, rate: u32) {
        self.ring.lock().unwrap().push(buf, channels, self.secs(at), rate);
    }

    fn play<T: SizedSample + FromSample<f32>>(&self, data: &mut [T], channels: usize, rate: u32, queued: Option<f64>) {
        let now = self.secs(Instant::now());
        if let Some(q) = queued {
            self.queue.store((q as f32).to_bits(), Ordering::Relaxed);
        }
        self.period.store((data.len() / channels.max(1)) as u32, Ordering::Relaxed);
        self.ring.lock().unwrap().play(data, channels, rate, now + self.device_queue());
    }
}

#[derive(Default)]
struct Ring {
    samples: VecDeque<f32>,
    // (the frames taken out before this buffer's first, the moment that frame is to be heard)
    marks: VecDeque<(u64, f64)>,
    // the frames taken out, played or dropped
    taken: u64,
    // the last sample played, so silence is let in only where the sound already is silent
    last: f32,
}

impl Ring {
    fn push(&mut self, buf: &[f32], channels: usize, at: f64, rate: u32) {
        let first = self.taken + (self.samples.len() / channels) as u64;
        self.marks.push_back((first, at));
        self.samples.extend(buf);
        // a device that stopped asking cannot fill memory
        let most = (MOST_QUEUED * rate as f64) as usize;
        let held = self.samples.len() / channels;
        if held > most {
            self.drop_frames(held - most, channels);
        }
    }

    fn drop_frames(&mut self, n: usize, channels: usize) {
        self.samples.drain(..n * channels);
        self.taken += n as u64;
    }

    // The moment the frame at the head is to be heard.
    fn head_at(&mut self, rate: u32) -> Option<f64> {
        while self.marks.len() > 1 && self.marks[1].0 <= self.taken {
            self.marks.pop_front();
        }
        let &(first, at) = self.marks.front().filter(|_| !self.samples.is_empty())?;
        Some(at + (self.taken - first) as f64 / rate as f64)
    }

    // Fill `out`, whose first frame is heard at `heard`. A head due earlier is dropped, and one due later
    // waits behind silence: all of the difference where what goes or comes in is silent, a frame a
    // buffer where it sounds, which keeps pace with the board's clock without a click.
    fn play<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], channels: usize, rate: u32, heard: f64) {
        let frames = out.len() / channels.max(1);
        let mut at = 0;
        if let Some(due) = self.head_at(rate) {
            let off = ((heard - due) * rate as f64).round() as i64;
            let tolerance = (0.0015 * rate as f64) as i64;
            if off > tolerance {
                let late = (off as usize).min(self.samples.len() / channels);
                let quiet = self.samples.iter().take(late * channels).all(|s| s.abs() < 1e-3);
                self.drop_frames(if quiet { late } else { 1 }, channels);
            } else if off < -tolerance {
                let early = ((-off) as usize).min(frames);
                at = if self.last.abs() < 1e-3 { early } else { 1 };
                for s in &mut out[..at * channels] {
                    *s = T::from_sample(self.last);
                }
            }
        }
        for f in at..frames {
            if self.samples.len() < channels {
                for s in &mut out[f * channels..] {
                    *s = T::from_sample(0.0f32);
                }
                self.last = 0.0;
                break;
            }
            for c in 0..channels {
                let s = self.samples.pop_front().unwrap_or(0.0);
                if c == 0 {
                    self.last = s;
                }
                out[f * channels + c] = T::from_sample(s);
            }
            self.taken += 1;
        }
    }
}

// The follower's stream on `device`, its callback the ring's.
pub(crate) fn follower_stream<T>(device: &cpal::Device, cfg: &cpal::StreamConfig, f: Arc<Follow>) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + 'static,
{
    let (channels, rate) = (cfg.channels as usize, cfg.sample_rate);
    device.build_output_stream(
        *cfg,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| f.play(data, channels, rate, super::device_queue(info.timestamp())),
        |e| {
            eprintln!("audio stream error: {e}");
            if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) {
                super::OUTPUT_LOST.store(true, Ordering::Release);
            }
        },
        None,
    )
}

// Whether the computer's audio has anything to play beside the board: the metronome, a take's
// count-in, the emulated chip asked for, a file the file window plays. Only then is the board held
// back to be heard with it.
fn computer_audible() -> bool {
    crate::metro::on()
        || super::TAKE_READY.load(Ordering::Relaxed)
        || HEAR_EMULATION.load(Ordering::Relaxed)
        || super::FILE_PLAY_ON.load(Ordering::Relaxed) != 0
}

/// Play on the board until the output is asked for again (true), or until it refuses or goes (false),
/// when the computer's audio plays the emulated chip instead. `open` opens the computer's audio as the
/// audio thread does, the stream it builds playing the follower's ring.
pub(crate) fn run(asks: u32, small: bool, open: impl FnOnce() -> Result<(cpal::Stream, super::Output), String>) -> bool {
    let n = BOARD_SID.load(Ordering::Relaxed);
    let refuse = |e: usbsid::Error| {
        eprintln!("usbsid: {e}");
        *STATE.lock().unwrap() = State::Failed(e);
        REFUSED_AT.store(asks, Ordering::Relaxed);
        false
    };
    // The Preferences page's look holds the board for a few milliseconds, and can be holding it as
    // the board is picked there.
    let mut opened = Board::open();
    for _ in 0..5 {
        if !matches!(opened, Err(usbsid::Error::Busy)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        opened = Board::open();
    }
    let mut board = match opened {
        Ok(b) => b,
        Err(e) => return refuse(e),
    };
    if n as usize > board.sids.len() {
        return refuse(usbsid::Error::NoSid(n));
    }
    if let Err(e) = board.start() {
        return refuse(e);
    }
    CLOSED.store(false, Ordering::Release);
    let base = (n - 1) * 0x20;

    let follow = Arc::new(Follow::new());
    *FOLLOWING.lock().unwrap() = Some(follow.clone());
    let opened = open();
    *FOLLOWING.lock().unwrap() = None;
    let (stream, out) = match opened {
        Ok((s, out)) => (Some(s), out),
        Err(e) => {
            eprintln!("audio: {e}; the board plays alone");
            (None, super::Output::Failed(e))
        }
    };
    let (rate, channels) = match &out {
        super::Output::Open { rate, channels, .. } => (*rate, *channels as usize),
        _ => (48000, 2),
    };
    *super::OUTPUT.lock().unwrap() = out;
    super::OUTPUT_OPENS.fetch_add(1, Ordering::Release);
    *STATE.lock().unwrap() = State::Playing { product: board.product.clone(), sids: board.sids.clone(), sid: n };
    eprintln!("usbsid: {} plays the song on SID {n}", board.product);

    let tap = Arc::new(Mutex::new(Tap::default()));
    let cfg = cpal::StreamConfig { channels: channels as u16, sample_rate: rate, buffer_size: cpal::BufferSize::Default };
    let mut engine = super::engine_with::<f32>(&cfg, channels, Some(tap.clone()));
    let mut buf = vec![0f32; FRAMES * channels];
    let mut packer = Packer::new(SPAN);
    packer.begin(0);
    let mut tracker = Tracker::new(super::CLOCK_PAL, Duration::from_secs(1), Instant::now());
    // the board's time line: the chip's cycles, and the time the chip stood still added
    let (mut idle, mut idle_part, mut chip_at) = (0u64, 0.0f64, 0u64);
    let per_buffer = FRAMES as f64 * super::CLOCK_PAL / rate as f64;
    // each voice's control byte as the song last wrote it, and whether the board's voices are silenced
    let (mut control, mut hushed) = ([0u8; 3], false);

    let asked_again = loop {
        if super::OUTPUT_ASKS.load(Ordering::Acquire) != asks
            || super::LOW_LATENCY.load(Ordering::Relaxed) != small
            || super::OUTPUT_LOST.load(Ordering::Acquire)
            || CLOSING.load(Ordering::Acquire)
        {
            break true;
        }
        // Heard with the computer's audio, the board is held back by all that audio waits: a buffer made
        // now reaches the device's ring a whole device buffer before the moment it is heard, at worst.
        let period = follow.period().max(1024) as f64 / rate as f64;
        let behind = if computer_audible() { follow.device_queue() + period + FRAMES as f64 / rate as f64 + MARGIN } else { 0.0 };
        let lead = if small { LEAD_SMALL } else { LEAD }.max(behind);
        let now = Instant::now();
        let queued = ((chip_at + idle) as f64 - tracker.position(now)) / super::CLOCK_PAL;
        if queued >= lead {
            match board.wait(Duration::from_millis(1)) {
                Some(Ok(())) => tracker.completed(Instant::now()),
                Some(Err(e)) => break lost(e, asks),
                None => {}
            }
            continue;
        }
        if board.pending() > MOST_PENDING {
            break lost(usbsid::Error::Lost("it took no packets".into()), asks);
        }
        let emu = HEAR_EMULATION.load(Ordering::Relaxed);
        COMPUTER_PLAYS_CHIP.store(emu, Ordering::Relaxed);
        engine(&mut buf, Some(queued));
        // the buffer is heard when the board plays the stretch it was made with
        follow.push(&buf, channels, now + Duration::from_secs_f64(queued.max(0.0)), rate);

        let (events, cycles) = {
            let mut t = tap.lock().unwrap();
            (std::mem::take(&mut t.events), t.cycles)
        };
        // the board's voices silenced or given back at once, not at their next write
        if emu != hushed {
            hushed = emu;
            for v in 0..3 {
                packer.write(chip_at + idle, base | (v as u8 * 7 + 4), hush(control[v], hushed));
            }
        }
        for e in events {
            match e {
                TapEvent::Write { at, reg, val } => {
                    let val = match reg {
                        0x04 | 0x0b | 0x12 => {
                            control[(reg / 7) as usize] = val;
                            hush(val, hushed)
                        }
                        _ => val,
                    };
                    packer.write(at + idle, base | reg, val);
                }
                // The emulation resets a live note's envelope rate counter, as no write can: a live
                // note has no hard restart, and a re-trigger in a release would wait out the ADSR
                // delay bug. On the board's chip it can.
                TapEvent::Resync { .. } => {}
                TapEvent::Reset { at } => {
                    packer.flush();
                    send(&mut board, &mut packer, &mut tracker);
                    let here = packer.last().unwrap_or(at + idle);
                    board.submit(&Board::reset_packet());
                    tracker.sent(&Packet { bytes: Vec::new(), from: here, to: here }, Instant::now());
                    control = [0; 3];
                }
            }
        }
        // a buffer the chip did not run in -- the transport stopped -- is time the board still plays
        if cycles == chip_at {
            idle_part += per_buffer;
            idle += idle_part as u64;
            idle_part = idle_part.fract();
        }
        chip_at = cycles;
        packer.advance(chip_at + idle);
        packer.flush();
        send(&mut board, &mut packer, &mut tracker);
    };
    COMPUTER_PLAYS_CHIP.store(true, Ordering::Relaxed);
    drop(stream);
    board.close();
    if asked_again {
        *STATE.lock().unwrap() = State::Off;
    }
    CLOSED.store(true, Ordering::Release);
    asked_again
}

// The control byte the board is given: as written, or with the voice silenced -- its gate and
// waveform bits off and its SYNC, RING and TEST kept, so it goes on steering its neighbours.
fn hush(control: u8, hushed: bool) -> u8 {
    if hushed { control & super::KEEPS_RUNNING } else { control }
}

fn send(board: &mut Board, packer: &mut Packer, tracker: &mut Tracker) {
    let now = Instant::now();
    for p in packer.ready.drain(..) {
        board.submit(&p.bytes);
        tracker.sent(&p, now);
    }
}

fn lost(e: usbsid::Error, asks: u32) -> bool {
    eprintln!("usbsid: {e}");
    *STATE.lock().unwrap() = State::Failed(e);
    REFUSED_AT.store(asks, Ordering::Relaxed);
    super::stop();
    false
}

