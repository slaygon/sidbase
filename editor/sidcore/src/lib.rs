// SIDbase engine core. Runs the real assembled player -- `player/c2/player3.s`, lowered by
// `pack3` and assembled in process by `asm6502`, inside the cpu6502 core -- into reSIDfp
// (vendored C++, ../csrc/residfp) and out through cpal. It is not merely the same source the
// `.sid` export is assembled from: it is the same image, blob and all, at the preview address,
// so preview and ship are one player and not two kept in step. Transport
// (play/pause/stop) is shared with the audio thread via atomics; the audio thread is the sole
// owner of the emulated machine. Rust owns the song (song.rs) and rebuilds the machine's image
// on every edit (`pack3::image::build`, 1.0-1.7 ms).
//
// This crate is front-end agnostic: it exposes a plain Rust control API (start,
// play/pause/stop, seek, playhead, with_song, edit_repush, ...). No Tauri, no
// serialization -- the egui editor calls these functions in-process.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

pub mod asm6502;
pub mod audiofile;
pub mod bendfit;
pub mod clipfile;
pub mod cmds;
pub mod compete;
pub mod edpack3;
pub mod envelope;
pub mod filtershape;
pub mod import;
pub mod instfile;
pub mod cpu6502;
mod history;
pub mod metro;
pub mod onsets;
pub mod midifile;
pub mod pack3;
pub mod render;
pub mod song;
pub mod slides;
pub mod spectrum;
pub mod still;
pub mod takeheard;
pub mod tempo;
pub mod usbsid;
mod board;
pub use board::{board_sid, board_state, close_board, hear_emulation, look_board, set_board_sid, set_hear_emulation, State as BoardState};
use history::History;
// How many states the undo history keeps.
pub use history::MAX_STATES as HISTORY_STATES;
use sidfp::Sid;
pub use takeheard::{take_follow, take_heard_ready, HeardMs, HEARD_BEND, HEARD_NOTE, HEARD_OFF, HEARD_STICK, HEARD_TIE};
pub use song::{ClipInst, InstrData, Params, SaveFile, Song, SID_MODEL_6581, SID_MODEL_8580};

/// The PAL raster frame in cycles: the 1x period of CIA 1 timer A.
pub const PAL_FRAME: u16 = 19656;

// reSIDfp SID engine over FFI (csrc/residfp_shim.cpp) -- hardware-accurate,
// replacing the resid-rs (reSID) crate. One instance == one reSIDfp::SID.
pub mod sidfp {
    use std::os::raw::{c_double, c_int, c_uint, c_void};

    extern "C" {
        fn sidfp_new() -> *mut c_void;
        fn sidfp_free(h: *mut c_void);
        fn sidfp_set_sampling(h: *mut c_void, clock_hz: c_double, sample_hz: c_double, method: c_int) -> c_int;
        fn sidfp_reset(h: *mut c_void);
        fn sidfp_write(h: *mut c_void, reg: c_int, val: u8);
        fn sidfp_read(h: *mut c_void, reg: c_int) -> u8;
        fn sidfp_set_combined_waveforms(h: *mut c_void, cws: c_int);
        fn sidfp_set_filter_curve(h: *mut c_void, curve: c_double);
        fn sidfp_set_filter_6581_range(h: *mut c_void, adjustment: c_double);
        fn sidfp_clock(h: *mut c_void, cycles: c_uint, buf: *mut i16, buf_len: c_int) -> c_int;
        fn sidfp_clock_scope(h: *mut c_void, cycles: c_uint, buf: *mut i16, wavtap: *mut i16, tap: c_int) -> c_int;
        fn sidfp_clock_voices(h: *mut c_void, cycles: c_uint);
        fn sidfp_env(h: *mut c_void, v: c_int) -> u8;
        fn sidfp_env_state(h: *mut c_void, v: c_int) -> u8;
        fn sidfp_env_sustain(h: *mut c_void, v: c_int) -> u8;
        fn sidfp_env_resync(h: *mut c_void, v: c_int);
        fn sidfp_osc_phase(h: *mut c_void, v: c_int) -> c_uint;
        fn sidfp_wave_out(h: *mut c_void, v: c_int) -> c_uint;
        fn sidfp_noise_sr(h: *mut c_void, v: c_int) -> c_uint;
        fn sidfp_voice_out(h: *mut c_void, v: c_int) -> f32;
        fn sidfp_set_dac_leakage(h: *mut c_void, enable: c_int);
        fn sidfp_set_noise_level(h: *mut c_void, level: c_int);
        fn sidfp_set_model(h: *mut c_void, model: c_int);
        fn sidfp_wave_table(model: c_int, waveform: c_int, accumulator: c_uint, pw: c_uint) -> c_uint;
        fn sidfp_env_dac(model: c_int, leak: c_int, out: *mut f32);
        fn sidfp_filter_probe(h: *mut c_void, input: *const i16, out: *mut u16, cycles: c_uint);
        fn sidfp_filter_dac_6581(out: *mut u16);
    }

    /// The 6581's cutoff DAC: the integrator voltage each of the 2048 cutoff values gives, in
    /// reSIDfp's normalized units. Uneven, as the chip's is.
    pub fn filter_dac_6581() -> Vec<u16> {
        let mut t = vec![0u16; 2048];
        // SAFETY: fills exactly the 2048 values it is given from a table it builds and frees.
        unsafe { sidfp_filter_dac_6581(t.as_mut_ptr()) };
        t
    }

    /// How loud each envelope level is on `model` (1 = 6581, 2 = 8580), as a share of level $ff:
    /// reSIDfp's envelope DAC, the factor a voice's output is multiplied by, under the preview's
    /// leakage preference. Even on the 8580; on the 6581 the steps are uneven and $80 is quieter
    /// than $7f.
    pub fn env_dac(model: u8) -> [f32; 256] {
        let mut t = [0f32; 256];
        let leak = super::leakage_for(model);
        // SAFETY: fills exactly the 256 floats it is given; builds a throwaway DAC, no chip.
        unsafe { sidfp_env_dac(model as c_int, leak as c_int, t.as_mut_ptr()) };
        let top = t[255];
        t.map(|x| x / top)
    }

    /// The 12-bit output the waveform generator makes at `acc`, from reSIDfp's own measured
    /// tables -- measured, in the sense the rest of the signal path uses the word, and a pure
    /// function so a drawing can evaluate it per pixel instead of per trace sample.
    ///
    /// `waveform` is the control byte's top nibble, and the answer is `None` for anything
    /// including noise (the LFSR is not a function of the accumulator) and for no waveform at
    /// all. Ring modulation is not accounted for: it XORs in the previous voice's accumulator.
    pub fn wave_table(model: u8, waveform: u8, acc: u32, pw: u16) -> Option<u16> {
        if !(1..=7).contains(&waveform) {
            return None;
        }
        // SAFETY: a pure table lookup over reSIDfp's static tables; no chip instance is touched.
        Some(unsafe {
            sidfp_wave_table(model as c_int, waveform as c_int, acc as c_uint, pw as c_uint) as u16
        })
    }

    /// The background noise every chip plays, on libresidfp's scale of 1-8 (6 dB a step): level 2
    /// puts a silent chip's floor 65 dB (8580) to 67 dB (6581) under a voice of noise at $ffff and
    /// sustain $F, where a C64C's own hiss measured 66 dB under it. libresidfp's default, 5, is
    /// some 19 dB louder.
    pub const NOISE_LEVEL: u8 = 2;

    pub struct Sid {
        h: *mut c_void,
        tap: Option<std::sync::Arc<std::sync::Mutex<Tap>>>,
    }

    /// What a chip was told and when, for real hardware that is to hear the same: each write on the
    /// cycle it landed on, counted from when the tap was set, and each reset.
    #[derive(Default)]
    pub struct Tap {
        pub cycles: u64,
        pub events: Vec<TapEvent>,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum TapEvent {
        Write { at: u64, reg: u8, val: u8 },
        Reset { at: u64 },
        /// `Sid::env_resync`: the emulation's own, which no write can do to a real chip.
        Resync { at: u64, voice: u8 },
    }

    impl Sid {
        // Constructor defaults to MOS8580 and resets; caller must set_sampling
        // before clock(). DAC leakage follows the song's chip under the mode (see
        // leakage_for) so every SID this process makes -- audio, the three scope
        // instances, the probes -- models the same chip, and the noise is NOISE_LEVEL's.
        pub fn new() -> Self {
            let mut s = Sid { h: unsafe { sidfp_new() }, tap: None };
            s.set_noise_level(NOISE_LEVEL);
            s.set_model(super::SID_MODEL.load(std::sync::atomic::Ordering::Relaxed));
            s
        }

        // libresidfp's background noise, 1-8; anything else leaves it as it is.
        pub fn set_noise_level(&mut self, level: u8) {
            unsafe { sidfp_set_noise_level(self.h, level as c_int) };
        }

        // 1 = MOS6581, 2 = MOS8580 (the song's params.sid_model, the PSID header's encoding).
        // Rebuilds this instance's DAC and filter tables, with that chip's leakage (leakage_for).
        pub fn set_model(&mut self, model: u8) {
            self.set_dac_leakage(super::leakage_for(model));
            unsafe { sidfp_set_model(self.h, model as c_int) };
        }

        // Subthreshold leakage in the envelope/waveform DACs: with it on, a voice whose
        // envelope reads 0 still passes its waveform at ~-49 dB. Rebuilds this instance's
        // DAC tables, so it is a setup call, not a per-frame one.
        pub fn set_dac_leakage(&mut self, enable: bool) {
            unsafe { sidfp_set_dac_leakage(self.h, enable as c_int) };
        }

        // Accurate resampling (RESAMPLE); clock and rate in Hz.
        pub fn set_sampling(&mut self, clock_hz: f64, sample_hz: u32) {
            unsafe { sidfp_set_sampling(self.h, clock_hz, sample_hz as c_double, 1) };
        }

        pub fn reset(&mut self) {
            unsafe { sidfp_reset(self.h) };
            if let Some(t) = &self.tap {
                let mut t = t.lock().unwrap();
                let at = t.cycles;
                t.events.push(TapEvent::Reset { at });
            }
        }

        pub fn write(&mut self, reg: u8, val: u8) {
            unsafe { sidfp_write(self.h, reg as c_int, val) };
            if let Some(t) = &self.tap {
                let mut t = t.lock().unwrap();
                let at = t.cycles;
                t.events.push(TapEvent::Write { at, reg, val });
            }
        }

        /// Keep what this chip is told in `tap`, or stop keeping it; the tap it kept before is
        /// returned.
        pub fn set_tap(&mut self, tap: Option<std::sync::Arc<std::sync::Mutex<Tap>>>) -> Option<std::sync::Arc<std::sync::Mutex<Tap>>> {
            std::mem::replace(&mut self.tap, tap)
        }

        // A register read as the 6510 makes one: OSC3 ($1b) and ENV3 ($1c) off voice 3. Only a
        // measurement reads the chip; the player never does.
        pub fn read(&mut self, reg: u8) -> u8 {
            unsafe { sidfp_read(self.h, reg as c_int) }
        }

        // reSIDfp's combined-waveform strength: 1 average (its default), 2 weak, 3 strong. Kept
        // across set_model; rebuilds the pulldown tables, so a setup call.
        pub fn set_combined_waveforms(&mut self, strength: u8) {
            unsafe { sidfp_set_combined_waveforms(self.h, strength as c_int) };
        }

        // reSIDfp's filter curve for this chip's model, 0.5 its default: 0 bright .. 1 dark on the
        // 8580, 0 dark .. 1 bright on the 6581; set after set_model. Only a measurement sets it.
        pub fn set_filter_curve(&mut self, curve: f64) {
            unsafe { sidfp_set_filter_curve(self.h, curve) };
        }

        // reSIDfp's 6581 filter range, 0 dark .. 1 bright, 0.5 its default: its one 6581 model, so
        // every 6581 chip in the process follows it.
        pub fn set_filter_6581_range(&mut self, adjustment: f64) {
            unsafe { sidfp_set_filter_6581_range(self.h, adjustment) };
        }

        /// The filter stage alone, one cycle per `input` value fed to EXT IN, its output per cycle
        /// into `out` -- before the external filter and the resampler, so nothing but the chip's
        /// own filter is in what it measures.
        pub fn filter_probe(&mut self, input: &[i16], out: &mut [u16]) {
            assert_eq!(input.len(), out.len());
            // SAFETY: both buffers hold exactly `input.len()` values, the cycle count passed.
            unsafe { sidfp_filter_probe(self.h, input.as_ptr(), out.as_mut_ptr(), input.len() as c_uint) };
        }

        // Clocks exactly `cycles`; returns samples written into buf. reSIDfp does
        // not bound its output to buf.len(), so the caller must cap `cycles` so the
        // produced count fits (see max_cycles at the call sites).
        pub fn clock(&mut self, cycles: u32, buf: &mut [i16]) -> usize {
            if let Some(t) = &self.tap {
                t.lock().unwrap().cycles += cycles as u64;
            }
            unsafe { sidfp_clock(self.h, cycles, buf.as_mut_ptr(), buf.len() as c_int) as usize }
        }

        // buf = mixed post-filter (waveform view), wavtap = voice `tap` raw
        // oscillator (oscillator view). Both must be >= the produced count; the
        // caller caps `cycles` so that holds. Returns the sample count.
        pub fn clock_scope(&mut self, cycles: u32, buf: &mut [i16], wavtap: &mut [i16], tap: usize) -> usize {
            unsafe {
                sidfp_clock_scope(self.h, cycles, buf.as_mut_ptr(), wavtap.as_mut_ptr(), tap as c_int) as usize
            }
        }

        /// The voices alone, `cycles` of them: the readbacks below as `clock` leaves them, and no
        /// output made -- the filter and the output stage stand still, so a chip clocked this way
        /// is a measurement's and is never heard.
        pub fn clock_voices(&mut self, cycles: u32) {
            unsafe { sidfp_clock_voices(self.h, cycles as c_uint) }
        }

        // Envelope level 0-255 of voice `v` (0-2). Preview-only: hardware exposes only ENV3.
        pub fn env(&self, v: usize) -> u8 {
            unsafe { sidfp_env(self.h, v as c_int) }
        }

        // The rest of voice `v`'s signal path, for the signal-path view. None of these
        // clock the chip or perturb it -- they read what the last clock stored, which is
        // why the amplitude-modulator value comes from probeOutput and not the
        // pulse-pipeline-advancing output(). Preview-only.
        //
        // phase: 24-bit oscillator accumulator. wave_out: 12-bit digital waveform, the
        // full width readOSC() only gives the top 8 of. voice_out: waveform DAC x envelope
        // DAC, i.e. the amplitude modulator's output, before any filter routing.
        // ADSR state: 0 attack, 1 decay-sustain, 2 release -- the chip's own, and its sustain
        // level. Read rather than inferred, because decay and sustain are a single state.
        pub fn env_state(&self, v: usize) -> u8 {
            unsafe { sidfp_env_state(self.h, v as c_int) }
        }

        pub fn env_sustain(&self, v: usize) -> u8 {
            unsafe { sidfp_env_sustain(self.h, v as c_int) }
        }

        // Reset voice `v`'s envelope rate counter, which no register write can do: the live
        // note's way past the ADSR delay bug (see `drain_live`). Emulator-only by construction.
        pub fn env_resync(&mut self, v: usize) {
            unsafe { sidfp_env_resync(self.h, v as c_int) }
            if let Some(t) = &self.tap {
                let mut t = t.lock().unwrap();
                let at = t.cycles;
                t.events.push(TapEvent::Resync { at, voice: v as u8 });
            }
        }

        pub fn osc_phase(&self, v: usize) -> u32 {
            unsafe { sidfp_osc_phase(self.h, v as c_int) }
        }

        pub fn wave_out(&self, v: usize) -> u16 {
            unsafe { sidfp_wave_out(self.h, v as c_int) as u16 }
        }

        pub fn voice_out(&self, v: usize) -> f32 {
            unsafe { sidfp_voice_out(self.h, v as c_int) }
        }

        /// Voice `v`'s noise is locked: its 23-bit shift register has been pulled all the way to
        /// zero by a combined-noise waveform, and zero is the one value it cannot leave on its
        /// own -- `bit0 = (bit22 | test) ^ bit17` shifts in nothing but zeros from an empty latch.
        ///
        /// Zero is therefore the whole test, and measuring bears it out: a register the writeback
        /// merely thinned recovers by itself, and anything that sets TEST shifts a 1 back in, so
        /// one hard-restart pulse takes the voice from 1 distinct output at peak $000 -- silence
        /// -- to 68 at $f70, converging on a healthy 101 within ten. Reporting a thinned register
        /// as locked would put the alarm on a voice whose noise is already back. Which way a song
        /// goes is the player's business, not ours: under a hard restart that writes no TEST bit
        /// at all, the zero stands until the chip is reset.
        pub fn noise_locked(&self, v: usize) -> bool {
            unsafe { sidfp_noise_sr(self.h, v as c_int) == 0 }
        }
    }

    impl Drop for Sid {
        fn drop(&mut self) {
            unsafe { sidfp_free(self.h) };
        }
    }

    // The audio thread is the sole owner; the C++ object holds no shared state.
    unsafe impl Send for Sid {}
}

// The default song, kept self-contained (no runtime file dependency) and parsed at start: the
// editor's saved project form, and what start-up loads, an empty song. It lives in assets/ rather
// than songs/ so that nothing globbing the song directories takes an editor asset for one more
// song.
pub const DEFAULT_SONG_JSON: &str = include_str!("../assets/editor_default_song.sidbase");

// The live song, shared with the UI (read for the arrangement view). Loaded once at startup;
// every edit restages the preview image and fences against the audio thread via the
// RELOAD/REPUSH/TABLE_PUSH atomics, applied at a callback boundary.
static SONG: Mutex<Option<Song>> = Mutex::new(None);

// Cut/copy clipboard: a clip's pattern content + metadata, held for paste.
#[derive(Clone)]
struct Clipboard {
    note: Vec<u8>,
    cmd: Vec<u8>,
    transpose: u8,
    name: String,
}
static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

// Undo/redo history: a snapshot of the whole song per music-data edit, with a short
// description. Lock order: never held at the same time as SONG (edit_repush drops the
// SONG lock before recording; undo/redo drop the HISTORY lock before restoring SONG).
static HISTORY: Mutex<Option<History<Song>>> = Mutex::new(None);

// The preview is the export. There is one player and one image: `pack3` lowers the live song
// and `asm6502` assembles `player3.flat.s` around it, in process, per edit -- the same blob and
// the same code the `.sid` ships, at the preview address. It runs inside `cpu6502` and reSIDfp
// is clocked between its writes at their true cycle offsets.
//
// There is no second player to keep in step with it, so what the composer hears is what the
// composer ships, to the cycle.
use crate::edpack3::{Preview, RunUp, Tables, There, PREVIEW_PLAYER_ADDR};
use crate::pack3::{image::Image3, Opts};

// The image the audio thread should adopt: rebuilt off the audio thread on every edit (about 1
// ms, under 2 ms at worst, against a 16.7 ms drag frame -- so one code path and no incremental
// one), and swapped in at a callback boundary. RELOAD/REPUSH/
// TABLE_PUSH say what to do after the swap -- re-init, re-seat, or nothing at all.
static ED_IMAGE: Mutex<Option<Image3>> = Mutex::new(None);
// The transport clock's tick -> time map: a copy of the last image staged, and the map walked off
// it -- (the `staged()` it was walked for, calls before each tick, calls a frame). Walked when the
// clock asks rather than in `stage_image`: ~0.5 ms in release but ~10 in a debug build on the
// longest songs, and a drag stages once a frame (`tick_seconds`).
static TIME_IMAGE: Mutex<Option<Image3>> = Mutex::new(None);
static TIME_MAP: Mutex<Option<(u32, Vec<u32>, u32)>> = Mutex::new(None);
// The song's file name, for the packer's report line. Not model state -- `Opts::song_name` is a
// label -- so it lives beside the image rather than in `Song`.
static SONG_NAME: Mutex<String> = Mutex::new(String::new());
// The song file's `ui` field: the editor's to shape, opaque here. Read from the file a load opens,
// written into the file a save writes, gone with a new song. Beside the song rather than in it, so
// no undo restores it and setting it is no edit.
static SONG_UI: Mutex<Option<serde_json::Value>> = Mutex::new(None);

pub fn song_ui() -> Option<serde_json::Value> {
    SONG_UI.lock().unwrap().clone()
}

pub fn set_song_ui(ui: Option<serde_json::Value>) {
    *SONG_UI.lock().unwrap() = ui;
}
// The song file's `import` field, kept the same way: read from the file a load opens or the save
// an import hands over, written into the file a save writes, gone with a new song.
static SONG_IMPORT: Mutex<Option<import::Record>> = Mutex::new(None);

pub fn song_import() -> Option<import::Record> {
    SONG_IMPORT.lock().unwrap().clone()
}
// Why the last image build failed, if it did. A song the packer refuses (a table past its cap,
// say) is a song the editor cannot preview or export, and the composer needs telling rather
// than left with silence.
static PREVIEW_ERR: Mutex<Option<String>> = Mutex::new(None);
// Instruments a live note asked for while stopped that no note in the song plays: the preview
// image cuts a record for each (`Opts::audition`) so they can be heard before they are placed.
// Emptied by `play`, which restages without them -- song playback is the export's image.
static AUDITION: Mutex<Vec<u8>> = Mutex::new(Vec::new());
// Of the last staged image: the instruments a note plays (`Packed::placed`, what the UI marks
// unused by) and the instruments it has a record for (placed + auditioned).
static PLACED: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static RECORDED: Mutex<Vec<u8>> = Mutex::new(Vec::new());
// A song replaced wholesale that the packer refuses: the audio thread must drop the machine it
// is holding.
//
// Keeping the last good image playing is deliberate for an edit -- a live tweak that refuses
// should not stop the music. On a load it is a lie: `SONG` is the new song, every view draws the
// new song, and the machine would go on playing the previous one.
//
// The callback's own `ed.is_none()` branch says what should happen -- "no image yet (start-up, or a
// song the packer refuses): silence, not a panic" -- and is unreachable once a machine exists.
// This is what reaches it.
static PREVIEW_DROP: AtomicBool = AtomicBool::new(false);
// The live register file, published per frame for the UI and probe reads.
static PLAY_REGS: [AtomicU8; 0x19] = [const { AtomicU8::new(0) }; 0x19];

// The PAL C64's system clock in Hz, the standard's own: the crystal is four times the
// 4433618.75 Hz colour subcarrier and the CPU takes it over 18. The often quoted 985248 is
// 0.62 ppm slow.
pub const CLOCK_PAL: f64 = 17_734_475.0 / 18.0;
const CYCLES_PER_FRAME: u32 = 19656; // PAL raster frame = 312 * 63
const CYCLES_PER_RASTER: u32 = 63; // PAL rasterline

// 0 = stopped, 1 = playing, 2 = paused
static TRANSPORT: AtomicU8 = AtomicU8::new(0);
// request the audio thread to re-init the player at a callback boundary
static RESET: AtomicBool = AtomicBool::new(false);
// ...and the tick the rewound machine stands on: 0 for a Stop, where the song was for a Pause, the loop's
// start for the loop's end. Every writer of RESET writes it too, so none can inherit another's.
static RESET_TICK: AtomicU32 = AtomicU32::new(0);
static HUSH: AtomicBool = AtomicBool::new(false); // stop/pause: gate off every voice once (kill lingering sustain)
// request a hard chip reset + warm-up (the Reset Chip button). Play/stop/seek deliberately
// do not reset the emulated SID -- only this does, so its noise LFSR / DC stay warm and the
// first note stays consistent with the rest. An escape hatch if the emulation goes haywire.
static RESET_CHIP: AtomicBool = AtomicBool::new(false);
// The three ways an edit reaches the player, all of them "adopt the staged image, then...":
// RELOAD re-inits (a replaced song, on load), REPUSH re-seats to SEEK_POS/SEEK_STEP (an
// arrangement edit -- keep playing where you were), TABLE_PUSH does neither (a value edit: the
// image's layout did not move, so the machine's state is still valid as it stands).
static RELOAD: AtomicBool = AtomicBool::new(false);
static REPUSH: AtomicBool = AtomicBool::new(false);
/// Counts `stage_image` calls -- every edit, load, undo and redo -- so a view holding something
/// derived from the song (the export page's base range) knows when to derive it again.
static STAGED: AtomicU32 = AtomicU32::new(0);
/// A restage from a gesture's write (`restage_live`): no measured image is started for it, since
/// a drag restages every frame -- `commit` starts the one it skipped when the gesture ends.
static LIVE_EDIT: AtomicBool = AtomicBool::new(false);
/// The staged image's bend lines are rated by the estimate: every stage builds that way on the
/// edit's own thread, and a measured image (`spawn_measured`) replaces it when one is done.
static STAGED_ESTIMATE: AtomicBool = AtomicBool::new(false);
/// A gesture's restage left the song with bend lines and no measured image on its way.
static MEASURE_DUE: AtomicBool = AtomicBool::new(false);
/// Measured images started: none in the middle of a gesture, one after it.
static MEASURES: AtomicU32 = AtomicU32::new(0);
/// Held while an image and its caps are published, so a measured image finishing on its thread
/// cannot land between a newer stage's count and its own publish.
static PUBLISH: Mutex<()> = Mutex::new(());
// set while a re-push is in flight: SONG is already the post-edit layout but PLAY_TICK is still
// the tick the pre-edit machine was on. playhead() sources from the committed re-seat target
// (SEEK_TICK) instead while this is set, so the readout stays consistent with SONG (no one-frame
// flick to a stale position). Cleared by the audio thread once it has re-seated and republished
// PLAY_TICK == SEEK_TICK.
static RESEAT_PENDING: AtomicBool = AtomicBool::new(false);
static TABLE_PUSH: AtomicBool = AtomicBool::new(false);
// Seek request: applied at a callback boundary (it mutates the machine, so only the audio thread
// may touch it). One absolute tick: the host owns the transport, and seating each voice's
// decoder out of the host index is `Preview::seek`'s job rather than a per-voice (entry, step)
// pair the host computes and the player is handed. A packed stream position is a byte offset
// plus in-flight state, and the index is what inverts a tick into one.
static SEEK_REQ: AtomicBool = AtomicBool::new(false);
static SEEK_TICK: AtomicU32 = AtomicU32::new(0);
// What the song played to a jump's tick leaves the player, for the callback to take over with the jump.
// Worked out on the thread that asks, from the staged image: playing a song silently to its end takes
// 4 ms, 15 for the longest and 90 for one at eight calls a frame, which no buffer can wait for. The
// run is kept (`RUN_UP`, with the `IMAGE_GEN` it played), so the next jump on the same image costs
// only what lies past it.
static THERE: Mutex<Option<There>> = Mutex::new(None);
static RUN_UP: Mutex<Option<(u32, RunUp)>> = Mutex::new(None);
// The transport was put somewhere while it stood still: the Play from there brings `THERE`, off the image
// it plays, since an edit made meanwhile is in it.
static JUMPED: AtomicBool = AtomicBool::new(false);
// The voices the staged image holds (`preview_held`).
static STAGED_HELD: AtomicU8 = AtomicU8::new(0);
// Synced DAW loop, as the two absolute ticks the host acts on: at CYCLE_END_TICK, seek to
// CYCLE_BACK_TICK. `loop_a` is where play starts and never reaches the player at all. The loop
// is the host's, not the player's: a host that owns the transport does it as a seek, which is
// one mechanism instead of two.
static CYCLE_DIRTY: AtomicBool = AtomicBool::new(false);
static CYCLE_ON: AtomicBool = AtomicBool::new(false);
static CYCLE_END_TICK: AtomicU32 = AtomicU32::new(0);
static CYCLE_BACK_TICK: AtomicU32 = AtomicU32::new(0);
static CYCLE_START_TICK: AtomicU32 = AtomicU32::new(0);
// The transport's Loop: on, the loop's end goes back to its loop point; off, it stops the song
// there -- and a take with it -- with the playhead back on the loop's start. The editor's for the
// session, on each time it starts: neither song nor setting.
static LOOP_WRAP: AtomicBool = AtomicBool::new(true);
// The loop's end stopped the transport, for the editor to take (`loop_ended`).
static LOOP_ENDED: AtomicBool = AtomicBool::new(false);
// The transport's Chase: on, playback that starts -- or a jump while it plays that lands -- inside a
// note held across that tick strikes the note there (`Preview::chase`), where a seek otherwise
// leaves every voice silent until its next note. The editor's for the session, off each time it
// starts, as the Loop is.
static CHASE: AtomicBool = AtomicBool::new(false);

pub fn chase() -> bool {
    CHASE.load(Ordering::Relaxed)
}

pub fn set_chase(on: bool) {
    CHASE.store(on, Ordering::Relaxed);
}

pub fn loop_wrap() -> bool {
    LOOP_WRAP.load(Ordering::Relaxed)
}

pub fn set_loop_wrap(on: bool) {
    LOOP_WRAP.store(on, Ordering::Relaxed);
    CYCLE_DIRTY.store(true, Ordering::Release);
}

/// The loop's end has stopped the transport since the last call, with the Loop off: the loop's start,
/// where the transport now stands. Takes the image off the playing transport as a Stop does.
pub fn loop_ended() -> Option<u32> {
    if !LOOP_ENDED.swap(false, Ordering::Acquire) {
        return None;
    }
    live_restage();
    Some(CYCLE_START_TICK.load(Ordering::Relaxed))
}

// The clip played round and round (F3, as GoatTracker's F3 plays the pattern it stands on):
// while one is set, the transport loops this stretch in place of the song's loop, which
// it leaves as it is -- no edit, nothing saved, and round again whatever the transport's Loop says.
// A pause, a stop and a seek end it.
static STRETCH_ON: AtomicBool = AtomicBool::new(false);
static STRETCH_A: AtomicU32 = AtomicU32::new(0);
static STRETCH_B: AtomicU32 = AtomicU32::new(0);

/// Plays from tick `a`, and from `b` back to `a`, round and round, until a pause, a stop or a seek.
pub fn play_stretch(a: u32, b: u32) {
    seek(a);
    STRETCH_A.store(a, Ordering::Relaxed);
    STRETCH_B.store(b, Ordering::Relaxed);
    STRETCH_ON.store(a < b, Ordering::Relaxed);
    refresh_cycle();
    play();
}

/// The stretch the transport loops in place of the song's loop, while one does.
pub fn stretch() -> Option<(u32, u32)> {
    STRETCH_ON.load(Ordering::Relaxed).then(|| (STRETCH_A.load(Ordering::Relaxed), STRETCH_B.load(Ordering::Relaxed)))
}

// The song's loop back on the machine at the next `refresh_cycle`, which every UI pass makes.
fn end_stretch() {
    if STRETCH_ON.swap(false, Ordering::Relaxed) {
        CYCLE_DIRTY.store(true, Ordering::Release);
    }
}
// The transport tick, published by the audio thread each frame for the UI to poll. Per-voice
// clip and step are derived from it through the song's own `seek_map`, not read back from the
// machine: the arrangement coordinate belongs to the model, and the index and the model are two
// renderings of one authored orderlist that agree at every tick.
static PLAY_TICK: AtomicU32 = AtomicU32::new(0);
// How far into the tick PLAY_TICK names the machine is, as a fraction of the last whole tick's
// length in frames (f32 bits). What recording rounds a key press to the nearest tick with; a tick
// changes length under swing, so the previous one is the estimate.
static PLAY_FRAC: AtomicU32 = AtomicU32::new(0);

// The machine put on tick `t` outside a walk -- a fresh machine, a rewind, a seek -- published as a frame
// would be: a Play from there reads the playhead before its first frame has run, and the last frame
// played is where the song was before it moved.
fn stand_at(t: u32) {
    PLAY_TICK.store(t, Ordering::Relaxed);
    PLAY_FRAC.store(0, Ordering::Relaxed);
    MACHINE_TICK.store(t, Ordering::Relaxed);
}

/// The transport's position in ticks, the fraction included (see `PLAY_FRAC`).
pub fn play_pos() -> f64 {
    PLAY_TICK.load(Ordering::Relaxed) as f64 + f32::from_bits(PLAY_FRAC.load(Ordering::Relaxed)) as f64
}

/// The step being heard at `at`, and the frames after its start, as (step + frames over the step's
/// length, frames): where a take places a move of the wheel or the stick, heard as soon as its frame
/// plays, where a note is heard a click's delay into its step (`take_pos`). The view clock maps the
/// instant to the output sample and the sample to the transport frame it began; the step is that frame's
/// tick less one, since `Preview::tick` counts the tick frames that have run -- a frame publishes
/// the step after the one it sounds, so reading `play_pos` would put every take a step late.
/// Before anything has played, the transport's own position, a buffer ahead of what is heard,
/// and no frames.
pub fn heard_pos(at: std::time::Instant) -> (f64, u8) {
    {
        let c = VIEW_CLOCK.lock().unwrap();
        if let Some(s) = c.sample_at(at) {
            let ring: Vec<(u64, u32)> = (1..=c.nframes.min(VIEW_FRAMES)).map(|k| c.frames[(c.nframes - k) % VIEW_FRAMES]).collect();
            // A seat's lead-in -- the frames a seek, a rewind or a fresh machine runs before the step it
            // landed on begins, each frame held since then carrying the tick it landed on -- is that step,
            // no frames in: read as the step before, the song would go a step back as it starts, which a
            // take reads as a jump back.
            let lead_in = |i: usize| ring[i..].iter().all(|f| f.1 == c.landed);
            if let Some(i) = ring.iter().position(|&(fs, _)| fs as f64 <= s) {
                let t = ring[i].1;
                if lead_in(i) {
                    return (t as f64, 0);
                }
                let k = ring[i..].iter().take_while(|f| f.1 == t).count() - 1;
                // the step's length is the one before's, as PLAY_FRAC estimates it: a swung tick changes it
                let len = ring.get(i + k + 1).map_or(0, |&(_, p)| ring[i + k + 1..].iter().take_while(|f| f.1 == p).count());
                return (t.saturating_sub(1) as f64 + k as f64 / len.max(k + 1) as f64, k.min(255) as u8);
            }
            // Nothing of it heard yet: the frames after a count-in, a seek or a rewind wait out the
            // device's queue, and until the first is heard a key is on the step it sounds -- or, with
            // none run yet, where the machine landed -- no frames in. Not the machine's own position:
            // that runs the queue ahead, and a take would read the fall back to what is heard as a
            // jump back, closing the stretch holding the first note and laying the next over it.
            return (ring.last().map_or(c.landed, |&(_, t)| if lead_in(ring.len() - 1) { t } else { t.saturating_sub(1) }) as f64, 0);
        }
    }
    (play_pos() - 1.0, 0)
}

/// Where a take places a key played at `at`: on the step whose click was heard then -- the output
/// sample heard less the click's delay (`metro::delay_us`), on the steps where the metronome anchors
/// its clicks -- as (step + the time into it over that step's own length, the frames into it to the
/// nearest), so a key played on a click lands on that click's step however late the click waits. A
/// key nearer the next step's start than to any frame of its own is on that step, no frames in, and
/// so is one past the middle of the loop's last step, the step after it being the loop's start.
/// Before any of the song is heard -- after a count-in, a seek or a rewind -- as `heard_pos`.
pub fn take_pos(at: std::time::Instant) -> (f64, u8) {
    click_pos(at, metro::delay_us())
}

fn click_pos(at: std::time::Instant, delay_us: u32) -> (f64, u8) {
    let s = {
        let c = VIEW_CLOCK.lock().unwrap();
        let Some(s) = c.heard_at(at) else { return (play_pos() - 1.0, 0) };
        // a whole sample, as the metronome delays its click
        s - (delay_us as u64 * c.rate as u64 / 1_000_000) as f64
    };
    pos_at_sample(s)
}

// `click_pos` for the output sample `s` on the steps' ring.
fn pos_at_sample(s: f64) -> (f64, u8) {
    let (t, x, len, next, frame) = {
        let c = VIEW_CLOCK.lock().unwrap();
        let n = c.nsteps.min(VIEW_FRAMES);
        let step = |k: usize| c.steps[(c.nsteps - k) % VIEW_FRAMES];
        let Some(k) = (1..=n).find(|&k| step(k).0 as f64 <= s) else {
            return ((if n > 0 { step(n).1 } else { c.landed }) as f64, 0);
        };
        let (s0, t) = step(k);
        // the step ends where the next began, or -- not written yet -- past the newest sample, and is
        // followed by the tick the machine plays next, which is the loop's start once it has wrapped
        let (len, next) = match k {
            1 => (None, c.nframes.checked_sub(1).map_or(t + 1, |i| c.frames[i % VIEW_FRAMES].1)),
            _ => (Some((step(k - 1).0 - s0) as f64), step(k - 1).1),
        };
        let frame = CYCLES_PER_FRAME as f64 * c.rate / CLOCK_PAL;
        (t, s - s0 as f64, len.ok_or(c.s1.saturating_sub(s0) as f64 + 1.0), next, frame)
    };
    let len = len.unwrap_or_else(|least| step_frames(t).map_or(least, |f| (f * frame).max(least)));
    let f = (x / frame).round().clamp(0.0, ((len / frame).ceil() - 1.0).max(0.0));
    // past the middle of a step the wrap follows, no position on it rounds to the step after the wrap
    if len - x < (x - f * frame).abs() || (next != t + 1 && 2.0 * x >= len) {
        return (next as f64, 0);
    }
    (t as f64 + x / len, f.min(255.0) as u8)
}

/// Where the steps played last began again (`ViewClock::played`): (output sample, step) of the newest
/// step that does not follow the one before it -- a loop's wrap, a jump, a Play after a Stop -- or,
/// with none, the oldest step held. None before any step has played.
pub fn played_jump() -> Option<(u64, u32)> {
    let c = VIEW_CLOCK.lock().unwrap();
    let n = c.nplayed.min(VIEW_FRAMES);
    let step = |k: usize| c.played[(c.nplayed - k) % VIEW_FRAMES];
    (1..n).find(|&k| step(k).1 != step(k + 1).1.wrapping_add(1)).map(|k| step(k)).or_else(|| (n > 0).then(|| step(n)))
}

/// The first step played at or after output sample `s` that does not follow the one before it, (output
/// sample, step): where the steps began again after a jump heard at `s`. A loop's wrap is heard before
/// its first step plays, the transport naming the loop's start through the loop's last step.
pub fn played_jump_after(s: f64) -> Option<(u64, u32)> {
    let c = VIEW_CLOCK.lock().unwrap();
    let n = c.nplayed.min(VIEW_FRAMES);
    let step = |k: usize| c.played[(c.nplayed - k) % VIEW_FRAMES];
    (1..n).rev().find(|&k| step(k).0 as f64 >= s && step(k).1 != step(k + 1).1.wrapping_add(1)).map(|k| step(k))
}

/// The output sample the newest step played began on.
pub fn played_newest() -> Option<u64> {
    let c = VIEW_CLOCK.lock().unwrap();
    (c.nplayed > 0).then(|| c.played[(c.nplayed - 1) % VIEW_FRAMES].0)
}

/// The output sample heard at `at`, as `heard_pos` reads it; None before anything has played.
pub fn heard_sample(at: std::time::Instant) -> Option<f64> {
    VIEW_CLOCK.lock().unwrap().heard_at(at)
}

// The step played at output sample `s`, off `ViewClock::played` as `click_pos` reads the steps: its tick,
// the sample it began on, `s` into it, its length and the step after it -- the newest step's length
// by the time map, and while the song plays at least what has been written of it, followed by the
// tick the machine plays next; standing, by the next tick. A frame's length in output samples beside.
struct PlayedAt {
    t: u32,
    s0: u64,
    x: f64,
    len: f64,
    next: u32,
    frame: f64,
}

fn played_at(s: f64) -> Option<PlayedAt> {
    let playing = TRANSPORT.load(Ordering::Relaxed) == 1;
    let (t, s0, len, next, least, frame) = {
        let c = VIEW_CLOCK.lock().unwrap();
        let n = c.nplayed.min(VIEW_FRAMES);
        let step = |k: usize| c.played[(c.nplayed - k) % VIEW_FRAMES];
        let k = (1..=n).find(|&k| step(k).0 as f64 <= s)?;
        let (s0, t) = step(k);
        let frame = CYCLES_PER_FRAME as f64 * c.rate / CLOCK_PAL;
        let (len, next) = match k {
            1 if playing => (None, c.nframes.checked_sub(1).map_or(t + 1, |i| c.frames[i % VIEW_FRAMES].1)),
            1 => (None, t + 1),
            _ => (Some((step(k - 1).0 - s0) as f64), step(k - 1).1),
        };
        let least = if playing { c.s1.saturating_sub(s0) as f64 + 1.0 } else { frame };
        (t, s0, len, next, least, frame)
    };
    let len = len.unwrap_or_else(|| match step_frames(t) {
        Some(f) if playing => (f * frame).max(least),
        Some(f) => f * frame,
        None => least,
    });
    Some(PlayedAt { t, s0, x: s - s0 as f64, len, next, frame })
}

// `click_pos`'s rounding at output sample `s` on the steps played: (step + the time into it over its
// length, the frames into it to the nearest, the sample the step named began on) -- the next step,
// no frames in, where its start is nearer than any frame of this one, or past the middle of a step
// the loop's start follows. None before every step held.
fn pos_at_played(s: f64) -> Option<(f64, u8, u64)> {
    let p = played_at(s)?;
    let f = (p.x / p.frame).round().clamp(0.0, ((p.len / p.frame).ceil() - 1.0).max(0.0));
    if p.len - p.x < (p.x - f * p.frame).abs() || (p.next != p.t + 1 && 2.0 * p.x >= p.len) {
        return Some((p.next as f64, 0, p.s0 + p.len.round() as u64));
    }
    Some((p.t as f64 + p.x / p.len, f.min(255.0) as u8, p.s0))
}

// With Quantize off, the placement nearest output sample `s` a take can write: on the step it falls
// in, as many frames late as the song's room for a note delay allows (`room` player calls, `calls` a
// frame) -- its fraction kept under a half, so the take drawn as it plays, which rounds, shows it there
// too -- or on the next step, no frames in, where its start is nearer.
fn reach_at_played(s: f64, room: u8, calls: u8) -> Option<(f64, u8, u64)> {
    let p = played_at(s)?;
    let most = ((room / calls.max(1)) as f64).min(((p.len / p.frame).ceil() - 1.0).max(0.0));
    let f = (p.x / p.frame).round().clamp(0.0, most);
    if p.len - p.x < (p.x - f * p.frame).abs() {
        return Some((p.next as f64, 0, p.s0 + p.len.round() as u64));
    }
    Some((p.t as f64 + (p.x / p.len).min(0.499), f as u8, p.s0))
}

/// What a take's event is, for where it is placed (`take_resolve`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeKind {
    Note,
    /// a legato tie: one the drain played as a note, having nothing to tie onto, is heard as a note
    Tie,
    /// a key-up
    Off,
    /// an Arp voice's strike
    Strike,
    /// a chord changed under an Arp voice's sounding arpeggio
    Chord,
    Stick,
    Wheel,
}

/// Where a take's event goes (`take_resolve`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolved {
    /// not yet: its post has not landed, its instrument's times are not measured for the images now
    /// staged, or it is heard in the step now playing, whose end and successor are not known yet
    Pending,
    /// by its key instead: its landing has gone from the ring, it landed while the transport stood or
    /// counted in, or before every step held
    Lost,
    /// `pos` and `frames` as `take_pos` gives them; `h`, the output sample it was heard at live, and
    /// `t`, the one it is heard at played back there; `step_sample`, where the step it goes on began
    Placed { pos: f64, frames: u8, h: f64, t: f64, step_sample: u64 },
}

/// The row of a heard table (`HeardMs`) that times a take's event of `kind` whose landing applied `what`:
/// a tie the drain played as a note, and an Arp strike, are heard as notes, and a chord changed under an
/// arpeggio as a tie.
pub fn heard_row(kind: TakeKind, what: u8) -> usize {
    match kind {
        TakeKind::Off => HEARD_OFF,
        TakeKind::Tie if what & LANDED_TIE != 0 => HEARD_TIE,
        TakeKind::Chord => HEARD_TIE,
        TakeKind::Note | TakeKind::Tie | TakeKind::Strike => HEARD_NOTE,
        TakeKind::Stick => HEARD_STICK,
        TakeKind::Wheel => HEARD_BEND,
    }
}

/// When a take's event of `kind` is heard after a landing that applied `what` with `left` cycles of the
/// frame under way left, ms -- read between the two eighths of a frame left that bracket it -- and
/// when it is heard after its step on playback, by table `h`.
pub fn heard_ms(kind: TakeKind, left: u32, what: u8, h: &HeardMs) -> (f32, f32) {
    let row = heard_row(kind, what);
    let x = (left as f32 / CYCLES_PER_FRAME as f32 * 8.0).clamp(0.0, 8.0);
    let (k, f) = (x.floor() as usize, x.fract());
    let l = &h.live[row];
    (l[k] + (l[(k + 1).min(8)] - l[k]) * f, h.play[row])
}

/// Where a take places post `seq` on row `row` (a voice, `LAND_STICK` or `LAND_WHEEL`), an event of
/// `kind` by song instrument `instr` on voice `voice`, so that played back it is heard where it was
/// heard live: H, its landing moved by when the instrument's table has it heard after a landing with
/// that much of the frame left; T, H less when it is heard after its step on playback -- the wheel
/// heard at its landing -- and the step T falls on, rounded as `take_pos` rounds one, or with Quantize
/// off the placement nearest T the song's room for a note delay can write. With `last`, the stretch
/// or the take ending, whatever has landed is placed now: by the instrument's newest table under any
/// image, or with none a frame's writes after its landing and the click's delay after its step.
pub fn take_resolve(row: usize, seq: u32, kind: TakeKind, voice: usize, instr: u8, last: bool) -> Resolved {
    let lands = &LANDED[row.min(LAND_WHEEL)];
    let Some((l, left, what)) = lands.find(seq) else {
        return if lands.gone(seq) { Resolved::Lost } else { Resolved::Pending };
    };
    if what & LANDED_STOPPED != 0 {
        return Resolved::Lost;
    }
    let table = takeheard::table(voice, instr, true).or_else(|| if last { takeheard::table(voice, instr, false) } else { None });
    if table.is_none() && !last {
        return Resolved::Pending;
    }
    let rate = VIEW_CLOCK.lock().unwrap().rate;
    let samples = |ms: f64| ms * rate / 1000.0;
    let l = l as f64;
    let (h, t) = match table {
        Some(tb) => {
            let (live, play) = heard_ms(kind, left, what, &tb);
            let h = l + samples(live as f64);
            (h, h - samples(play as f64))
        }
        None if kind == TakeKind::Wheel => (l, l),
        None => {
            let h = l + samples(left as f64 * 1000.0 / CLOCK_PAL + 0.6);
            (h, h - samples(metro::delay_us() as f64 / 1000.0))
        }
    };
    if !last && played_newest().is_none_or(|s| t >= s as f64) {
        return Resolved::Pending;
    }
    let delays = matches!(kind, TakeKind::Note | TakeKind::Tie | TakeKind::Strike | TakeKind::Chord);
    let room = params().filter(|p| p.note_delay == 1 && delays).map(|p| (ndl_room(), p.tempo_calls()));
    let placed = match room {
        Some((r, calls)) => reach_at_played(t, r, calls),
        None => pos_at_played(t),
    };
    match placed {
        Some((pos, frames, step_sample)) => Resolved::Placed { pos, frames, h, t, step_sample },
        None => Resolved::Lost,
    }
}

// The frames step `t` lasts, as the time map of the image staged has it.
fn step_frames(t: u32) -> Option<f64> {
    with_time_map(t + 1, true, |map, multi| Some((*map.get(t as usize + 1)? - *map.get(t as usize)?) as f64 / multi as f64)).flatten()
}

// Recording: the voices whose own clips the preview leaves out while a take runs, so what is
// heard on them is the take alone -- a SID voice sounds one note at a time. The song is not
// touched: `stage_image` builds the image from a copy with those voices holding (see there), and
// every edit made during the take goes through the same path.
static REC_SILENCE: AtomicU8 = AtomicU8::new(0);
// ...and the voices a take has just begun holding, which the callback releases once their held
// image is seated: a hold never gates off, so a note the voice was sounding as the take began --
// the transport's Record switched on with the song playing -- would ring under the take.
static REC_HUSH: AtomicU8 = AtomicU8::new(0);
// The R voices, whose own clips the preview leaves out whenever the song plays, Record or not, as a
// take's: a solo is practised over the song as it will be recorded.
static PLAY_HOLD: AtomicU8 = AtomicU8::new(0);

// A take's hush (`REC_HUSH`) of the voices `held`, each's (note, song instrument, gate) as the
// machine has it now (`Preview::sounding`): the voices it releases, and of those the ones whose key
// is held, to play again once quiet, so a note played as a count-in ends is not silenced. A voice
// whose held key is the note it sounds -- its
// note, its instrument, gated -- is left alone; one whose key is held while the song's own note has
// the voice, or has released it, is released and the key played again.
fn take_hush(sounding: [(u8, u8, u8); 3], held: u8) -> (u8, u8) {
    let key = |v: usize| LIVE_ON_LAST[v].load(Ordering::Relaxed);
    let own = |v: usize| {
        let p = LIVE_NOTE[v].load(Ordering::Relaxed);
        key(v) && sounding[v] == ((p >> 8) as u8, p as u8, 0xff)
    };
    let quiet = (0..3).filter(|&v| held & (1 << v) != 0 && !own(v)).fold(0, |m, v| m | 1 << v);
    (quiet, (0..3).filter(|&v| quiet & (1 << v) != 0 && key(v)).fold(0, |m, v| m | 1 << v))
}
// Run on: the tick the preview plays empty steps on to past the song's end, 0
// for none -- the loop's end where the loop reaches past the song, and while Record is on with a
// voice armed a stretch ahead of the transport, so a loop or a take past the last clip plays where
// it is drawn. Plain playback still loops the song at its end, as the export does. Preview-only, as
// REC_SILENCE is: `preview_song`'s copy carries it, and the export is built from the song.
static RUN_TO: AtomicU32 = AtomicU32::new(0);
// The last image staged plays every voice together (`Song::voices_together`), which switching the
// loop on or off can change without an edit: `refresh_cycle` restages when it does.
static STAGED_TOGETHER: AtomicBool = AtomicBool::new(false);
// How far ahead of the transport a take runs on: past the frame or two a restage takes to land.
const RUN_AHEAD: u32 = 128;
// The geometry the drawn playhead folds the transport's tick by while the image is `preview_song`'s
// copy rather than the song: (the copy's seats, per voice and orderlist entry the song's clip -- -1
// where the copy made the entry -- and its ticks). None while the image is the song's own.
static VIEW_MAP: Mutex<Option<(song::Seats, [Vec<(i32, u32)>; 3])>> = Mutex::new(None);

/// Where the song's longest voices end: past it the song has nothing. The tick Last clip wins takes
/// every voice to, so the run-on begins where the lowering's empty steps end.
fn song_end(song: &Song) -> u32 {
    song.clips_end()
}

fn voice_end(song: &Song, v: usize) -> u32 {
    song.arrangement[v].iter().map(|k| k.start + song.played_len(k)).max().unwrap_or(0)
}

// The `RUN_TO` for `song` with a take ready or running at the transport's tick `take`, in whole 255-step
// clips past the song's end, so a drag of the loop or a take's progress restages once a clip rather
// than once a frame.
fn run_to(song: &Song, take: Option<u32>) -> u32 {
    let end = song_end(song);
    let looped = song.loop_on && song.loop_r < song.loop_b && song.loop_a < song.loop_b;
    let mut want = if looped { song.loop_b } else { 0 };
    // inside the loop the transport goes no further than the loop's end
    if let Some(at) = take.filter(|&at| !(looped && at < song.loop_b)) {
        want = want.max(at + RUN_AHEAD);
    }
    if want <= end { 0 } else { end + (want - end).div_ceil(255) * 255 }
}

// ...with the take the editor has ready or running, where the transport stands.
fn run_to_wanted(song: &Song) -> u32 {
    let take = (TAKE_READY.load(Ordering::Relaxed) || REC_SILENCE.load(Ordering::Relaxed) != 0).then(|| {
        let at = if SEEK_REQ.load(Ordering::Acquire) { SEEK_TICK.load(Ordering::Acquire) } else { MACHINE_TICK.load(Ordering::Relaxed) };
        at.max(PREROLL_TO.load(Ordering::Relaxed))
    });
    run_to(song, take)
}

// The song the preview's image is built from where it is not the song itself: a copy whose voices in
// `held` hold (see `REC_SILENCE`), and whose voices ending where the song does play empty steps on to
// `to` -- one that runs out earlier loops on its own where each voice does, and under Last clip wins
// or with the loop on the lowering takes it on to the copy's end with the rest
// (`Song::voices_together`). With it, the instruments the held voices'
// own clips place: their records go with those clips, and the composer records with exactly those.
fn preview_song(song: &Song, held: u8, to: u32) -> Option<(Song, Vec<u8>)> {
    let end = song_end(song);
    if held == 0 && to <= end {
        return None;
    }
    let mut c = song.clone();
    let mut rec_instrs: Vec<u8> = Vec::new();
    let seq = c.pool.len();
    // Holds, not an empty voice: an empty voice packs as a looping rest, whose gate-off cuts a live
    // note played over it the frame after it starts, and a take is exactly notes played over it. A
    // hold never touches the gate, so what the keys play sounds until the key comes up. One hold
    // pattern, repeated to the song's last tick, or on to where it runs on.
    for v in (0..3).filter(|v| held & (1 << v) != 0) {
        for k in &c.arrangement[v] {
            let Some(pat) = c.pool.get(k.seq as usize) else { continue };
            for st in pat.chunks(4) {
                if st[0] != 0 && st[0] != 0x60 && !rec_instrs.contains(&st[2]) {
                    rec_instrs.push(st[2]);
                }
            }
        }
        c.arrangement[v].clear();
        if seq < 256 {
            c.arrangement[v] = (0..end.max(to).div_ceil(255).max(1))
                .map(|k| crate::song::ClipInst { start: k * 255, transpose: 0, seq: seq as u8, name: String::new(), offset: 0, len: 0 })
                .collect();
        }
    }
    // the same pattern is the empty steps: no event, so a note still ringing at the end rings on, as
    // into any gap between clips
    if seq < 256 {
        for v in (0..3).filter(|&v| held & (1 << v) == 0 && voice_end(song, v) == end) {
            c.arrangement[v].extend((end..to).step_by(255)
                .map(|t| crate::song::ClipInst { start: t, transpose: 0, seq: seq as u8, name: String::new(), offset: 0, len: 0 }));
        }
        c.pool.push(vec![0; 255 * 4]);
        c.cmds.push(vec![0; 255 * 3]);
    }
    Some((c, rec_instrs))
}

// `VIEW_MAP` for a copy `preview_song` made: an entry the copy added, and every entry of a held voice,
// is no clip of the song's.
fn view_map(copy: &Song, held: u8, live: [usize; 3]) -> (song::Seats, [Vec<(i32, u32)>; 3]) {
    let lo = copy.lower();
    let entries = std::array::from_fn(|v| lo.entries[v].iter()
        .map(|&(c, t)| (if held & (1 << v) != 0 || c < 0 || c as usize >= live[v] { -1 } else { c }, t))
        .collect());
    (copy.seats(), entries)
}

// (clip, step, tick) of voice `v`'s head over a `VIEW_MAP`, at the transport's tick `at`.
fn view_at(map: &(song::Seats, [Vec<(i32, u32)>; 3]), v: usize, at: u32) -> (i32, u16, u32) {
    let (e, s) = map.0.at(v, at);
    let es = &map.1[v];
    (es.get(e as usize).map_or(-1, |x| x.0), s, es.iter().take(e as usize).map(|x| x.1).sum::<u32>() + s as u32)
}

pub fn rec_silence() -> u8 {
    REC_SILENCE.load(Ordering::Relaxed)
}

pub fn set_rec_silence(mask: u8) {
    let was = REC_SILENCE.swap(mask & 0x07, Ordering::Relaxed);
    if was != mask & 0x07 {
        let snapshot = SONG.lock().unwrap().as_ref().map(|s| {
            SEEK_TICK.store(PLAY_TICK.load(Ordering::Relaxed), Ordering::Relaxed);
            RESEAT_PENDING.store(true, Ordering::Release);
            s.clone()
        });
        if let Some(s) = snapshot {
            stage_image(&s);
            // after the held image is staged and before the re-push: the re-seat that takes it is
            // the one that releases the voices, never an earlier edit's under the old image
            REC_HUSH.fetch_or(mask & 0x07 & !was, Ordering::Relaxed);
            REPUSH.store(true, Ordering::Release);
        }
    }
}

pub fn set_play_hold(mask: u8) {
    change_held(|| PLAY_HOLD.store(mask & 0x07, Ordering::Relaxed));
}

// The voices the preview's image holds (`preview_song`): a take's, the R voices (`PLAY_HOLD`), and a
// voice the keys play on that has no clip -- which packs as a looping rest, whose gate-off would cut
// every key played over it while the song plays.
fn preview_held(song: &Song) -> u8 {
    let empty = (0..3).filter(|&v| song.arrangement[v].is_empty()).fold(0u8, |m, v| m | 1 << v);
    REC_SILENCE.load(Ordering::Relaxed) | PLAY_HOLD.load(Ordering::Relaxed) | (MONITOR_MASK.load(Ordering::Relaxed) & empty)
}

// A mask `preview_held` reads, changed by `set`: where the voices held change, the image is staged
// again and the machine re-seated where the transport stands, so a voice whose orderlist changed
// reads its new one, and the voices newly held go quiet as a take's do (`REC_HUSH`).
fn change_held(set: impl FnOnce()) {
    let song = SONG.lock().unwrap();
    let was = song.as_ref().map_or(0, preview_held);
    set();
    let Some(s) = song.as_ref().filter(|s| preview_held(s) != was).cloned() else { return };
    drop(song);
    stage_image(&s);
    REC_HUSH.fetch_or(preview_held(&s) & !was, Ordering::Relaxed);
    REPUSH.store(true, Ordering::Release);
}

// The count-in: a Play that starts a take -- the editor's Record on and a voice
// armed, `set_take_ready` -- first gives the song's Count-in bars of clicks (`Params::count_in`).
static TAKE_READY: AtomicBool = AtomicBool::new(false);
// The count-in `play` worked out, for the callback to take as it starts playing.
static COUNT_IN: Mutex<Option<CountIn>> = Mutex::new(None);
// From that Play until the count-in's last frame has run: the song stands where the take starts.
static COUNTING: AtomicBool = AtomicBool::new(false);
// ...and its clicks still to come, the one sounding counted: what Record's button counts down.
static COUNT_LEFT: AtomicU32 = AtomicU32::new(0);
// A count-in of the song's own bars (`Params::count_song`): the tick the take starts on, 0 none.
// The clicks of the steps before it are heard whatever the metronome's switch says.
static PREROLL_TO: AtomicU32 = AtomicU32::new(0);
// The machine's tick after a seek or a rewind too (`stand_at`): where a count-in starts from.
static MACHINE_TICK: AtomicU32 = AtomicU32::new(0);
// The take waits for the loop's start: with the loop on and the transport starting -- or Record
// coming on -- before the loop's start, the song plays up to it and the take starts there; the
// record range's start in its place where one is set. The tick, 0 for none; the
// engine clears it once its machine has begun that step, as PREROLL_TO, and unlike it forces no
// clicks: the metronome is the composer's while the song plays up to it.
static PUNCH_AT: AtomicU32 = AtomicU32::new(0);

/// Where a take waits to start while the song plays up to the loop's start (`PUNCH_AT`).
pub fn punch_at() -> Option<u32> {
    Some(PUNCH_AT.load(Ordering::Relaxed)).filter(|&t| t > 0)
}

// Where a take ready at the transport's `at` waits to start: the record range's start, or with none
// set the loop's where it is on; 0 where it starts at once.
fn punch_for(song: &Song, at: u32) -> u32 {
    let looped = song.loop_on && song.loop_r < song.loop_b && song.loop_a < song.loop_b;
    let start = match song.rec_range {
        Some((a, _)) => Some(a),
        None => looped.then_some(song.loop_a),
    };
    start.filter(|&a| at < a).unwrap_or(0)
}

// The click follows the song: it waits for where the song's own beats are heard. The notes struck on
// the beats are measured as the song plays, off the image the callback plays (`onsets`), on a thread
// of their own, whether the song plays or not and the metronome is on or not, since a take places
// its keys by the same delay. Each image is measured once, with the chip and the meter it was measured
// for: one staged again -- Play's export image and Stop's live one, an undo -- is not measured twice,
// and a newer one while one is measured stops that walk and is measured next.
static IMAGE_GEN: AtomicU32 = AtomicU32::new(0);
// The `IMAGE_GEN` and the output's rate the click's delays were last worked out for, and a worker at it.
static HEARD_GEN: AtomicU32 = AtomicU32::new(0);
static HEARD_RATE: AtomicU32 = AtomicU32::new(0);
static HEARD_WORKING: AtomicBool = AtomicBool::new(false);
static HEARD: Mutex<Vec<(u64, std::sync::Arc<Vec<onsets::Heard>>)>> = Mutex::new(Vec::new());
// The click's delay in us for each set of voices heard (bit v, voice v), and whether a song's own notes
// set them: until they have, its settings do (`settings_ms`).
static CLICK_US: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
static CLICK_MEASURED: AtomicBool = AtomicBool::new(false);
// The output's sample rate, which the chip's resampler lags by.
static OUT_RATE: AtomicU32 = AtomicU32::new(48000);
// A beat heard later than this is a slow attack, no beat to wait for.
const CLICK_MAX_MS: f32 = 80.0;

/// When a note on a beat is heard: the first moment it changes what is heard -- a legato note's or a
/// held envelope's new pitch, a waveform over an envelope still sounding, an envelope's rise.
fn heard_at(h: &onsets::Heard) -> Option<f32> {
    h.at[onsets::Def::NewSound as usize]
}

/// The click's delay over the notes on `voices`, ms of chip time after its anchor: on each beat the
/// first heard of its notes, and the median of those over the song's beats, so that a beat whose notes
/// are heard early or late moves it no more than any other beat.
fn click_ms(notes: &[onsets::Heard], voices: u8) -> Option<f32> {
    // the notes come in tick order (`onsets::measure`)
    let mut beats: Vec<(u32, f32)> = Vec::new();
    for h in notes.iter().filter(|h| voices & (1 << h.voice) != 0) {
        let Some(at) = heard_at(h) else { continue };
        match beats.last_mut().filter(|b| b.0 == h.tick) {
            Some(b) => b.1 = b.1.min(at),
            None => beats.push((h.tick, at)),
        }
    }
    let mut xs: Vec<f32> = beats.into_iter().map(|b| b.1).collect();
    xs.sort_by(f32::total_cmp);
    let n = xs.len();
    (n > 0).then(|| if n % 2 == 1 { xs[n / 2] } else { (xs[n / 2 - 1] + xs[n / 2]) / 2.0 })
}

/// What the song's settings alone say the click waits, ms of chip time: until its own notes are
/// measured, and for a song with none on its beats. A note's envelope waits out its rate counter's
/// wrap after the gate -- where a new song's own instrument is heard -- and where the player is called
/// more than once a frame a song's notes are heard a call on; the gate's write comes about 0.6 ms into
/// the frame, and Buffered writes' Full form hands the chip every write a call late.
fn settings_ms(p: &Params) -> f32 {
    let frame = CYCLES_PER_FRAME as f32 * 1000.0 / CLOCK_PAL as f32;
    let calls = if p.multispeed_mode == 1 { 1 } else { p.multispeed.max(1) };
    let call = frame / calls as f32;
    let wrap = 32768.0 * 1000.0 / CLOCK_PAL as f32;
    let wait = if calls > 1 { call } else { wrap };
    wait + 0.6 + if p.buffered_writes != 0 && p.buffer_form != 1 { call } else { 0.0 }
}

fn click_us(ms: f32, lag: f32) -> u32 {
    ((ms + lag).clamp(0.0, CLICK_MAX_MS) * 1000.0) as u32
}

// What decides an image's notes as the chip plays them: the image, the chip, the meter and the end.
fn heard_key(img: &pack3::image::Image3, model: u8, meter: (u8, u8), end: u32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&img.ram, model, meter, end).hash(&mut h);
    h.finish()
}

// The images' notes, measured for every new one as it lands: one staged after another while it is
// measured stops the walk, and the next pass measures the newest.
fn spawn_heard() {
    std::thread::spawn(|| {
        loop {
            // an image staged a frame at a time by a gesture settles before it is measured
            std::thread::sleep(std::time::Duration::from_millis(200));
            let gen = IMAGE_GEN.load(Ordering::Acquire);
            let rate = OUT_RATE.load(Ordering::Relaxed);
            let img = TIME_IMAGE.lock().ok().and_then(|g| g.clone());
            let song = SONG.lock().unwrap().as_ref().map(|s| (s.params.clone(), s.clips_end()));
            let stop = || IMAGE_GEN.load(Ordering::Acquire) != gen;
            if let (Some(img), Some((p, end))) = (img, song) {
                let meter = (p.beat_ticks, p.time_sig[0]);
                let key = heard_key(&img, p.sid_model, meter, end);
                let known = HEARD.lock().unwrap().iter().find(|e| e.0 == key).map(|e| e.1.clone());
                let notes = match known {
                    Some(n) => Ok(n),
                    None => onsets::measure(img, p.sid_model, meter, end, &stop).map(|n| {
                        let n = std::sync::Arc::new(n);
                        let mut c = HEARD.lock().unwrap();
                        c.insert(0, (key, n.clone()));
                        c.truncate(4);
                        n
                    }),
                };
                if stop() {
                    continue;
                }
                // a song the walk cannot play keeps what the click had
                if let Ok(notes) = notes {
                    let (all, lag) = (click_ms(&notes, 7).unwrap_or_else(|| settings_ms(&p)), onsets::lag_ms(rate));
                    for (voices, d) in CLICK_US.iter().enumerate() {
                        d.store(click_us(click_ms(&notes, voices as u8).unwrap_or(all), lag), Ordering::Relaxed);
                    }
                    CLICK_MEASURED.store(true, Ordering::Release);
                    // an idle editor runs no pass to take it, and Play's first click can come before the next
                    click_now();
                }
            }
            HEARD_RATE.store(rate, Ordering::Relaxed);
            HEARD_GEN.store(gen, Ordering::Release);
            if !stop() {
                break;
            }
        }
        HEARD_WORKING.store(false, Ordering::Release);
    });
}

// A song put in the live song's place, once its image is staged -- which stops a walk of the old one
// rather than letting it land: until the new song's own notes are measured, its settings say the delay,
// and a take is placed by none of the old song's heard tables.
fn heard_forget() {
    CLICK_MEASURED.store(false, Ordering::Release);
    takeheard::forget_song();
}

/// Keeps the metronome's delay where the song's beats are heard, on the voices heard now -- not muted
/// and not held by a take -- so that a mute, a take's hold or the switch going on takes it at once.
/// Called every pass; a new image is measured off this thread (`spawn_heard`).
pub fn metro_follow() {
    let stale = IMAGE_GEN.load(Ordering::Acquire) != HEARD_GEN.load(Ordering::Acquire)
        || OUT_RATE.load(Ordering::Relaxed) != HEARD_RATE.load(Ordering::Relaxed);
    if stale && !HEARD_WORKING.swap(true, Ordering::AcqRel) {
        spawn_heard();
    }
    click_now();
}

// The click's delay for the voices heard now.
fn click_now() {
    let Some((held, settings)) = SONG.lock().unwrap().as_ref().map(|s| (preview_held(s), settings_ms(&s.params))) else { return };
    let voices = 7 & !(voice_mask() | held);
    metro::set_delay_us(if CLICK_MEASURED.load(Ordering::Acquire) {
        CLICK_US[voices as usize].load(Ordering::Relaxed)
    } else {
        // the lag is measured on the walk's thread; a 48 kHz output's stands in until it has been
        click_us(settings, onsets::lag_cached(OUT_RATE.load(Ordering::Relaxed)).unwrap_or(0.46))
    });
}

// A count-in as the callback runs it: the frames it lasts, and its clicks as (frame, call, a bar's
// first beat).
struct CountIn {
    frames: u32,
    clicks: Vec<(u32, u8, bool)>,
}

pub fn set_take_ready(on: bool) {
    // Record coming on, or a voice armed under it, with the song playing: a take before the record
    // range's or the loop's start waits for it, as one a Play starts does (`count_in`)
    let was = TAKE_READY.swap(on, Ordering::Relaxed);
    if on && !was && TRANSPORT.load(Ordering::Relaxed) == 1 {
        let at = MACHINE_TICK.load(Ordering::Relaxed);
        if let Some(p) = SONG.lock().unwrap().as_ref().map(|s| punch_for(s, at)) {
            PUNCH_AT.store(p, Ordering::Relaxed);
        }
    }
}

/// The count-in is running: Play started a take, and the song stands where the take starts while
/// the clicks count it in.
pub fn counting_in() -> bool {
    COUNTING.load(Ordering::Relaxed)
}

/// Where a take waits to start while the song's bars before it play -- until the transport has
/// begun the step there.
pub fn take_from() -> Option<u32> {
    Some(PREROLL_TO.load(Ordering::Relaxed)).filter(|&t| t > 0)
}

/// The beats a count-in has still to click before its take starts, the one clicking counted: what
/// Record's button counts down while one runs. Its clicks, or the song's own beats
/// to the take's place where the count-in plays the song.
pub fn count_down() -> Option<u32> {
    if COUNTING.load(Ordering::Relaxed) {
        return Some(COUNT_LEFT.load(Ordering::Relaxed)).filter(|&n| n > 0);
    }
    let to = take_from()?;
    let (beat, beats) = SONG.lock().unwrap().as_ref().map_or((4, 4), |s| {
        (s.params.beat_ticks.max(1) as u32, s.params.count_in as u32 * s.params.time_sig[0].max(1) as u32)
    });
    // the machine's tick names the step after the one sounding, and before the first frame the first
    Some((to + 1).saturating_sub(standing_tick()).div_ceil(beat).min(beats)).filter(|&n| n > 0)
}

fn cancel_count_in() {
    COUNT_IN.lock().unwrap().take();
    COUNTING.store(false, Ordering::Relaxed);
    COUNT_LEFT.store(0, Ordering::Relaxed);
    PREROLL_TO.store(0, Ordering::Relaxed);
    PUNCH_AT.store(0, Ordering::Relaxed);
}

// Play starting a take: before the record range's or the loop's start it waits for it (`PUNCH_AT`);
// and with a count-in set, its bars of clicks with the song held where the transport starts, or the
// song's own bars before that place, played -- the clicks alone where there are not that many before
// it.
fn count_in() {
    let Some(song) = SONG.lock().unwrap().clone() else { return };
    // the tempo the image plays there, which past the song's end is the run-on's
    let song = preview_song(&song, preview_held(&song), RUN_TO.load(Ordering::Relaxed)).map_or(song, |c| c.0);
    let p = &song.params;
    let from = standing_tick();
    PUNCH_AT.store(punch_for(&song, from), Ordering::Relaxed);
    let ticks = p.count_in as u32 * p.time_sig[0].max(1) as u32 * p.beat_ticks.max(1) as u32;
    if ticks == 0 {
        return;
    }
    if p.count_song == 1 && from >= ticks {
        seek(from - ticks);
        PREROLL_TO.store(from, Ordering::Relaxed);
        return;
    }
    if let Some(c) = count_in_clicks(&song, from, ticks) {
        // the transport seated where the count-in's machine was: paused inside a tick, or ahead of the
        // song's first, it would begin the take's step after what is left there instead of after a
        // seat's lead-in
        seek(from);
        COUNT_LEFT.store(c.clicks.len() as u32, Ordering::Relaxed);
        *COUNT_IN.lock().unwrap() = Some(c);
        COUNTING.store(true, Ordering::Relaxed);
    }
}

// The clicks of a count-in of `ticks` ticks before a take at `from`, at the song's own tempo
// there: the player run from a seat at that tick, a click on every Ticks a beat it begins counted
// from the take's step, a bar's first on every bar of the time signature. The transport stands
// seated there too, so once the count-in ends it takes the calls this machine took to begin the
// take's step: the count-in ends that long before the beat after its clicks, and its first click
// falls as early as the frame's calls let the take's step land on that beat. A song the preview
// refuses has none.
fn count_in_clicks(song: &Song, from: u32, ticks: u32) -> Option<CountIn> {
    let mut o = Opts::for_song(song, "");
    o.exact_bends = false; // the tempo is all a count-in asks of the image (`stage_image`)
    let mut m = Preview::for_song(song, &o).ok()?;
    m.set_loop(song.loop_on.then_some((song.loop_r, song.loop_b)));
    m.jump(from).ok()?;
    let (beat, bar) = (song.params.beat_ticks.max(1) as u32, song.params.time_sig[0].max(1) as u32);
    let calls = m.img.packed.multi.max(1) as u32;
    // where each step from the take's begins, in calls from the seat
    let mut at = Vec::new();
    // at most 256 frames a tick, which no tempo the player takes reaches
    for frame in 0..ticks.saturating_mul(256).max(1) {
        m.play_frame();
        at.extend(m.begun().iter().map(|&(call, _)| frame * calls + call as u32));
        if at.len() > ticks as usize {
            break;
        }
    }
    let (&lead_in, &next) = (at.first()?, at.get(ticks as usize)?);
    let frames = (next - lead_in).saturating_sub(lead_in).div_ceil(calls).max(1);
    let first = frames * calls + 2 * lead_in - next;
    let clicks = (0..ticks).step_by(beat as usize).map(|n| {
        let c = first + at[n as usize] - lead_in;
        (c / calls, (c % calls) as u8, (n / beat) % bar == 0)
    }).collect();
    Some(CountIn { frames, clicks })
}
// What the player costs the raster, published each played frame and read by the header's
// min/avg/max readout. Cycles, not rasterlines: the division is the reader's, so nothing is
// rounded before it is accumulated. The numbers are about the stretch of song last heard, and
// stand through a stop or a pause, so a composer can stop the transport and still read what the
// passage cost: Play and a seek start a new stretch with the first frame they play
// (`RASTER_FRESH`), and only a song replaced clears them (`RASTER_CLEAR`).
static RASTER_NOW: AtomicU32 = AtomicU32::new(0);
static RASTER_MIN: AtomicU32 = AtomicU32::new(u32::MAX);
static RASTER_MAX: AtomicU32 = AtomicU32::new(0);
static RASTER_SUM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static RASTER_N: AtomicU32 = AtomicU32::new(0);
static RASTER_FRESH: AtomicBool = AtomicBool::new(false);
static RASTER_CLEAR: AtomicBool = AtomicBool::new(false);
// ...and the tallest frame since the song last played from a stop, which the header's bars stand
// against: a seek or a pause leaves it, so a spike keeps the bars' scale once it has gone by.
static RASTER_HOLD: AtomicU32 = AtomicU32::new(0);
static RASTER_HOLD_FRESH: AtomicBool = AtomicBool::new(false);
// The stretch's last frames, each one's cycles, for the header's bars: frame n of the stretch is
// slot n % RASTER_RING, so RASTER_N is the ring's head as well as the count.
const RASTER_RING: usize = 512;
static RASTER_HIST: [AtomicU32; RASTER_RING] = [const { AtomicU32::new(0) }; RASTER_RING];
// per-voice current instrument + each lane's cursor (pitch/wave/pulse/filt), published each
// player frame for the instrument-editor lane playhead overlay. Instrument 0xff = this voice
// is not stepping an instrument program right now (idle under play-along monitoring). Starts at
// the sentinel, not 0: before the first player tick publishes, 0 would read as instrument 00.
static PLAY_INSTR: [AtomicU8; 3] = [AtomicU8::new(0xff), AtomicU8::new(0xff), AtomicU8::new(0xff)];
// The note each voice is sounding (the player's `v_note`, 1 = C-0), 0 while the voice is not
// stepping: what the piano keys along the instrument editor light in the voice's colour.
static PLAY_NOTE: [AtomicU8; 3] = [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)];
// The curve playheads, published beside the lane cursors: per slot and voice, the cursor the
// curve walker was about to read and the frames still to run of the row it is inside. A cursor
// read where the table walkers' are cannot serve -- the curve walker advances earlier in the
// frame than the table walkers, so it is already the next frame's -- and the cursor alone only
// names a row, which may run 200 frames. Together they place the head on the exact frame being
// heard.
//
// Indexed by slot rather than a pair of statics per walker, so neither end can leave a walker
// out. The pulse, vibrato and cutoff curves walk separate tables from separate cursors, and a
// view drawn off another walker's cursor puts its head on a row its own walker is not on.
// `publish_lanes` reads one `Preview::read` and the slot picks the head there, in one
// place -- and the row it names is the placement map's, not a translation that has to agree
// with the packer's.
static PLAY_CURVE: [[AtomicU8; 3]; song::LANE_SLOTS] = [
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
];
/// What every published coordinate holds where there is no head at all (`Head::Idle`): a lane
/// holds at most 255 rows, so row 255 is never one. `lane_playheads`'s rows take it too -- a
/// walker that has not been placed since the voice changed instrument names no row of the lane
/// the view has open.
pub const NO_CURVE_ROW: u8 = 0xff;
/// Whether a slot's walker has a playhead this frame, and whether it is still moving.
///
/// The player stops a program by zeroing its cursor (`encode_wave`'s `($ff, 0)` stop row -- "the
/// wave byte stands"), so a parked walker names no row. Published as row 0, it would draw as a
/// head on the first entry that the engine never placed -- and parked frames are far more common
/// than frames genuinely on authored row 0. The coordinate statics keep the last row a `Parked`
/// walker walked, because that row's value is what the chip is still playing -- the head is drawn
/// held on it, not moved.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum Head {
    /// nothing is walking this slot for this voice, and its published coordinate is stale
    #[default]
    Idle = 0,
    /// the walker stepped this frame; the published coordinate is where it stands
    Walking = 1,
    /// the program ran to its stop row and holds; the published coordinate is the last row it
    /// walked
    Parked = 2,
}
/// Per slot, two bits a voice: `Head`, as `publish_lanes` last left it.
static PLAY_HEAD: [AtomicU8; song::LANE_SLOTS] = [
    AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0),
    AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0),
];
static PLAY_CLEFT: [[AtomicU8; 3]; song::LANE_SLOTS] = [
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
];
// ...and the song lane each curve walker is in (`Playhead::src`), u16::MAX for none: whether the value
// the chip holds is a curve's own. The cutoff walker is one program whichever voice seized it, so a
// voice whose instrument plays one cutoff curve sounds under another's once a second voice takes the
// filter. The curve view's value bar reads it.
static PLAY_CURVE_SRC: [[AtomicU16; 3]; song::LANE_SLOTS] = [
    [AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX)],
    [AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX)],
    [AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX)],
    [AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX)],
    [AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX)],
    [AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX), AtomicU16::new(u16::MAX)],
];
// LANE_SLOTS wide like the three above, not 4: the arp slot walks its own cursor and the lane
// view indexes this by `sel_lane`.
static PLAY_LANE: [[AtomicU8; 3]; song::LANE_SLOTS] = [
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
];

// ...and the same four cursors as the player itself holds them: absolute rows in the shared flat
// tables. Two publishes rather than one translated at the reader, because the two coordinates
// have different consumers and silently swapping them puts a head on the wrong row -- the
// instrument editor's overlay wants the pool lane's index, the Retro table view wants the row a
// jump would name.
static PLAY_LANE_RAW: [[AtomicU8; 3]; song::LANE_SLOTS] = [
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
    [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)],
];
// Per-voice oscilloscope. When SCOPE_ACTIVE (panel visible), the audio thread
// publishes a SID register snapshot per player frame into SCOPE_REGS; a dedicated
// scope thread (not the realtime audio callback) consumes them, runs 3 isolated
// SIDs, and fills SCOPE_OSC (raw oscillator, pre-envelope) + SCOPE_WAVE (mixed
// post-filter). Keeping this off the audio callback is what prevents underruns.
// SCOPE_MODE 1 = waveform (post-filter), 0 = oscillator (raw). scope_data() reads
// the matching buffer.
static SCOPE_ACTIVE: AtomicBool = AtomicBool::new(false);
static SCOPE_MODE: AtomicU8 = AtomicU8::new(1);
static SCOPE_RESET: AtomicBool = AtomicBool::new(false);
const SCOPE_LEN: usize = 1024; // samples kept per voice (~23ms at 44.1kHz)
// One published frame: the end-of-frame register file (where $15/$17/$18 come from) and the
// (register, value) sequence the player wrote that frame. The sequence has to travel with the
// snapshot -- the scope thread runs up to 16 frames behind, so reading the live write log there
// would isolate one frame's voice out of another frame's writes. Fixed arrays, no allocation:
// this is published from the audio callback.
#[derive(Clone, Copy)]
struct ScopeFrame {
    regs: [u8; 25],
    writes: [u8; 128],
    nwrites: u8,
    // Each write's cycle offset from the start of its frame. The audio path already lands
    // every write on its true cycle; this carries the same stamps to the off-audio
    // consumers, which the scope's uniform WRITE_GAP could only approximate. The stamps
    // arrive with the writes as (cycle, reg, val). u16 because a PAL frame is 19656
    // cycles; a write past 65535 would be a multi-frame call and cannot occur.
    cycles: [u16; 64],
    // Voices whose envelope rate counter the audio chip reset ahead of this frame (a live note,
    // see drain_live). Not a register write, so it travels beside them; bit v = voice v.
    resync: u8,
    // How many of the writes, from the front, the machine made between frames. The audio chip
    // took them back to back with no clock between, and so must a replay: spaced out, the cycles
    // between a reset and the gate-on it was made for run the counter past a fast rate again.
    lead: u8,
}
static SCOPE_REGS: Mutex<VecDeque<ScopeFrame>> = Mutex::new(VecDeque::new());
static SCOPE_OSC: Mutex<[VecDeque<i16>; 3]> =
    Mutex::new([VecDeque::new(), VecDeque::new(), VecDeque::new()]);
static SCOPE_WAVE: Mutex<[VecDeque<i16>; 3]> =
    Mutex::new([VecDeque::new(), VecDeque::new(), VecDeque::new()]);
// SCOPE_WAVE's signal, kept for as long as a spectrum looks back.
static SPECTRUM_PCM: Mutex<[VecDeque<i16>; 3]> =
    Mutex::new([VecDeque::new(), VecDeque::new(), VecDeque::new()]);
// ---- signal-path view -----------------------------------------------------------------
// The scope answers "what shape is this voice making". This answers "what was every stage of
// the voice doing at cycle N", which is the question a click actually is -- gate against
// envelope level, and above all the oscillator phase at gate-on, since a pulse gated during
// its high half starts on a full-amplitude step.
//
// SCOPE_REGS cannot serve it: it holds 16 frames and the scope thread drains it. So the
// frames are retained here too, and a replay chip is walked to whatever cycle the UI parks on.
//
// Replay is always from the start of the retained history, never from a seeded snapshot.
// reSIDfp state is a running sum -- the accumulator is phase -- so there is no way to drop a
// chip in mid-song and have the phase be right, and the phase is the entire point at an onset.
// Measured 25x realtime, so the 60 s kept here is ~2.4 s to rebuild worst case; that is why
// this runs on its own thread, and why seeking forward just continues from where it stands.
const DIAG_FRAMES: usize = 3000; // 60 s at 50 Hz; a ScopeFrame is 282 B, so ~846 KB
static DIAG_ACTIVE: AtomicBool = AtomicBool::new(false);
static DIAG_HIST: Mutex<VecDeque<ScopeFrame>> = Mutex::new(VecDeque::new());
// Absolute frame number of DIAG_HIST's front, i.e. how many have been dropped off it. Positions
// are quoted in absolute frames because a ring index is not a position: once the history fills
// and starts sliding, index N means a different frame every frame, so a replay tracking indices
// silently stops advancing and then rebuilds itself over and over.
static DIAG_BASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
// Requested position, (frame << 32) | cycle-within-frame. One slot: a scrub supersedes the
// position it was dragged past, so only the newest request is worth serving.
// Samples per frame per voice in the rolling trace. The trace records phase, and phase
// advances linearly between register writes, so the drawing reconstructs the waveform
// analytically between these -- sampling at audio rate would cost ~100x the memory to draw the
// same curve. 128 puts a sample every ~153 cycles.
pub const TRACE_SUBS: usize = 128;

/// One voice at one sub-step: enough to draw its oscillator and envelope without the UI
/// re-deriving anything. `phase` is the 24-bit accumulator at the end of the sub-step.
#[derive(Clone, Copy, Default, Debug)]
pub struct TracePoint {
    pub phase: u32,
    pub pw: u16,
    pub env: u8,
    pub ctl: u8,
    /// 0 attack, 1 decay-sustain, 2 release -- the ADSR state machine's own state.
    pub state: u8,
    /// The level decay-sustain is falling towards; env == sustain there is "sustaining".
    pub sustain: u8,
}

#[derive(Clone, Copy)]
struct TraceFrame {
    pts: [[TracePoint; TRACE_SUBS]; 3],
}

// The trace the replay chip lays down as it walks, and the absolute frame its front holds.
// Recorded continuously rather than on demand: a replay cannot be rewound (chip state is a
// running sum), so answering each scrub by replaying would cost a full rebuild every time the
// window moved back even one frame. Walking forward once and keeping what it saw makes every
// scrub inside the window free, at the cost of ~9 MB and about 1/25th of a core while on.
// Frozen = stop feeding the capture, so a parked window stays put instead of sliding out from
// under the reader. Resuming cannot simply continue: the frames that elapsed while frozen were
// never captured, and the replay walks contiguous frames -- stitching across the hole would put
// the chip in a state the song never reached. So a resume starts a fresh capture, which the
// epoch tells the tracer to do.
// Mixed output, all three voices: this is measured on what the audio callback produces, which
// is the only audio-rate signal the callback has. A per-voice figure would need a per-voice
// render at true cycles, which nothing on this path produces (the scope's is spaced uniformly).
// So a marker derived from this says "something in the mix stepped here", not "this voice did".
//
// Per captured frame: the worst sample-to-sample step, and how many steps in that frame came
// within half of it. The pair is what separates a click from a waveform, and the size alone is
// not: a sawtooth's reset is a near-full-scale discontinuity every single period, so a big step
// is completely normal for one -- but then dozens of steps in the frame are comparably big. A
// click is one step unlike its neighbours. Measured per frame so it needs no knowledge of what
// the voice is playing. Parallel to DIAG_HIST, pushed and dropped under the same lock.
static DIAG_STEP: Mutex<VecDeque<(u16, u16)>> = Mutex::new(VecDeque::new());
static DIAG_FROZEN: AtomicBool = AtomicBool::new(false);
static DIAG_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DIAG_TRACE: Mutex<VecDeque<TraceFrame>> = Mutex::new(VecDeque::new());
static TRACE_BASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// Per-voice envelope level (0-255), sampled ENV_SUBS times per frame off the scope SIDs.
// Hardware only exposes ENV3; reading all three is preview-only (see sidfp_env). Sub-frame
// resolution on purpose: the SID ADSR delay bug shows up as an attack that has not started
// partway through the gate-on frame, which a once-per-frame sample would miss.
const ENV_SUBS: usize = 8; // samples per frame -> 400Hz
const ENV_LEN: usize = 400 * 4; // ~4s of history
static SCOPE_ENV: Mutex<[VecDeque<u8>; 3]> =
    Mutex::new([VecDeque::new(), VecDeque::new(), VecDeque::new()]);
// Each voice's ADSR state (0 attack, 1 decay-sustain, 2 release) as of the newest SCOPE_ENV
// sample, written under that lock so the two agree.
static SCOPE_ENV_STATE: Mutex<[u8; 3]> = Mutex::new([0; 3]);
// Combined main-output rolling waveform: the actual audible mix (all 3 voices, post-
// filter) the audio callback already produces. When the "main output" view is expanded,
// the callback decimates its output into MAIN_BINS (min, max) bins spanning ~4s; the UI
// reads them for a scrolling overview. Taps the real output, so it needs no extra SIDs.
static MAIN_SCOPE_ACTIVE: AtomicBool = AtomicBool::new(false);
const MAIN_BINS: usize = 1024; // bins in the visible ~4s window (min/max envelope per bin)
// Keep some history beyond the visible window: the UI's scroll head lags `produced`
// slightly (its jitter buffer), so it needs older bins to fill the left edge -- without
// this margin the left side reads empty while playing and only fills once playback stops.
const MAIN_RING: usize = MAIN_BINS + 256;
static MAIN_SCOPE: Mutex<VecDeque<(i16, i16)>> = Mutex::new(VecDeque::new());
// Total bins ever pushed into the ring (monotonic): the absolute index of the ring's newest bin,
// which the view clock's bin position is read against.
static MAIN_PRODUCED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
// The clock the views paint by. PLAY_TICK and MAIN_PRODUCED move once per audio buffer -- every
// 32 ms under PipeWire, one or two player frames at a go -- so a 60 Hz paint reading them would
// draw a speed-2 song's rows 2,2,2,2,4 paints apart instead of 2,3,2,3, and scroll the output
// wave by alternately 3.6 and 4.7 bins a paint. Each callback stamps
// when it began and which output samples it wrote, and which sample each transport frame began
// on, so a view reads where the output stood at the instant it paints (`view_playhead`,
// `main_scope_data`) rather than where the newest buffer left it.
const VIEW_FRAMES: usize = 128; // ~2.5 s of transport frames; a view reads within one buffer
struct ViewClock {
    at: Option<std::time::Instant>, // when the newest publishing callback began
    from: u64,                      // the output sample the stamp last started again on
    s0: u64,                        // output samples the callbacks had written before it ...
    s1: u64,                        // ... and after it
    queued: Option<f64>,            // samples the device holds ahead of a callback's first, as it reports them
    rate: f64,                      // output samples a second
    bins: f64,                      // main-output bins completed by s1, the open one's share included
    decim: f64,                     // output samples a bin
    frames: [(u64, u32); VIEW_FRAMES], // ring: (output sample a transport frame began on, its tick)
    nframes: usize,                    // frames ever pushed; the newest is at (nframes - 1) % VIEW_FRAMES
    landed: u32,                       // the machine's tick as a jump last emptied the ring: the step it plays next
    steps: [(u64, u32); VIEW_FRAMES],  // ring: (output sample a step began on -- its click's, before the delay --, the step)
    nsteps: usize,                     // steps ever pushed, as `nframes`
    played: [(u64, u32); VIEW_FRAMES], // ...and the same steps on a ring no jump empties, where a take's event is
    nplayed: usize,                    // placed by the steps it was heard among (`pos_at_played`)
}
static VIEW_CLOCK: Mutex<ViewClock> = Mutex::new(ViewClock {
    at: None,
    from: 0,
    s0: 0,
    s1: 0,
    queued: None,
    rate: 1.0,
    bins: 0.0,
    decim: 1.0,
    frames: [(0, 0); VIEW_FRAMES],
    nframes: 0,
    landed: 0,
    steps: [(0, 0); VIEW_FRAMES],
    nsteps: 0,
    played: [(0, 0); VIEW_FRAMES],
    nplayed: 0,
});

impl ViewClock {
    // The output sample being heard at `now`: the newest callback's first sample is played as long
    // after it began as the device reports having queued ahead of it, so the clock reads that far
    // behind it. Read from its first sample, the clock would reach the last one it wrote whenever
    // the next callback is late and hold there until it lands, which is the burst again in smaller
    // pieces; this far back it holds only past the queue's lateness. A device that reports no
    // queue is read one buffer back. That is not enough where the device reports one: PipeWire's
    // default queue is 32 ms and its buffer 10.7, so one buffer back reads 21 ms ahead of the
    // sound, and a take would put every key that much late.
    // A clock started again (play after a pause or a stop, which wrote nothing) holds at its
    // first sample for that buffer rather than reading back into the one before the gap.
    fn sample_at(&self, now: std::time::Instant) -> Option<f64> {
        let at = self.at?;
        let ahead = now.saturating_duration_since(at).as_secs_f64() * self.rate;
        let behind = self.queued.unwrap_or((self.s1 - self.s0) as f64);
        Some((self.s0 as f64 + ahead - behind).clamp(self.from as f64, self.s1 as f64))
    }
    // `sample_at` for an instant before the newest stamp too: a key read after a callback has run
    // was heard where it was pressed, not where that callback's first sample was.
    fn heard_at(&self, t: std::time::Instant) -> Option<f64> {
        let at = self.at?;
        let d = t.checked_duration_since(at).map_or_else(|| -at.duration_since(t).as_secs_f64(), |d| d.as_secs_f64());
        let behind = self.queued.unwrap_or((self.s1 - self.s0) as f64);
        Some((self.s0 as f64 + d * self.rate - behind).clamp(self.from as f64, self.s1 as f64))
    }
    // The tick of the newest transport frame begun by sample `s`.
    fn tick_at(&self, s: f64) -> Option<u32> {
        let n = self.nframes.min(VIEW_FRAMES);
        (1..=n)
            .map(|k| self.frames[(self.nframes - k) % VIEW_FRAMES])
            .find(|&(fs, _)| fs as f64 <= s)
            .or_else(|| (n > 0).then(|| self.frames[(self.nframes - n) % VIEW_FRAMES]))
            .map(|(_, t)| t)
    }
}
// No per-edit mailbox carries a step, command, lane or filter-control byte to the audio thread:
// an edit restages the whole image and the callback swaps it in, so there is one path for every
// edit.
// Per-voice silence mask (bit v set = voice v muted in the audible output). The editor
// derives it from the track Mute/Solo buttons; the audio callback zeroes those voices'
// control registers as it writes the SID each frame. Per-voice metering (SCOPE_WAVE) is
// left untouched, so the UI zeroes muted meters itself.
static VOICE_MASK: AtomicU8 = AtomicU8::new(0);
// Instrument solo (bit i set = instrument i soloed); 0 = the feature is off. Unlike the voice
// mask this is not a fixed set of voices: it is resolved per frame against the instrument each
// voice is sounding, so an instrument stays audible wherever the song happens to place it and
// everything else is suppressed on the voice it lands on. The song walk is untouched -- every
// other instrument keeps triggering, keeps stepping its lanes and keeps writing the registers
// that are not a voice's own gate and waveform, which is what makes the soloed one sound in
// context (the global filter still moves under it) rather than in isolation.
static INSTR_SOLO: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
// Instrument mute (bit i set = instrument i muted), resolved the same way: a voice sounding a muted
// instrument is suppressed for that frame. Any solo wins over the mutes, as on the voices.
static INSTR_MUTE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// Live play-along (editor monitor). MONITOR_MASK is the set of "armed" voices; while
// nonzero the audio engine stays alive when stopped and renders those voices via
// ed_monitor_render so held notes sound. Per-voice mailboxes carry note-on (packed
// note<<8|instr) and note-off, drained at the callback top onto the player's thread.
static MONITOR_MASK: AtomicU8 = AtomicU8::new(0);
static LIVE_NOTE: [AtomicU16; 3] = [AtomicU16::new(0), AtomicU16::new(0), AtomicU16::new(0)];
static LIVE_TRIG: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
static LIVE_OFF: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
// Which of the two came last, when a key-up and the next key-down reach one callback together:
// the drain has to apply them in that order, or a release lands on the note pressed after it.
static LIVE_ON_LAST: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
// The mailbox's note is a tie onto the note the voice is sounding (`live_tie`), not a new one.
static LIVE_TIE: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
// Each voice's posts counted -- a note, a tie, a key-up -- and the count the mailbox's note and its
// key-up were posted under, so a take can find where on the output its own post landed (`landed`).
static LIVE_SEQ: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static LIVE_NOTE_SEQ: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static LIVE_OFF_SEQ: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
// ...and the count of a chord changed under a sounding arpeggio (`set_live_arp` with `under`)
static LIVE_ARPSET_SEQ: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
// Where the drain put each voice's posts, the newest LANDS of them: (count << 40 | the output sample the
// chip stood at) and (count << 40 | what was applied << 16 | the cycles left of the frame under way, 0
// where the next frame began there). The count is the newest post the drain took; written by the
// audio thread alone, the second word first.
const LANDS: usize = 32;
struct Lands {
    slots: [(AtomicU64, AtomicU64); LANDS],
    n: AtomicU32,
}

impl Lands {
    const fn new() -> Self {
        Lands { slots: [const { (AtomicU64::new(0), AtomicU64::new(0)) }; LANDS], n: AtomicU32::new(0) }
    }

    fn publish(&self, seq: u32, what: u8, at: u64, left: u32) {
        let n = self.n.load(Ordering::Relaxed);
        let (a, b) = &self.slots[n as usize % LANDS];
        let s = (seq as u64 & 0xff_ffff) << 40;
        b.store(s | (what as u64) << 16 | left.min(0xffff) as u64, Ordering::Relaxed);
        a.store(s | (at & 0xff_ffff_ffff), Ordering::Release);
        self.n.store(n.wrapping_add(1), Ordering::Release);
    }

    // The first landing whose count is `seq` or later, newest to oldest until one is earlier; None
    // where none is yet, or the ring has gone round past it. A slot being written is passed over.
    fn find(&self, seq: u32) -> Option<(u64, u32, u8)> {
        let n = self.n.load(Ordering::Acquire) as usize;
        let mut best = None;
        for k in 1..=n.min(LANDS) {
            let (a, b) = &self.slots[(n - k) % LANDS];
            let (x, y) = (a.load(Ordering::Acquire), b.load(Ordering::Relaxed));
            if x >> 40 != y >> 40 {
                continue;
            }
            if ((x >> 40) as u32).wrapping_sub(seq) & 0xff_ffff >= 0x80_0000 {
                return best;
            }
            best = Some((x & 0xff_ffff_ffff, (y & 0xffff) as u32, (y >> 16) as u8));
        }
        if n > LANDS { None } else { best }
    }

    // Whether the ring has gone round past `seq`: the oldest landing it still holds is counted at or
    // past it, so the first one that was may have been written over.
    fn gone(&self, seq: u32) -> bool {
        let n = self.n.load(Ordering::Acquire) as usize;
        n > LANDS && (0..LANDS).map(|k| &self.slots[(n + k) % LANDS]).find_map(|(a, b)| {
            let (x, y) = (a.load(Ordering::Acquire), b.load(Ordering::Relaxed));
            (x >> 40 == y >> 40).then(|| ((x >> 40) as u32).wrapping_sub(seq) & 0xff_ffff < 0x80_0000)
        }).unwrap_or(true)
    }

    fn clear(&self) {
        self.n.store(0, Ordering::Release);
    }
}
// Rows 0-2 the voices, LAND_STICK the vibrato stick's moves, LAND_WHEEL the wheel's: those two land at
// the frame that first plays them, the stick's where the drain runs its row.
static LANDED: [Lands; 5] = [const { Lands::new() }; 5];
pub const LAND_STICK: usize = 3;
pub const LAND_WHEEL: usize = 4;
// The stick's and the wheel's moves counted, as the voices' posts are.
static STICK_SEQ: AtomicU32 = AtomicU32::new(0);
static WHEEL_SEQ: AtomicU32 = AtomicU32::new(0);
/// What a landing applied: a note, a tie, a key-up -- before the note where it came first -- a chord
/// changed under an arpeggio; and whether the transport was standing or counting in there.
pub const LANDED_NOTE: u8 = 1;
pub const LANDED_TIE: u8 = 2;
pub const LANDED_OFF: u8 = 4;
pub const LANDED_OFF_FIRST: u8 = 8;
pub const LANDED_ARP: u8 = 16;
pub const LANDED_STOPPED: u8 = 0x80;
// The live arpeggio a voice's next note plays (`set_live_arp`): its cells, how many, and its speed,
// frames-1 a step; None plays the note plainly. Behind a lock the audio thread only tries, and the
// voice's change under a sounding note raised beside it (`LIVE_ARP_SET`).
type LiveArp = Option<([i8; pack3::LIVE_ARP_CELLS], u8, u8)>;
static LIVE_ARP: Mutex<[LiveArp; 3]> = Mutex::new([None; 3]);
static LIVE_ARP_SET: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
// Play-along legato (bit v = voice v): the voices whose live ties the preview assembles the tie
// for in a live image (`STAGED_LIVE`, `Opts::live_tie`). Which key is a tie is the editor's call.
static LEGATO: AtomicU8 = AtomicU8::new(0);
// The vibrato stick: up or down, the move not yet drained (1 up, 2 down), and the preset as a
// Vibrato command's operands (p1 << 8 | p2). Every live image carries its two rows
// (`Opts::live_vib`): adding them on the stick's first move would restage under the held key, and
// a re-seat at tick 0 is an init, so the note it was moved for would lose its voice.
static STICK_UP: AtomicBool = AtomicBool::new(false);
static STICK_POST: AtomicU8 = AtomicU8::new(0);
static STICK_VIB: AtomicU16 = AtomicU16::new(((song::VIB_NEW[0] as u16) << 8) | song::VIB_NEW[1] as u16);
// Whether the song has room for those rows (`stick_fits`), as the last live image found.
static STICK_FITS: AtomicBool = AtomicBool::new(true);
// Whether the image staged last is a live one (`stage_image`), with the stick's rows and legato's
// tie in it: one staged by an edit while the song played has neither, and a Stop that left it in
// place would leave the mod wheel moving nothing until the next edit made stopped.
static STAGED_LIVE: AtomicBool = AtomicBool::new(true);
// How late a note of the song may be (`Packed::ndl_room`), as the last image staged found it: what a
// take with Quantize off keeps.
static NDL_ROOM: AtomicU8 = AtomicU8::new(0);
// The calls a frame of the last image staged (`Packed::multi`): under the Instruments multispeed the
// least common multiple of the voices' rates and the instruments' own lane rates.
static STAGED_CALLS: AtomicU8 = AtomicU8::new(1);
// The cutoff commands whose move wraps a jump (`Packed::cut_wraps`), as the last image staged found them.
static CUT_WRAPS: std::sync::Mutex<Vec<pack3::CutWrap>> = std::sync::Mutex::new(Vec::new());

// ---- public control API -----------------------------------------------------

// Parse the built-in default song, the one the editor opens: empty.
pub fn default_song() -> Song {
    let save: SaveFile =
        serde_json::from_str(DEFAULT_SONG_JSON).expect("built-in editor_default_song.sidbase parses");
    Song::from_save(with_origin(save, DEFAULT_SONG_JSON))
}

/// A song's origin is a fact about the file, and the `origin` field is where it lives. A file
/// saved before that field existed carries 0, and the presence rule that answers it -- is the
/// `adsr_sf2` key there, and what is it -- can only be asked of the raw text: `Params` gives the
/// key a default, so by the time a `Song` exists the difference between "absent" and "present and
/// 0" is gone.
///
/// So every door that turns JSON into a `Song` goes through here, and there are two: the file the
/// composer opens and the built-in default. It is one function so that neither is missed: the
/// built-in default has no `origin` either, and migrating only `load_file` would leave the
/// editor's own starting song packing under GoatTracker's rules instead of CensorEd's.
///
/// An old shape is upgraded on the way in rather than accommodated.
///
/// Naming the origin also pins the filter rule the file was saved under. In a file with no origin
/// a `filter_law` of 0 packs as the owner voice's under every origin, where in a newer file 0 is
/// "the origin's default". Left at 0 behind a named origin, a SID-Wizard import would take
/// GoatTracker's rule and lose its filtering (`pack3::filter_law_for`, which keeps the same rule
/// for a file loaded without this door).
pub fn with_origin(mut save: SaveFile, text: &str) -> SaveFile {
    if save.params.origin == song::ORIGIN_UNSET {
        save.params.origin = match pack3::family_of_json(text) {
            pack3::Family::Gt => song::ORIGIN_GT,
            pack3::Family::Sf2 => song::ORIGIN_SF2,
            pack3::Family::Censored => song::ORIGIN_NATIVE,
            pack3::Family::Sw => song::ORIGIN_SW,
        };
        if save.params.filter_law == 0 {
            save.params.filter_law = 1;
        }
    }
    save
}

// Stage `song` for the preview machine and start the audio + scope threads. Call once at
// startup, before any transport call. The song becomes the live, editable song.
pub fn start(song: Song) {
    stage_image(&song); // built here, adopted by the callback's first RELOAD
    heard_forget();
    RELOAD.store(true, Ordering::Release);
    TRYOUT_BASE.lock().unwrap().take(); // a try-out of the song this one replaces
    *HISTORY.lock().unwrap() = Some(History::new(song.clone(), "Open"));
    *SONG.lock().unwrap() = Some(song);
    std::thread::spawn(audio_thread);
    std::thread::spawn(scope_thread);
    std::thread::spawn(diag_thread);
}

/// Rebuild the preview image from `song` and hand it to the audio thread. Called from the
/// edit side (UI thread), never from the callback: it packs and allocates.
///
/// A rebuild per edit rather than an in-place poke path, deliberately. It takes about 1 ms, under
/// 2 ms at worst, and the alternative is a second encoder that writes single bytes into the image
/// and has to agree with `pack3` about where everything landed -- which is precisely the class of
/// second-implementation drift that one image avoids. The swap itself preserves the machine's
/// state region, so a value-only edit is inaudible (`edpack3::Preview::reload`).
///
/// It climbs the packer's retry ladder, because `image::build` does: a song the export accepts is
/// a song the preview accepts, which is the other half of "one image".
fn stage_image(song: &Song) {
    stage_image_for(song, TRANSPORT.load(Ordering::Relaxed) == 1);
}

// ...for a transport that plays or does not: `play` stages its image just before it starts.
fn stage_image_for(song: &Song, playing: bool) {
    let gen = STAGED.fetch_add(1, Ordering::Relaxed) + 1;
    // every song the transport can play comes through here: a load, an edit, an undo
    metro::set_meter(song.params.beat_ticks, song.params.time_sig[0]);
    metro::set_rec_click(song.params.rec_click != 0);
    STAGED_TOGETHER.store(song.voices_together(), Ordering::Relaxed);
    let silenced;
    // Instruments the silenced voices' own clips place: their records go with those clips, and
    // the composer records with exactly those, so they are auditioned into the take's image.
    let mut rec_instrs: Vec<u8> = Vec::new();
    let held = preview_held(song);
    let live_clips: [usize; 3] = std::array::from_fn(|v| song.arrangement[v].len());
    let (song, copied) = match preview_song(song, held, RUN_TO.load(Ordering::Relaxed)) {
        None => (song, false),
        Some((c, instrs)) => {
            rec_instrs = instrs;
            silenced = c;
            (&silenced, true)
        }
    };
    let name = SONG_NAME.lock().map(|g| g.clone()).unwrap_or_default();
    // The caps come back whether the build succeeds or not, which is the point of `build_caps`:
    // the caps view has to describe the song the packer just refused, and a refusal carries no
    // `Packed`.
    let mut caps = None;
    let mut o = Opts::for_song(song, &name);
    // Bend lines rated by the estimate here, on the edit's own thread: measuring them plays the
    // song (`pack3::image::build_caps`), 40-65 ms more a rebuild in the debug build and 0.7 s on an
    // 8x song. The measured image follows from a thread (`spawn_measured`).
    o.exact_bends = false;
    // The instruments a key played that no note places, whatever the transport does: with the song
    // playing they would otherwise have no record, and sound nothing until a clip with them was put
    // down somewhere. And the held voices' own instruments (see `REC_SILENCE`), which
    // would otherwise leave the image with their clips.
    o.audition = AUDITION.lock().map(|a| a.clone()).unwrap_or_default();
    // What only live notes need (`Opts::live_tie`, the stick's rows), wherever keys play over the
    // image: off the playing transport, and while the song plays with a voice held -- a take's, an R
    // voice, or one the keys play on with no clip, which plays as in a take. Song playback otherwise
    // plays the export's image, with an instrument a key played and no note places beside it.
    let live = !playing || held != 0;
    STAGED_LIVE.store(live, Ordering::Relaxed);
    if live {
        o.live_tie = LEGATO.load(Ordering::Relaxed) != 0;
        o.live_vib = Some(stick_vib());
        o.live_arp = true;
    }
    for i in rec_instrs {
        if !o.audition.contains(&i) {
            o.audition.push(i);
        }
    }
    let mut r = pack3::image::build_caps(song, &o, PREVIEW_PLAYER_ADDR, &mut caps);
    // The stick's rows bind a Vibrato, which a song can refuse (a fused glide on the vibrato
    // pool's second page): that song keeps its image, and the stick moves nothing on it.
    if o.live_vib.is_some() {
        STICK_FITS.store(r.is_ok(), Ordering::Relaxed);
        if r.is_err() {
            o.live_vib = None;
            r = pack3::image::build_caps(song, &o, PREVIEW_PLAYER_ADDR, &mut caps);
        }
    }
    // The live arpeggios bind the arp walker and a command row: a song that refuses the image with
    // them keeps its own, and its Arp voices play their keys plainly.
    if o.live_arp && r.is_err() {
        o.live_arp = false;
        r = pack3::image::build_caps(song, &o, PREVIEW_PLAYER_ADDR, &mut caps);
    }
    let _g = PUBLISH.lock();
    if let Ok(mut g) = PREVIEW_CAPS.lock() {
        // A refusal from before the check point reports no caps; keeping the last ones would
        // describe a song that is no longer the live one, which is worse than an empty view.
        *g = caps;
    }
    match r {
        Ok(img) => {
            NDL_ROOM.store(img.packed.ndl_room.min(7) as u8, Ordering::Relaxed);
            STAGED_HELD.store(held, Ordering::Relaxed);
            STAGED_CALLS.store(img.packed.multi.max(1), Ordering::Relaxed);
            if let Ok(mut g) = CUT_WRAPS.lock() {
                *g = img.packed.cut_wraps.clone();
            }
            let bent = !img.packed.bend_spans.is_empty();
            let live = LIVE_EDIT.load(Ordering::Relaxed);
            STAGED_ESTIMATE.store(bent, Ordering::Relaxed);
            MEASURE_DUE.store(bent && live, Ordering::Relaxed);
            if bent && !live {
                spawn_measured(song.clone(), o.clone(), gen);
            }
            publish_flat(&img);
            if let Ok(mut g) = PLACED.lock() {
                *g = img.packed.placed.clone();
            }
            if let Ok(mut g) = RECORDED.lock() {
                *g = img.packed.places.recs.iter().map(|p| p.instr).collect();
            }
            if let Ok(mut g) = TIME_IMAGE.lock() {
                *g = Some(img.clone());
            }
            IMAGE_GEN.fetch_add(1, Ordering::Release);
            if let Ok(mut g) = ED_IMAGE.lock() {
                *g = Some(img);
            }
            if let Ok(mut g) = VIEW_MAP.lock() {
                *g = copied.then(|| view_map(song, held, live_clips));
            }
            if let Ok(mut e) = PREVIEW_ERR.lock() {
                *e = None;
            }
        }
        Err(e) => {
            // Keep the machine as it stands -- the old song keeps playing -- and record why.
            // Silence with no explanation is the worst of the three outcomes.
            eprintln!("preview: {e}");
            if let Ok(mut g) = PREVIEW_ERR.lock() {
                *g = Some(e);
            }
        }
    }
}

/// Rebuild from whatever the live song now is. Call after any mutation, with the SONG lock
/// released -- a std Mutex is not reentrant.
fn restage() {
    restage_for(TRANSPORT.load(Ordering::Relaxed) == 1);
}

fn restage_for(playing: bool) {
    let song = SONG.lock().ok().and_then(|g| g.clone());
    if let Some(s) = song {
        stage_image_for(&s, playing);
    }
}

/// A restage from a gesture's write, which may come every frame: no measured image follows it
/// (`LIVE_EDIT`), and `commit` starts the one it skipped when the gesture ends.
fn restage_live() {
    LIVE_EDIT.store(true, Ordering::Relaxed);
    restage();
    LIVE_EDIT.store(false, Ordering::Relaxed);
}

/// Build the image stage `gen` staged with its bend lines measured, on a thread, and put it in
/// place of that stage's estimate -- unless a newer stage has come since, whose own replacement is
/// then the one due. Swapped in as a value edit (`TABLE_PUSH`): the song is the same, and a layout
/// the new rates moved is re-seated by the swap. Its caps replace the estimate's, and a refusal the
/// estimate did not meet is the preview's to report, as the export would: the estimate's image
/// plays on meanwhile, as a refused edit's song does.
fn spawn_measured(song: Song, mut o: Opts, gen: u32) {
    o.exact_bends = true;
    MEASURES.fetch_add(1, Ordering::Relaxed);
    std::thread::spawn(move || {
        let mut caps = None;
        let r = pack3::image::build_caps(&song, &o, PREVIEW_PLAYER_ADDR, &mut caps);
        let _g = PUBLISH.lock();
        if STAGED.load(Ordering::Relaxed) != gen {
            return;
        }
        if let Ok(mut g) = PREVIEW_CAPS.lock() {
            *g = caps;
        }
        let img = match r {
            Ok(img) => img,
            Err(e) => {
                eprintln!("preview: {e}");
                if let Ok(mut g) = PREVIEW_ERR.lock() {
                    *g = Some(e);
                }
                return;
            }
        };
        publish_flat(&img);
        if let Ok(mut g) = TIME_IMAGE.lock() {
            *g = Some(img.clone());
        }
        IMAGE_GEN.fetch_add(1, Ordering::Release);
        if let Ok(mut g) = ED_IMAGE.lock() {
            *g = Some(img);
        }
        STAGED_ESTIMATE.store(false, Ordering::Relaxed);
        TABLE_PUSH.store(true, Ordering::Release);
    });
}

/// The pools the preview player is walking, and where each program sits in them. The packed
/// coordinate -- absolute rows, terminator rows and their destinations -- which is what the Retro
/// table view draws and what `lane_playheads_raw` indexes. Distinct from everything the
/// instrument editor shows, which speaks the pool lane's own index.
///
/// `edpack3::Tables` is the type; it is `pack3`'s blob sections plus its `PlaceMap`, so the view
/// reads the tables at the offsets the header already carries rather than at a layout the host
/// restates. Snapshotted at stage time rather than derived on demand: the tables can only change
/// when the image is rebuilt, and re-lowering per frame to draw a read-only view would put the
/// packer on the paint path.
static FLAT: std::sync::Mutex<Option<Tables>> = std::sync::Mutex::new(None);

fn publish_flat(img: &Image3) {
    let t = crate::edpack3::tables(img);
    if let Ok(mut g) = FLAT.lock() {
        *g = Some(t);
    }
}

/// Read the staged pools. None before the first image is built.
pub fn with_flat<R>(f: impl FnOnce(&Tables) -> R) -> Option<R> {
    FLAT.lock().ok()?.as_ref().map(f)
}

/// Whether `song` packs as an edit stages it -- the same build and the same ladder, nothing staged --
/// or why not: a take's bend dots are checked against it before they go into the song.
pub fn packs(song: &Song) -> Result<(), String> {
    let mut o = Opts::for_song(song, "");
    o.exact_bends = false;
    pack3::image::build_caps(song, &o, PREVIEW_PLAYER_ADDR, &mut None).map(|_| ())
}

/// About how many more pitch-bend lines the live song has room for (`Packed::bend_room`), off the
/// image staged last -- None before one has built, and while the live song does not pack, where
/// the refusal is what there is to say.
pub fn bend_room() -> Option<usize> {
    if preview_error().is_some() {
        return None;
    }
    let (layered, pitch) = with_song(|s| (s.params.pitch_layer == 1, s.params.bend_rule == 1))?;
    let room = TIME_IMAGE.lock().ok()?.as_ref().map(|img| img.packed.bend_room(layered, pitch));
    room
}

/// Why the preview could not be rebuilt for the live song, if it could not. The same limits
/// the export hits (a lane table overflow, an image past the machine's RAM), reported at
/// edit time instead of at save time.
pub fn preview_error() -> Option<String> {
    PREVIEW_ERR.lock().ok().and_then(|g| g.clone())
}

/// What every capped table of the live song holds, and who filled it. Staged beside
/// the image on every rebuild, refused or not -- so the caps view describes the song a composer
/// is looking at rather than the last one that packed.
static PREVIEW_CAPS: std::sync::Mutex<Option<pack3::Caps>> = std::sync::Mutex::new(None);

/// Read the staged caps. `None` before the first rebuild, and for a refusal the lowering raised
/// before it reached the check point -- those name their own object rather than a table.
pub fn preview_caps() -> Option<pack3::Caps> {
    PREVIEW_CAPS.lock().ok().and_then(|g| g.clone())
}

/// Whether the song now loaded left the preview with nothing to play. Set by a load the packer
/// refused and cleared by the audio thread once it has let its machine go, so it is a handover
/// and not a state: a view wanting to say "this song cannot play" reads `preview_error()`, which
/// stays until an edit makes the song build. This exists so a headless caller can see the
/// handover at all -- nothing headless runs the audio callback.
pub fn preview_dropped() -> bool {
    PREVIEW_DROP.load(Ordering::Acquire)
}

/// Plays the transport has refused (`play`), counted: the raster box flashes CANNOT PLAY at each.
static PLAY_REFUSED: AtomicU32 = AtomicU32::new(0);

pub fn play_refusals() -> u32 {
    PLAY_REFUSED.load(Ordering::Relaxed)
}

pub fn play() {
    // A song the packer refuses does not start: what would sound is the last image that packed,
    // taken for the song and its edits. One already playing plays on. The image a stopped transport
    // stages holds the instruments the keys played that no note places, which playback drops, so a
    // refusal that is theirs alone is no refusal: they go first.
    let mut had = false;
    if TRANSPORT.load(Ordering::Relaxed) != 1 && preview_error().is_some() {
        had = AUDITION.lock().map(|mut a| !std::mem::take(&mut *a).is_empty()).unwrap_or(false);
        if had {
            restage();
        }
        if preview_error().is_some() {
            end_stretch();
            PLAY_REFUSED.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
    // the open song's playing takes the output back from a file a file window plays
    file_play_stop();
    let starts = TRANSPORT.load(Ordering::Relaxed) != 1;
    if starts {
        cancel_count_in();
        if TAKE_READY.load(Ordering::Relaxed) {
            count_in();
        }
    }
    // Song playback plays the export's image: drop the audition records before the first frame.
    // ...and the tie legato assembled into it. Before the transport starts, which what a jump takes over
    // is read off it for.
    let had = had | AUDITION.lock().map(|mut a| !std::mem::take(&mut *a).is_empty()).unwrap_or(false);
    if had || LEGATO.load(Ordering::Relaxed) != 0 {
        restage_for(true);
        REPUSH.store(true, Ordering::Release);
    }
    if starts {
        let there = JUMPED.swap(false, Ordering::Acquire).then(|| there_at(standing_tick())).flatten();
        *THERE.lock().unwrap() = there;
    }
    // Release: the callback that sees the transport start sees all of the above
    TRANSPORT.store(1, Ordering::Release);
}

// `THERE` for tick `tick` of the staged image. The start of the song has nothing before it.
fn there_at(tick: u32) -> Option<There> {
    if tick == 0 {
        return None;
    }
    let gen = IMAGE_GEN.load(Ordering::Acquire);
    let mut run = RUN_UP.lock().unwrap();
    if run.as_ref().is_none_or(|r| r.0 != gen) {
        let img = TIME_IMAGE.lock().unwrap().clone();
        *run = img.and_then(|i| RunUp::new(i).ok()).map(|r| (gen, r));
    }
    let mut there = run.as_mut()?.1.at(tick)?;
    there.held = STAGED_HELD.load(Ordering::Relaxed);
    Some(there)
}
// A Pause is a Stop that stands where the song was: its rewind and its cut, since a voice the keys keep
// alive would walk its programs on, and a closed 6581 voice passes its waveform. The Play after it takes
// the song over there, as after a jump.
pub fn pause() {
    HUSH.store(true, Ordering::Release); // gate off held notes so nothing sustains past the pause
    cancel_count_in();
    end_stretch();
    RESET_TICK.store(standing_tick(), Ordering::Relaxed);
    RESET.store(true, Ordering::Relaxed);
    JUMPED.store(true, Ordering::Release);
    TRANSPORT.store(2, Ordering::Relaxed);
    live_restage();
}
pub fn stop() {
    HUSH.store(true, Ordering::Release); // an armed voice keeps the engine alive, so gate off explicitly
    cancel_count_in();
    end_stretch();
    RESET_TICK.store(0, Ordering::Relaxed);
    RESET.store(true, Ordering::Relaxed); // rewind to the start
    TRANSPORT.store(0, Ordering::Relaxed);
    live_restage();
}
// Off the playing transport the image takes legato's tie and the stick's rows again (`stage_image`),
// where the one in place was staged without them -- by Play, or by an edit while the song played.
fn live_restage() {
    if !STAGED_LIVE.load(Ordering::Relaxed) {
        restage();
        REPUSH.store(true, Ordering::Release);
    }
}
// Graceful teardown before the process exits. The app calls _exit() (skips destructors
// to avoid racing the audio thread), which would otherwise close the output device
// mid-waveform on a DC-biased note -- the exit "scrunch" the DAC's AC-coupling rings out.
// Setting TRANSPORT=0 makes the still-running audio callback ramp the output to silence
// (see build_stream); the sleep gives that fade time to render and drain through the
// device buffer before exit closes the stream. No RESET: exit does not care about
// rewinding, only about not cutting a live note. Call once, right before exit.
pub fn shutdown() {
    TRANSPORT.store(0, Ordering::Relaxed);
    std::thread::sleep(std::time::Duration::from_millis(150));
    close_board();
}
// Manual "Reset Chip": reset + warm the emulated SID. The only path that resets the chip.
pub fn reset_chip() {
    RESET_CHIP.store(true, Ordering::Relaxed);
}

// DAC subthreshold leakage (residfp/Dac.h -- a local divergence from upstream reSIDfp). With it
// on a voice whose envelope reads 0 still passes its waveform at -42.5 dB (6581) / -49.1 dB
// (8580), so a silent voice hard-synced to an arpeggiating one plays that arpeggio faintly.
// Real: it is what the engine models, and it can be heard. But sidplayfp, VICE 3.7.1,
// JSIDPlay2, WebSid and Hermit's all render it silent.
//
// It follows the chip: measured on a real C64, a 6581R3's closed voice passes its waveform at
// -43.6 dB, as the model has it, and an 8580's not at the model's -49 dB (-70, no more than its
// oscillator leaves with no waveform selected at all). 0 = by the chip (on for the 6581), 1 =
// on, 2 = off: the Edit menu can force it.
static DAC_LEAKAGE: AtomicU8 = AtomicU8::new(0);

// The chip the preview emulates, from the loaded song's params.sid_model (1 = 6581, 2 = 8580).
// A song property, not a global preference: it is the same byte the exported .sid declares in
// its PSID header, so the editor and any player agree about which SID the tune is written for.
static SID_MODEL: AtomicU8 = AtomicU8::new(crate::song::SID_MODEL_8580);
pub fn set_sid_model(model: u8) {
    if SID_MODEL.swap(model, Ordering::Relaxed) != model {
        RESET_CHIP.store(true, Ordering::Relaxed);  // the audio SID rebuilds its tables there
        SCOPE_RESET.store(true, Ordering::Relaxed); // and the three scope SIDs at theirs
    }
}
pub fn sid_model() -> u8 {
    SID_MODEL.load(Ordering::Relaxed)
}

/// The loaded song's name, as `load_file` set it. It rides into an image as a label, so a still
/// run has to pass the same one or its image is not the one the editor packs.
pub fn song_name() -> String {
    SONG_NAME.lock().map(|g| g.clone()).unwrap_or_default()
}
/// 0 = by the chip, 1 = on, 2 = off.
pub fn set_dac_leakage_mode(mode: u8) {
    DAC_LEAKAGE.store(mode, Ordering::Relaxed);
    RESET_CHIP.store(true, Ordering::Relaxed);  // the audio SID rebuilds its DAC tables there
    SCOPE_RESET.store(true, Ordering::Relaxed); // and the three scope SIDs at theirs
}
pub fn dac_leakage_mode() -> u8 {
    DAC_LEAKAGE.load(Ordering::Relaxed)
}
/// Whether a chip of `model` (1 = 6581, 2 = 8580) leaks, under the mode.
pub fn leakage_for(model: u8) -> bool {
    match DAC_LEAKAGE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => model == crate::song::SID_MODEL_6581,
    }
}

// --- audition the export ------------------------------------------------------------------
// Off: the preview machine (`edpack3::Preview`) -- seek, live edit, the playhead. On: the
// exported .sid itself, through the PSID loader and its multispeed stub. The export is the
// preview's image (`pack3::export`), so the two sides play the same bytes and the toggle is a
// no-op by construction.
//
// Playback only while it is on, structurally: the packed walk has no seek, and its blob is
// not something the editor can mutate in place, so the transport, live edit, monitoring and
// the readbacks are inoperative and an edit is heard after re-toggling.
static PREVIEW_EMU: AtomicBool = AtomicBool::new(false);
// The packed .sid the audition toggle runs. Built off the audio thread -- packing walks
// the whole song and allocates -- and swapped in by the callback at a frame boundary.
static EMU_IMAGE: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static EMU_RELOAD: AtomicBool = AtomicBool::new(false);

/// Re-pack the loaded song for the export-audition toggle. Call after an edit; a no-op unless
/// the toggle is on. Returns the pack error rather than logging it, since a
/// song the packer rejects is exactly what the composer needs told.
///
/// The same image save_sid writes, deliberately: this toggle exists to audition the export,
/// so building it from a different player than the one exported would
/// make it audition something nobody ships.
pub fn rebuild_emu_image() -> Result<(), String> {
    let guard = SONG.lock().map_err(|_| "song lock poisoned".to_string())?;
    let song = guard.as_ref().ok_or("no song loaded")?;
    let img = pack3::export::build_sid(song, "preview", "SIDbase", None, None)?;
    *EMU_IMAGE.lock().map_err(|_| "emu image lock poisoned".to_string())? = Some(img);
    EMU_RELOAD.store(true, Ordering::Release);
    Ok(())
}

pub fn set_preview_emu(on: bool) -> Result<(), String> {
    if on {
        rebuild_emu_image()?;
    }
    PREVIEW_EMU.store(on, Ordering::Release);
    RESET_TICK.store(0, Ordering::Relaxed);
    RESET.store(true, Ordering::Relaxed); // rewind both engines so the two paths start alike
    Ok(())
}

pub fn preview_emu() -> bool {
    PREVIEW_EMU.load(Ordering::Relaxed)
}
// 0 = stopped, 1 = playing, 2 = paused.
pub fn transport() -> u8 {
    TRANSPORT.load(Ordering::Relaxed)
}

// Enable/disable per-voice scope capture (the panel is visible / hidden). Off by
// default so the 3 extra SIDs cost nothing until the UI asks for them.
pub fn scope_active(on: bool) {
    SCOPE_ACTIVE.store(on, Ordering::Relaxed);
    if on {
        SCOPE_RESET.store(true, Ordering::Relaxed); // start the scope SIDs clean
    }
}
// 1 = post-filter waveform view, 0 = raw oscillator view, 2 = envelope (display-only
// choice; the scope thread computes all three, this just selects which scope_data returns).
pub fn scope_mode(mode: u8) {
    SCOPE_MODE.store(mode, Ordering::Relaxed);
}
// Latest per-voice scope window (oldest -> newest) for the selected mode. Envelope is 0-255
// unsigned, scaled to the upper half of the i16 range so it reads as a level rising from the
// centre line rather than a bipolar waveform.
pub fn scope_data() -> Vec<Vec<i16>> {
    match SCOPE_MODE.load(Ordering::Relaxed) {
        0 => SCOPE_OSC.lock().unwrap().iter().map(|q| q.iter().copied().collect()).collect(),
        2 => SCOPE_ENV
            .lock()
            .unwrap()
            .iter()
            .map(|q| q.iter().map(|&e| (e as i16) * 128).collect())
            .collect(),
        _ => SCOPE_WAVE.lock().unwrap().iter().map(|q| q.iter().copied().collect()).collect(),
    }
}
// Per-voice envelope history (0-255, oldest -> newest) at ENV_SUBS samples per frame, and the
// current level. Preview-only: hardware exposes only ENV3 ($d41c), so this is a debug view.
pub fn env_data() -> Vec<Vec<u8>> {
    SCOPE_ENV.lock().unwrap().iter().map(|q| q.iter().copied().collect()).collect()
}
// Seconds each voice's level has stood unchanged, off the same history (so capped at its ~4 s).
// Held at sustain the level is the only thing a reading says and it says nothing about time;
// this is what lets a head travel the plateau instead of parking at the decay's end.
pub fn env_hold() -> [f32; 3] {
    let g = SCOPE_ENV.lock().unwrap();
    let hz = CLOCK_PAL as f32 / CYCLES_PER_FRAME as f32 * ENV_SUBS as f32;
    std::array::from_fn(|v| {
        let last = g[v].back().copied();
        g[v].iter().rev().take_while(|&&x| Some(x) == last).count() as f32 / hz
    })
}
// The chip's own ADSR state per voice (0 attack, 1 decay-sustain, 2 release). The level cannot
// say it: a gate-off mid-decay starts a release above the sustain level, which reads as decay.
pub fn env_state_now() -> [u8; 3] {
    *SCOPE_ENV_STATE.lock().unwrap()
}
pub fn env_now() -> [u8; 3] {
    let g = SCOPE_ENV.lock().unwrap();
    [
        g[0].back().copied().unwrap_or(0),
        g[1].back().copied().unwrap_or(0),
        g[2].back().copied().unwrap_or(0),
    ]
}

// Live pitch bend (a MIDI controller's wheel): the voices in `mask` sound `semitones` off what
// the player writes. Preview only -- the frequency writes are scaled on their way to the chip
// (`LiveBend`), so the player, the song and the export never see it.
static LIVE_BEND_MASK: AtomicU8 = AtomicU8::new(0);
static LIVE_BEND: AtomicU32 = AtomicU32::new(0);

pub fn set_live_bend(mask: u8, semitones: f32) {
    LIVE_BEND.store(semitones.to_bits(), Ordering::Relaxed);
    LIVE_BEND_MASK.store(mask & 0x07, Ordering::Relaxed);
    WHEEL_SEQ.fetch_add(1, Ordering::Release);
}

/// The count the next post on voice `v` takes (`landed`), or with `LAND_STICK` and `LAND_WHEEL` the
/// stick's and the wheel's next move. Asked under the keys' lock, before the post.
pub fn live_seq_next(v: usize) -> u32 {
    let c = match v {
        LAND_STICK => &STICK_SEQ,
        LAND_WHEEL => &WHEEL_SEQ,
        _ => &LIVE_SEQ[v.min(2)],
    };
    c.load(Ordering::Relaxed).wrapping_add(1)
}

fn publish_landing(row: usize, seq: u32, what: u8, at: u64, left: u32) {
    LANDED[row].publish(seq, what, at, left);
}

/// Where post `seq` on row `row` (a voice, `LAND_STICK` or `LAND_WHEEL`) landed: the output sample the
/// chip stood at, the cycles left of the frame under way there (0 where the next began there), and
/// what was applied (`LANDED_*`). The landing of the first drain that took it or a later post on the row,
/// which is where an overwritten post's successor sounded; None until one has, or once the ring has
/// gone round past it.
pub fn landed(row: usize, seq: u32) -> Option<(u64, u32, u8)> {
    LANDED[row.min(LAND_WHEEL)].find(seq)
}

// Scales the bent voices' frequency writes by 2^(semitones/12). The frequency is two registers,
// so a write to either byte sends both, bent from the player's own word; and a voice whose bend
// changed, or is held, gets its bent word at the frame's cycle 0, since a held note's frequency
// may not be written again. `pre` is the player's register file before the frame ran -- it
// includes the writes made between frames (a live note), which land on the same cycle 0.
struct LiveBend {
    applied: [f32; 3],
}

impl LiveBend {
    fn apply(&mut self, pre: &[u8; 0x19], writes: &[(u64, u8, u8)], base: u64, out: &mut Vec<(u64, u8, u8)>) {
        out.clear();
        let (mask, semis) = (LIVE_BEND_MASK.load(Ordering::Relaxed), f32::from_bits(LIVE_BEND.load(Ordering::Relaxed)));
        let ratio: [f32; 3] = std::array::from_fn(|v| if mask & (1 << v) != 0 && semis != 0.0 { (semis / 12.0).exp2() } else { 1.0 });
        let mut raw: [u16; 3] = std::array::from_fn(|v| u16::from_le_bytes([pre[v * 7], pre[v * 7 + 1]]));
        let bent = |w: u16, r: f32| (w as f32 * r).round().min(65535.0) as u16;
        for v in 0..3 {
            if ratio[v] != 1.0 || self.applied[v] != 1.0 {
                let [lo, hi] = bent(raw[v], ratio[v]).to_le_bytes();
                out.push((base, (v * 7) as u8, lo));
                out.push((base, (v * 7 + 1) as u8, hi));
            }
            self.applied[v] = ratio[v];
        }
        for &(c, r, val) in writes {
            let v = (r / 7) as usize;
            if r < 0x15 && r % 7 < 2 && ratio[v] != 1.0 {
                let mut b = raw[v].to_le_bytes();
                b[(r % 7) as usize] = val;
                raw[v] = u16::from_le_bytes(b);
                let [lo, hi] = bent(raw[v], ratio[v]).to_le_bytes();
                out.push((c, (v * 7) as u8, lo));
                out.push((c, (v * 7 + 1) as u8, hi));
            } else {
                out.push((c, r, val));
            }
        }
    }
}

// Set the per-voice silence mask (bit v = mute voice v). The editor derives it from the
// track Mute/Solo buttons; the audio callback applies it. Only the low 3 bits matter.
pub fn set_voice_mask(mask: u8) {
    VOICE_MASK.store(mask & 0x07, Ordering::Relaxed);
}
// Silence the device and nothing else: the callback still runs and clocks the engine -- the
// transport, live notes and every published readback are its work -- but writes zeros to the
// output. For a study of a device's own cadence that nobody needs to hear; a run that needs no
// device at all opens none (`set_no_device`).
static OUTPUT_SILENT: AtomicBool = AtomicBool::new(false);

pub fn set_output_silent(on: bool) {
    OUTPUT_SILENT.store(on, Ordering::Relaxed);
}

// The loudest sample of the last buffer the engine rendered, with everything mixed in (f32 bits):
// how a check sees the metronome reach the output, which no scope shows.
static OUT_PEAK: AtomicU32 = AtomicU32::new(0);

pub fn out_peak() -> f32 {
    f32::from_bits(OUT_PEAK.load(Ordering::Relaxed))
}

// Open no audio device at all: the engine runs on a clock of its own (`engine_clock`), so a run
// nobody hears -- a headless check, the editor under SIDBASE_SILENT -- shares no device with what
// else the machine is playing. Set before `start`, which opens the output.
static NO_DEVICE: AtomicBool = AtomicBool::new(false);

pub fn set_no_device(on: bool) {
    NO_DEVICE.store(on, Ordering::Relaxed);
}

pub fn voice_mask() -> u8 {
    VOICE_MASK.load(Ordering::Relaxed)
}

// Set the soloed instruments (bit i = instrument i soloed, 0 = solo off). Applies to the
// preview, which is the editing mode; the export-audition toggle plays the packed image, which
// carries no symbol table and so cannot say which instrument a voice is on.
pub fn set_instr_solo(mask: u64) {
    INSTR_SOLO.store(mask, Ordering::Relaxed);
}
pub fn instr_solo() -> u64 {
    INSTR_SOLO.load(Ordering::Relaxed)
}

// Set the muted instruments (bit i = instrument i muted, 0 = none), for the preview as the solo is.
pub fn set_instr_mute(mask: u64) {
    INSTR_MUTE.store(mask, Ordering::Relaxed);
}

pub fn instr_mute() -> u64 {
    INSTR_MUTE.load(Ordering::Relaxed)
}

// The extra silence bits one frame's instrument solo and mute ask for: with any instrument soloed,
// a voice sounding one outside the soloed set is suppressed for that frame; with none soloed, a
// voice sounding a muted one is. Its own function so the rule is testable away from the audio
// callback, and so the render path and the callback share one copy of it.
fn instr_silence(instr: [u8; 3], solo: u64, mute: u64) -> u8 {
    if solo == 0 && mute == 0 {
        return 0; // neither: the feature costs the mask nothing
    }
    let mut m = 0u8;
    for v in 0..3 {
        // An instrument index past 63 is in no set (the bitmasks are exactly NUM_INSTRUMENTS
        // wide): a voice on one is suppressed under a solo like any other non-soloed voice, and
        // no mute names it.
        let bit = if instr[v] < 64 { 1u64 << instr[v] } else { 0 };
        if if solo != 0 { solo & bit == 0 } else { mute & bit != 0 } {
            m |= 1 << v;
        }
    }
    m
}

// Live play-along: arm/disarm voices for keyboard monitoring (bit v = voice v armed).
// Nonzero keeps the engine rendering while stopped so held notes sound.
pub fn set_monitor_mask(mask: u8) {
    change_held(|| MONITOR_MASK.store(mask & 0x07, Ordering::Relaxed));
}
// Trigger a held note on a voice (audition the current global instrument). Applied at
// the next callback boundary; a following live_off releases it.
pub fn live_note(voice: usize, note: u8, instr: u8) {
    post_live(voice, note, instr, false);
}
fn post_live(voice: usize, note: u8, instr: u8, tie: bool) {
    if voice < 3 {
        let recorded = RECORDED.lock().map(|r| r.contains(&instr)).unwrap_or(true);
        // ...and while a take runs, where the transport is playing: the take's voices hold rather
        // than play (`set_rec_silence`), so an instrument only their own notes placed has no
        // record in that image -- and what a composer records with is very often exactly that
        // instrument. Without this the keys sound while stopped and nothing while recording. The
        // same holds while the song just plays.
        if !recorded {
            audition(instr);
        }
        post_mailbox(voice, note, instr, tie);
    }
}
fn post_mailbox(voice: usize, note: u8, instr: u8, tie: bool) {
    let seq = LIVE_SEQ[voice].fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    LIVE_NOTE_SEQ[voice].store(seq, Ordering::Relaxed);
    LIVE_NOTE[voice].store(((note as u16) << 8) | instr as u16, Ordering::Relaxed);
    LIVE_TIE[voice].store(tie, Ordering::Relaxed);
    LIVE_ON_LAST[voice].store(true, Ordering::Relaxed);
    LIVE_TRIG[voice].store(true, Ordering::Release);
}
/// The image rebuilt with `instr` in it if it has no record yet, so a key on it can be played from a
/// thread that may not rebuild (`live_note_ready`). The edit side only.
pub fn prepare_live(instr: u8) {
    if !RECORDED.lock().map(|r| r.contains(&instr)).unwrap_or(true) {
        audition(instr);
    }
}
/// What a live note on `voice` plays: an arpeggio over `cells` -- semitones from the note, the first
/// sixteen -- a step every `speed`+1 frames, or with None the note alone. Set before the note is
/// posted, which it then rides; set with `under` while the voice sounds a live arpeggio, the chord
/// changes under it with nothing struck again. Any thread: nothing here rebuilds the image.
pub fn set_live_arp(voice: usize, arp: Option<(&[i8], u8)>, under: bool) {
    if voice >= 3 {
        return;
    }
    let a = arp.map(|(c, spd)| {
        let mut cells = [0i8; pack3::LIVE_ARP_CELLS];
        let n = c.len().min(cells.len());
        cells[..n].copy_from_slice(&c[..n]);
        (cells, n as u8, spd)
    });
    let counted = a.is_some();
    if let Ok(mut g) = LIVE_ARP.lock() {
        g[voice] = a;
    }
    if under {
        if counted {
            let seq = LIVE_SEQ[voice].fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            LIVE_ARPSET_SEQ[voice].store(seq, Ordering::Relaxed);
        }
        LIVE_ARP_SET[voice].store(true, Ordering::Release);
    }
}

/// `live_note`, or `live_tie` where `tie`, from a thread that must not rebuild the image -- a MIDI
/// input's: false, and nothing posted, where the instrument has no record in it yet. Only the edit
/// side may give it one, which its own `live_note` does.
pub fn live_note_ready(voice: usize, note: u8, instr: u8, tie: bool) -> bool {
    if voice >= 3 || !RECORDED.lock().map(|r| r.contains(&instr)).unwrap_or(false) {
        return false;
    }
    post_mailbox(voice, note, instr, tie);
    true
}
// Tie the note sounding on a voice over to `note`, as a tied row would (`Preview::live_tie`). The
// drain plays it as a `live_note` where there is nothing to tie onto: the voice released, or an
// image with no tie in it.
pub fn live_tie(voice: usize, note: u8, instr: u8) {
    post_live(voice, note, instr, true);
}
// Which voices have play-along legato. A change restages when the image it applies to is up.
pub fn set_legato(mask: u8) {
    if LEGATO.swap(mask & 0x07, Ordering::Relaxed) != mask & 0x07 && STAGED_LIVE.load(Ordering::Relaxed) {
        restage();
        REPUSH.store(true, Ordering::Release);
    }
}
pub fn legato() -> u8 {
    LEGATO.load(Ordering::Relaxed)
}
// The vibrato stick going up or down: the voices a live note may be
// sounding take the preset, or go back to their instruments' own vibrato, at the next callback, and
// a key pressed while it is up starts with the preset. Heard where the image is a live one
// (`STAGED_LIVE`), which carries the stick's two rows. Whether it moved, which is a post.
pub fn set_stick(up: bool) -> bool {
    let moved = STICK_UP.swap(up, Ordering::Relaxed) != up;
    if moved {
        STICK_SEQ.fetch_add(1, Ordering::Relaxed);
        STICK_POST.store(if up { 1 } else { 2 }, Ordering::Release);
    }
    moved
}
pub fn stick() -> bool {
    STICK_UP.load(Ordering::Relaxed)
}
// The stick's preset, a Vibrato command's operands: p1 the leg | follows << 7, p2 the depth. A
// change restages the live image, so the next move plays it.
pub fn set_stick_vib(p1: u8, p2: u8) {
    let v = (p1 as u16) << 8 | p2 as u16;
    if STICK_VIB.swap(v, Ordering::Relaxed) != v && STAGED_LIVE.load(Ordering::Relaxed) {
        restage();
        REPUSH.store(true, Ordering::Release);
    }
}
pub fn stick_vib() -> [u8; 2] {
    let v = STICK_VIB.load(Ordering::Relaxed);
    [(v >> 8) as u8, v as u8]
}
// Whether the song has room for the stick's Vibrato. A song whose fused glides fill the vibrato
// pool's second page refuses one, so its live image goes without the stick -- and a take records
// the stick only where this returns true, or it would write the song a command that stops it
// playing.
pub fn stick_fits() -> bool {
    STICK_FITS.load(Ordering::Relaxed)
}
// How many frames late a take with Quantize off may put a note: the song's shortest tick, less one,
// less its longest gatetimer, capped at the seven a step's flags hold (`Packed::ndl_room`).
pub fn ndl_room() -> u8 {
    NDL_ROOM.load(Ordering::Relaxed)
}
// The cutoff commands on restarting notes whose move takes a jump past $00 or $ff, under the
// Cutoff Offset setting, in the song now staged.
pub fn cut_wraps() -> Vec<pack3::CutWrap> {
    CUT_WRAPS.lock().map(|g| g.clone()).unwrap_or_default()
}
// The calls a frame the song now staged plays at (the voices' and the lanes' rates).
pub fn staged_calls() -> u8 {
    STAGED_CALLS.load(Ordering::Relaxed)
}
// Rebuild the preview image with `instr` cut as if a note played it, so a live note can sound an
// instrument that is not placed yet. An instrument the packer refuses is dropped again, leaving
// the image and PREVIEW_ERR as they were: the song did not change, so neither may its verdict.
fn audition(instr: u8) {
    let before = PREVIEW_ERR.lock().map(|e| e.clone()).unwrap_or(None);
    if before.is_some() {
        return;
    }
    if let Ok(mut a) = AUDITION.lock() {
        a.push(instr);
    }
    restage();
    let refused = PREVIEW_ERR.lock().map(|e| e.is_some()).unwrap_or(false);
    if refused {
        if let Ok(mut a) = AUDITION.lock() {
            a.retain(|&i| i != instr);
        }
        restage(); // puts back the caps and the verdict the refused build replaced
        return;
    }
    REPUSH.store(true, Ordering::Release);
}

/// The instruments the last staged image cut a record for: what a live note can sound without a
/// rebuild. Wider than `placed_instruments` by the audition set -- and during a take that set
/// carries the silenced voices' own instruments, so a key pressed then needs no rebuild.
pub fn recorded_instruments() -> Vec<u8> {
    RECORDED.lock().map(|r| r.clone()).unwrap_or_default()
}

/// The instruments a note in the song plays, as of the last staged image. The others are cut
/// into no export, and the instrument list marks them so a composer can see what could go.
pub fn placed_instruments() -> Vec<u8> {
    PLACED.lock().map(|p| p.clone()).unwrap_or_default()
}

// Release a voice's live note (gate off; the instrument's release tail rings out).
pub fn live_off(voice: usize) {
    if voice < 3 {
        let seq = LIVE_SEQ[voice].fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        LIVE_OFF_SEQ[voice].store(seq, Ordering::Relaxed);
        LIVE_ON_LAST[voice].store(false, Ordering::Relaxed);
        LIVE_OFF[voice].store(true, Ordering::Release);
    }
}
// Per-voice output level (DC-removed peak / i16 full-scale, so ~0..1) from the post-
// filter per-voice scope buffer -- for the timeline's track meters. Reads SCOPE_WAVE
// regardless of the display scope_mode, so it tracks the audible envelope, not the raw
// oscillator. Needs scope rendering active (scope_active(true)).
pub fn voice_levels() -> [f32; 3] {
    let mut out = [0.0f32; 3];
    if let Ok(g) = SCOPE_WAVE.lock() {
        for (v, o) in out.iter_mut().enumerate() {
            let buf = &g[v];
            if buf.is_empty() {
                continue;
            }
            let mean: f32 = buf.iter().map(|&s| s as f32).sum::<f32>() / buf.len() as f32;
            let peak = buf.iter().map(|&s| (s as f32 - mean).abs()).fold(0.0, f32::max);
            *o = peak / 32768.0;
        }
    }
    out
}
// Each voice's level per frequency band (`spectrum::bands`), from its own output after the
// filter. The transforms run here, outside the lock the scope thread pushes under.
pub fn voice_spectrum(bands: usize) -> [Vec<f32>; 3] {
    spectrum_pcm().map(|p| spectrum::bands(&p, bands))
}
pub fn voice_curves(points: usize, tilt: f32, smooth: f32, span: (f32, f32)) -> [Vec<f32>; 3] {
    spectrum_pcm().map(|p| spectrum::curve(&p, points, tilt, smooth, span))
}
fn spectrum_pcm() -> [Vec<i16>; 3] {
    let g = SPECTRUM_PCM.lock().unwrap();
    std::array::from_fn(|v| g[v].iter().copied().collect())
}
// Enable/disable the combined main-output capture (the view is expanded / collapsed).
pub fn main_scope_active(on: bool) {
    MAIN_SCOPE_ACTIVE.store(on, Ordering::Relaxed);
}
// Rolling main-output envelope (interleaved min,max oldest -> newest), the produced-bin count
// read under the ring lock so it stays consistent with the bins, and where the output stands now
// in the same bins (`VIEW_CLOCK`) -- never past the newest one the ring holds, and `produced`
// itself until a callback has published.
pub fn main_scope_data() -> (Vec<i16>, u64, f64) {
    let (flat, produced) = {
        let q = MAIN_SCOPE.lock().unwrap();
        let produced = MAIN_PRODUCED.load(Ordering::Relaxed);
        let mut flat = Vec::with_capacity(q.len() * 2);
        for &(lo, hi) in q.iter() {
            flat.push(lo);
            flat.push(hi);
        }
        (flat, produced)
    };
    let head = {
        let c = VIEW_CLOCK.lock().unwrap();
        c.sample_at(std::time::Instant::now()).map(|s| c.bins - (c.s1 as f64 - s) / c.decim)
    };
    (flat, produced, head.map_or(produced as f64, |h| h.min(produced as f64)))
}

// Read the live song (arrangement view, sequences, ...). None if no song loaded.
pub fn with_song<R>(f: impl FnOnce(&Song) -> R) -> Option<R> {
    SONG.lock().unwrap().as_ref().map(f)
}
// Mutate the live song without re-pushing (model-only changes, e.g. clip name).
pub fn with_song_mut<R>(f: impl FnOnce(&mut Song) -> R) -> Option<R> {
    end_try_out_for_edit();
    SONG.lock().unwrap().as_mut().map(f)
}

// Replace the song with a fresh project (File > New): empty, with the init sound on instrument 0.
pub fn new_song() {
    new_song_as(Song::new_project());
}

/// `new_song` with the song File > New made of `new_project` -- in the editor, the tempo and meter
/// its New song window set -- as the history's first step.
pub fn new_song_as(song: Song) {
    set_song_ui(None);
    *SONG_IMPORT.lock().unwrap() = None;
    set_sid_model(song.params.sid_model); // the preview emulates the song's own chip
    TRYOUT_BASE.lock().unwrap().take(); // a try-out of the song this one replaces
    *HISTORY.lock().unwrap() = Some(History::new(song.clone(), "New"));
    *SONG.lock().unwrap() = Some(song);
    restage();
    heard_forget();
    TRANSPORT.store(0, Ordering::Relaxed);
    RASTER_CLEAR.store(true, Ordering::Relaxed); // the last song's cost is not this one's
    RELOAD.store(true, Ordering::Release);
    // No image for the new song = nothing for the machine to adopt, so it goes rather than plays
    // on. Raised here and not in `stage_image`, because the same failure during an edit means
    // the opposite: hold what is sounding.
    PREVIEW_DROP.store(preview_error().is_some(), Ordering::Release);
    if preview_emu() {
        let _ = rebuild_emu_image(); // the export-audition toggle runs a packed snapshot
    }
}
// Replace the song from a parsed project file; applied at the audio callback boundary
// (RELOAD) so re-pushing never races playback. Lands stopped at the new song's start.
pub fn load_save(save: SaveFile) {
    let song = Song::from_save(save);
    set_sid_model(song.params.sid_model); // the preview emulates the song's own chip
    TRYOUT_BASE.lock().unwrap().take(); // a try-out of the song this one replaces
    *HISTORY.lock().unwrap() = Some(History::new(song.clone(), "Load"));
    *SONG.lock().unwrap() = Some(song);
    restage();
    heard_forget();
    TRANSPORT.store(0, Ordering::Relaxed);
    RASTER_CLEAR.store(true, Ordering::Relaxed); // the last song's cost is not this one's
    RELOAD.store(true, Ordering::Release);
    // No image for the new song = nothing for the machine to adopt, so it goes rather than plays
    // on. Raised here and not in `stage_image`, because the same failure during an edit means
    // the opposite: hold what is sounding.
    PREVIEW_DROP.store(preview_error().is_some(), Ordering::Release);
    if preview_emu() {
        let _ = rebuild_emu_image(); // the export-audition toggle runs a packed snapshot
    }
}

// Read a saved project file (the human-readable JSON from SaveFile::to_pretty) off
// disk and load it. Err(reason) on any I/O or parse failure so the caller can surface it.
pub fn load_file(path: &std::path::Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    load_str(&text, &name)
}

/// `load_file` from text already in hand, which is what File->Import has: the importers build a
/// SaveFile in memory and there is no file to read it back from. Same checked door -- a song a
/// person is about to edit goes through the version check and the origin migration either way.
pub fn load_str(text: &str, name: &str) -> Result<(), String> {
    {
    let save: SaveFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
    // The checked door. Every other from_save caller loads material of known version; this is
    // the one that opens a file a person chose, which is where a silent misread costs them the
    // song they then save back over it.
    save.check_version()?;
    // The origin, migrated where the raw text is (see `with_origin`).
    let save = with_origin(save, text);
    if let Ok(mut g) = SONG_NAME.lock() {
        *g = name.to_string();
    }
    set_song_ui(save.ui.clone());
    *SONG_IMPORT.lock().unwrap() = save.import.clone();
    load_save(save);
    Ok(())
    }
}

/// The song as the file at `path` holds it, through `load_str`'s door, in place of the open one as
/// a step of its history -- an undo takes the changes back -- re-seated where the transport stands,
/// as an undo is. The step is the song as saved.
pub fn revert_file(path: &std::path::Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let save: SaveFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    save.check_version()?;
    let save = with_origin(save, &text);
    set_song_ui(save.ui.clone());
    *SONG_IMPORT.lock().unwrap() = save.import.clone();
    let song = Song::from_save(save);
    set_sid_model(song.params.sid_model);
    if let Some(h) = HISTORY.lock().unwrap().as_mut() {
        h.record(song.clone(), "Revert to latest save");
        h.mark_saved();
    }
    restore(Some(song));
    Ok(())
}

/// What a song file holds, read through Open's own door but kept apart from the song in the editor,
/// for a file window to say before the file is opened.
#[derive(Clone, Debug, Default)]
pub struct FileInfo {
    pub title: String,
    pub author: String,
    pub released: String,
    pub origin: u8,
    pub model: u8,
    /// its starting tempo, in quarter notes a minute
    pub bpm: f64,
    /// how long it plays to its last clip's end, where it packs
    pub seconds: Option<f64>,
    /// its instruments' names in slot order, an unnamed one empty
    pub instruments: Vec<String>,
}

/// `FileInfo` for a song file's text. Packs the song to time it, so it is for a thread of its own.
pub fn file_info(text: &str) -> Result<FileInfo, String> {
    let save: SaveFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
    save.check_version()?;
    let song = Song::from_save(with_origin(save, text));
    let end = song.clips_end();
    let seconds = preview_for(&song).ok().and_then(|mut m| {
        let calls = *m.tick_calls(end).get(end as usize)?;
        Some(calls as f64 / m.img.packed.tempo_calls() as f64 * PAL_FRAME as f64 / CLOCK_PAL)
    });
    let p = &song.params;
    Ok(FileInfo {
        title: song.export.title.clone(),
        author: song.export.author.clone(),
        released: song.export.released.clone(),
        origin: p.origin,
        model: p.sid_model,
        bpm: tempo::Tempo::of(p).bpm(render::quarter_ticks(p)),
        seconds,
        instruments: song.names.clone(),
    })
}

// A song file heard from a file window before it is opened: read, packed and rendered from a machine
// of its own on a thread of its own, into a queue the audio callback plays in place of the open
// song, which `file_play` pauses if it played and nothing else touches. The run playing is the one
// whose number `FilePlay::run` holds; any other ends at its next look. The callback's side is
// FILE_PLAY_ON, which only a run starting (to 1) and `file_play_stop` (1 to 2) set, under the lock,
// and the callback ends (2 to 0) once its fade is out.
struct FilePlay {
    path: Option<std::path::PathBuf>,
    run: u32,
    failed: Option<(std::path::PathBuf, String)>,
}
static FILE_PLAY: Mutex<FilePlay> = Mutex::new(FilePlay { path: None, run: 0, failed: None });
static FILE_PLAY_ON: AtomicU8 = AtomicU8::new(0);
static FILE_PLAY_Q: Mutex<VecDeque<i16>> = Mutex::new(VecDeque::new());

/// Play the song file at `path` from its start, in place of the open song, which pauses if it
/// played. Where it cannot -- unreadable, refused by the packer -- `file_play_state` says why.
pub fn file_play(path: std::path::PathBuf) {
    if TRANSPORT.load(Ordering::Relaxed) == 1 {
        pause();
    }
    let run = {
        let mut f = FILE_PLAY.lock().unwrap();
        f.run = f.run.wrapping_add(1);
        (f.path, f.failed) = (Some(path.clone()), None);
        f.run
    };
    std::thread::spawn(move || file_play_run(path, run));
}

/// Stop a file playing, fading it out, the output going back to the open song.
pub fn file_play_stop() {
    let mut f = FILE_PLAY.lock().unwrap();
    f.run = f.run.wrapping_add(1);
    f.path = None;
    let _ = FILE_PLAY_ON.compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire);
}

/// The file playing, or starting to, and the last that could not play with the reason.
pub fn file_play_state() -> (Option<std::path::PathBuf>, Option<(std::path::PathBuf, String)>) {
    let f = FILE_PLAY.lock().unwrap();
    (f.path.clone(), f.failed.clone())
}

fn file_play_run(path: std::path::PathBuf, run: u32) {
    let built = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| {
        let save: SaveFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        save.check_version()?;
        let song = Song::from_save(with_origin(save, &text));
        preview_for(&song).map(|m| (song.params.sid_model, m))
    });
    let (model, mut m) = match built {
        Ok(b) => b,
        Err(why) => {
            let mut f = FILE_PLAY.lock().unwrap();
            if f.run == run {
                (f.path, f.failed) = (None, Some((path, why)));
            }
            return;
        }
    };
    // the chip set up as the live path's and an offline render's are
    let rate = OUT_RATE.load(Ordering::Relaxed).max(8000);
    let mut sid = Sid::new();
    sid.set_model(model);
    sid.set_sampling(CLOCK_PAL, rate);
    let mut tmp = [0i16; 4096];
    let max_cycles = ((tmp.len() as u64 - 2) * CLOCK_PAL as u64 / rate as u64) as u32;
    warmup_chip(&mut sid, max_cycles);
    let mut shadow = [0u8; 25];
    push_writes(&mut sid, &m.bus.writes, &mut shadow);
    {
        let f = FILE_PLAY.lock().unwrap();
        if f.run != run {
            return;
        }
        FILE_PLAY_Q.lock().unwrap().clear();
        FILE_PLAY_ON.store(1, Ordering::Release);
    }
    // a quarter of a second ahead of the callback, a frame at a time
    let ahead = rate as usize / 4;
    let (mut keys, mut masks, mut out) = (Vec::new(), Vec::new(), Vec::new());
    while FILE_PLAY.lock().unwrap().run == run {
        if FILE_PLAY_Q.lock().unwrap().len() >= ahead {
            std::thread::sleep(std::time::Duration::from_millis(5));
            continue;
        }
        play_keyed(&mut m, &mut keys, |_| {});
        call_masks(&keys, 0, 0, 0, &mut masks);
        out.clear();
        render_writes_keyed(&mut sid, &m.bus.writes, m.frame_base(), CYCLES_PER_FRAME, &mut tmp, max_cycles, &masks, &mut shadow,
                            |s| out.extend_from_slice(s));
        FILE_PLAY_Q.lock().unwrap().extend(out.iter().copied());
    }
}

// Write the live song to `path` as the human-readable JSON project form (File > Save/Save As),
// with the editor's `ui` value (`set_song_ui`) in its field.
pub fn save_file(path: &std::path::Path) -> Result<(), String> {
    let (ui, import) = (song_ui(), song_import());
    let text = with_song(|s| file_text(s, ui, import)).ok_or("no song loaded")?;
    std::fs::write(path, text).map_err(|e| e.to_string())?;
    mark_saved(); // the on-disk file now matches the current undo state -> clears the dirty "*"
    Ok(())
}

/// The project file's text for `song`, with the editor's `ui` value and the import record in their
/// fields: what `save_file` writes, and the copy the editor keeps against a crash (its recover.rs),
/// which takes a clone of the song and does this off the UI thread.
pub fn file_text(song: &Song, ui: Option<serde_json::Value>, import: Option<import::Record>) -> String {
    let mut save = song.to_save();
    save.ui = ui;
    save.import = import;
    save.to_pretty()
}

// ---- undo / redo -------------------------------------------------------------

// Restore a snapshot into the live song at the callback boundary, re-seated on the transport's
// tick by a seamless REPUSH, as an edit is (`edit_repush`) -- playing, paused or stopped. A RELOAD
// would init a fresh machine at tick 0, so a Play after an undo would start from the song's start
// wherever the song had stood.
fn restore(snapshot: Option<Song>) -> bool {
    let Some(s) = snapshot else { return false };
    TRYOUT_BASE.lock().unwrap().take(); // the restored song replaces the try-out's base too
    let mut guard = SONG.lock().unwrap();
    // The transport's own tick is the re-seat target, and it is the same number in both
    // songs -- an edit changes what plays at tick T, never which tick the transport is on.
    // So nothing maps the outgoing song's per-voice positions into the incoming song's
    // seats: a (clip, step) pair is what an edit can move out from under the playhead, and a
    // tick is not.
    SEEK_TICK.store(PLAY_TICK.load(Ordering::Relaxed), Ordering::Relaxed);
    RESEAT_PENDING.store(true, Ordering::Release); // gate playhead() onto SEEK_TICK until re-seated
    *guard = Some(s);
    drop(guard);
    restage();
    REPUSH.store(true, Ordering::Release);
    true
}

// Whether the song differs from the on-disk file (drives the title's "*"). Compares the live undo
// cursor to the last saved point, so undo/redo back to a saved state clears it -- unlike can_undo.
pub fn dirty() -> bool {
    HISTORY.lock().unwrap().as_ref().map_or(false, |h| h.is_dirty())
}

// Record the current undo state as matching disk (call right after a successful save).
pub fn mark_saved() {
    if let Some(h) = HISTORY.lock().unwrap().as_mut() {
        h.mark_saved();
    }
}

// The steps the undo history has taken -- an edit, an undo, a redo, a jump -- counted again from 0 by
// a new or opened song's: the editor writes its copy against a crash on a step.
pub fn history_steps() -> u64 {
    HISTORY.lock().unwrap().as_ref().map_or(0, |h| h.steps())
}

// Record that no file holds the song as it stands: a song the editor restored from the copy it kept
// against a crash, which a load otherwise opens as matching its file.
pub fn mark_unsaved() {
    if let Some(h) = HISTORY.lock().unwrap().as_mut() {
        h.mark_unsaved();
    }
}

// Move the undo cursor with `step` and put back the song it lands on -- unless every step it crossed
// changed no song (a key bound on the editor's Input tab), which leaves the song standing as it is.
fn history_move(step: impl FnOnce(&mut History<Song>) -> Option<Song>) -> bool {
    let (snap, same) = {
        let mut g = HISTORY.lock().unwrap();
        let Some(h) = g.as_mut() else { return false };
        let from = h.cursor();
        let snap = step(h);
        (snap, h.same_state(from, h.cursor()))
    };
    if same {
        snap.is_some()
    } else {
        restore(snap)
    }
}

pub fn undo() -> bool {
    history_move(|h| h.undo())
}
pub fn redo() -> bool {
    history_move(|h| h.redo())
}
// Jump to an absolute history index (the history-window click target).
pub fn history_jump(index: usize) -> bool {
    history_move(|h| h.jump(index))
}
// Back to the step the history last left, and on the next call forward again: the A/B (Ctrl+B).
pub fn history_flip() -> bool {
    history_move(|h| h.flip())
}
// The step `history_flip` goes to, for the history window's mark.
pub fn history_back() -> Option<usize> {
    HISTORY.lock().unwrap().as_ref().and_then(|h| h.back())
}
pub fn can_undo() -> bool {
    HISTORY.lock().unwrap().as_ref().map_or(false, |h| h.can_undo())
}
pub fn can_redo() -> bool {
    HISTORY.lock().unwrap().as_ref().map_or(false, |h| h.can_redo())
}
// The id of the state the undo cursor stands on, unique across every song's history: what the
// editor keeps the clip editor's selection for a step by.
pub fn history_id() -> u64 {
    HISTORY.lock().unwrap().as_ref().map_or(0, |h| h.id())
}
// Descriptions (oldest -> newest) + the current cursor, for the history view.
pub fn history() -> (Vec<String>, usize) {
    HISTORY.lock().unwrap().as_ref().map_or((Vec::new(), 0), |h| (h.descriptions(), h.cursor()))
}

/// Record a step that changes no song (a key bound on the editor's Input tab is an undo step),
/// carrying `extra` for the editor to read back as the cursor moves
/// (`history_extras`); the song stays as saved as it was.
pub fn commit_extra(desc: impl Into<String>, extra: String) {
    end_try_out_for_edit();
    let snapshot = SONG.lock().unwrap().as_ref().cloned();
    if let Some(s) = snapshot {
        if let Some(h) = HISTORY.lock().unwrap().as_mut() {
            h.record_extra(s, desc, extra);
        }
    }
}

/// Each step's extra (oldest -> newest), and the cursor.
pub fn history_extras() -> (Vec<Option<String>>, usize) {
    HISTORY.lock().unwrap().as_ref().map_or((Vec::new(), 0), |h| (h.extras(), h.cursor()))
}

// Jump playback to an absolute timeline tick, stored for the audio thread to apply at a
// callback boundary, where `Preview::jump` seats each voice. Pair with play() for "play from
// tick N".
pub fn seek(tick: u32) {
    end_stretch();
    if TRANSPORT.load(Ordering::Relaxed) == 1 {
        let there = there_at(tick);
        *THERE.lock().unwrap() = there;
    } else {
        JUMPED.store(true, Ordering::Release);
    }
    // a rewind still waiting for its fade would put the machine back where it was sent before this
    if RESET.load(Ordering::Relaxed) {
        RESET_TICK.store(tick, Ordering::Relaxed);
    }
    SEEK_TICK.store(tick, Ordering::Relaxed);
    SEEK_REQ.store(true, Ordering::Release);
}

// Write the DAW timeline loop range + engaged flag into the live song (persisted on save). The
// loop reaches the transport via refresh_cycle, not here. Pair with commit() for one undo step.
pub fn set_loop(a: u32, r: u32, b: u32, on: bool) {
    end_try_out_for_edit();
    if let Some(s) = SONG.lock().unwrap().as_mut() {
        s.loop_a = a;
        s.loop_r = r;
        s.loop_b = b;
        s.loop_on = on;
    }
}

// The current loop: (start, loop-back, end, engaged). For the timeline overlay + the synced seek.
pub fn loop_range() -> (u32, u32, u32, bool) {
    SONG.lock().unwrap().as_ref().map_or((0, 0, 16, false), |s| (s.loop_a, s.loop_r, s.loop_b, s.loop_on))
}

/// Write the record range (`Song::rec_range`) into the live song, as `set_loop` does the loop's
/// points; None, or an empty one, takes it off. Pair with commit() for one undo step.
pub fn set_rec_range(range: Option<(u32, u32)>) {
    end_try_out_for_edit();
    if let Some(s) = SONG.lock().unwrap().as_mut() {
        s.rec_range = range.filter(|&(a, b)| a < b);
        // a take waiting for the range's start waits for the new one, or starts where the song is:
        // a range's start set by a MIDI button as the song plays up to the old one
        if PUNCH_AT.load(Ordering::Relaxed) > 0 {
            PUNCH_AT.store(punch_for(s, standing_tick()), Ordering::Relaxed);
        }
    }
}

/// The record range, (start, end) in ticks, where one is set.
pub fn rec_range() -> Option<(u32, u32)> {
    SONG.lock().unwrap().as_ref().and_then(|s| s.rec_range)
}

// Recompute the transport's loop ticks from the song (the start loop_a, the loop-back loop_r and
// the end loop_b) and raise CYCLE_DIRTY so the audio thread takes them up. Call whenever the loop
// or the arrangement changes; cheap (once per UI frame is fine). loop_b is the exclusive end -- a
// tick locator only. It moves the run-on
// (`RUN_TO`) too, which a take's progress moves as well, and that restages, once a 255-step clip.
pub fn refresh_cycle() {
    let run = match SONG.lock().unwrap().as_ref() {
        Some(s) => {
            // a clip played round and round loops its own stretch, the song's loop left as it is
            let (a, r, b, on) = match stretch() {
                Some((a, b)) => (a, a, b, true),
                None => (s.loop_a, s.loop_r, s.loop_b, s.loop_on),
            };
            CYCLE_END_TICK.store(b, Ordering::Relaxed);
            CYCLE_BACK_TICK.store(r, Ordering::Relaxed);
            CYCLE_START_TICK.store(a, Ordering::Relaxed);
            // guard a degenerate loop (empty range or start past the end)
            CYCLE_ON.store(on && r < b && a < b, Ordering::Relaxed);
            CYCLE_DIRTY.store(true, Ordering::Release);
            (run_to_wanted(s), s.voices_together())
        }
        None => return,
    };
    // where the preview runs on to moved, or whether its voices go together: the image is built
    // again, re-seated where the transport is
    let (run, together) = run;
    if RUN_TO.swap(run, Ordering::Relaxed) != run || STAGED_TOGETHER.load(Ordering::Relaxed) != together {
        restage();
        REPUSH.store(true, Ordering::Release);
    }
}

// Each voice's current playhead: (clip index, -1 = gap), (step within clip),
// (absolute tick). Computed from the engine cursors + the live song.
pub fn playhead() -> ([i32; 3], [u16; 3], [u32; 3]) {
    // While a re-push is in flight, PLAY_TICK is still the pre-edit machine's but SONG is the
    // post-edit layout -- read the committed re-seat target (SEEK_TICK, where the machine will
    // land) instead so the playhead does not flick to a stale position for a frame.
    let at = if RESEAT_PENDING.load(Ordering::Acquire) {
        SEEK_TICK.load(Ordering::Acquire)
    } else if COUNTING.load(Ordering::Relaxed) {
        // A count-in holds the song where the take starts, which no frame has played yet, and the seek
        // seating it there may not have reached the machine: PLAY_TICK names where it stood before, and
        // the head would go back there
        standing_tick()
    } else {
        PLAY_TICK.load(Ordering::Relaxed)
    };
    playhead_at(at)
}

// Where the transport stands while no frame plays: a seek or a rewind may not have reached the machine
// yet.
fn standing_tick() -> u32 {
    if SEEK_REQ.load(Ordering::Acquire) {
        SEEK_TICK.load(Ordering::Acquire)
    } else if RESET.load(Ordering::Relaxed) {
        RESET_TICK.load(Ordering::Relaxed)
    } else {
        MACHINE_TICK.load(Ordering::Relaxed)
    }
}

/// `playhead` for a view about to paint: the tick of the output sample being written now (see
/// `VIEW_CLOCK`), so the rows move on the song's own grid instead of in audio-buffer bursts.
/// `playhead`'s answer until a callback has published, which is every headless run.
pub fn view_playhead() -> ([i32; 3], [u16; 3], [u32; 3]) {
    // a count-in's frames walk no song, so the clock still holds the frames before it
    if COUNTING.load(Ordering::Relaxed) {
        return playhead();
    }
    // ...and until a buffer has carried a seek or a rewind out, the clock's frames and the machine's tick
    // are from before it: a Play in the frame of the seek (F1 from a pause) would draw the old place again
    if SEEK_REQ.load(Ordering::Acquire) || RESET.load(Ordering::Relaxed) {
        return playhead_at(standing_tick());
    }
    let at = {
        let c = VIEW_CLOCK.lock().unwrap();
        c.sample_at(std::time::Instant::now()).and_then(|s| c.tick_at(s))
    };
    match at {
        // Never past the re-seat target while one is pending, which is `playhead`'s guarantee.
        Some(t) if RESEAT_PENDING.load(Ordering::Acquire) => playhead_at(t.min(SEEK_TICK.load(Ordering::Acquire))),
        Some(t) => playhead_at(t),
        None => playhead(),
    }
}

fn playhead_at(at: u32) -> ([i32; 3], [u16; 3], [u32; 3]) {
    // One number, and the model turns it into three seats. The engine holds a byte offset into a
    // prefix-coded stream plus in-flight state, which is not a coordinate a view can speak; the
    // song's own `seek_map` says where tick `at` falls in each voice's orderlist, and the packer's
    // index and the engine's position bytes are two renderings of that orderlist that agree at
    // every tick.
    let mut clip = [-1i32; 3];
    let mut step = [0u16; 3];
    let mut tick = [0u32; 3];
    // ...the image's own geometry where it is not the song's: a take's held voices, the run-on
    if let Some(map) = VIEW_MAP.lock().unwrap().as_ref() {
        for v in 0..3 {
            (clip[v], step[v], tick[v]) = view_at(map, v, at);
        }
        return (clip, step, tick);
    }
    if let Some(song) = SONG.lock().unwrap().as_ref() {
        // Wrapped, not clamped. `seek_map` answers "where would a seek to `at` land", and past the
        // last tick that is the last tick -- right for a seek target and wrong for a cursor, since
        // the player wraps each voice's orderlist at its own end while this host counter free-runs.
        // Clamped, the playhead would freeze at the end of every song.
        let m = song.seek_map_wrapped(at);
        for v in 0..3 {
            let (c, t) = song.playhead_map(v, m[v].0, m[v].1);
            clip[v] = c;
            step[v] = m[v].1;
            tick[v] = t;
        }
    }
    (clip, step, tick)
}

// Per-voice (current instrument, [pitch, wave, pulse, filt] lane cursors) for the
// instrument-editor lane playhead overlay. Live engine state, published each player frame.
// Per voice: (curve cursor, frames left in its row) for the curve `slot` walks. Feed both to
// `song::curve_frame_at` for the exact frame a voice is playing of a curve program. The slot
// picks the walker, not just the data: the pulse, the cutoff and the vibrato have a cursor each.
/// Per voice, slot 2 (pulse): the curve cursor as a byte offset from its own program's first byte,
/// and the frames left on the row it names. Both are what `song::curve_frame_at` takes; the offset
/// is not the shared pool's coordinate (that is `lane_playheads_raw`) and not an authored row.
/// Slots 3 (cutoff) and `VIB_SLOT`: the authored row and the frames into it, `NO_CURVE_ROW` where
/// the head names none -- the frame is `curve_row_spans(rows)[row].1 + into`, because neither
/// program is laid out the way `curve_frame_at` reads a byte offset.
pub fn curve_playhead(slot: usize) -> ([u8; 3], [u8; 3]) {
    let l3 = |a: &[AtomicU8; 3]| [a[0].load(Ordering::Relaxed), a[1].load(Ordering::Relaxed), a[2].load(Ordering::Relaxed)];
    (l3(&PLAY_CURVE[slot]), l3(&PLAY_CLEFT[slot]))
}

/// Per voice, the song lane (an index into `Song::lanes`) the curve walker of `slot` is in -- the
/// pulse, the cutoff or the vibrato -- None where it is in bytes the packer made or in nothing. The
/// cutoff's is the one walker's, on every voice, and stands while that walker is parked or in the
/// packer's bytes: the program it last walked, None until it has walked one.
pub fn curve_src(slot: usize) -> [Option<u16>; 3] {
    std::array::from_fn(|v| Some(PLAY_CURVE_SRC[slot][v].load(Ordering::Relaxed)).filter(|&l| l != u16::MAX))
}

/// The same cursors as `lane_playheads`, but as absolute rows in the shared flat tables --
/// the coordinate the Retro table view draws and the one a packed jump names.
pub fn lane_playheads_raw() -> [[u8; 3]; song::LANE_SLOTS] {
    let load3 = |a: &[AtomicU8; 3]| [a[0].load(Ordering::Relaxed), a[1].load(Ordering::Relaxed), a[2].load(Ordering::Relaxed)];
    std::array::from_fn(|s| load3(&PLAY_LANE_RAW[s]))
}

/// Per voice, whether this slot's walker is walking the coordinate `lane_playheads` /
/// `curve_playhead` publishes for it, holding parked on the last row it walked, or not running at
/// all. A coordinate alone cannot say which: a parked cursor is 0 and row 0 is a row like any
/// other, which is the confusion this answers (`Head`).
pub fn lane_head(slot: usize) -> [Head; 3] {
    let b = PLAY_HEAD[slot].load(Ordering::Relaxed);
    std::array::from_fn(|v| match (b >> (v * 2)) & 3 {
        1 => Head::Walking,
        2 => Head::Parked,
        _ => Head::Idle,
    })
}

/// LANE_SLOTS wide, not 4: the lane view indexes this by `sel_lane`, which reaches 4 (the
/// vibrato slot) and 5 (the arp's tab) -- a short array here is an
/// out-of-bounds index the moment either is opened on a lane the curve branch does not claim.
pub fn lane_playheads() -> ([u8; 3], [[u8; 3]; song::LANE_SLOTS]) {
    let load3 = |a: &[AtomicU8; 3]| [a[0].load(Ordering::Relaxed), a[1].load(Ordering::Relaxed), a[2].load(Ordering::Relaxed)];
    (load3(&PLAY_INSTR), std::array::from_fn(|s| load3(&PLAY_LANE[s])))
}

/// The note each voice is sounding, 1 = C-0 as the song stores it, 0 for a voice the engine is
/// not stepping; under an arpeggio, the note of the step it is on (`VoiceRead::sounding`).
/// Published beside `lane_playheads`, and stale the same way outside the liveness
/// window (playing, or armed for play-along), so it is read under the same guard.
pub fn notes_now() -> [u8; 3] {
    std::array::from_fn(|v| PLAY_NOTE[v].load(Ordering::Relaxed))
}

// Snapshot of the live SID register file as the player last left it -- the registers that reach
// reSIDfp, including the ones the per-frame flush does not cover ($d415-$d418). Published by the
// audio callback each frame (the emulated chip is write-only, so this is a shadow, which is also
// the only honest form: a register the player never wrote has no value to report).
pub fn regs_now() -> [u8; 0x19] {
    let mut r = [0u8; 0x19];
    for (i, b) in r.iter_mut().enumerate() {
        *b = PLAY_REGS[i].load(Ordering::Relaxed);
    }
    r
}

// Fold one played frame's player cost in. Audio thread only; the four stores are independent
// (a reader can catch a new max against an older sum), which is a frame of skew on a readout
// that repaints at 60 Hz and never a wrong number -- not worth a lock on the callback.
fn publish_raster(cycles: u32) {
    // A new stretch begins with this frame. Emptied first, so a reader between these stores sees
    // no numbers for a moment rather than an old sum over a new count.
    if RASTER_FRESH.swap(false, Ordering::Relaxed) {
        raster_reset();
    }
    if RASTER_HOLD_FRESH.swap(false, Ordering::Relaxed) {
        RASTER_HOLD.store(0, Ordering::Relaxed);
    }
    RASTER_HOLD.fetch_max(cycles, Ordering::Relaxed);
    RASTER_NOW.store(cycles, Ordering::Relaxed);
    RASTER_MIN.fetch_min(cycles, Ordering::Relaxed);
    RASTER_MAX.fetch_max(cycles, Ordering::Relaxed);
    RASTER_SUM.fetch_add(cycles as u64, Ordering::Relaxed);
    let n = RASTER_N.load(Ordering::Relaxed);
    RASTER_HIST[n as usize % RASTER_RING].store(cycles, Ordering::Relaxed);
    RASTER_N.store(n + 1, Ordering::Relaxed);
}

// Clear the rasterline accumulators. Called by the audio thread -- as a new stretch's first frame
// is published, and when a song is replaced -- rather than by `play()`/`seek()` or the song's
// loading themselves: a callback that read TRANSPORT before the store is still in flight and would
// publish one more frame after a UI-thread clear. Clearing where the counting happens makes the
// order the thread's own.
fn raster_reset() {
    RASTER_NOW.store(0, Ordering::Relaxed);
    RASTER_MIN.store(u32::MAX, Ordering::Relaxed);
    RASTER_MAX.store(0, Ordering::Relaxed);
    RASTER_SUM.store(0, Ordering::Relaxed);
    RASTER_N.store(0, Ordering::Relaxed);
}

/// (this frame, min, avg, max) rasterlines the player spent per frame over the stretch last played,
/// or None if nothing has played since the song was opened. One PAL rasterline is 63 cycles (312
/// of them to the frame). The frame is the last one the audio thread played, which at 60 Hz
/// repaint is the one being heard; the other three are the whole stretch since Play or a seek,
/// and all four stand while the transport is stopped or paused.
/// How many frames the band above is averaged over. Not drawn anywhere -- it exists because a
/// seek's clear is otherwise unobservable from outside: playback continues, so the band refills
/// within a few frames of the jump and a reader cannot tell a restarted count from an unbroken
/// one.
pub fn raster_frames() -> u32 {
    RASTER_N.load(Ordering::Relaxed)
}

/// The tallest frame's cycles since the song last played from a stop, or was replaced: what the
/// header's bars stand against (`RASTER_HOLD`).
pub fn raster_hold() -> u32 {
    RASTER_HOLD.load(Ordering::Relaxed)
}

pub fn raster_stats() -> Option<(f32, f32, f32, f32)> {
    let n = RASTER_N.load(Ordering::Relaxed);
    if n == 0 {
        return None;
    }
    let l = |c: u32| c as f32 / CYCLES_PER_RASTER as f32;
    let avg = RASTER_SUM.load(Ordering::Relaxed) as f32 / n as f32 / CYCLES_PER_RASTER as f32;
    Some((l(RASTER_NOW.load(Ordering::Relaxed)), l(RASTER_MIN.load(Ordering::Relaxed)), avg,
          l(RASTER_MAX.load(Ordering::Relaxed))))
}

/// The cycles of the stretch's last frames, oldest first: at most `max`, and fewer than the ring
/// holds, so the slot the audio thread writes next is never one of them.
pub fn raster_history(max: usize) -> Vec<u32> {
    let n = RASTER_N.load(Ordering::Relaxed) as usize;
    let k = n.min(max).min(RASTER_RING - 1);
    (n - k..n).map(|f| RASTER_HIST[f % RASTER_RING].load(Ordering::Relaxed)).collect()
}

/// `raster_stats` in cycles: (this frame, min, avg, max).
pub fn raster_cycles() -> Option<(u32, u32, f32, u32)> {
    let n = RASTER_N.load(Ordering::Relaxed);
    if n == 0 {
        return None;
    }
    Some((RASTER_NOW.load(Ordering::Relaxed), RASTER_MIN.load(Ordering::Relaxed),
          RASTER_SUM.load(Ordering::Relaxed) as f32 / n as f32, RASTER_MAX.load(Ordering::Relaxed)))
}

/// The transport's raw state, for a caller that has to tell "nothing is playing" apart from
/// "the playhead is pinned": (the machine's tick, the committed re-seat target, whether a re-push
/// is still in flight). `playhead()` reads the second while the third is set, so a re-seat that
/// never completes shows as a playhead frozen at 0 on a song that is audibly playing -- which is
/// two very different bugs wearing one symptom.
pub fn transport_diag() -> (u32, u32, bool) {
    (PLAY_TICK.load(Ordering::Relaxed), SEEK_TICK.load(Ordering::Relaxed),
     RESEAT_PENDING.load(Ordering::Acquire))
}

// Apply an arrangement edit and request a seamless re-push: capture each voice's tick
// before the edit, mutate, then store the post-edit seek target so the audio thread
// re-seats playback where it was instead of restarting from the top.
pub fn edit_repush(desc: impl Into<String>, f: impl FnOnce(&mut Song)) {
    // An edit made while a try-out plays starts from the try-out's base: the try-out was never
    // the song, and recording on top of it would keep a choice nobody made.
    let base = TRYOUT_BASE.lock().unwrap().take();
    // Apply under the SONG lock, snapshot the result, then release SONG before taking
    // the HISTORY lock (keeps the two locks from ever being held together).
    let snapshot = {
        let mut guard = SONG.lock().unwrap();
        guard.as_mut().map(|song| {
            if let Some(b) = base {
                *song = b;
            }
            f(song);
            // The tick the transport is on is the re-seat target and survives the edit as itself
            // (see `restore`), so nothing has to be mapped across the mutation.
            SEEK_TICK.store(PLAY_TICK.load(Ordering::Relaxed), Ordering::Relaxed);
            // gate playhead() onto SEEK_TICK until the machine re-seats (Release pairs with the
            // Acquire load there so the write above is visible once it reads true).
            RESEAT_PENDING.store(true, Ordering::Release);
            song.clone()
        })
    };
    if let Some(s) = snapshot {
        stage_image(&s); // the clone the history took is the post-edit song
        if let Some(h) = HISTORY.lock().unwrap().as_mut() {
            h.record(s, desc);
        }
    }
    REPUSH.store(true, Ordering::Release);
}

/// How the song exports (`song::ExportSettings`); None if no song is loaded.
pub fn export_settings() -> Option<song::ExportSettings> {
    with_song(|s| s.export.clone())
}

/// Edit the export settings as one undo step. Not `edit_repush`: nothing here reaches the
/// preview's image, so there is nothing to re-stage or re-seat -- and a re-stage per keystroke's
/// commit is work the page would wait for.
pub fn set_export(f: impl FnOnce(&mut song::ExportSettings)) {
    end_try_out_for_edit();
    let snapshot = SONG.lock().unwrap().as_mut().map(|song| {
        f(&mut song.export);
        song.clone()
    });
    if let (Some(s), Some(h)) = (snapshot, HISTORY.lock().unwrap().as_mut()) {
        h.record(s, "export settings");
    }
}

/// How many times the song has been re-staged; changes whenever the song may have.
pub fn staged() -> u32 {
    STAGED.load(Ordering::Relaxed)
}

/// Whether the staged image's bend lines are rated by the estimate: until its measured image is in
/// place, which follows every stage but a gesture's, and follows a gesture from its `commit`.
pub fn staged_estimate() -> bool {
    STAGED_ESTIMATE.load(Ordering::Relaxed)
}

/// Measured images started since the editor did.
pub fn measures() -> u32 {
    MEASURES.load(Ordering::Relaxed)
}

/// Where `tick` falls in time, in seconds from the song's start, as the player times it: every
/// tick's length off the walk a seek replays, so TEMPO and SWING rows anywhere before it count
/// (`Preview::tick_calls`, which agrees tick for tick with the machine playing). `None` before
/// any image has built. With `refresh` false a map walked for
/// an earlier image is kept rather than walked again -- for a caller in the middle of a gesture --
/// but a tick past the map's end is always walked to, since the transport runs on past the song.
pub fn tick_seconds(tick: u32, refresh: bool) -> Option<f64> {
    with_time_map(tick, refresh, |map, multi| {
        map.get(tick as usize).map(|&calls| calls as f64 / multi as f64 * PAL_FRAME as f64 / CLOCK_PAL as f64)
    })
    .flatten()
}

/// The play calls before each tick from `tick` through `tick + n`, as `tick_seconds` times them:
/// tick `tick + k` runs from call `[k]` up to call `[k + 1]`.
pub fn tick_calls(tick: u32, n: u32, refresh: bool) -> Option<Vec<u32>> {
    with_time_map(tick + n, refresh, |map, _| map.get(tick as usize..=(tick + n) as usize).map(|c| c.to_vec())).flatten()
}

// The time map of the image staged now, walked as far as `tick`, handed to `f` with the calls a
// frame makes.
fn with_time_map<R>(tick: u32, refresh: bool, f: impl FnOnce(&[u32], u32) -> R) -> Option<R> {
    let key = staged();
    let mut g = TIME_MAP.lock().ok()?;
    let stale = g.as_ref().map_or(true, |m| m.0 != key && refresh);
    let short = g.as_ref().map_or(0, |m| m.1.len()) <= tick as usize;
    if stale || short {
        let img = TIME_IMAGE.lock().ok()?.clone()?;
        let multi = img.packed.tempo_calls() as u32;
        let song_end = with_song(|s| {
            (0..3).flat_map(|v| s.arrangement[v].iter().map(|c| c.start + s.played_len(c))).max().unwrap_or(0)
        })
        .unwrap_or(0);
        let had = g.as_ref().map_or(0, |m| m.1.len() as u32);
        // doubling past the end, so a transport left running walks again a handful of times
        let end = song_end.max(tick + 1).max(if short { had * 2 } else { 0 });
        let mut m = Preview::new(img).ok()?;
        m.init();
        *g = Some((key, m.tick_calls(end), multi));
    }
    let (_, map, multi) = g.as_ref()?;
    Some(f(map, *multi))
}

/// Would the song export under `e`? The packer's and the placement rules' own refusal if not, a
/// `.sid`'s among them, since the settings are the `.sid`'s. The first pads, not the search: it
/// answers the same and the page asks on every change.
pub fn export_check(e: &song::ExportSettings) -> Result<(), String> {
    let lay = pack3::export::Layout { search: None, ..pack3::export::Layout::from(e) };
    with_song(|s| pack3::export::build_sid_in(s, "", "", &lay).map(|_| ())).unwrap_or_else(|| Err("no song loaded".into()))
}

/// What the song's export delivers under `e`: its block(s) and their rough size.
pub fn export_delivered(e: &song::ExportSettings) -> Option<Result<String, String>> {
    with_song(|s| pack3::export::delivered(s, &pack3::export::Layout::from(e)))
}

/// Song-wide settings (tempo/volume/filter/...); None if no song is loaded.
pub fn params() -> Option<Params> {
    with_song(|s| s.params)
}

/// Export the live song as a packed, ready-to-play PSID (.sid): player3 with the song's blob
/// (`pack3::export`), laid out by the song's own export settings (`song::ExportSettings`) --
/// compact unless the composer chose the preview's page-aligned image -- with their PSID text,
/// `title` standing in for an empty one. Either layout writes the registers the preview writes.
/// No toolchain needed at save time -- the player is assembled in process from the embedded
/// `player3.flat.s`. Errors if no song is loaded or the packer refuses the song.
pub fn save_sid(path: &std::path::Path, title: &str) -> Result<(), String> {
    let bytes = with_song(|s| pack3::export::build_sid_for(s, title))
        .ok_or_else(|| "no song loaded".to_string())??;
    std::fs::write(path, &bytes).map_err(|e| e.to_string())
}

/// Edit the song-wide settings as one undo step; the re-push restages the image with them.
pub fn set_params(f: impl FnOnce(&mut Params)) {
    edit_repush("song settings", |s| {
        f(&mut s.params);
        // an origin change can move the compat binding the generated vibratos were written for
        s.regen_bindings();
    });
}

/// Edit a song-wide setting live as a drag moves it, heard at once and recorded as nothing:
/// pair with `commit` at the drag's end, so the whole drag is one undo step. For settings that
/// are values only (the Tuning); one that can move the origin's bindings goes through `set_params`.
pub fn set_params_live(f: impl FnOnce(&mut Params)) {
    edit_live(|s| f(&mut s.params));
}

/// The vibrato generator's knobs [rate, depth, delay, ramp] for one instrument, applied live as
/// a drag moves (pair with `commit`). It regenerates the curve, so the lane view draws the new
/// shape on the same frame -- and it does so only in generator mode, which is the caller's to
/// check: the knobs are dimmed in curve mode. A setting whose curve no lane can hold is refused
/// and the knobs stay where they were, so the knobs never describe a curve the lane does not have.
pub fn set_vibgen_live(instr: usize, knobs: [u8; 4]) -> Result<(), String> {
    let mut res = Ok(());
    edit_live(|s| res = s.set_vibgen(instr, knobs));
    res
}

/// A sweep's knobs [min, max, rate, start] and SWEEP_DOWN / SWEEP_LATCH flags for `slot` 2 (pulse,
/// 12-bit) or 3 (cutoff, 8-bit), applied live as a drag moves (pair with `commit`). In Sweep mode it
/// regenerates the slot's curve; a setting no curve can hold is refused whole.
pub fn set_sweep_live(instr: usize, slot: usize, knobs: [u16; 4], flags: u8) -> Result<(), String> {
    let mut res = Ok(());
    edit_live(|s| res = s.set_sweep(instr, slot, knobs, flags));
    res
}

/// Flip a pulse or cutoff slot's source: 0 Sweep, 1 Table, 2 Curve. Table and Curve start a
/// program of their kind where the slot holds none (`Song::set_sweep_source`); arming a lane
/// re-lays the image, so it re-pushes.
pub fn set_sweep_source(instr: usize, slot: usize, src: usize) {
    let what = ["Sweep", "Table", "Curve"].get(src).copied().unwrap_or("?");
    edit_repush(format!("{}: {what}", if slot == 2 { "Pulse" } else { "Filter" }), move |s| s.set_sweep_source(instr, slot, src));
}

/// Pick an instrument's vibrato source -- 0 generator, 1 curve, 2 the Vibrato (`Song::set_vib_source`).
/// A flip moves which program the record carries, so it re-pushes.
pub fn set_vib_source(instr: usize, src: usize) -> Result<(), String> {
    let what = ["generator", "curve", "Vibrato"].get(src).copied().unwrap_or("?");
    let mut res = Ok(());
    edit_repush(format!("Vibrato: {what}"), |s| res = s.set_vib_source(instr, src));
    res
}

/// An instrument's Vibrato values, [leg | follows << 7, depth, delay], applied live as a knob
/// drags (pair with `commit`).
pub fn set_vibrato_live(instr: usize, v: [u8; 3]) -> Result<(), String> {
    let mut res = Ok(());
    edit_live(|s| res = s.set_instr_vibrato(instr, v));
    res
}

// A try-out: a gallery entry under the pointer plays live, and while it does
// the live song is the song as it was when the try-out began plus that one choice, recorded
// nowhere. (Not an `audition`, which is the image a live note on an unplaced instrument plays.)
// The base is kept here rather than by the gallery so that nothing else can bake a try-out into
// history: every recorded edit starts from the base again (`edit_repush` takes it first), and
// undo, redo and a new or loaded song drop it.
static TRYOUT_BASE: Mutex<Option<Song>> = Mutex::new(None);

/// Play `f` applied to the song as it was when the try-out began -- the first call takes that
/// base -- recording no undo step. Every call starts from the base, so moving from one entry to
/// the next never stacks two choices.
pub fn try_out(f: impl FnOnce(&mut Song)) {
    let held = TRYOUT_BASE.lock().unwrap().clone();
    let base = match held {
        Some(b) => b,
        None => {
            let Some(s) = with_song(|s| s.clone()) else { return };
            *TRYOUT_BASE.lock().unwrap() = Some(s.clone());
            s
        }
    };
    {
        let mut guard = SONG.lock().unwrap();
        let Some(song) = guard.as_mut() else { return };
        *song = base;
        f(song);
    }
    restage_live();
    TABLE_PUSH.store(true, Ordering::Release);
}

/// End a try-out without choosing: the song goes back to its base. Nothing to do when none is
/// playing.
pub fn try_out_cancel() {
    let Some(base) = TRYOUT_BASE.lock().unwrap().take() else { return };
    if let Some(song) = SONG.lock().unwrap().as_mut() {
        *song = base;
    }
    restage();
    TABLE_PUSH.store(true, Ordering::Release);
}

/// Whether a try-out is playing.
pub fn trying_out() -> bool {
    TRYOUT_BASE.lock().unwrap().is_some()
}

/// End a try-out because the song is about to be edited: the try-out was never the song, so the
/// edit is made to the song as it was. Every mutating entry point calls this first, so no edit --
/// in place or recorded -- can land on a tried choice, and no `commit` can record one.
fn end_try_out_for_edit() {
    let base = TRYOUT_BASE.lock().unwrap().take();
    if let Some(b) = base {
        if let Some(song) = SONG.lock().unwrap().as_mut() {
            *song = b;
        }
        restage();
        TABLE_PUSH.store(true, Ordering::Release);
    }
}

/// Read the song a try-out started from -- the live song when none is playing. A gallery is
/// drawn from this: drawn from the live song, the entry under the pointer would become "the
/// current one" and re-sort the gallery under the pointer.
pub fn with_song_base<R>(f: impl FnOnce(&Song) -> R) -> Option<R> {
    let base = TRYOUT_BASE.lock().unwrap();
    match base.as_ref() {
        Some(b) => Some(f(b)),
        None => {
            drop(base);
            with_song(f)
        }
    }
}

// Live edit for continuous drags (instrument knob / lane table): mutate + copy just the
// tables to the engine so it is audible right away, without a full re-push or re-seek (a
// per-frame storm of those stutters playback). Records no undo snapshot; pair with commit() at drag
// end so a whole drag folds into one undo step. For instrument/lane byte edits only -- edits
// that change sequences/orderlists must go through edit_repush.
pub fn edit_live(f: impl FnOnce(&mut Song)) {
    end_try_out_for_edit();
    {
        let mut guard = SONG.lock().unwrap();
        if let Some(song) = guard.as_mut() {
            f(song);
        }
    }
    restage_live();
    TABLE_PUSH.store(true, Ordering::Release);
}

// Record the current live song as one undo step (after a run of edit_live drags). The gesture's
// restages started no measured image of its bend lines: the song at rest gets one.
pub fn commit(desc: impl Into<String>) {
    end_try_out_for_edit();
    let snapshot = SONG.lock().unwrap().as_ref().cloned();
    if let Some(s) = snapshot {
        if let Some(h) = HISTORY.lock().unwrap().as_mut() {
            h.record(s, desc);
        }
    }
    if MEASURE_DUE.swap(false, Ordering::Relaxed) {
        restage();
        TABLE_PUSH.store(true, Ordering::Release);
    }
}

// Copy a clip's content to the clipboard (no model change).
pub fn copy_clip(voice: usize, index: usize) {
    let data = SONG.lock().unwrap().as_ref().and_then(|s| s.clip_data(voice, index));
    if let Some((note, cmd, transpose, name)) = data {
        *CLIPBOARD.lock().unwrap() = Some(Clipboard { note, cmd, transpose, name });
    }
}
// Cut = copy to clipboard, then delete + seamless re-push.
pub fn cut_clip(voice: usize, index: usize) {
    copy_clip(voice, index); // reads clip_data under its own lock, then releases it
    edit_repush("Cut clip", |song| song.delete_clip(voice, index));
}
// Paste the clipboard as a new clip at a tick on a voice (copy-on-write).
pub fn paste_clip(voice: usize, start: u32) {
    let clip = CLIPBOARD.lock().unwrap().clone(); // release the clipboard lock before edit_repush
    if let Some(c) = clip {
        edit_repush("Paste clip", |song| song.paste_clip(voice, start, c.note, c.cmd, c.transpose, c.name));
    }
}

// Live note entry: update the Rust Song (source of truth) and restage, for the audio thread
// to adopt at a callback boundary.
pub fn write_step(pattern: u8, step: u8, note: u8, ctrl: u8, instr: u8, glide: u8) {
    end_try_out_for_edit();
    if let Some(song) = SONG.lock().unwrap().as_mut() {
        if let Some(p) = song.pool.get_mut(pattern as usize) {
            let o = step as usize * 4;
            if o + 4 <= p.len() {
                p[o] = note;
                p[o + 1] = ctrl;
                p[o + 2] = instr;
                p[o + 3] = glide;
            }
        }
    }
    // No in-place poke: the image rebuild below carries the byte, and the swap keeps the
    // machine's state, so the note lands without disturbing the sounding one.
    restage_live();
    TABLE_PUSH.store(true, Ordering::Release);
}

// Live command entry: update the Song's parallel command lane + queue the write.
pub fn write_cmd(pattern: u8, step: u8, ctype: u8, p1: u8, p2: u8) {
    end_try_out_for_edit();
    if let Some(song) = SONG.lock().unwrap().as_mut() {
        if let Some(c) = song.cmds.get_mut(pattern as usize) {
            let o = step as usize * 3;
            if o + 3 <= c.len() {
                c[o] = ctype;
                c[o + 1] = p1;
                c[o + 2] = p2;
            }
        }
    }
    restage_live();
    TABLE_PUSH.store(true, Ordering::Release);
}

// Paste clipboard rows into a clip's pattern from `start` down (row basis). The pattern is
// forked-if-shared and grown when the paste runs past its end; overflow lands in the inactive
// tail (see Song::paste_pattern). One undo step -- a structural re-push, unlike write_step.
pub fn paste_pattern(voice: usize, index: usize, start: usize, notes: Vec<u8>, cmds: Vec<u8>) {
    edit_repush("Paste pattern", move |s| s.paste_pattern(voice, index, start, notes, cmds));
}

// Insert (down) / delete (up) a row at `at`, shifting the given lane(s) within the stored
// pattern (length unchanged, content flows through the inactive tail). One undo step.
pub fn shift_rows(voice: usize, index: usize, at: usize, down: bool, note: bool, cmd: bool) {
    edit_repush("Shift rows", move |s| s.shift_rows(voice, index, at, down, note, cmd));
}

// Live lane-value edit: update the stored lane (source of truth) and restage, for the audio
// thread to adopt at a callback boundary (like write_step).
// Audible on the next step without a re-push. `lane` is the pool index (from instr_lanes),
// `index` the position in the lane's data. Records no undo step; pair with commit() at drag end.
pub fn write_lane(lane: usize, index: usize, value: u8) {
    end_try_out_for_edit();
    if let Some(song) = SONG.lock().unwrap().as_mut() {
        if let Some(l) = song.lanes.get_mut(lane) {
            if index < l.data.len() {
                l.data[index] = value;
            }
        }
    }
    restage_live();
    TABLE_PUSH.store(true, Ordering::Release);
}

// End a multi-cell gesture that wrote through the live paths (the bar grid's right-drag line,
// a pattern-editor block op): the cells are already in the Song. Re-push once here --
// position-preserving, like any structural edit -- and record the batch as one undo step.
pub fn commit_batch(desc: &str) {
    edit_repush(desc.to_string(), |_| {});
}

// One step of the cutoff lane's per-row filter control, live: same live path as write_lane,
// so dragging the resonance row is audible immediately and the whole drag folds into one undo
// step at commit(). Silently does nothing on an unarmed lane -- arming is set_lane_ctl_armed,
// which is structural because the packer tests whether the array exists.
pub fn write_lane_ctl(lane: usize, index: usize, value: u8) {
    end_try_out_for_edit();
    if let Some(song) = SONG.lock().unwrap().as_mut() {
        match song.lanes.get_mut(lane) {
            Some(l) if index < l.ctl.len() => l.ctl[index] = value,
            _ => return,
        }
    }
    restage_live();
    TABLE_PUSH.store(true, Ordering::Release);
}

/// `Song::set_lane_ctl_bits` live, rows `from..to`, in one restage, recording nothing: the caller
/// commits the gesture (a curve's pass band toggles and resonance field, for the program or a span).
pub fn write_lane_ctl_bits(instr: usize, slot: usize, from: usize, to: usize, mask: u8, value: u8) {
    edit_live(|s| s.set_lane_ctl_bits(instr, slot, from, to, mask, value));
}

pub fn set_lane_ctl_armed(instr: usize, slot: usize, armed: bool) {
    edit_repush(if armed { "Add filter control" } else { "Remove filter control" },
                move |s| s.set_lane_ctl_armed(instr, slot, armed));
}

// Grow/shrink a lane (right-edge resize handle). Structural (lane length + pool may fork), so it
// goes through edit_repush -- a full fenced re-push + re-seek -- not the live write_lane path.
pub fn resize_lane(instr: usize, slot: usize, new_len: usize) {
    edit_repush("Resize lane", move |s| s.resize_lane(instr, slot, new_len));
}

// Take a step out of a lane (the x on its box in the lane view, `Song::delete_lane_step`).
// Structural, so it goes through edit_repush.
pub fn delete_lane_step(ri: usize, at: usize) {
    edit_repush("Delete step", move |s| s.delete_lane_step(ri, at));
}

// Set a lane's loop window (repeat + end, absolute data indices) from the loop-region drag.
// Structural (the engine window is re-pushed), so it goes through edit_repush.
pub fn set_lane_loop(instr: usize, slot: usize, start: usize, repeat: usize, end: usize) {
    edit_repush("Set lane loop", move |s| s.set_lane_loop(instr, slot, start, repeat, end));
}

// Take a slot's program off one instrument (the editor's Clear button, `Song::clear_lane`).
// Structural, so it goes through edit_repush like resize/add -- and only when the song takes it,
// so a refusal records no undo step.
pub fn clear_lane(instr: usize, slot: usize) -> Result<(), String> {
    if let Some(why) = with_song_base(|s| s.clear_refusal(instr, slot)).flatten() {
        return Err(why);
    }
    edit_repush("Clear lane", move |s| { let _ = s.clear_lane(instr, slot); });
    Ok(())
}

/// Take a curve out of the song, clearing every slot that plays it (`Song::delete_curve`).
pub fn delete_curve(lane: usize) -> Result<(), String> {
    if let Some(why) = with_song_base(|s| s.delete_refusal(lane)).flatten() {
        return Err(why);
    }
    edit_repush("Delete curve", move |s| { let _ = s.delete_curve(lane); });
    Ok(())
}

// Delete an instrument, renumbering all references (Song::remove_instrument) -- only when the song
// takes it, so a refusal records no undo step (`Song::remove_refusal`).
pub fn remove_instrument(i: usize) -> Result<(), String> {
    if let Some(why) = with_song_base(|s| s.remove_refusal(i)).flatten() {
        return Err(why);
    }
    edit_repush("Remove instrument", move |s| s.remove_instrument(i));
    Ok(())
}

/// Instrument `i` as a value -- what Copy, Duplicate and Save take -- from
/// the song a try-out started from, so the entry under the pointer is never what gets copied.
pub fn instr_data(i: usize) -> Option<InstrData> {
    with_song_base(|s| s.instr_data(i)).flatten()
}

/// Paste, Load and the picker's All: put `ds` over the instruments from `from` on, slot for slot,
/// adding slots past the end (`Song::put_instr`). One undo step, and none when the song refuses
/// any of them, in which case nothing changes.
pub fn put_instrs(from: usize, ds: &[InstrData], desc: &str) -> Result<(), String> {
    let trial = with_song_base(|s| {
        let mut t = s.clone();
        ds.iter().enumerate().try_for_each(|(k, d)| {
            t.put_instr(from + k, d).map_err(|why| match (ds.len(), d.name.as_str()) {
                (1, _) => why,
                (_, "") => format!("instrument {} of the {}: {why}", k + 1, ds.len()),
                (_, name) => format!("{name}: {why}"),
            })
        })
    });
    if let Some(Err(why)) = trial {
        return Err(why);
    }
    let ds = ds.to_vec();
    edit_repush(desc.to_owned(), move |s| {
        for (k, d) in ds.iter().enumerate() {
            let _ = s.put_instr(from + k, d);
        }
    });
    Ok(())
}

/// The instrument picker's hover: `d` over instrument `i` as a try-out (`try_out`), recorded nowhere.
pub fn try_instr(i: usize, d: &InstrData) {
    let d = d.clone();
    try_out(move |s| {
        let _ = s.put_instr(i, &d);
    });
}

// Set a lane's advance rate (arp speed, 0-15). Structural (the window re-pushes), so edit_repush.
pub fn set_lane_speed(instr: usize, slot: usize, nibble: u8) {
    edit_repush("Set lane speed", move |s| s.set_lane_speed(instr, slot, nibble));
}

// Set the rate an instrument steps a lane at (`Song::set_lane_rate`); a refused one changes nothing.
pub fn set_lane_rate(instr: usize, slot: usize, rate: u8) {
    edit_repush("Set lane rate", move |s| {
        let _ = s.set_lane_rate(instr, slot, rate);
    });
}

// Set a cutoff lane's own filter routing. Structural: the packer bakes the nibble into the
// program's SETF rows, so the blob moves -- edit_repush, not the live path.
pub fn set_lane_routing(instr: usize, slot: usize, bits: u8) {
    edit_repush("Filter routing", move |s| s.set_lane_routing(instr, slot, bits));
}

// Add a program to an empty lane (the "+" affordance). Seeds blank steps, sets the engine read-flag
// for pulse/cutoff, and auto-adds a default waveform program when adding pitch/cutoff (which the
// engine only runs alongside a waveform). See Song::add_program.
pub fn add_lane_program(instr: usize, slot: usize, len: usize) {
    edit_repush("Add lane program", move |s| s.add_program(instr, slot, len));
}

// ...and its curve sibling. Structural for the same reason (the lane changes kind), so it takes
// the same re-push path. Slots the player has no curve walker for are refused in Song.
pub fn add_curve_program(instr: usize, slot: usize) {
    edit_repush("Add curve program", move |s| s.add_curve_program(instr, slot));
}

// ---- the curve library ------------------------------------------------------
//
// A curve is a pool object the composer names and points instruments at, not a field of the
// instrument that happens to be stored in the pool. All
// four of these are structural -- they add a pool entry or move a reference -- so they take the
// re-push path, and each is its own undo step.

/// A fresh curve of `kind` (2 pulse, 3 cutoff, VIB_SLOT vibrato), referenced by nobody.
/// Returns its pool index.
pub fn new_curve(kind: usize) -> Option<usize> {
    let mut li = None;
    edit_repush("New curve", |s| li = s.new_curve(kind));
    li
}

/// Point one instrument slot at an existing pool curve.
pub fn assign_curve(instr: usize, slot: usize, lane: usize) {
    edit_repush("Assign curve", move |s| { s.assign_curve(instr, slot, lane); });
}

/// Put one instrument slot on a private copy of the curve it plays, so an edit to it stops
/// reaching the original's other users. Returns the new index.
pub fn fork_curve(instr: usize, slot: usize) -> Option<usize> {
    let mut li = None;
    edit_repush("Clone curve", |s| li = s.fork_curve(instr, slot));
    li
}

/// The same for a stepped table lane: a private copy of what the slot plays, leaving the other
/// instruments on the original. Structural, so it goes through `edit_repush` like `fork_curve`.
pub fn fork_lane(instr: usize, slot: usize) -> usize {
    let mut li = 0;
    edit_repush("Clone lane", |s| li = s.fork_lane(instr, slot));
    li
}

/// A new arpeggio for `instr` alone, one step long. The one it played stays with whoever else plays it.
pub fn new_arp(instr: usize) {
    edit_repush("New arpeggio", move |s| {
        let _ = s.clear_lane(instr, song::ARP_SLOT);
        s.add_program(instr, song::ARP_SLOT, song::NEW_TABLE_STEPS);
    });
}

/// Every instrument slot that plays pool lane `lane` -- who a shared-lane edit reaches.
pub fn lane_users(lane: usize) -> Vec<(usize, usize)> {
    with_song(|s| s.lane_users(lane)).unwrap_or_default()
}

/// Put `instr` on another instrument's waveform program (`Song::join_wave`), keeping its first
/// frame by taking `fw` as its own byte when `Song::wave_join` says it must.
pub fn join_wave(instr: usize, lane: usize, fw: Option<u8>) {
    edit_repush("Join waveform program", move |s| s.join_wave(instr, lane, fw));
}

/// Put `instr` on another instrument's arp program (`Song::join_arp`), as one undo step.
pub fn join_arp(instr: usize, lane: usize) {
    edit_repush("Pick arpeggio", move |s| s.join_arp(instr, lane));
}

pub fn name_arp(lane: usize, name: String) {
    edit_repush("Name arpeggio", move |s| s.name_arp(lane, name));
}

/// Delete an arpeggio: every pool lane holding it (`Song::delete_arp`), as one undo step -- unless an
/// ARP command plays it (`Song::arp_delete_refusal`), which records nothing.
pub fn delete_arp(lanes: Vec<usize>) -> Result<(), String> {
    if let Some(why) = with_song_base(|s| s.arp_delete_refusal(&lanes)).flatten() {
        return Err(why);
    }
    edit_repush("Delete arpeggio", move |s| lanes.iter().for_each(|&l| s.delete_arp(l)));
    Ok(())
}

/// The instrument's own first-frame byte: 0 hands the frame back to the wave lane's first cell,
/// `$fe`/`$ff` are GoatTracker's carry masks, anything else is a control byte this instrument
/// enters on. Structural -- it is a record column the packer reads, not a lane cell to poke.
pub fn set_instr_fw(instr: usize, fw: u8) {
    edit_repush("First frame", move |s| {
        if let Some(b) = s.instr_fw.get_mut(instr) {
            *b = fw;
        }
    });
}

pub fn rename_curve(lane: usize, name: String) {
    edit_repush("Rename curve", move |s| s.rename_curve(lane, name));
}

// ---- curve row editing ------------------------------------------------------
//
// A curve edit rewrites the lane's rows, so there is no in-place cell to poke: the preview is
// rebuilt from the song either way (edit_live restages the whole image, since the preview is the
// player). So the split here is about undo, not about the engine -- a drag is one undo step
// committed when the pointer lifts, while a click that changes the row count is its own.

/// Live during a vertical drag: the joint's slope, or a Set's value. Pair with `commit`.
pub fn drag_curve_value(instr: usize, slot: usize, row: usize, arrival: bool, target: i32) {
    edit_live(move |s| s.drag_curve_value(instr, slot, row, arrival, target));
}

/// Live during a horizontal drag: the owning row's duration, the dot on `frame`. Pair with `commit`.
pub fn drag_curve_duration(instr: usize, slot: usize, row: usize, arrival: bool, frame: usize) {
    edit_live(move |s| s.drag_curve_duration(instr, slot, row, arrival, frame));
}

/// Live during an absolute drag, either way (`Song::drag_curve_abs`): the dot moves and no other
/// dot does, computed from `base`, the program the drag began on, and the cutoff Start it had.
/// Pair with `commit`.
#[allow(clippy::too_many_arguments)]
pub fn drag_curve_abs(instr: usize, slot: usize, base: Vec<song::CurveRow>, base_start: u8, row: usize,
                      arrival: bool, frame: Option<usize>, value: Option<i32>) {
    edit_live(move |s| s.drag_curve_abs(instr, slot, &base, base_start, row, arrival, frame, value));
}

/// Several dots of a curve moved as one (`Song::move_curve_dots`), live from the lane and the cutoff
/// Start the gesture began on, as a dot's drag is; the caller commits at pointer-up. Answers the
/// dots where they now stand.
#[allow(clippy::too_many_arguments)]
pub fn drag_curve_group(instr: usize, slot: usize, base: &song::Lane, base_start: u8, sel: &[(usize, bool)],
                        dt: i64, dv: i32, abs: bool) -> Vec<(usize, bool)> {
    let mut now = sel.to_vec();
    edit_live(|s| now = s.move_curve_dots(instr, slot, base, base_start, sel, dt, dv, abs));
    now
}

/// Make a program's first frame a jump so its start value can be dragged. Structural, and it
/// precedes the drag that gives it a value -- so this is the step that records, and the drag
/// commits its own.
pub fn anchor_curve_start(instr: usize, slot: usize) -> bool {
    let mut ok = false;
    edit_repush("Curve start value", |s| ok = s.anchor_curve_start(instr, slot));
    ok
}

pub fn set_curve_row_type(instr: usize, slot: usize, row: usize, want_set: bool) {
    edit_repush("Curve row type", move |s| s.set_curve_row_type(instr, slot, row, want_set));
}

pub fn insert_curve_joint(instr: usize, slot: usize, frame: usize) {
    edit_repush("Insert curve joint", move |s| s.insert_curve_joint(instr, slot, frame));
}

/// The curve menu's "Add a jump" / "Make it a jump" (`Song::add_curve_jump`), one undo step.
pub fn add_curve_jump(instr: usize, slot: usize, frame: usize, value: Option<i32>, abs: bool) {
    let desc = if value.is_some() { "Add curve jump" } else { "Make curve jump" };
    edit_repush(desc, move |s| { s.add_curve_jump(instr, slot, frame, value, abs); });
}

/// The curve menu's "Make it a ramp" (`Song::ramp_curve_jump`), one undo step.
pub fn ramp_curve_jump(instr: usize, slot: usize, row: usize) {
    edit_repush("Make curve ramp", move |s| { s.ramp_curve_jump(instr, slot, row); });
}

/// The curve menu's "Hold from here" (`Song::hold_curve_from`), one undo step.
pub fn hold_curve_from(instr: usize, slot: usize, end_row: usize) {
    edit_repush("Hold curve", move |s| { s.hold_curve_from(instr, slot, end_row); });
}

/// Dots taken off a curve (`Song::remove_curve_rows`): a double-click's or the curve menu's
/// "Remove" one, Delete the picked ones. `abs` is the drag switch: an absolute removal keeps every
/// other dot where it was. One undo step, and none where no dot can go, since the history keeps a
/// step that changed nothing. The dots the lines needed where they run longer than a ramp holds,
/// or None where nothing went.
pub fn remove_curve_rows(instr: usize, slot: usize, rows: Vec<usize>, abs: bool) -> Option<usize> {
    with_song(|s| s.clone().remove_curve_rows(instr, slot, &rows, abs))??;
    let desc = if rows.len() == 1 { "Remove curve row" } else { "Remove curve dots" };
    let mut joints = 0;
    edit_repush(desc, |s| joints = s.remove_curve_rows(instr, slot, &rows, abs).unwrap_or(0));
    Some(joints)
}

pub fn set_curve_repeat(instr: usize, slot: usize, row: usize) {
    edit_repush("Set curve loop", move |s| s.set_curve_repeat(instr, slot, row));
}

// Toggle a pitch step between offset and fixed absolute-note. Structural (grows the parallel fixed
// flag array + re-pushes the pool), so it goes through edit_repush.
pub fn set_step_fixed(instr: usize, slot: usize, step: usize, fixed: bool, note: u8) {
    edit_repush("Toggle fixed note", move |s| s.set_step_fixed(instr, slot, step, fixed, note));
}

// ---- engine internals -------------------------------------------------------

// How a frame reaches the chip. The player does not write the register file in one burst: per
// frame it writes $16, the hard-restart test-bit pulse for any voice re-triggering, then each
// voice as freq lo/hi, pw lo/hi, AD & $f0, control, AD, SR -- spread over 1400-3800 cycles.
// Pushing all 25 registers back to back instead lands SR before reSIDfp's 2-cycle-pipelined gate
// transition resolves, which hides ADSR-delay-bug behaviour a real C64 shows: preview and ship
// then diverge audibly while the register values stay byte-identical, so a value comparison
// misses it entirely.
//
// The emulated player needs no approximation at all -- every write carries the cycle the 6502
// made it on, so `render_writes` places it exactly there.

// Clock the chip through one frame, landing each write at its true cycle offset. `mask` mutes a
// voice by zeroing its control register; `shadow` receives the unmuted register file for the
// scopes. Samples produced along the way go to `sink`; exactly CYCLES_PER_FRAME cycles are
// clocked.
fn render_writes(
    sid: &mut Sid,
    writes: &[(u64, u8, u8)],
    base: u64,
    tmp: &mut [i16],
    max_cycles: u32,
    mask: u8,
    shadow: &mut [u8; 25],
    sink: impl FnMut(&[i16]),
) {
    render_writes_keyed(sid, writes, base, CYCLES_PER_FRAME, tmp, max_cycles, &[(u64::MAX, mask)], shadow, sink);
}

// `render_writes` for a frame of `frame` cycles, with a mask for each of its calls: `masks` pairs
// the cycle of each call's last write with the voices muted in it, the frame's last call at
// u64::MAX (`play_keyed`).
#[allow(clippy::too_many_arguments)]
fn render_writes_keyed(
    sid: &mut Sid,
    writes: &[(u64, u8, u8)],
    base: u64,
    frame: u32,
    tmp: &mut [i16],
    max_cycles: u32,
    masks: &[(u64, u8)],
    shadow: &mut [u8; 25],
    mut sink: impl FnMut(&[i16]),
) {
    let mut clock = |sid: &mut Sid, mut n: u32, sink: &mut dyn FnMut(&[i16])| {
        while n > 0 {
            let step = n.min(max_cycles.max(1));
            let got = sid.clock(step, tmp);
            sink(&tmp[..got]);
            n -= step;
        }
    };
    let mut at = 0u32;
    for &(cyc, r, v) in writes {
        // Clamped: a play() overrunning the frame must not run the spacing negative.
        let off = ((cyc - base) as u32).min(frame.saturating_sub(1));
        if off > at {
            clock(sid, off - at, &mut sink);
            at = off;
        }
        if (r as usize) < shadow.len() {
            shadow[r as usize] = v;
        }
        let val = if matches!(r, 0x04 | 0x0b | 0x12) && (mask_at(masks, cyc) & (1 << (r / 7))) != 0 {
            v & KEEPS_RUNNING
        } else {
            v
        };
        sid.write(r, val);
    }
    clock(sid, frame.saturating_sub(at), &mut sink);
}

// The voices a write at `cyc` is muted on: its call's entry in `masks` (`render_writes_keyed`).
fn mask_at(masks: &[(u64, u8)], cyc: u64) -> u8 {
    masks.iter().find(|m| m.0 >= cyc).map_or(0, |m| m.1)
}

// One frame of `m`, each of its calls keyed for `render_writes_keyed`: the cycle of the call's last
// write (the frame's last call at u64::MAX) with the song instrument each voice's writes in it
// carry (`Preview::writes_instr`). `each` runs between the calls as `play_frame_each`'s hook does.
fn play_keyed(m: &mut Preview, keys: &mut Vec<(u64, [u8; 3])>, mut each: impl FnMut(&Preview)) {
    keys.clear();
    m.play_frame_each(|m| {
        each(m);
        keys.push((m.bus.writes.last().map_or(0, |w| w.0), m.writes_instr()));
    });
    keys.push((u64::MAX, m.writes_instr()));
}

// The frame's masks from its keys (`play_keyed`): the voices `voices` mutes, and on each call those
// the instrument solo and mute ask for by the instruments the call's writes carry.
fn call_masks(keys: &[(u64, [u8; 3])], voices: u8, solo: u64, mute: u64, out: &mut Vec<(u64, u8)>) {
    out.clear();
    out.extend(keys.iter().map(|&(c, i)| (c, voices | instr_silence(i, solo, mute))));
}

// One frame on its way to the chip, clocked only as far as the output needs it. A frame rendered
// whole the moment the last ran out would put the chip up to 20 ms ahead of the output, and a key
// drained at the next callback would be heard behind all of it -- with PipeWire's own 32 ms,
// 32-80 ms from a key to its sound. Fed a buffer at a time, the chip stands where the output
// does. Its writes land on their true cycles as `render_writes` lands them, sample for sample,
// and the frame is published once its last sample is made, with the step its samples hold.
struct Feed {
    writes: Vec<(u64, u8, u8)>,
    base: u64,
    next: usize, // the first write not on the chip yet
    at: u32,     // cycles of the frame clocked; CYCLES_PER_FRAME once it is done
    masks: Vec<(u64, u8)>, // the voices each call's writes are muted on (`render_writes_keyed`)
    // what `publish_frame` is given when the frame is done
    regs: [u8; 25],
    between: Vec<(u64, u8, u8)>,
    resync: u8,
    samples: VecDeque<i16>,
    published: bool,
}

impl Feed {
    fn new() -> Self {
        Feed {
            writes: Vec::with_capacity(256),
            base: 0,
            next: 0,
            at: CYCLES_PER_FRAME,
            masks: Vec::with_capacity(17),
            regs: [0; 25],
            between: Vec::with_capacity(64),
            resync: 0,
            samples: VecDeque::with_capacity(2048),
            published: true,
        }
    }

    fn done(&self) -> bool {
        self.at >= CYCLES_PER_FRAME
    }

    fn start(&mut self, writes: &[(u64, u8, u8)], base: u64, mask: u8, regs: &[u8; 25], resync: u8) {
        self.start_keyed(writes, base, &[(u64::MAX, mask)], regs, resync);
    }

    fn start_keyed(&mut self, writes: &[(u64, u8, u8)], base: u64, masks: &[(u64, u8)], regs: &[u8; 25], resync: u8) {
        self.writes.clear();
        self.writes.extend_from_slice(writes);
        self.masks.clear();
        self.masks.extend_from_slice(masks);
        (self.base, self.next, self.at, self.regs, self.resync) = (base, 0, 0, *regs, resync);
        self.samples.clear();
        self.published = false;
    }

    // Clamped as `render_writes` clamps it: a play() overrunning the frame must not run the spacing negative.
    fn offset(&self, i: usize) -> Option<u32> {
        self.writes.get(i).map(|&(cyc, _, _)| ((cyc - self.base) as u32).min(CYCLES_PER_FRAME - 1))
    }

    fn write(&self, sid: &mut Sid, cyc: u64, r: u8, v: u8) {
        let val = if matches!(r, 0x04 | 0x0b | 0x12) && (mask_at(&self.masks, cyc) & (1 << (r / 7))) != 0 { v & KEEPS_RUNNING } else { v };
        sid.write(r, val);
    }

    // Clock up to `cycles` more of the frame, stopping at its end, every write landing on its cycle.
    fn clock(&mut self, sid: &mut Sid, tmp: &mut [i16], max_cycles: u32, cycles: u32, out: &mut VecDeque<i16>) {
        let end = self.at.saturating_add(cycles).min(CYCLES_PER_FRAME);
        loop {
            while self.offset(self.next).is_some_and(|off| off <= self.at) {
                let (c, r, v) = self.writes[self.next];
                self.write(sid, c, r, v);
                self.next += 1;
            }
            if self.at >= end {
                return;
            }
            let stop = self.offset(self.next).map_or(end, |off| off.min(end));
            let mut n = stop - self.at;
            while n > 0 {
                let step = n.min(max_cycles.max(1));
                let got = sid.clock(step, tmp);
                out.extend(&tmp[..got]);
                self.samples.extend(&tmp[..got]);
                n -= step;
            }
            self.at = stop;
        }
    }

    // A live note took these voices: the frame's writes to them still to come were made for the
    // note it replaced, and would write its waveform, its gate and its pitch over the new one.
    fn drop_voices(&mut self, voices: u8) {
        drop_voice_writes(&mut self.writes, self.next, voices);
    }

    // Leave the frame where it stands: the machine has moved (a seek, a stop, a new image), so the
    // writes still to come describe nothing that plays -- or a key landed on a stopped transport,
    // where the next frame, begun at once, writes every register again. Truncated so the scopes are
    // not sent writes the chip never had.
    fn abandon(&mut self) {
        self.writes.truncate(self.next);
        self.at = CYCLES_PER_FRAME;
    }

    fn finish(&mut self, last_sample: &mut i16) {
        if !self.published {
            let step = frame_step(&self.samples, last_sample);
            publish_frame(&self.regs, &self.between, &self.writes, self.base, step, self.resync);
            self.published = true;
        }
    }
}

// A frame's writes from `from` on, less those to the voices in `voices`: what is left of the frame
// under way once live notes have taken them (`Feed::drop_voices`).
pub(crate) fn drop_voice_writes(writes: &mut Vec<(u64, u8, u8)>, from: usize, voices: u8) {
    let mut w = from;
    for i in from..writes.len() {
        let r = writes[i].1; // $15-$18 are "voice" 3, which no key takes
        if voices & (1 << (r / 7)) == 0 {
            writes[w] = writes[i];
            w += 1;
        }
    }
    writes.truncate(w);
}

// The output's next `n` samples into `out`, what it holds already counting: the frame under way
// clocked as far as they need and no further, and each next frame begun by `begin` as the last
// ends -- given the samples `out` holds by then, so the caller can say which output sample the
// frame begins on.
fn produce(feed: &mut Feed, sid: &mut Sid, tmp: &mut [i16], max_cycles: u32, rate: u64, n: usize,
           out: &mut VecDeque<i16>, last_sample: &mut i16, mut begin: impl FnMut(&mut Feed, &Sid, usize)) {
    while out.len() < n {
        if feed.done() {
            feed.finish(last_sample);
            begin(feed, sid, out.len());
        }
        let want = ((n - out.len()) as u64 * CLOCK_PAL as u64 / rate) as u32 + 1;
        feed.clock(sid, tmp, max_cycles, want, out);
        if feed.done() {
            feed.finish(last_sample);
        }
    }
}

// The keys posted since the last callback, onto the machine where the output stands: inside the
// frame under way (`Feed`), which keeps none of its writes to a voice a key took -- and on a
// stopped transport that frame ends there, so the note's first frame follows its init at once
// rather than whenever the grid comes round: the grid is nobody's while nothing plays. The voices
// whose rate counter was reset (`drain_live`).
fn land_keys(m: &mut Preview, sid: &mut Sid, shadow: &mut [u8; 25], between: &mut Vec<(u64, u8, u8)>,
             feed: &mut Feed, stopped: bool, last_sample: &mut i16, at: u64) -> u8 {
    let (resync, took, landed) = drain_live(m, sid, shadow, between);
    if took != 0 {
        feed.drop_voices(took);
        if stopped {
            feed.abandon();
            feed.finish(last_sample);
        }
    }
    // where each post landed (`landed`): the output sample the chip stands at, and how much of the
    // frame under way is left before the next frame's writes
    let left = if feed.done() { 0 } else { CYCLES_PER_FRAME - feed.at };
    let stood = if stopped { LANDED_STOPPED } else { 0 };
    for (row, l) in landed.iter().enumerate() {
        if let &Some((seq, what)) = l {
            publish_landing(row, seq, what | stood, at, left);
        }
    }
    resync
}

// A live note struck on voice `v`, onto the machine and the chip where they stand: as the drain lands
// a key and as a probe of when one is heard does (`onsets::probe_walk`). `arp`, the live arpeggio it
// rides, and `held`, the stick's row where it is up; `stopped`, a transport standing (a pause is not).
#[allow(clippy::too_many_arguments)]
pub(crate) fn land_note(m: &mut Preview, sid: &mut Sid, shadow: &mut [u8; 25], between: &mut Vec<(u64, u8, u8)>,
                        v: usize, note: u8, rec: u8, arp: Option<(&[i8], u8)>, held: u8, stopped: bool) {
    // Stopped only: under a playing song the filter a key inherits is the song's own.
    // Paused is not stopped -- the resume carries the machine's state on.
    if stopped {
        m.live_clean_filter(v, rec);
    }
    // An arpeggio enters by its row, which takes the note's one command, so the stick's
    // follows it; an image with no region for one plays the note alone.
    let row = match arp {
        Some((cells, spd)) => m.live_arp_cells(v, cells, spd),
        None => {
            m.live_arp_end(v);
            None
        }
    };
    m.live_note_cmd(v, note, rec, row.unwrap_or(held));
    // A live note has no hard-restart window, so a re-trigger during a release would
    // wait ~33 ms for the rate counter to wrap (the ADSR delay bug) -- longer than a
    // one-frame gate, so the note would be lost outright. The counter is reset instead.
    sid.env_resync(v);
    push_writes(sid, &m.bus.writes, shadow);
    between.extend_from_slice(&m.bus.writes);
    if row.is_some() && held != 0 {
        m.live_cmd(v, held);
        push_writes(sid, &m.bus.writes, shadow);
        between.extend_from_slice(&m.bus.writes);
    }
}

// A legato tie onto the note voice `v` sounds, as `land_note` lands a note: false, having done
// nothing, where the image has no tie or the voice has let go.
pub(crate) fn land_tie(m: &mut Preview, sid: &mut Sid, shadow: &mut [u8; 25], between: &mut Vec<(u64, u8, u8)>, v: usize, note: u8) -> bool {
    if !m.live_tie(v, note) {
        return false;
    }
    push_writes(sid, &m.bus.writes, shadow);
    between.extend_from_slice(&m.bus.writes);
    true
}

// A key-up on voice `v`. The push re-sends the machine's whole write log, which still holds the frame
// under way's: the release itself writes nothing, only the gate mask the next frame reads.
pub(crate) fn land_off(m: &mut Preview, sid: &mut Sid, shadow: &mut [u8; 25], v: usize) {
    m.live_off(v);
    push_writes(sid, &m.bus.writes, shadow);
}

// A command row run on voice `v` where it stands: the vibrato stick's move.
pub(crate) fn land_cmd(m: &mut Preview, sid: &mut Sid, shadow: &mut [u8; 25], v: usize, row: u8) {
    m.live_cmd(v, row);
    push_writes(sid, &m.bus.writes, shadow);
}

// Drain the live play-along mailboxes onto the machine, one note-on and one note-off per voice,
// in the order they were posted: a key-up then the next key-down in one buffer must release and
// then play, where a quick tap (down then up) must play and then release.
//
// A note-on's writes also go into `between` (a note-off makes none: it only lowers the gate
// mask the next frame reads), and the return is the voices whose rate counter was reset:
// both happen between frames, so no frame's own writes carry them, and the scope and signal-path
// chips replaying those frames would otherwise run a live note on whatever AD/SR they last saw.
// Beside it, the voices a key took -- a note or a tie -- whose writes the frame under way must
// not overwrite (`Feed::drop_voices`).
fn drain_live(m: &mut Preview, sid: &mut Sid, shadow: &mut [u8; 25], between: &mut Vec<(u64, u8, u8)>) -> (u8, u8, [Option<(u32, u8)>; 4]) {
    let (mut resync, mut took) = (0u8, 0u8);
    let mut landed: [Option<(u32, u8)>; 4] = [None; 4];
    let mut land = |row: usize, seq: u32, what: u8| {
        let l = landed[row].get_or_insert((seq, 0));
        if seq.wrapping_sub(l.0) & 0xff_ffff < 0x80_0000 {
            l.0 = seq;
        }
        l.1 |= what;
    };
    // The vibrato stick's move: the preset's row, or the return to the instruments' own vibrato, on
    // every voice play-along may sound -- before the keys, so a note pressed in the same buffer
    // starts as the stick now stands. Held behind an image still being adopted (a take or a stop
    // restages the live image), dropped where none is coming: song playback plays the export's.
    let rows = m.img.packed.live_rows;
    let post = STICK_POST.swap(0, Ordering::Acquire);
    if let (Some((vib, back)), 1 | 2) = (rows, post) {
        let voices = MONITOR_MASK.load(Ordering::Relaxed) | REC_SILENCE.load(Ordering::Relaxed);
        for v in (0..3).filter(|&v| voices & (1 << v) != 0) {
            land_cmd(m, sid, shadow, v, if post == 1 { vib } else { back });
        }
        land(LAND_STICK, STICK_SEQ.load(Ordering::Relaxed), post);
    } else if post != 0 && (REPUSH.load(Ordering::Acquire) || RELOAD.load(Ordering::Acquire)) {
        let _ = STICK_POST.compare_exchange(0, post, Ordering::Release, Ordering::Relaxed);
    }
    let held = if STICK_UP.load(Ordering::Relaxed) { rows.map_or(0, |r| r.0) } else { 0 };
    // What each voice's live note arpeggiates over; None where the edit side holds the lock, and a
    // note struck then waits for the next callback rather than sound without its arpeggio.
    let arps = LIVE_ARP.try_lock().ok().map(|g| *g);
    for v in 0..3 {
        let trig = LIVE_TRIG[v].swap(false, Ordering::Acquire);
        let off = LIVE_OFF[v].swap(false, Ordering::Acquire);
        let on_last = LIVE_ON_LAST[v].load(Ordering::Relaxed);
        // A chord changed under a sounding arpeggio: the cells, the walker going on through them. One
        // posted with a strike in the same buffer rides the strike, which reads the cells as they stand.
        let arp_set = LIVE_ARP_SET[v].swap(false, Ordering::Acquire);
        if arp_set && !trig {
            match arps {
                None => LIVE_ARP_SET[v].store(true, Ordering::Release),
                Some(a) => {
                    if let Some((cells, n, spd)) = a[v] {
                        m.live_arp_cells(v, &cells[..n as usize], spd);
                    }
                    land(v, LIVE_ARPSET_SEQ[v].load(Ordering::Relaxed), LANDED_ARP);
                }
            }
        }
        if off && on_last {
            land_off(m, sid, shadow, v);
            land(v, LIVE_OFF_SEQ[v].load(Ordering::Relaxed), LANDED_OFF | LANDED_OFF_FIRST);
        }
        // The mailbox carries the song's instrument; the player wants its packed record. An
        // instrument no note in the song plays has no record, and sounds nothing.
        let p = LIVE_NOTE[v].load(Ordering::Relaxed);
        let rec = m.record_of(p as u8);
        // An auditioned instrument's image may still be staged behind a busy lock: hold the note
        // for the callback that adopts it rather than drop it.
        let staged = REPUSH.load(Ordering::Acquire) || RELOAD.load(Ordering::Acquire);
        if trig && rec.is_none() && staged && !off {
            LIVE_TRIG[v].store(true, Ordering::Release);
        }
        // A tie carries the envelope, the programs and the filter on: none of the note's resets.
        if trig && rec.is_some() && LIVE_TIE[v].load(Ordering::Relaxed) && land_tie(m, sid, shadow, between, v, (p >> 8) as u8) {
            took |= 1 << v;
            land(v, LIVE_NOTE_SEQ[v].load(Ordering::Relaxed), LANDED_TIE);
        } else if let Some(rec) = rec.filter(|_| trig && arps.is_some()) {
            land(v, LIVE_NOTE_SEQ[v].load(Ordering::Relaxed), LANDED_NOTE);
            if arp_set {
                land(v, LIVE_ARPSET_SEQ[v].load(Ordering::Relaxed), LANDED_ARP);
            }
            let arp = arps.and_then(|a| a[v]);
            land_note(m, sid, shadow, between, v, (p >> 8) as u8, rec, arp.as_ref().map(|(cells, n, spd)| (&cells[..*n as usize], *spd)), held,
                      TRANSPORT.load(Ordering::Relaxed) == 0);
            resync |= 1 << v;
            took |= 1 << v;
        } else if trig && rec.is_some() {
            LIVE_TRIG[v].store(true, Ordering::Release);
        }
        if off && !on_last {
            land_off(m, sid, shadow, v);
            land(v, LIVE_OFF_SEQ[v].load(Ordering::Relaxed), LANDED_OFF);
        }
    }
    (resync, took, landed)
}

// The Chase: each voice holding a note across the tick the machine stands at strikes it there, its
// writes to the chip as a live note's go. The voices whose envelope that restarts.
fn chase_notes(m: &mut Preview, sid: &mut Sid, shadow: &mut [u8; 25], between: &mut Vec<(u64, u8, u8)>) -> u8 {
    let mut resync = 0u8;
    for v in 0..3 {
        m.bus.writes.clear();
        if m.chase(v) {
            sid.env_resync(v);
            resync |= 1 << v;
            push_writes(sid, &m.bus.writes, shadow);
            between.extend_from_slice(&m.bus.writes);
        }
    }
    m.bus.writes.clear();
    resync
}

// One monitor frame, and the voices it leaves live for the readbacks. An armed voice whose key is
// up is still walked by the player and still sounding its release; the gate alone would drop it
// from the readbacks mid-release, and every head on it with it.
// The frame's calls before its last publish their readbacks on the way, as the transport's do
// (`play_frame_each`): the caller publishes the last.
fn monitor_live(m: &mut Preview, sid: &Sid, armed: u8, keys: &mut Vec<(u64, [u8; 3])>) -> u8 {
    let sounding = (0..3).fold(0u8, |acc, v| acc | u8::from(sid.env(v) > 0) << v);
    keys.clear();
    let gated = m.monitor_frame_each(armed, |m, gated| {
        publish_lanes(&m.read(), gated | (armed & sounding));
        keys.push((m.bus.writes.last().map_or(0, |w| w.0), m.writes_instr()));
    });
    keys.push((u64::MAX, m.writes_instr()));
    gated | (armed & sounding)
}

// Writes a call made outside a frame -- seek, a live note-on, hush. They reach the chip with no
// clocking: they happen between frames, and the frame that follows carries its own spacing.
fn push_writes(sid: &mut Sid, writes: &[(u64, u8, u8)], shadow: &mut [u8; 25]) {
    for &(_, r, v) in writes {
        if (r as usize) < shadow.len() {
            shadow[r as usize] = v;
        }
        sid.write(r, v);
    }
}

const WRITE_GAP: u32 = 8; // the scope path still spaces uniformly; see scope_isolate_write

// Control bits a suppressed voice keeps -- sync, ring and test -- when it is muted or when
// another voice is isolated. Its gate and its four waveform bits go, so it produces nothing;
// everything that steers its accumulator stays, because that accumulator is what a neighbour's
// hard sync and ring modulation read, and neither looks at its waveform or its envelope.
// Measured, not reasoned: zeroing the whole byte changes what the sounding voices play by up to
// 10532 LSB on music that uses sync and ring; keeping only TEST still costs up to 5979 LSB on a
// sync chain, where dropping the muted voice's own SYNC bit stops its accumulator being reset by
// its source.
const KEEPS_RUNNING: u8 = 0x02 | 0x04 | 0x08;

// One published frame for the scope thread, out of the register file and this frame's writes.
// The write sequence has to travel with the snapshot: the scope thread runs up to 16 frames
// behind, so reading the live log there would isolate one frame's voice out of another frame's
// writes. Carrying the values too is what lets the scope reproduce the masked `AD & $f0` store
// and the trigger's test-bit pulse, neither of which exists in a frame-end register file at all.
fn scope_frame(regs: &[u8; 25], between: &[(u64, u8, u8)], writes: &[(u64, u8, u8)], base: u64, resync: u8) -> ScopeFrame {
    let mut f = ScopeFrame { regs: *regs, writes: [0; 128], nwrites: 0, cycles: [0; 64], resync, lead: 0 };
    f.lead = between.len().min(f.cycles.len()) as u8;
    for &(c, r, v) in between.iter().chain(writes).take(f.writes.len() / 2) {
        let i = f.nwrites as usize * 2;
        f.writes[i] = r;
        f.writes[i + 1] = v;
        f.cycles[f.nwrites as usize] = c.saturating_sub(base).min(u16::MAX as u64) as u16;
        f.nwrites += 1;
    }
    f
}

// Publish one frame to whichever off-audio consumers are switched on. Called from the audio
// callback, so both queues are try_lock + bounded: the scope drops oldest at 16 frames because
// it only ever draws the newest, the signal-path history at DIAG_FRAMES because it is history.
// Building the ScopeFrame once and handing it to both is the only reason this is a function.
// (worst step, how many steps reached at least half of it) across a freshly rendered frame.
// `last` carries in from the previous frame so a discontinuity on the boundary is measured --
// which is exactly where a gate write puts one. Two passes because the half-threshold is not
// known until the max is; a frame is ~880 samples, so this is nothing.
fn frame_step(samples: &VecDeque<i16>, last: &mut i16) -> (u16, u16) {
    let start = *last;
    let mut worst = 0i32;
    let mut prev = start;
    for &s in samples.iter() {
        worst = worst.max((s as i32 - prev as i32).abs());
        prev = s;
    }
    *last = prev;
    let half = worst / 2;
    let mut near = 0u16;
    if worst > 0 {
        let mut prev = start;
        for &s in samples.iter() {
            if (s as i32 - prev as i32).abs() >= half {
                near = near.saturating_add(1);
            }
            prev = s;
        }
    }
    (worst.min(u16::MAX as i32) as u16, near)
}

fn publish_frame(regs: &[u8; 25], between: &[(u64, u8, u8)], writes: &[(u64, u8, u8)], base: u64, step: (u16, u16), resync: u8) {
    let scope_on = SCOPE_ACTIVE.load(Ordering::Relaxed);
    let diag_on = DIAG_ACTIVE.load(Ordering::Relaxed);
    if !scope_on && !diag_on {
        return;
    }
    let f = scope_frame(regs, between, writes, base, resync);
    if scope_on {
        if let Ok(mut q) = SCOPE_REGS.try_lock() {
            q.push_back(f);
            while q.len() > 16 {
                q.pop_front();
            }
        }
    }
    if diag_on && !DIAG_FROZEN.load(Ordering::Relaxed) {
        if let Ok(mut h) = DIAG_HIST.try_lock() {
            h.push_back(f);
            // The step ring is indexed by the same absolute frame numbers, so it has to be
            // pushed and dropped in lockstep -- under the same lock, or a dropped audio frame
            // on one and not the other silently shifts every marker.
            if let Ok(mut st) = DIAG_STEP.try_lock() {
                st.push_back(step);
                while st.len() > DIAG_FRAMES {
                    st.pop_front();
                }
            }
            while h.len() > DIAG_FRAMES {
                h.pop_front();
                DIAG_BASE.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

// The live register file, for `regs_now()` -- the UI and probe read.
fn publish_regs(regs: &[u8; 25]) {
    for (r, slot) in PLAY_REGS.iter().enumerate() {
        slot.store(regs[r], Ordering::Relaxed);
    }
}

/// Which voices have a locked noise shift register (bit v), read off the chip the callback is
/// clocking. A composer editing a waveform lane one bit at a time passes through noise combined
/// with another waveform, which zeroes that voice's register for good -- so the state is real,
/// permanent and invisible, and the editor shows it rather than leaving the composer wondering why
/// a voice stopped. Nothing here clears it: a chip reset does, or the voice's TEST bit (reSIDfp
/// puts a 1 back into the register as TEST falls), and the next publish sees that on its own.
static NOISE_LOCK: AtomicU8 = AtomicU8::new(0);

fn publish_noise_lock(sid: &Sid) {
    let mut m = 0u8;
    for v in 0..3 {
        if sid.noise_locked(v) {
            m |= 1 << v;
        }
    }
    NOISE_LOCK.store(m, Ordering::Relaxed);
}

/// Bit v set: voice v's noise is locked, until a chip reset or the voice's TEST bit. See
/// `publish_noise_lock`.
pub fn noise_locked() -> u8 {
    NOISE_LOCK.load(Ordering::Relaxed)
}

/// One slot's head state for one voice, advanced: walking this frame, else parked if it was
/// running or parked before, else idle. `moved` (the voice changed instrument) drops a held head
/// rather than carrying the last instrument's row under the new one.
fn set_head(slot: usize, v: usize, run: bool, moved: bool) -> Head {
    let cell = &PLAY_HEAD[slot];
    let cur = cell.load(Ordering::Relaxed);
    let st = if run { Head::Walking }
             else if moved || (cur >> (v * 2)) & 3 == Head::Idle as u8 { Head::Idle }
             else { Head::Parked };
    cell.store((cur & !(3 << (v * 2))) | ((st as u8) << (v * 2)), Ordering::Relaxed);
    st
}

// Publish the lane cursors for the voices whose instrument program the engine just advanced.
// `live` masks the ones that did: while monitoring only the sounding play-along voices step,
// and an idle voice's cursors are stale, so it publishes instrument 0xff -- the lane overlay
// draws no head for it.
/// Publish one frame's readback for the UI: the sounding instrument per voice, and every walker's
/// playhead in both coordinates -- the authored lane or curve row the composer drew, and the
/// absolute pool row the player is on.
///
/// Nothing here guesses which instrument a cursor belongs to, translates a flat row into a pool
/// lane's own index or un-merges the pitch and wave tables: `Preview::read` answers all of it as
/// a fact, since the packer's placement map says whose program a cursor is in and which authored
/// row it names. A curve the 1.7 controls generated is a curve like any other, so there is one
/// kind of playhead and not two.
///
/// The snapshot is taken on the way into the call, so the coordinate is the one the frame sounded
/// under -- which is what the overlay wants.
fn publish_lanes(r: &crate::edpack3::Read, live: u8) {
    // Pitch and wave are two lanes of one walker: the merged table's row stands for a run of
    // authored rows in each, and which row of each it is on is a question about `v_wavetime` as
    // well as the cursor. `WaveHead` carries both answers and the same raw row for both slots,
    // because there is one cursor.
    for v in 0..3 {
        let vr = &r.voices[v];
        // A voice the engine is not stepping has stale cursors, so it publishes no instrument and
        // no head -- `run` carries the mask rather than letting a stale `Some` read as walking.
        let on = live & (1 << v) != 0;
        // Nor does one that has struck no note yet: the player's instrument starts at 0, and the
        // one cutoff walker runs for every voice, so instrument 0's curve would draw it a head.
        let instr = if on && vr.note != 0 { vr.song_instr } else { 0xff };
        // A held head is a claim about the instrument whose lane the view has open, so it cannot
        // outlive the voice moving to another one: what it last walked is not that instrument's
        // row. `swap`, so the comparison is against the frame before this one.
        let moved = PLAY_INSTR[v].swap(instr, Ordering::Relaxed) != instr;
        PLAY_NOTE[v].store(if on { vr.sounding } else { 0 }, Ordering::Relaxed);
        // Per slot: is the walker running this frame, and the authored row it stands on. A head on
        // bytes the packer made (a pulse seed, a wave fold) is running and names no row; a parked
        // one names none either. Neither stores, so the published row stays the last one walked --
        // where a parked head is drawn, and where a running one that has stepped off the authored
        // grid for a frame stays rather than blinking out.
        let wraw = vr.wave.map_or(0, |w| w.raw);
        // Past the stop of a table the packer ended where nothing changes any more, the head walks
        // on through the lanes as written rather than parking on the row the table ended on --
        // which would read as the program stopping on its first step.
        let walks = on && (vr.wave.is_some() || vr.walk_past.is_some());
        for (slot, run, row) in [
            (0usize, walks, vr.wave.and_then(|w| w.pitch_row).or(vr.walk_past.and_then(|w| w.0))),
            (1, walks, vr.wave.and_then(|w| w.wave_row).or(vr.walk_past.and_then(|w| w.1))),
            (2, on && vr.pulse.is_some(), vr.pulse.and_then(|p| p.row)),
            (3, on && r.filt.is_some(), r.filt.and_then(|p| p.row)),
            (song::VIB_SLOT, on && vr.vib.is_some(), vr.vib.and_then(|p| p.row)),
            (song::ARP_SLOT, on && vr.arp.is_some(), vr.arp.and_then(|p| p.row)),
        ] {
            match set_head(slot, v, run, moved) {
                Head::Idle => PLAY_LANE[slot][v].store(NO_CURVE_ROW, Ordering::Relaxed),
                _ => if let Some(row) = row.and_then(|r| u8::try_from(r).ok()) {
                    PLAY_LANE[slot][v].store(row, Ordering::Relaxed);
                },
            }
        }
        // The raw cursors are the player's own byte and are published whatever the state: 0 there
        // is not a guess, it is the shared flat table's dead row, which is exactly what a parked
        // walker holds and what the Retro table view draws.
        for (slot, raw) in [(0usize, wraw), (1, wraw), (2, vr.pulse.map_or(0, |p| p.raw)),
                            (3, r.filt.map_or(0, |p| p.raw)), (song::VIB_SLOT, vr.vib.map_or(0, |p| p.raw)),
                            (song::ARP_SLOT, vr.arp.map_or(0, |p| p.raw))] {
            PLAY_LANE_RAW[slot][v].store(raw, Ordering::Relaxed);
        }
        // The curve heads, per walking slot: the cursor as a byte offset into its own program,
        // and the frames still to run of the row it is on. The pulse, the cutoff and the vibrato
        // walk separate pools from separate cursors, and publishing one for another is the defect
        // this shape exists to make impossible.
        //
        // `local`, not `row`, for the pulse: its reader hands it to `curve_frame_at`, whose `off`
        // is a byte offset, and the authored row less `CURVE_LANE_BASE` is not one -- rows 0-2
        // would draw no head at all and every row above would land on the first encoded row.
        // `local` is the unit that function documents, and the engine is where the base is known.
        //
        // The cutoff and vibrato slots publish (row, frames into it) instead, `NO_CURVE_ROW` for no
        // row: `curve_frame_at` walks the pulse layout, and neither of theirs is it -- a cutoff
        // program carries a seed head, SETF prefixes and split rows, a vibrato Set is a 3-byte
        // ramp. The pulse slot is exact on its own layout and stays on it.
        //
        // Like the rows above, a coordinate is stored only where the walker has one: the pair a
        // parked curve head is drawn held on is the last it walked, and `NO_CURVE_ROW` means the
        // slot has no head at all.
        let row_into = |p: Option<crate::edpack3::Playhead>| -> Option<(u8, u8)> {
            let (row, into) = p.and_then(|p| Some((u8::try_from(p.row?).ok()?, u8::try_from(p.into_row?).ok()?)))?;
            (row != NO_CURVE_ROW).then_some((row, into))
        };
        for (slot, pair) in [(2usize, vr.pulse.map(|p| (p.local, p.left))),
                             (3, row_into(r.filt)),
                             (song::VIB_SLOT, row_into(vr.vib))] {
            match (lane_head(slot)[v], pair) {
                (Head::Idle, _) => {
                    PLAY_CURVE[slot][v].store(NO_CURVE_ROW, Ordering::Relaxed);
                    PLAY_CLEFT[slot][v].store(0, Ordering::Relaxed);
                }
                (_, Some((off, left))) => {
                    PLAY_CURVE[slot][v].store(off, Ordering::Relaxed);
                    PLAY_CLEFT[slot][v].store(left, Ordering::Relaxed);
                }
                (_, None) => {}
            }
        }
        for (slot, p) in [(2usize, vr.pulse), (3, r.filt), (song::VIB_SLOT, vr.vib)] {
            let src = p.and_then(|p| match p.src {
                crate::pack3::place::Src::Lane(l) => Some(l),
                crate::pack3::place::Src::Packer => None,
            });
            // The one cutoff walker's program stands until it walks another's rows: parked, it
            // holds the last value the program it walked set, and the packer's bytes name none.
            if slot == 3 && src.is_none() {
                continue;
            }
            PLAY_CURVE_SRC[slot][v].store(src.unwrap_or(u16::MAX), Ordering::Relaxed);
        }
    }
}

// The emulated preview's audio-thread state. The 64KB bus is allocated once when the
// stream is built, never in the callback, and `writes` keeps its capacity across frames,
// so a frame in emulated mode allocates nothing.
struct Emu {
    bus: cpu6502::Bus,
    cpu: cpu6502::Cpu,
    play: u16,
    /// Calls to `play` per frame: N on a multispeed export, read off the timer its init latched.
    calls: u8,
    ready: bool,
}

// Load a packed .sid into the emulated player and run its init, pushing init's writes
// ($15/$17/$18, set once and never again) straight to the chip. Not per-frame work.
fn emu_load(emu: &mut Emu, image: &[u8], sid: &mut Sid) {
    let (load, body, init, play) = cpu6502::load_psid(image);
    emu.bus.ram.fill(0);
    emu.bus.load(load, &body);
    emu.cpu = cpu6502::Cpu::default();
    emu.play = play;
    emu.bus.writes.clear();
    emu.cpu.run_call(&mut emu.bus, init);
    for &(_, r, v) in emu.bus.writes.iter() {
        sid.write(r, v);
    }
    // The PSID speed word says CIA; the latch init wrote says how fast.
    let speed = u32::from_be_bytes([image[0x12], image[0x13], image[0x14], image[0x15]]);
    let t = emu.bus.ram[0xdc04] as u32 | (emu.bus.ram[0xdc05] as u32) << 8;
    emu.calls = if speed == 0 || t == 0 {
        1
    } else {
        ((PAL_FRAME as f64 / (t + 1) as f64).round() as u8).max(1)
    };
    emu.ready = true;
}

// One emulated frame: run the real player code, then clock the chip between its writes at
// their true cycle offsets. `shadow` receives the unmuted register file for the scopes.
#[allow(clippy::too_many_arguments)]
fn emu_frame(
    emu: &mut Emu,
    sid: &mut Sid,
    tmp: &mut [i16],
    max_cycles: u32,
    mask: u8,
    shadow: &mut [u8; 25],
    sink: impl FnMut(&[i16]),
) -> u64 {
    let base = emu_run(emu);
    render_writes(sid, &emu.bus.writes, base, tmp, max_cycles, mask, shadow, sink);
    // Returned so the scope/diagram publishers can turn this frame's absolute write
    // stamps into offsets from its start; the caller's emu.cpu.cycles is the end by now.
    base
}

// One frame of the packed image's calls, its writes left in `emu.bus.writes`; the frame's base.
fn emu_run(emu: &mut Emu) -> u64 {
    let base = emu.cpu.cycles;
    emu.bus.writes.clear();
    // N calls a frame sit on CIA 1 timer A's grid; stamped there as `Preview::play_frame` stamps
    // them (`grid_stamp`), or reSIDfp hears the whole frame's work inside its first 1/N.
    let period = PAL_FRAME as u64 / emu.calls as u64;
    let mut endc = base;
    for i in 0..emu.calls as u64 {
        let (c0, first) = (emu.cpu.cycles, emu.bus.writes.len());
        emu.cpu.run_call(&mut emu.bus, emu.play);
        let at = if emu.calls < 2 { c0 } else { (base + i * period).max(endc) };
        for w in emu.bus.writes[first..].iter_mut() {
            w.0 = at + (w.0 - c0);
        }
        endc = at + (emu.cpu.cycles - c0);
    }
    base
}

// Write the whole SID register file ($00-$18) to `dst`, isolating voice `v`: the
// other two voices keep KEEPS_RUNNING so their oscillators still run
// -- preserving v's hard-sync / ring-mod source -- while producing no audible
// output. dst.clock() then yields voice v soloed (post-filter if dst's filter is
// enabled, raw waveform if not). Control regs are $04/$0b/$12 (== r/7 for those r).
// Spaced uniformly (WRITE_GAP), unlike the audio path, which lands every write on its true
// cycle: the scope draws a shape rather than measuring onset timing; samples produced between stores go into the same windows. Returns cycles consumed.
fn scope_isolate_write(
    dst: &mut Sid,
    regs: &[u8; 25],
    writes: &[(u8, u8)],
    lead: usize, // leading writes made between frames: back to back, as the audio chip took them
    v: usize,
    wtmp: &mut [i16],
    otmp: &mut [i16],
    wav: &mut Vec<i16>,
    osc: &mut Vec<i16>,
) -> u32 {
    // $15/$17/$18 (cutoff lo, res/filt, volume) come off the published register file: a frame
    // in which no command touched them writes none of them, and a scope chip that never saw
    // the volume renders silence. The envelope registers too: a held live note writes its AD/SR
    // once, in the trigger frame, and that frame can be the one the bounded try-lock queue drops
    // -- the scope chip would then see the gate (the flush writes the control byte every frame)
    // but decay to a sustain of 0, and the ADSR head and the piano keys would show a silent note
    // the audio chip is sounding. Both writes only set values, so the file's are re-stated every
    // frame; the control bytes are not, since the file holds the frame's end state and a gate
    // edge inside the frame's own writes must stay an edge.
    const STATIC_REGS: [u8; 9] = [0x05, 0x06, 0x0c, 0x0d, 0x13, 0x14, 0x15, 0x17, 0x18];
    let mut used = 0;
    for &r in STATIC_REGS.iter() {
        dst.write(r, regs[r as usize]);
    }
    for (i, &(r, val)) in writes.iter().enumerate() {
        let masked = if matches!(r, 0x04 | 0x0b | 0x12) && (r / 7) as usize != v {
            val & KEEPS_RUNNING
        } else {
            val
        };
        dst.write(r, masked);
        if i < lead {
            continue;
        }
        let n = dst.clock_scope(WRITE_GAP, wtmp, otmp, v);
        wav.extend_from_slice(&wtmp[..n]);
        osc.extend_from_slice(&otmp[..n]);
        used += WRITE_GAP;
    }
    used
}

// A freshly reset reSIDfp chip seeds its 23-bit noise shift register to a static
// 0x7fffff and needs the TEST bit held ~1s (SHIFT_REGISTER_RESET_8580R5 = 986000 cycles)
// to reshuffle it, so the first note's noise reads as a uniform outlier vs later notes
// (whose LFSR is already running), and the output DC/filter is still settling. Run the
// oscillator with the noise waveform briefly to shuffle the LFSR and let the DC settle;
// output discarded. Only on a real chip reset (startup / the Reset Chip button), never
// per play -- so once warm the chip stays warm across stop/play.
fn warmup_chip(sid: &mut Sid, max_cycles: u32) {
    // A real chip has no emulation to warm and would only sound the burst: the tap sees none of it.
    let tap = sid.set_tap(None);
    warmup_untapped(sid, max_cycles);
    sid.set_tap(tap);
}

fn warmup_untapped(sid: &mut Sid, max_cycles: u32) {
    let mut tmp = [0i16; 4096];
    for v in 0u8..3 {
        let b = v * 7;
        sid.write(b, 0xff); // FREQ lo/hi = max: oscillator (and thus the LFSR) run fast
        sid.write(b + 1, 0xff);
        sid.write(b + 4, 0x81); // noise waveform + gate
    }
    let mut warm: u32 = CYCLES_PER_FRAME * 12; // ~0.24s: well past 23 LFSR shifts and DC settling
    while warm > 0 {
        let step = warm.min(max_cycles.max(1));
        let _ = sid.clock(step, &mut tmp);
        warm -= step;
    }
    for r in 0u8..=0x18 {
        sid.write(r, 0); // clear regs; the player repopulates all of them every frame
    }
    // ...and let our own transient go. The burst above leaves the output stage charged, and
    // handing over there rides a decaying DC across the song's first third of a second -- which
    // is where the first note is, so the cure would print its own symptom. Clock silence until
    // it has settled; discarded like the rest.
    let mut settle: u32 = CYCLES_PER_FRAME * 20;
    while settle > 0 {
        let step = settle.min(max_cycles.max(1));
        let _ = sid.clock(step, &mut tmp);
        settle -= step;
    }
}

// Build an output stream for the device's sample format, its callback the engine's.
fn build_stream<T>(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    channels: usize,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + 'static,
{
    // the board paces the engine, and this stream plays what the engine made, as the board plays it
    if let Some(f) = board::following() {
        return board::follower_stream::<T>(device, cfg, f);
    }
    let mut engine = engine::<T>(cfg, channels);
    device.build_output_stream(
        *cfg,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| engine(data, device_queue(info.timestamp())),
        |e| {
            eprintln!("audio stream error: {e}");
            // Unplugged or switched off, or -- WASAPI's word for a stream on the default device when
            // the default moves -- left on a device it no longer plays: the audio thread opens the
            // output again.
            if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) {
                OUTPUT_LOST.store(true, Ordering::Release);
                if let Some(t) = AUDIO_THREAD.get() {
                    t.unpark();
                }
            }
        },
        None,
    )
}

// How long a buffer waits to be heard, as the device's timestamps put it: what it has queued ahead
// of the callback. A queue longer than the view clock keeps frames of is no device's but a broken
// timestamp, and the clock keeps the last it believed: cpal 0.18.2's ASIO host counts every step
// back in a driver's clock as the 49.7-day wrap of the counter it is read from, which a driver
// jittering back a few times a second carries past 64 bits in minutes, and from then on, until the
// stream is opened again, `playback` stands centuries after `callback`.
fn device_queue(ts: cpal::OutputStreamTimestamp) -> Option<f64> {
    let most = VIEW_FRAMES as f64 * CYCLES_PER_FRAME as f64 / CLOCK_PAL;
    ts.playback.checked_duration_since(ts.callback).map(|d| d.as_secs_f64()).filter(|&q| q < most)
}

// The engine, a buffer at a time, told how long the buffer waits to be heard where that is known:
// what a device's callback runs, or the clock's when no device is open (`engine_clock`). The
// callback is the only thing that touches the emulated machine, so its state stays single-owner.
fn engine<T>(cfg: &cpal::StreamConfig, channels: usize) -> Box<dyn FnMut(&mut [T], Option<f64>) + Send>
where
    T: SizedSample + FromSample<f32>,
{
    engine_with(cfg, channels, None)
}

// `engine`, its chip keeping in `tap` what it is told, for a board that plays the same (`board`).
fn engine_with<T>(cfg: &cpal::StreamConfig, channels: usize, tap: Option<std::sync::Arc<Mutex<sidfp::Tap>>>)
    -> Box<dyn FnMut(&mut [T], Option<f64>) + Send>
where
    T: SizedSample + FromSample<f32>,
{
    let mut sid = Sid::new();
    sid.set_sampling(CLOCK_PAL, cfg.sample_rate);
    OUT_RATE.store(cfg.sample_rate, Ordering::Relaxed);
    // a stream counts its output samples from 0: the landings and the steps played on the last one's
    // count stand nowhere on this one's
    for l in &LANDED {
        l.clear();
    }
    VIEW_CLOCK.lock().unwrap().nplayed = 0;
    let mut leftover: VecDeque<i16> = VecDeque::new();
    let mut feed = Feed::new();
    // Carried across frames so a step landing exactly on a frame boundary is measured -- which
    // is where a gate write puts one.
    let mut last_sample: i16 = 0;
    let mut tmp = [0i16; 4096];
    // Cap cycles per clock() call so its output never overflows tmp (reSIDfp emits
    // ~cycles*rate/clock samples in one shot, unbounded by the buffer length).
    let max_cycles =
        ((tmp.len() as u64 - 2) * CLOCK_PAL as u64 / cfg.sample_rate.max(1) as u64) as u32;
    warmup_chip(&mut sid, max_cycles); // the constructor reset the chip cold; warm it once
    sid.set_tap(tap);

    // Main-output scope: decimate the mono output into ~4s of (min,max) bins. State
    // lives here (single-owner, like `leftover`); one bin every `decim` output samples.
    let decim = (4 * cfg.sample_rate.max(1) as usize / MAIN_BINS).max(1);
    let (mut bin_lo, mut bin_hi, mut bin_n) = (i16::MAX, i16::MIN, 0usize);
    let mut pending: Vec<(i16, i16)> = Vec::new();

    // Output fade gain: ramps toward 1.0 while playing, 0.0 while stopped/paused, over
    // ~6ms. The SID output is DC-biased and a note sits far from zero, so a hard 0-fill
    // on stop (or a hard onset on play) is a step the DAC's AC-coupling rings out as a
    // click/thump. Ramping the output to/from silence removes the step at its source.
    let mut gain: f32 = 0.0;
    let ramp_inc = 1.0 / (0.006 * cfg.sample_rate.max(1) as f32);
    // ...and a file a file window plays (`file_play`), faded in and out the same way.
    let mut file_gain: f32 = 0.0;
    // The transport as the last callback saw it, so the edge into Stop can be acted on here.
    let mut prev_transport: u8 = 0;

    // Emulated-preview state, allocated here so the callback never does (see Emu).
    let mut emu = Emu {
        bus: cpu6502::Bus::new(),
        cpu: cpu6502::Cpu::default(),
        play: 0,
        calls: 1,
        ready: false,
    };
    let mut emu_regs = [0u8; 25]; // the emulated register file, for the scopes
    // The preview machine: the packed player running the live song's image. Built here, from the
    // image the edit side stages, and owned solely by the callback -- so nothing but this thread
    // ever touches the emulated RAM.
    let mut ed: Option<Preview> = None;
    let mut ed_regs = [0u8; 25];
    // Writes the machine made between frames (init, re-seat, seek, live notes, hush) and the voices
    // a live note reset the rate counter of, held for the next published frame: the scope and
    // signal-path chips replay published frames only, so without them they never see a live
    // note's AD/SR at all. Stamped before the frame's base, so they land on its cycle 0.
    let mut between: Vec<(u64, u8, u8)> = Vec::new();
    let mut between_resync = 0u8;
    let mut bend = LiveBend { applied: [1.0; 3] };
    // the wheel's move the frames have played, which lands at the first frame after it (`LAND_WHEEL`)
    let mut wheel_seen: u32 = WHEEL_SEQ.load(Ordering::Acquire);
    let mut tick_frac: (u32, u32, u32) = (u32::MAX, 0, 6); // (tick, frames into it, last tick's length)
    let mut bent: Vec<(u64, u8, u8)> = Vec::with_capacity(64);
    // each call of the frame by the instruments its writes carry (`play_keyed`), and its mask
    let mut keys: Vec<(u64, [u8; 3])> = Vec::with_capacity(17);
    let mut masks: Vec<(u64, u8)> = Vec::with_capacity(17);
    let mut metro = metro::Metro::new(cfg.sample_rate);
    // the count-in running (`count_in`), with the frames of it run
    let mut counting: Option<(CountIn, u32)> = None;
    // a count-in of clicks alone has ended in the buffer before, and the song walks from here
    let mut count_ended = false;
    // a frame's length in output samples, which a multispeed frame's calls share
    let frame_len = CYCLES_PER_FRAME as f64 * cfg.sample_rate as f64 / CLOCK_PAL;
    // The view clock's side of the callback (`VIEW_CLOCK`): output samples written, bins
    // completed, and the transport frames begun since the last publish that landed.
    let rate = cfg.sample_rate.max(1) as f64;
    let cfg_rate = cfg.sample_rate.max(1) as u64;
    let mut out_samples: u64 = 0;
    // Counted on from the ring's own count (`MAIN_PRODUCED`): from 0 in a stream opened again, the
    // view clock would put the output wave's head far behind every bin the ring holds.
    let mut bins_made: u64 = MAIN_PRODUCED.load(Ordering::Relaxed);
    let mut view_frames: Vec<(u64, u32)> = Vec::with_capacity(VIEW_FRAMES);
    let mut view_steps: Vec<(u64, u32)> = Vec::with_capacity(VIEW_FRAMES);
    let mut view_jump = false; // a seek, a rewind or a fresh machine since the last publish
    let mut jump_tick: u32 = 0; // ...and the machine's tick where it landed (`ViewClock::landed`)
    let (mut clock_at, mut clock_s, mut clock_from): (Option<std::time::Instant>, u64, u64) = (None, 0, 0);
    let mut clock_queued: Option<f64> = None; // the device's queue ahead of a callback, in samples

    Box::new(
        move |data: &mut [T], queued: Option<f64>| {
            let cb_at = std::time::Instant::now();
            if let Some(q) = queued {
                let half = (data.len() / channels.max(1)) as f64 / rate / 2.0;
                KEY_DELAY.store(((q + half) as f32).to_bits(), Ordering::Relaxed);
            }
            // A file a file window plays: its queue in place of everything below, which waits,
            // the machine untouched, until its fade out ends it.
            let file = FILE_PLAY_ON.load(Ordering::Acquire);
            if file != 0 {
                let span = output_span(OUTPUT_PAIR.load(Ordering::Relaxed), channels);
                let mut q = FILE_PLAY_Q.lock().unwrap();
                let mut peak = 0.0f32;
                for f in 0..data.len() / channels.max(1) {
                    file_gain = if file == 1 { (file_gain + ramp_inc).min(1.0) } else { (file_gain - ramp_inc).max(0.0) };
                    let s = (q.pop_front().unwrap_or(0) as f32 / 32768.0 * file_gain).clamp(-1.0, 1.0);
                    peak = peak.max(s.abs());
                    let v = T::from_sample(s);
                    for c in 0..channels {
                        data[f * channels + c] = if span.contains(&c) { v } else { T::EQUILIBRIUM };
                    }
                }
                OUT_PEAK.store(peak.to_bits(), Ordering::Relaxed);
                // not where a run started meanwhile, whose queue this is
                if file == 2 && file_gain == 0.0 && FILE_PLAY_ON.compare_exchange(2, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    q.clear();
                }
                return;
            }
            // Let the machine go. A song loaded that the packer refused has no image, and the
            // machine still holds the previous song -- which would keep playing under the new
            // song's arrangement, drawn by every view. Before the adoption below, because there
            // is nothing to adopt.
            if PREVIEW_DROP.swap(false, Ordering::Acquire) {
                ed = None;
                // The hard cut `stop()` makes, and for its reason: gate off with the fastest
                // release and mute the master, without resetting the chip, so no sustaining note
                // rings on into the silence. Done here rather than left to RESET, whose own
                // branch waits for the fade and never runs once this callback returns zeros.
                for v in 0u8..3 {
                    let b = v * 7;
                    sid.write(b + 4, 0);
                    sid.write(b + 6, 0);
                }
                sid.write(0x18, 0);
                // Four frames clocked in no time at all: a board, whose chip releases in its own
                // time, is given the writes above and none of the time.
                let tap = sid.set_tap(None);
                let mut flush = CYCLES_PER_FRAME * 4;
                while flush > 0 {
                    let step = flush.min(max_cycles.max(1));
                    let _ = sid.clock(step, &mut tmp);
                    flush -= step;
                }
                sid.set_tap(tap);
                feed.abandon();
                leftover.clear();
                metro.abandon();
                RESET.store(false, Ordering::Relaxed);
            }
            // Adopt a rebuilt image. RELOAD re-inits (a new song), REPUSH re-seats (a structural
            // edit), TABLE_PUSH neither (a value edit -- the layout did not move). try_lock so a
            // packing edit thread never stalls audio; the flags stay raised if it is busy.
            let want_image = RELOAD.load(Ordering::Acquire)
                || REPUSH.load(Ordering::Acquire)
                || TABLE_PUSH.load(Ordering::Acquire);
            if want_image {
                if let Ok(mut guard) = ED_IMAGE.try_lock() {
                    let fresh = RELOAD.swap(false, Ordering::Acquire) || ed.is_none();
                    let mut reseat = REPUSH.swap(false, Ordering::Acquire);
                    TABLE_PUSH.store(false, Ordering::Release);
                    // take(): the image is the machine's now. A later swap with no new image
                    // stages nothing, which is what the ed.is_none() guard above covers.
                    if let Some(img) = guard.take() {
                        match ed.as_mut() {
                            Some(m) if !fresh => {
                                // a value edit re-seats too when its image moved the layout
                                // (the song's first Vibrato adds a record column): the voices'
                                // pointers still address the old blob
                                match m.reload(img) {
                                    Ok(moved) => reseat |= moved,
                                    Err(e) => eprintln!("preview: {e}"),
                                }
                            }
                            _ => ed = Preview::new(img).map_err(|e| eprintln!("preview: {e}")).ok(),
                        }
                    }
                    if let Some(m) = ed.as_mut() {
                        if fresh {
                            m.init();
                            push_writes(&mut sid, &m.bus.writes, &mut ed_regs);
                            between.extend_from_slice(&m.bus.writes);
                            feed.abandon();
                            leftover.clear();
                            metro.abandon();
                            // a fresh machine sounds nothing for a take to release, and a release
                            // left pending would cut whatever a later edit's re-seat finds playing
                            REC_HUSH.store(0, Ordering::Relaxed);
                            stand_at(m.tick());
                            view_frames.clear();
                            view_steps.clear();
                            (view_jump, jump_tick) = (true, m.tick());
                        } else if reseat {
                            // Soft re-seat (`reseat_edit`, not `reseat`): the sounding note is not
                            // gated off and re-triggered, so a no-op edit is inaudible, and the
                            // in-flight tick's countdown is carried so a replayed TEMPO does not
                            // retime the grid under the composer's hands. A transport seek is the
                            // other gesture and does release, which is why `Preview` has two
                            // routines for this. `leftover` is kept for the same
                            // reason -- dropping a frame of resampled output would be the click
                            // the fade exists to remove.
                            let unplayed = m.unplayed();
                            if let Err(e) = m.reseat_edit() {
                                eprintln!("preview: {e}");
                            }
                            // At the song's start that re-seat is an `init`, which takes a held
                            // key's note with it: struck again, under the new image.
                            if unplayed {
                                for v in (0..3).filter(|&v| LIVE_ON_LAST[v].load(Ordering::Relaxed)) {
                                    LIVE_TIE[v].store(false, Ordering::Relaxed);
                                    LIVE_TRIG[v].store(true, Ordering::Release);
                                }
                            }
                            push_writes(&mut sid, &m.bus.writes, &mut ed_regs);
                            between.extend_from_slice(&m.bus.writes);
                            // the voices a take has just begun holding go quiet (`REC_HUSH`), the
                            // frame under way's writes to them with it, which the old image made --
                            // all but a held key's own note, and a key held where the song's own note
                            // has the voice plays again once it is quiet (`take_hush`)
                            let (held, again) = take_hush(std::array::from_fn(|v| m.sounding(v)), REC_HUSH.swap(0, Ordering::Relaxed));
                            if held != 0 {
                                feed.drop_voices(held);
                                m.bus.writes.clear();
                                m.hush_voices(held);
                                push_writes(&mut sid, &m.bus.writes, &mut ed_regs);
                                between.extend_from_slice(&m.bus.writes);
                                for v in (0..3).filter(|&v| again & (1 << v) != 0) {
                                    LIVE_TIE[v].store(false, Ordering::Relaxed);
                                    LIVE_TRIG[v].store(true, Ordering::Release);
                                }
                            }
                            // Republish the re-seated playhead and release playhead() back onto
                            // PLAY_TICK: after the re-seat the two agree, so the handoff is
                            // seamless. Deterministic here rather than left to the next tick,
                            // since a small buffer may not tick this callback at all.
                            PLAY_TICK.store(m.tick(), Ordering::Relaxed);
                            MACHINE_TICK.store(m.tick(), Ordering::Relaxed);
                        }
                    }
                    // Cleared whenever the re-push was consumed, not only when an image was
                    // adopted. `RESEAT_PENDING` means "read SEEK_TICK, the machine has not caught
                    // up yet", and two edits in quick succession can leave REPUSH raised with
                    // `ED_IMAGE` already taken by the callback that ran between the stage and the
                    // flag -- so the branch above finds no image, the flag is swapped false, and
                    // nothing else would ever clear the gate. The playhead would then sit at the
                    // re-seat target for ever on a song that is audibly playing, which is a frozen
                    // readout and not a frozen player.
                    if reseat {
                        RESEAT_PENDING.store(false, Ordering::Release);
                    }
                }
            }
            // Hand the player its loop locators when they change. Before the RESET path below so
            // a play-from-start (init) seats at a freshly-set start point. The player runs the
            // loop itself from here on -- the audio thread never steers it per frame.
            // The loop is two absolute ticks, not locators and per-voice seats: the host owns
            // the transport, so "at the end tick, seek to the loop-back tick" is the whole of it
            // and the seats are what the seek derives. `loop_a` is where play starts and is not
            // the player's business at all.
            if CYCLE_DIRTY.load(Ordering::Acquire) {
                if let Some(m) = ed.as_mut() {
                    CYCLE_DIRTY.store(false, Ordering::Release);
                    m.set_loop(CYCLE_ON.load(Ordering::Relaxed).then(|| {
                        (CYCLE_BACK_TICK.load(Ordering::Relaxed), CYCLE_END_TICK.load(Ordering::Relaxed))
                    }));
                    m.set_loop_stop(!LOOP_WRAP.load(Ordering::Relaxed) && !STRETCH_ON.load(Ordering::Relaxed));
                }
            }
            // stop() sets RESET + TRANSPORT=0; defer the rewind + graceful cut until the
            // output has faded out (gain reaches 0), so the fade acts on the real note
            // instead of on already-muted silence. While gain > 0 the note stays gated on.
            // An armed voice keeps the engine alive at full gain, so there is no fade to wait
            // for: the rewind runs at once (HUSH has already cut the notes). Waiting would leave it
            // never running, and HUSH's gate-off with it, so a Play after a Stop would sound no
            // voice at all.
            let rewound = RESET.load(Ordering::Relaxed) && (gain <= 0.0 || MONITOR_MASK.load(Ordering::Relaxed) != 0);
            if rewound {
                RESET.store(false, Ordering::Relaxed);
                let here = RESET_TICK.load(Ordering::Relaxed);
                if let Some(m) = ed.as_mut() {
                    // rewind cursors; the chip stays warm (no cold reset)
                    if here == 0 {
                        m.init();
                    } else if let Err(e) = m.rewind_to(here) {
                        eprintln!("preview: {e}");
                    }
                }
                stand_at(here);
                view_frames.clear();
                view_steps.clear();
                (view_jump, jump_tick) = (true, here);
                // the band starts again with the first frame played from the start, as at a seek
                RASTER_FRESH.store(true, Ordering::Relaxed);
                // Rewind the packed audition image too: re-running its init is its only rewind
                // (it has no seek, so it goes on from a pause). Handled by the EMU_RELOAD block below.
                if PREVIEW_EMU.load(Ordering::Relaxed) && here == 0 {
                    EMU_RELOAD.store(true, Ordering::Release);
                }
                // Hard-cut every voice without resetting the chip (keep the noise LFSR / DC
                // warm): gate off with the fastest release + mute the master volume, then
                // clock it out so no ringing/long-release/noise note lingers into the next
                // play. Since stop does not reset() the SID, an un-cut note would otherwise
                // sound on resume. Muting keeps the output DC step (a stop click) smaller than
                // a reset would; the next frame restores volume + the voices on resume.
                for v in 0u8..3 {
                    let b = v * 7;
                    sid.write(b + 4, 0); // control: gate off, all waveforms off
                    sid.write(b + 6, 0); // sustain/release = 0 -> envelope falls to 0 in ~7ms
                }
                sid.write(0x18, 0); // master volume 0
                let tap = sid.set_tap(None); // the board is given the writes and none of the time
                let mut flush = CYCLES_PER_FRAME * 4;
                while flush > 0 {
                    let step = flush.min(max_cycles.max(1));
                    let _ = sid.clock(step, &mut tmp);
                    flush -= step;
                }
                sid.set_tap(tap);
                feed.abandon();
                leftover.clear();
                metro.abandon();
            }
            // Swap in a freshly packed image (the export-audition toggle, or a re-pack after an
            // edit) and re-run its init. try_lock so a packing host thread never stalls audio.
            if EMU_RELOAD.load(Ordering::Acquire) {
                if let Ok(guard) = EMU_IMAGE.try_lock() {
                    if let Some(img) = guard.as_ref() {
                        emu_load(&mut emu, img, &mut sid);
                        feed.abandon();
                    }
                    EMU_RELOAD.store(false, Ordering::Release);
                }
            }
            if RESET_CHIP.swap(false, Ordering::Relaxed) {
                // reset() does not rebuild the DAC tables, so re-apply the model, and with it the
                // chip's leakage: this is also the path set_dac_leakage_mode uses to take hold.
                sid.set_model(SID_MODEL.load(Ordering::Relaxed));
                sid.reset(); // hard reset, then re-warm so the next
                warmup_chip(&mut sid, max_cycles); // note is not a cold-chip outlier
                SCOPE_RESET.store(true, Ordering::Relaxed);
                feed.abandon();
                leftover.clear();
                metro.abandon();
            }
            // Once per callback, and here rather than beside the render: every path below this
            // can return early -- a stopped, faded-out transport renders nothing at all -- and a
            // reset taken while stopped has to clear the alarm it was clicked from. At most one
            // buffer stale, which is not a delay anyone can see in a header.
            publish_noise_lock(&sid);
            let Some(m) = ed.as_mut() else {
                // No image yet (start-up, or a song the packer refuses): silence, not a panic.
                for s in data.iter_mut() {
                    *s = T::from_sample(0.0f32);
                }
                return;
            };
            let mut sought = SEEK_REQ.swap(false, Ordering::Acquire);
            // `init` plays tick 0 at once, with no frame before it for a release or a hard restart.
            // So a jump there while the song plays is a Stop's rewind -- its gate-off, its fade and its
            // cut -- and the song goes on from tick 0 as a Play after a Stop does. A Pause has had its
            // rewind already.
            if sought && SEEK_TICK.load(Ordering::Acquire) == 0 && prev_transport == 1 {
                sought = false;
                HUSH.store(true, Ordering::Release);
                RESET_TICK.store(0, Ordering::Relaxed);
                RESET.store(true, Ordering::Relaxed);
            }
            // A rewind waiting for its fade, a Stop's or a jump's: the song stands meanwhile, and a
            // Play in that time plays from the start once the rewind is through.
            let rewinding = RESET.load(Ordering::Relaxed);
            if sought {
                if let Err(e) = m.jump(SEEK_TICK.load(Ordering::Acquire)) {
                    eprintln!("preview: {e}");
                }
                stand_at(m.tick());
                view_frames.clear();
                view_steps.clear();
                (view_jump, jump_tick) = (true, m.tick());
                // A jump lands somewhere with its own cost, so the band starts again from here,
                // with the first frame played there: stopped, the last stretch's numbers stand.
                // The synced loop's wrap does not come through this path (`Preview::loop_check`
                // seeks inside the walk), and deliberately: a loop is one passage played over,
                // and its band is the passage's.
                RASTER_FRESH.store(true, Ordering::Relaxed);
                push_writes(&mut sid, &m.bus.writes, &mut ed_regs);
                between.extend_from_slice(&m.bus.writes);
                feed.abandon();
                leftover.clear();
                metro.abandon();
            }
            // Drain live play-along events (before the render below). One note-on + one
            // note-off per voice per buffer is plenty: each voice is monophonic and key events
            // are far slower than the buffer rate.
            // a count-in plays the keys as the stopped transport does: the song is not walking
            let stopped = TRANSPORT.load(Ordering::Relaxed) != 1 || COUNTING.load(Ordering::Relaxed);
            between_resync |= land_keys(m, &mut sid, &mut ed_regs, &mut between, &mut feed, stopped, &mut last_sample,
                                        out_samples + leftover.len() as u64);
            // Stop/pause gate-off: an armed voice keeps `alive` true, so the RESET path above
            // (which only fires once the output has faded out) never runs and a held note would
            // sustain forever. Cut every voice here, on the transport transition.
            if HUSH.swap(false, Ordering::Acquire) {
                feed.abandon();
                m.hush();
                push_writes(&mut sid, &m.bus.writes, &mut ed_regs);
                between.extend_from_slice(&m.bus.writes);
            }
            let transport = TRANSPORT.load(Ordering::Acquire);
            // The rasterline readout describes one continuous stretch of playback: Play begins a
            // new one, and a stop or a pause leaves the last standing to be read.
            let started = transport == 1 && prev_transport != 1;
            if started {
                RASTER_FRESH.store(true, Ordering::Relaxed);
                // from a stop and not a pause, the bars' scale starts again too
                if prev_transport == 0 {
                    RASTER_HOLD_FRESH.store(true, Ordering::Relaxed);
                }
            }
            if RASTER_CLEAR.swap(false, Ordering::Relaxed) {
                raster_reset();
                RASTER_HOLD.store(0, Ordering::Relaxed);
            }
            prev_transport = transport;
            let playing = transport == 1;
            // The song goes on from here as it does played to here, after a jump: one made while it plays,
            // or the place a Play starts from -- once a rewind waiting for its fade has put the machine there.
            if (started || (sought || rewound) && playing) && !rewinding {
                if let Ok(mut g) = THERE.try_lock() {
                    if let Some(t) = g.take_if(|t| t.tick == m.tick()) {
                        m.take_over(t);
                    }
                }
            }
            // The Chase, where the song starts walking: at Play, at a jump made while it plays, and
            // after a count-in of clicks alone, a buffer on from where it ended.
            let counted = std::mem::take(&mut count_ended);
            if (started || (sought || counted || rewound) && playing) && CHASE.load(Ordering::Relaxed) && !COUNTING.load(Ordering::Relaxed) && !rewinding {
                between_resync |= chase_notes(m, &mut sid, &mut ed_regs, &mut between);
            }
            // The count-in `play` worked out runs from here, frame by frame, and a Pause or a Stop
            // ends it with the transport.
            if !playing {
                counting = None;
            } else if rewinding {
                // it counts from the song's start, once the rewind has put the song there
            } else if let Ok(mut c) = COUNT_IN.try_lock() {
                if let Some(c) = c.take() {
                    counting = Some((c, 0));
                }
            }
            let mon_mask = MONITOR_MASK.load(Ordering::Relaxed);
            // Monitoring keeps the engine alive (and at full gain) while stopped so a held
            // play-along note sounds.
            let alive = playing || mon_mask != 0;
            let gain_target = if alive && !rewinding { 1.0f32 } else { 0.0f32 };
            // Not alive, or a rewind waiting, and already faded out: cheap steady-state silence,
            // skip the player. While fading out (gain still > 0) we fall through and keep rendering
            // so the ramp acts on real audio.
            if (!alive || rewinding) && gain <= 0.0 {
                for s in data.iter_mut() {
                    *s = T::from_sample(0.0f32);
                }
                // ...but a seek or a rewind made meanwhile reaches the view clock, or a Play from there
                // reads the head off the frames played before it until its first buffer is published
                if view_jump {
                    if let Ok(mut c) = VIEW_CLOCK.try_lock() {
                        (c.nframes, c.nsteps, c.landed) = (0, 0, jump_tick);
                        view_jump = false;
                    }
                }
                return;
            }
            let nframes = data.len() / channels.max(1);
            let silent = OUTPUT_SILENT.load(Ordering::Relaxed);
            // the board plays the chip, and this output the metronome alone (`board`)
            let chip = if board::COMPUTER_PLAYS_CHIP.load(Ordering::Relaxed) { 1.0f32 } else { 0.0 };
            let s_begin = out_samples;
            // The chip runs only as far as this buffer needs (`produce`): a frame begins once the last
            // has been clocked through, and is clocked as far as the samples still to write.
            produce(&mut feed, &mut sid, &mut tmp, max_cycles, cfg_rate, nframes, &mut leftover, &mut last_sample,
                    |feed, sid, ahead| {
                let mask = VOICE_MASK.load(Ordering::Relaxed);
                // The export-audition toggle: the packed image drives the chip instead, so
                // what is heard is the .sid a composer would ship. Playback only -- the
                // packed walk has no seek, no live edit and no readbacks, which is what
                // makes it an audition rather than an editing mode.
                let emu_active = PREVIEW_EMU.load(Ordering::Relaxed) && emu.ready;
                if emu_active && playing {
                    let fbase = emu_run(&mut emu);
                    for &(_, r, v) in &emu.bus.writes {
                        if (r as usize) < emu_regs.len() {
                            emu_regs[r as usize] = v;
                        }
                    }
                    feed.start(&emu.bus.writes, fbase, mask, &emu_regs, 0);
                    feed.between.clear();
                    publish_regs(&emu_regs);
                    publish_raster((emu.cpu.cycles - fbase) as u32);
                } else {
                    // One player frame -> SID writes at their true cycles -> reSIDfp
                    // samples. While stopped but monitoring, render only the armed live
                    // voices (no song walk).
                    let pre = m.regs();
                    let walks = playing && counting.is_none() && !rewinding;
                    let live = if walks {
                        // `play_frame`, not `play_call`: a multispeed song calls the player
                        // N times a frame (`MULTI`, the header) and the transport counts
                        // calls, not frames -- which is the rule every host-side count takes.
                        // The calls before the last publish their readbacks on the way: a walker
                        // that runs out between two of them shows the rows it walked.
                        play_keyed(m, &mut keys, |m| publish_lanes(&m.read(), 0x07));
                        // The loop's end stops the song with the transport's Loop off: the machine holds
                        // there, and the next callback's gate-off and rewind are a Stop's, standing on
                        // the loop's start -- here, since the machine is the one that knows where it stands
                        if m.ended() && TRANSPORT.load(Ordering::Relaxed) == 1 {
                            JUMPED.store(true, Ordering::Release);
                            TRANSPORT.store(0, Ordering::Relaxed);
                            HUSH.store(true, Ordering::Release);
                            RESET_TICK.store(CYCLE_START_TICK.load(Ordering::Relaxed), Ordering::Relaxed);
                            RESET.store(true, Ordering::Relaxed);
                            LOOP_ENDED.store(true, Ordering::Release);
                        }
                        publish_raster(m.frame_cycles());
                        PLAY_TICK.store(m.tick(), Ordering::Relaxed);
                        MACHINE_TICK.store(m.tick(), Ordering::Relaxed);
                        view_frames.push((out_samples + ahead as u64, m.tick())); // its samples start at this one
                        let calls = m.img.packed.multi.max(1) as f64;
                        for &(call, step) in m.begun() {
                            view_steps.push((out_samples + ahead as u64 + (call as f64 * frame_len / calls) as u64, step));
                        }
                        // Click while recording off (`Params::rec_click`) silences the song's beats while
                        // a take runs or is about to; the bars a take waits through are heard anyway
                        let heard = metro::on() && !(TAKE_READY.load(Ordering::Relaxed) && !metro::rec_click());
                        metro.frame(m.begun(), out_samples + ahead as u64, frame_len, m.img.packed.multi.max(1),
                                    PREROLL_TO.load(Ordering::Relaxed), heard);
                        // ...and those bars end once the take's step has begun, a take or not: here,
                        // where the machine's tick is the truth, and not by the heard position, which
                        // still names where the last playback stopped until frames reach it
                        let to = PREROLL_TO.load(Ordering::Relaxed);
                        if to > 0 && m.tick() > to {
                            PREROLL_TO.store(0, Ordering::Relaxed);
                        }
                        // ...and the loop's start a take waits for, the same way
                        let punch = PUNCH_AT.load(Ordering::Relaxed);
                        if punch > 0 && m.tick() > punch {
                            PUNCH_AT.store(0, Ordering::Relaxed);
                        }
                        // frames into this tick over the last whole tick's length; a jump
                        // (seek, loop) keeps the old length, which is the best guess there
                        let t = m.tick();
                        if t != tick_frac.0 {
                            if t == tick_frac.0.wrapping_add(1) {
                                tick_frac.2 = tick_frac.1.max(1);
                            }
                            tick_frac = (t, 0, tick_frac.2);
                        }
                        PLAY_FRAC.store((tick_frac.1 as f32 / tick_frac.2 as f32).min(0.999).to_bits(), Ordering::Relaxed);
                        tick_frac.1 += 1;
                        0x07
                    } else {
                        // A count-in's frame: its clicks, with the song standing where the take
                        // starts and the keys sounding as while stopped.
                        let done = counting.as_mut().is_some_and(|(c, f)| {
                            let calls = m.img.packed.multi.max(1) as f64;
                            // the last frame places the clicks after it too: a beat no longer than the
                            // take's lead-in ends after the count-in has handed the song back
                            let last = *f + 1 >= c.frames;
                            for &(at, call, first) in c.clicks.iter().filter(|k| k.0 == *f || last && k.0 > *f) {
                                let off = ((at - *f) as f64 * calls + call as f64) * frame_len / calls;
                                metro.count(out_samples + ahead as u64 + off as u64, first);
                            }
                            let sounded = c.clicks.iter().filter(|k| k.0 <= *f).count();
                            COUNT_LEFT.store((c.clicks.len() + 1).saturating_sub(sounded).min(c.clicks.len()) as u32, Ordering::Relaxed);
                            *f += 1;
                            *f >= c.frames
                        });
                        if done {
                            counting = None;
                            count_ended = true;
                            COUNTING.store(false, Ordering::Relaxed);
                            COUNT_LEFT.store(0, Ordering::Relaxed);
                        }
                        monitor_live(m, sid, mon_mask, &mut keys)
                    };
                    // The frame's last readback, for the overlay. The solo mask goes by `keys`
                    // instead: this is the state a note's first call was entered with, which still
                    // names the note before it.
                    let rd = m.read();
                    publish_lanes(&rd, live);
                    let regs = m.regs();
                    for (r, b) in ed_regs.iter_mut().enumerate() {
                        *b = regs[r];
                    }
                    call_masks(&keys, mask, instr_solo(), instr_mute(), &mut masks);
                    let wheel = WHEEL_SEQ.load(Ordering::Acquire);
                    if wheel != wheel_seen {
                        wheel_seen = wheel;
                        publish_landing(LAND_WHEEL, wheel, if walks { 0 } else { LANDED_STOPPED }, out_samples + ahead as u64, CYCLES_PER_FRAME);
                    }
                    bend.apply(&pre, &m.bus.writes, m.frame_base(), &mut bent);
                    for &(_, r, v) in &bent {
                        if (r as usize) < ed_regs.len() {
                            ed_regs[r as usize] = v;
                        }
                    }
                    publish_regs(&ed_regs);
                    // The frame's registers go to the scope and signal-path threads (which do
                    // the heavy rendering off this realtime callback) once it is done
                    // (`Feed::finish`), with the writes made before it began.
                    feed.start_keyed(&bent, m.frame_base(), &masks, &ed_regs, between_resync);
                    std::mem::swap(&mut feed.between, &mut between);
                    between.clear();
                    between_resync = 0;
                }
            });
            let mut peak = 0.0f32;
            let span = output_span(OUTPUT_PAIR.load(Ordering::Relaxed), channels);
            for f in 0..nframes {
                let raw = leftover.pop_front().unwrap_or(0);
                // this sample's share of the metronome, by the index `Metro::frame` placed it at
                let click = metro.next(out_samples);
                out_samples += 1;
                // Fold this output sample into the current main-output bin (min/max).
                if MAIN_SCOPE_ACTIVE.load(Ordering::Relaxed) {
                    bin_lo = bin_lo.min(raw);
                    bin_hi = bin_hi.max(raw);
                    bin_n += 1;
                    if bin_n >= decim {
                        pending.push((bin_lo, bin_hi));
                        bins_made += 1;
                        (bin_lo, bin_hi, bin_n) = (i16::MAX, i16::MIN, 0);
                    }
                }
                // Step the fade gain once per output frame toward the transport target.
                if gain < gain_target {
                    gain = (gain + ramp_inc).min(gain_target);
                } else if gain > gain_target {
                    gain = (gain - ramp_inc).max(gain_target);
                }
                // The click takes the chip's fade out and not its fade in, which would swallow the
                // first beat's rise.
                let click = if gain_target > 0.0 { click } else { click * gain };
                let s = if silent { 0.0 } else { (raw as f32 / 32768.0 * gain * chip + click).clamp(-1.0, 1.0) };
                peak = peak.max(s.abs());
                let v = T::from_sample(s);
                for c in 0..channels {
                    data[f * channels + c] = if span.contains(&c) { v } else { T::EQUILIBRIUM };
                }
            }
            OUT_PEAK.store(peak.to_bits(), Ordering::Relaxed);
            // Publish completed bins in one try_lock (never stall audio); keep pending if
            // the reader holds the lock, capped so it can't grow without bound.
            if !pending.is_empty() {
                if let Ok(mut q) = MAIN_SCOPE.try_lock() {
                    MAIN_PRODUCED.fetch_add(pending.len() as u64, Ordering::Relaxed);
                    q.extend(pending.drain(..));
                    while q.len() > MAIN_RING {
                        q.pop_front();
                    }
                } else if pending.len() > MAIN_RING {
                    let excess = pending.len() - MAIN_RING;
                    pending.drain(0..excess);
                }
            }
            // The view clock. The stamp is the callback's wake-up, which the scheduler jitters by a
            // millisecond or so, and a view reading on from it would jump that much at every
            // buffer -- so it is where the previous stamp says this buffer begins, pulled a
            // twentieth of the way to the wake-up (which still follows the device clock's drift),
            // and a miss of more than a buffer (the stream starting, or a stop that wrote nothing)
            // starts it again.
            let span = (out_samples - s_begin) as f64 / rate;
            clock_at = Some(match clock_at {
                Some(p) => {
                    let pred = p + std::time::Duration::from_secs_f64((s_begin - clock_s) as f64 / rate);
                    let late = cb_at.saturating_duration_since(pred).as_secs_f64();
                    let early = pred.saturating_duration_since(cb_at).as_secs_f64();
                    if late.max(early) > span {
                        clock_from = s_begin;
                        cb_at
                    } else if late > 0.0 {
                        pred + std::time::Duration::from_secs_f64(late / 20.0)
                    } else {
                        pred - std::time::Duration::from_secs_f64(early / 20.0)
                    }
                }
                None => {
                    clock_from = s_begin;
                    cb_at
                }
            });
            clock_s = s_begin;
            // Pulled a twentieth of the way too, as the stamp is: the queue moves by up to a buffer
            // with where in the device's period the callback woke.
            if let Some(q) = queued.map(|q| q * rate) {
                clock_queued = Some(clock_queued.map_or(q, |p| p + (q - p) / 20.0));
            }
            // A reader holding the lock costs the views one buffer's stamp (they read on from the
            // last one), never the audio a wait.
            if let Ok(mut c) = VIEW_CLOCK.try_lock() {
                // A jump starts the ring again (and drops the frames still waiting from before
                // it), so a view reading behind it sees where the jump lands.
                if view_jump {
                    (c.nframes, c.nsteps, c.landed) = (0, 0, jump_tick);
                    view_jump = false;
                }
                c.at = clock_at;
                c.from = clock_from;
                c.s0 = s_begin;
                c.s1 = out_samples;
                c.queued = clock_queued;
                c.rate = rate;
                c.bins = bins_made as f64 + bin_n as f64 / decim as f64;
                c.decim = decim as f64;
                for &fr in &view_frames {
                    let i = c.nframes % VIEW_FRAMES;
                    c.frames[i] = fr;
                    c.nframes += 1;
                }
                view_frames.clear();
                for &st in &view_steps {
                    let i = c.nsteps % VIEW_FRAMES;
                    c.steps[i] = st;
                    c.nsteps += 1;
                    let j = c.nplayed % VIEW_FRAMES;
                    c.played[j] = st;
                    c.nplayed += 1;
                }
                view_steps.clear();
            } else if view_frames.len() > VIEW_FRAMES / 2 {
                let excess = view_frames.len() - VIEW_FRAMES / 2;
                view_frames.drain(0..excess);
                let excess = view_steps.len().saturating_sub(VIEW_FRAMES / 2);
                view_steps.drain(0..excess);
            }
        },
    )
}

// Pick the output config, preferring the audio-graph rate over cpal's default pick.
// A Linux-only concern: cpal's ALSA backend (under PipeWire) can report 44100 for a
// device whose graph actually runs at 48000, making us the lone off-rate client. The
// server then resamples us and, with default.clock.allowed-rates set, switches the
// whole hardware clock to 44100 on connect and back on disconnect -- gapping every
// other app's audio (worst on our shutdown, when it reverts). Prefer 48000 (the near-
// universal modern default) so no per-client resample/clock-switch is needed; fall back
// to the device default if it isn't offered.
//
// WASAPI (shared) and CoreAudio report the real engine/device rate via
// default_output_config, and forcing a different rate there would add an engine
// resample (Windows) or switch the whole device (macOS) -- so off Linux, trust the
// default, where the chip can run at it (`config_at`). SIDBASE_RATE overrides on any
// platform for odd hardware.
fn pick_output_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, String> {
    let default = device.default_output_config().map_err(|e| format!("no default output config: {e}"))?;
    let own = default.sample_rate();
    let asked = std::env::var("SIDBASE_RATE").ok().and_then(|s| s.parse::<u32>().ok())
        .or(cfg!(target_os = "linux").then_some(48000));
    let at = |rate| {
        device
            .supported_output_configs()
            .ok()?
            .filter(|c| {
                c.channels() == default.channels()
                    && c.sample_format() == default.sample_format()
                    && c.min_sample_rate() <= rate
                    && rate <= c.max_sample_rate()
            })
            .map(|c| c.with_sample_rate(rate))
            .next()
    };
    config_at(own, default.clone(), asked, at)
        .ok_or_else(|| format!("a sample rate of {own} Hz, where SIDbase plays at 8 to 192 kHz"))
}

// The rates the chip is let run at. reSIDfp's resampler builds its tables from the rate unchecked:
// at 0, and from some 219 kHz up, clocking it reads outside them and the program crashes.
const CHIP_RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

// What to open a device with, whose own config, at `own` Hz, is `default`: `at` the rate `asked`
// for where the device has it, else its own -- or, where the chip cannot run at that, 48 kHz. That
// is a DAC set to 352.8 or 384 kHz, and an interface's driver that answers 0 until something
// streams on it, as Realtek's does. None where the device has not got 48 kHz either.
fn config_at<C>(own: u32, default: C, asked: Option<u32>, at: impl FnOnce(u32) -> Option<C>) -> Option<C> {
    let runs = CHIP_RATES.contains(&own);
    let want = asked.filter(|r| CHIP_RATES.contains(r)).or((!runs).then_some(48000));
    want.filter(|&r| r != own).and_then(at).or(runs.then_some(default))
}

// Low latency: a key heard in under 10 ms, a switch, off by default, kept with the editor's
// settings. Left to the system, PipeWire's ALSA plugin runs the stream in 512-frame callbacks
// played 32 ms after them. cpal's ALSA host takes the size asked for as its callback's and keeps
// two callbacks queued, and PipeWire plays them a third later: 128 frames are played 8 ms after
// their callback (256, 16 ms), and the chip is clocked a callback at a time (`Feed`), so that is
// all a key waits for. But PipeWire runs every program on the device in the smallest period any
// of them asks for, so while it is on a browser plays in 2.67 ms periods too, which can break up
// its audio. Elsewhere 256 frames: a callback's on CoreAudio, the ring's on WASAPI.
static LOW_LATENCY: AtomicBool = AtomicBool::new(false);
const LOW_LATENCY_FRAMES: u32 = if cfg!(target_os = "linux") { 128 } else { 256 };
static AUDIO_THREAD: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
// How long a key waits to be heard, in seconds (f32 bits): the device's queue ahead of a callback,
// as it reports it, and half a callback for where a key falls between two. 0 before any.
static KEY_DELAY: AtomicU32 = AtomicU32::new(0);

/// Switch the small buffer on or off. The stream is opened again for it, so the transport stops,
/// and the song is handed to the new stream from the top.
pub fn set_low_latency(on: bool) {
    if LOW_LATENCY.swap(on, Ordering::Relaxed) != on {
        if let Some(t) = AUDIO_THREAD.get() {
            stop();
            t.unpark();
        }
    }
}

pub fn low_latency() -> bool {
    LOW_LATENCY.load(Ordering::Relaxed)
}

// Whether the stream open now is on the small buffer: the switch asks, and a silent stream or a
// device refusing the size answers otherwise.
static SMALL_BUFFER: AtomicBool = AtomicBool::new(false);

pub fn small_buffer() -> bool {
    SMALL_BUFFER.load(Ordering::Relaxed)
}

/// How long after its key a note is heard, as far as the audio device decides it, in seconds:
/// None until the stream has played.
pub fn key_delay() -> Option<f64> {
    let d = f32::from_bits(KEY_DELAY.load(Ordering::Relaxed)) as f64;
    (d > 0.0).then_some(d)
}

// Where the sound goes. A device is asked for by the name the system gives it, None being the
// system's default output, followed when the system picks another; asks are counted, so the audio
// thread can tell one came while it was parked.
static OUTPUT_DEVICE: Mutex<Option<String>> = Mutex::new(None);
static OUTPUT_ASKS: AtomicU32 = AtomicU32::new(0);
// The driver the output is reached through, 1 for an audio interface's own (`Driver`), and the
// interface driver picked.
static OUTPUT_DRIVER: AtomicU8 = AtomicU8::new(0);
static INTERFACE_DEVICE: Mutex<Option<String>> = Mutex::new(None);
// An interface's driver is its maker's own code, run in this program, which it can take down. So its
// name stands in the file `DRIVER_MARK` says from just before it is loaded until its stream has held
// for DRIVER_HOLDS: a run it ended leaves the name there for the next start to read. And which is
// being opened, and since when: one that never answers holds the audio thread for good.
static DRIVER_MARK: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
static DRIVER_OPENING: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);
const DRIVER_HOLDS: std::time::Duration = std::time::Duration::from_secs(5);
// Set by a stream whose device has gone, for the audio thread to open the output again.
static OUTPUT_LOST: AtomicBool = AtomicBool::new(false);
// How often the audio thread looks at the devices while a stream plays, where they are listed: for
// a default the system has moved, and a device asked for coming back.
const OUTPUT_WATCH: std::time::Duration = std::time::Duration::from_secs(1);
// Whether a stream opened on the system's default moves with it: CoreAudio's default output unit
// does, and a WASAPI stream stays on the device it opened on.
const DEFAULT_FOLLOWS: bool = !cfg!(windows);
// The first of the two channels the sound is written to, the rest given silence -- or every
// channel the stream has, which is how a device is opened by default. The callback reads it each
// buffer, so a pick needs no stream opened again.
const ALL_CHANNELS: u32 = u32::MAX;
static OUTPUT_PAIR: AtomicU32 = AtomicU32::new(ALL_CHANNELS);
// What the audio thread opened last, and how many times it has opened one, or failed to.
static OUTPUT: Mutex<Output> = Mutex::new(Output::None);
static OUTPUT_OPENS: AtomicU32 = AtomicU32::new(0);
// cpal lists an ALSA device by opening it, both ways, for every name ALSA's configuration holds --
// each card's own hardware among them, from under the sound server that runs it. So on ALSA only
// the default plays, and the sound server's own settings say which device that is.
const LISTS_OUTPUTS: bool =
    !cfg!(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "netbsd"));

/// The output the audio thread opened last.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// None opened yet, or none at all (`set_no_device`).
    None,
    /// `device` plays, its stream `channels` wide at `rate` Hz. `missing` is the device asked for
    /// when no device had its name, and the system's default plays instead. `refused` is the
    /// interface driver picked when it did not open, and why: the system's audio plays instead.
    Open { device: String, channels: u16, rate: u32, missing: Option<String>, refused: Option<(String, String)> },
    /// Nothing plays, and why.
    Failed(String),
}

/// Play through the output device of this name (`output_devices`), or the system's default for
/// None. The stream is opened again for it, so the transport stops, as for Low latency's switch.
/// Asked for the device playing already nothing happens, while one that was not found or would
/// not open is looked for again. Before `start`, it is the device `start` opens. Where devices are
/// not listed (`lists_output_devices`), a name is dropped and the default plays.
pub fn set_output_device(name: Option<String>) {
    let name = name.filter(|_| LISTS_OUTPUTS);
    {
        let mut asked = OUTPUT_DEVICE.lock().unwrap();
        let retry = matches!(&*OUTPUT.lock().unwrap(), Output::Open { missing: Some(_), .. } | Output::Failed(_));
        if *asked == name && !retry {
            return;
        }
        *asked = name;
    }
    OUTPUT_ASKS.fetch_add(1, Ordering::Release);
    if let Some(t) = AUDIO_THREAD.get() {
        stop();
        t.unpark();
    }
}

/// The output device asked for, None for the system's default.
pub fn output_device() -> Option<String> {
    OUTPUT_DEVICE.lock().unwrap().clone()
}

/// How the output is reached: through the system's own audio, every device by its mixer and the
/// default followed, or through an audio interface's own driver, one at a time, at the buffer the
/// driver's own panel sets (`interface_drivers`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    System,
    Interface,
}

/// Whether an audio interface's own driver can be picked: on Windows.
pub fn interface_drivers() -> bool {
    cfg!(windows)
}

/// Reach the output through `driver`, an interface's only where `interface_drivers`. The stream is
/// opened again for it, so the transport stops, as for a device switched.
pub fn set_output_driver(driver: Driver) {
    let d = (driver == Driver::Interface && interface_drivers()) as u8;
    if OUTPUT_DRIVER.swap(d, Ordering::Relaxed) == d {
        return;
    }
    OUTPUT_ASKS.fetch_add(1, Ordering::Release);
    if let Some(t) = AUDIO_THREAD.get() {
        stop();
        t.unpark();
    }
}

pub fn output_driver() -> Driver {
    if OUTPUT_DRIVER.load(Ordering::Relaxed) == 1 { Driver::Interface } else { Driver::System }
}

/// Play through the interface driver of this name (`interface_devices`), as `set_output_device` does
/// among the system's devices; it opens the output again only while the output is reached through an
/// interface's driver. None, with such a driver asked for, is what settings saved before one had to be
/// picked hold: the first that opens, which is the pick from then on.
pub fn set_interface_device(name: Option<String>) {
    {
        let mut asked = INTERFACE_DEVICE.lock().unwrap();
        let retry = matches!(&*OUTPUT.lock().unwrap(), Output::Open { refused: Some(_), .. } | Output::Failed(_));
        if *asked == name && !retry {
            return;
        }
        *asked = name;
    }
    if output_driver() == Driver::Interface {
        OUTPUT_ASKS.fetch_add(1, Ordering::Release);
        if let Some(t) = AUDIO_THREAD.get() {
            stop();
            t.unpark();
        }
    }
}

/// The interface driver picked.
pub fn interface_device() -> Option<String> {
    INTERFACE_DEVICE.lock().unwrap().clone()
}

/// The interface drivers installed, by the names `set_interface_device` takes, off the system's list
/// of them: none is loaded for it, so one whose interface is switched off is listed as well. Asking
/// can take a tenth of a second.
#[cfg(windows)]
pub fn interface_devices() -> Vec<String> {
    asio_sys::Asio::new().driver_names()
}

#[cfg(not(windows))]
pub fn interface_devices() -> Vec<String> {
    Vec::new()
}

/// The file an interface driver's name stands in while it opens and for a few seconds after, for the
/// next start to read where the driver ended the program: set before `start`, and None as the program
/// ends by itself, from when on the file is the caller's.
pub fn set_driver_mark(file: Option<std::path::PathBuf>) {
    *DRIVER_MARK.lock().unwrap() = file;
}

/// The interface driver being opened, and how long it has been: None once it has answered.
pub fn driver_opening() -> Option<(String, std::time::Duration)> {
    DRIVER_OPENING.lock().unwrap().as_ref().map(|(n, at)| (n.clone(), at.elapsed()))
}

// Nothing to do about a file that cannot be written: the driver is opened all the same.
fn mark_driver(name: Option<&str>) {
    if let Some(file) = &*DRIVER_MARK.lock().unwrap() {
        let _ = match name {
            Some(n) => std::fs::write(file, n),
            None => std::fs::remove_file(file),
        };
    }
}

/// Write the sound to the two channels from `first`, counted from 0, and silence to the rest --
/// or to every channel for None, as a device is opened by default. It holds from the next buffer
/// on, and a pair the device has not got plays on every channel.
pub fn set_output_channels(first: Option<u16>) {
    OUTPUT_PAIR.store(first.map_or(ALL_CHANNELS, u32::from), Ordering::Relaxed);
}

pub fn output_channels() -> Option<u16> {
    u16::try_from(OUTPUT_PAIR.load(Ordering::Relaxed)).ok()
}

/// What the audio thread opened last, and a count of its opens, failed ones too: it moves once the
/// stream a switch asked for has opened, or failed to.
pub fn output() -> (Output, u32) {
    (OUTPUT.lock().unwrap().clone(), OUTPUT_OPENS.load(Ordering::Acquire))
}

/// Whether output devices are listed and picked here: not on ALSA, where the sound server's own
/// settings choose the device the default plays through.
pub fn lists_output_devices() -> bool {
    LISTS_OUTPUTS
}

/// The output devices there are, by the names `set_output_device` takes, and the system's default
/// one -- none where devices are not listed (`lists_output_devices`) or with no device
/// (`set_no_device`). Asking can take a tenth of a second.
pub fn output_devices() -> (Vec<String>, Option<String>) {
    if NO_DEVICE.load(Ordering::Relaxed) || !LISTS_OUTPUTS {
        return (Vec::new(), None);
    }
    let host = cpal::default_host();
    let mut names: Vec<String> = Vec::new();
    for d in host.output_devices().into_iter().flatten() {
        if let Some(n) = device_name(&d) {
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    (names, host.default_output_device().and_then(|d| device_name(&d)))
}

// A device by the name the output list and `set_output_device` use: the system's own for it.
fn device_name(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|d| d.name().to_string())
}

// The channels of each frame the sound goes to, in a stream `channels` wide: the pair from `first`,
// or every channel when no pair is asked for or the stream has not got it.
fn output_span(first: u32, channels: usize) -> std::ops::Range<usize> {
    let first = first as usize;
    if first < channels {
        first..(first + 2).min(channels)
    } else {
        0..channels
    }
}

// Whether the output is opened again, the song stopping, without anyone switching it: the device
// has gone (`lost`); the system's default output has `moved` under a stream playing on it that does
// not follow it, or under no stream at all; or the device asked for, missing when the stream
// opened, is `listed` now -- asked only then, as listing takes a while.
fn output_reopens(lost: bool, out: &Output, asked: Option<&str>, moved: bool, follows: bool,
                  listed: impl FnOnce(&str) -> bool) -> bool {
    match out {
        _ if lost => true,
        Output::None => false,
        Output::Failed(_) => moved,
        Output::Open { missing, .. } => {
            let on_default = asked.is_none() || missing.is_some();
            (on_default && moved && !follows) || missing.as_deref().is_some_and(listed)
        }
    }
}

// Runs on its own thread: opens the output asked for (`set_output_device`), plays, and parks to
// keep the (non-Send) stream alive, opening it again when the output or the buffer is switched or
// when `output_reopens` says -- or, wanting no device, runs the engine on its own clock. A failure
// logs and waits -- the window still comes up.
fn audio_thread() {
    AUDIO_THREAD.set(std::thread::current()).ok();
    if NO_DEVICE.load(Ordering::Relaxed) {
        return engine_clock();
    }
    let host = cpal::default_host();
    let mut first = true;
    loop {
        let asked = LOW_LATENCY.load(Ordering::Relaxed);
        // read before the name, so a switch landing between the two opens again
        let asks = OUTPUT_ASKS.load(Ordering::Acquire);
        let interface = output_driver() == Driver::Interface;
        let pick = INTERFACE_DEVICE.lock().unwrap().clone();
        let name = OUTPUT_DEVICE.lock().unwrap().clone();
        // start() staged the song's image before this thread spawned, and the callback adopts it
        // and runs its init on the first buffer. A stream opened again starts with no machine, so
        // the song is staged for it once more.
        if !first {
            restage();
            if PREVIEW_EMU.load(Ordering::Relaxed) {
                EMU_RELOAD.store(true, Ordering::Release);
            }
            RELOAD.store(true, Ordering::Release);
        }
        first = false;
        KEY_DELAY.store(0, Ordering::Relaxed); // the old stream's figure says nothing of the new one
        SMALL_BUFFER.store(false, Ordering::Relaxed);
        OUTPUT_LOST.store(false, Ordering::Release); // what the last stream said is answered here
        // The board, when it is asked for, plays until the output is asked for again -- or until it
        // refuses or goes, when the computer's audio below plays a machine staged once more.
        if board::wanted(asks) {
            let open = || match interface.then(|| open_interface(pick.clone())) {
                Some(Ok(open)) => Ok(open),
                Some(Err(refused)) => open_output(&host, name.clone(), asked, Some(refused)),
                None => open_output(&host, name.clone(), asked, None),
            };
            let again = board::run(asks, asked, open);
            mark_driver(None);
            if again {
                continue;
            }
            restage();
            if PREVIEW_EMU.load(Ordering::Relaxed) {
                EMU_RELOAD.store(true, Ordering::Release);
            }
            RELOAD.store(true, Ordering::Release);
            OUTPUT_LOST.store(false, Ordering::Release);
        }
        let default = || host.default_output_device().and_then(|d| device_name(&d));
        let then = LISTS_OUTPUTS.then(default).flatten();
        let (opened, on_interface) = match interface.then(|| open_interface(pick)) {
            Some(Ok(open)) => (Ok(open), true),
            Some(Err(refused)) => {
                eprintln!("audio: {} did not open: {}; the system's audio plays instead", refused.0, refused.1);
                (open_output(&host, name.clone(), asked, Some(refused)), false)
            }
            None => (open_output(&host, name.clone(), asked, None), false),
        };
        let mut marked = on_interface.then(std::time::Instant::now);
        // An interface's driver has no default to follow, so on one only the stream's own word that
        // it is lost opens it again.
        let watch = LISTS_OUTPUTS && !on_interface;
        let (stream, out) = match opened {
            Ok((s, out)) => (Some(s), out),
            Err(e) => {
                eprintln!("audio: {e}");
                (None, Output::Failed(e))
            }
        };
        *OUTPUT.lock().unwrap() = out.clone();
        OUTPUT_OPENS.fetch_add(1, Ordering::Release);
        while LOW_LATENCY.load(Ordering::Relaxed) == asked && OUTPUT_ASKS.load(Ordering::Acquire) == asks {
            if let Some(at) = marked {
                std::thread::park_timeout(DRIVER_HOLDS.saturating_sub(at.elapsed()));
                if at.elapsed() >= DRIVER_HOLDS {
                    mark_driver(None);
                    marked = None;
                }
            } else if !watch {
                std::thread::park();
            } else {
                std::thread::park_timeout(OUTPUT_WATCH);
            }
            let lost = OUTPUT_LOST.load(Ordering::Acquire);
            let moved = watch && default() != then;
            let listed = |n: &str| watch && host.output_devices().is_ok_and(|mut ds| ds.any(|d| device_name(&d).is_some_and(|d| d == n)));
            if output_reopens(lost, &out, name.as_deref(), moved, DEFAULT_FOLLOWS, listed) {
                eprintln!("audio: the output moved; opening it again");
                stop();
                break;
            }
        }
        drop(stream);
        if marked.is_some() {
            mark_driver(None);
        }
    }
}

// Open the interface driver picked, at the buffer its own panel sets, or say which did not open and
// why. No other is loaded. With none picked, the first that opens is the pick from here on.
#[cfg(windows)]
fn open_interface(pick: Option<String>) -> Result<(cpal::Stream, Output), (String, String)> {
    let first = pick.is_none();
    let mut refused = ("An interface driver".to_owned(), "none is installed".to_owned());
    for name in pick.map_or_else(interface_devices, |n| vec![n]) {
        mark_driver(Some(&name));
        *DRIVER_OPENING.lock().unwrap() = Some((name.clone(), std::time::Instant::now()));
        let opened = open_driver(&name);
        *DRIVER_OPENING.lock().unwrap() = None;
        match opened {
            Ok(open) => {
                if first {
                    INTERFACE_DEVICE.lock().unwrap().get_or_insert(name);
                }
                return Ok(open);
            }
            Err(why) => {
                mark_driver(None);
                refused = (name, why);
            }
        }
    }
    Err(refused)
}

#[cfg(windows)]
fn open_driver(name: &str) -> Result<(cpal::Stream, Output), String> {
    let host = cpal::host_from_id(cpal::HostId::Asio).map_err(|e| e.to_string())?;
    let device = host.device_by_id(&cpal::DeviceId::new(cpal::HostId::Asio, name))
        .ok_or("switched off, unplugged, or in use by another program")?;
    open_device(&device, false)
}

#[cfg(not(windows))]
fn open_interface(pick: Option<String>) -> Result<(cpal::Stream, Output), (String, String)> {
    Err((pick.unwrap_or_default(), "no interface drivers here".into()))
}

// Open the output device named `name` -- the system's default for None, or when no device has that
// name -- on the small buffer when `small`, and start it playing. `refused`: the interface driver it
// plays in place of.
fn open_output(host: &cpal::Host, name: Option<String>, small: bool, refused: Option<(String, String)>) -> Result<(cpal::Stream, Output), String> {
    let found = name.as_deref().and_then(|n| host.output_devices().ok()?.find(|d| device_name(d).is_some_and(|d| d == n)));
    let missing = name.filter(|_| found.is_none());
    if let Some(n) = &missing {
        eprintln!("audio: no output device is named {n:?}; the system's default plays instead");
    }
    // a failure names the device: the default is none the composer picked
    let opened = found.or_else(|| host.default_output_device()).ok_or("no default output device".to_owned())
        .and_then(|d| open_device(&d, small).map_err(|e| format!("{}: {e}", device_name(&d).unwrap_or_default())));
    match (opened, refused) {
        (Ok((stream, Output::Open { device, channels, rate, .. })), refused) =>
            Ok((stream, Output::Open { device, channels, rate, missing, refused })),
        (Err(e), Some((driver, why))) => Err(format!("{driver}: {why}; and {e}")),
        (opened, _) => opened,
    }
}

// Open `device`, on the small buffer when `small`, and start it playing.
fn open_device(device: &cpal::Device, small: bool) -> Result<(cpal::Stream, Output), String> {
    let supported = pick_output_config(device)?;
    let channels = supported.channels() as usize;
    // a device with no float output is offered at its widest integers
    let build = |cfg: &cpal::StreamConfig| match supported.sample_format() {
        cpal::SampleFormat::F32 => Some(build_stream::<f32>(device, cfg, channels)),
        cpal::SampleFormat::I32 => Some(build_stream::<i32>(device, cfg, channels)),
        cpal::SampleFormat::I24 => Some(build_stream::<cpal::I24>(device, cfg, channels)),
        cpal::SampleFormat::I16 => Some(build_stream::<i16>(device, cfg, channels)),
        cpal::SampleFormat::U16 => Some(build_stream::<u16>(device, cfg, channels)),
        _ => None,
    };
    let mut cfg: cpal::StreamConfig = supported.clone().into();
    // A stream writing silence has nobody to answer quickly, and asking
    // would chop up whatever else the machine is playing.
    if small && !OUTPUT_SILENT.load(Ordering::Relaxed) {
        cfg.buffer_size = cpal::BufferSize::Fixed(match *supported.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } => LOW_LATENCY_FRAMES.clamp(min, max),
            cpal::SupportedBufferSize::Unknown => LOW_LATENCY_FRAMES,
        });
    }
    let mut stream =
        build(&cfg).ok_or_else(|| format!("unsupported sample format {:?}", supported.sample_format()))?;
    if let (Err(e), cpal::BufferSize::Fixed(n)) = (&stream, cfg.buffer_size) {
        eprintln!("audio: a {n}-frame buffer was refused ({e}); the device's own instead");
        cfg.buffer_size = cpal::BufferSize::Default;
        stream = build(&cfg).expect("the sample format was built a moment ago");
    }
    let stream = stream.map_err(|e| format!("build stream failed: {e}"))?;
    stream.play().map_err(|e| format!("play failed: {e}"))?;
    let device = device_name(device).unwrap_or_default();
    eprintln!("audio: {device}, {} Hz x{channels} channels, buffer {:?}", cfg.sample_rate, cfg.buffer_size);
    SMALL_BUFFER.store(matches!(cfg.buffer_size, cpal::BufferSize::Fixed(_)), Ordering::Relaxed);
    Ok((stream, Output::Open { device, channels: channels as u16, rate: cfg.sample_rate, missing: None, refused: None }))
}

// The engine with no device (`set_no_device`): a buffer of 1536 frames at 48 kHz at a time, at
// that pace, what it writes going nowhere. Its queue is the one buffer a device would be playing
// meanwhile: 32 ms, the delay PipeWire puts between a callback and its sound when left to choose.
// Having no buffer to size, it plays on through Low latency's switch, which stops the song.
fn engine_clock() {
    const RATE: u32 = 48000;
    const FRAMES: usize = 1536;
    let cfg = cpal::StreamConfig { channels: 2, sample_rate: RATE, buffer_size: cpal::BufferSize::Default };
    let period = std::time::Duration::from_secs_f64(FRAMES as f64 / RATE as f64);
    let mut buf = vec![0f32; FRAMES * 2];
    let mut engine = engine::<f32>(&cfg, 2);
    eprintln!("audio: no device -- the engine on a clock of {FRAMES} frames at {RATE} Hz");
    let mut due = std::time::Instant::now();
    loop {
        engine(&mut buf, Some(period.as_secs_f64()));
        due += period;
        // Behind -- a debug build under load -- it carries on from now, as a device that ran dry
        // would, rather than racing through what it missed.
        match due.checked_duration_since(std::time::Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            None => due = std::time::Instant::now(),
        }
    }
}

// Append a frame's per-voice samples to the rolling display windows (capped).
fn push_window(dst: &Mutex<[VecDeque<i16>; 3]>, src: &[Vec<i16>; 3], len: usize) {
    if let Ok(mut g) = dst.lock() {
        for v in 0..3 {
            g[v].extend(src[v].iter().copied());
            while g[v].len() > len {
                g[v].pop_front();
            }
        }
    }
}

// Renders the per-voice scopes off the realtime audio callback: consumes the
// register snapshots the audio thread publishes and runs 3 isolated SIDs (see
// scope_isolate_write), filling the raw-oscillator + filtered rolling windows.
// Its own SIDs run at a fixed 44.1kHz (display only). This decoupling is what
// keeps the ~3x scope cost out of the audio deadline (no underruns).
// Walk one retained frame on the replay chip, recording TRACE_SUBS samples of every voice as
// it goes. Writes land on their true cycles, exactly as the audio path placed them; samples are
// taken at the end of each sub-step. The audio clock() is used rather than clockSilent because
// the latter advances voice 3's envelope alone (SID.cpp), which cannot answer a per-voice
// question. Its samples -- the chip's post-filter output -- go to `out` when one is given (the
// still run's `filtered` row) and are discarded otherwise.
fn diag_trace_frame(
    sid: &mut Sid,
    regs: &mut [u8; 25],
    f: &ScopeFrame,
    buf: &mut [i16],
    max_cycles: u32,
    mut out: Option<&mut Vec<i16>>,
) -> TraceFrame {
    let mut tf = TraceFrame { pts: [[TracePoint::default(); TRACE_SUBS]; 3] };
    for v in (0..3).filter(|v| f.resync & (1 << v) != 0) {
        sid.env_resync(v);
    }
    let step = CYCLES_PER_FRAME / TRACE_SUBS as u32;
    let mut at = 0u32;
    let mut wi = 0usize;
    for sub in 0..TRACE_SUBS {
        // The last sub-step takes the remainder, so the frame ends exactly on CYCLES_PER_FRAME
        // however the division rounded -- otherwise the replay drifts a few cycles a frame.
        let target = if sub + 1 == TRACE_SUBS { CYCLES_PER_FRAME } else { (sub as u32 + 1) * step };
        while wi < f.nwrites as usize && (f.cycles[wi] as u32) < target {
            let c = f.cycles[wi] as u32;
            while at < c {
                let d = (c - at).min(max_cycles);
                let n = sid.clock(d, buf);
                if let Some(o) = out.as_deref_mut() {
                    o.extend_from_slice(&buf[..n]);
                }
                at += d;
            }
            let (r, v) = (f.writes[2 * wi], f.writes[2 * wi + 1]);
            if (r as usize) < regs.len() {
                regs[r as usize] = v;
            }
            sid.write(r, v);
            wi += 1;
        }
        while at < target {
            let d = (target - at).min(max_cycles);
            let n = sid.clock(d, buf);
            if let Some(o) = out.as_deref_mut() {
                o.extend_from_slice(&buf[..n]);
            }
            at += d;
        }
        for v in 0..3 {
            let b = v * 7;
            tf.pts[v][sub] = TracePoint {
                phase: sid.osc_phase(v),
                pw: u16::from_le_bytes([regs[b + 2], regs[b + 3]]) & 0x0fff,
                env: sid.env(v),
                ctl: regs[b + 4],
                state: sid.env_state(v),
                sustain: sid.env_sustain(v),
            };
        }
    }
    tf
}

// Walks the replay chip forward through the retained history, one frame at a time, laying down
// the trace. It only ever moves forward: the chip cannot be rewound, so falling off the back of
// the history is the one case that costs a rebuild, and at ~25x realtime it keeps up with
// playback with a lot to spare.
fn diag_thread() {
    const RATE: u32 = 44100;
    let mut sid = Sid::new();
    sid.set_sampling(CLOCK_PAL, RATE);
    // 4096 to match every other clock site here: warmup_chip clocks into a private buffer of
    // that size and takes max_cycles on trust, so a larger one derived from a larger buffer
    // overruns it. reSIDfp does not bound its output to the buffer it is handed.
    let mut buf = [0i16; 4096];
    let max_cycles = ((buf.len() as u64 - 2) * CLOCK_PAL as u64 / RATE as u64) as u32;
    warmup_chip(&mut sid, max_cycles);
    let mut regs = [0u8; 25];
    let mut next: Option<u64> = None; // absolute frame the chip is about to consume
    let mut epoch = DIAG_EPOCH.load(Ordering::Acquire);
    loop {
        // A capture reset (resume-from-frozen, or the panel toggled) renumbers from zero and
        // leaves the chip holding state from a span that no longer exists. Rebuild on it.
        let e = DIAG_EPOCH.load(Ordering::Acquire);
        if e != epoch {
            epoch = e;
            next = None;
        }
        if !DIAG_ACTIVE.load(Ordering::Relaxed) {
            next = None;
            std::thread::sleep(std::time::Duration::from_millis(30));
            continue;
        }
        // Base and frames under one lock: read apart, the audio callback can slide the ring
        // between them and every index is off by whatever it dropped.
        let taken = {
            let Ok(h) = DIAG_HIST.lock() else { continue };
            let base = DIAG_BASE.load(Ordering::Relaxed);
            let len = h.len() as u64;
            // Rebuild when starting, and when the chip has fallen off the back of the history:
            // the frames between where it stands and the new base are gone, so it cannot go on.
            let restart = next.map_or(true, |n| n < base);
            let want = if restart { base } else { next.unwrap() };
            if len == 0 || want >= base + len {
                None
            } else {
                Some((want, h[(want - base) as usize], restart, base))
            }
        };
        let Some((want, frame, restart, base)) = taken else {
            std::thread::sleep(std::time::Duration::from_millis(4));
            continue;
        };
        if restart {
            sid.set_model(SID_MODEL.load(Ordering::Relaxed));
            sid.reset();
            warmup_chip(&mut sid, max_cycles);
            // The chip never saw what happened before the history begins, so seed it with the
            // register file this frame ended on. Only the first frames of a trace are affected.
            regs = frame.regs;
            for (r, &v) in regs.iter().enumerate() {
                sid.write(r as u8, v);
            }
            if let Ok(mut t) = DIAG_TRACE.lock() {
                t.clear();
                TRACE_BASE.store(base, Ordering::Relaxed);
            }
        }
        let tf = diag_trace_frame(&mut sid, &mut regs, &frame, &mut buf, max_cycles, None);
        if let Ok(mut t) = DIAG_TRACE.lock() {
            t.push_back(tf);
            while t.len() > DIAG_FRAMES {
                t.pop_front();
                TRACE_BASE.fetch_add(1, Ordering::Relaxed);
            }
        }
        next = Some(want + 1);
    }
}

// Switch the signal-path view on (the panel is visible). Off by default: it costs the audio
// callback a second bounded publish per frame, and the replay chip about 1/25th of a core.
pub fn diag_active(on: bool) {
    if DIAG_ACTIVE.swap(on, Ordering::Relaxed) == on {
        return;
    }
    DIAG_FROZEN.store(false, Ordering::Relaxed);
    diag_reset();
}

// The span captured, as absolute frame numbers: (first, count). This is the trace's span, not
// the write history's -- the tracer lags the audio callback by a frame or two, and a window it
// has not reached yet has nothing to draw.
pub fn diag_window() -> (u64, usize) {
    let n = DIAG_TRACE.lock().map(|t| t.len()).unwrap_or(0);
    (TRACE_BASE.load(Ordering::Relaxed), n)
}

pub fn diag_frame_cycles() -> u32 {
    CYCLES_PER_FRAME
}

// Stop (or resume) feeding the capture. Parking the view freezes it, so the window being read
// stays exactly where it is however long the song plays on -- without this the ring slides and
// the frames under inspection eventually fall off the back. Resuming discards what was held and
// starts over, for the contiguity reason at DIAG_FROZEN.
pub fn diag_freeze(on: bool) {
    if DIAG_FROZEN.swap(on, Ordering::Relaxed) == on || on {
        return;
    }
    diag_reset();
}

fn diag_reset() {
    if let Ok(mut h) = DIAG_HIST.lock() {
        h.clear();
    }
    if let Ok(mut st) = DIAG_STEP.lock() {
        st.clear();
    }
    if let Ok(mut t) = DIAG_TRACE.lock() {
        t.clear();
    }
    DIAG_BASE.store(0, Ordering::Relaxed);
    TRACE_BASE.store(0, Ordering::Relaxed);
    DIAG_EPOCH.fetch_add(1, Ordering::Release);
}

// `frames` frames of voice `v`'s trace from absolute frame `first`, oldest first, TRACE_SUBS
// points per frame. Short (or empty) where the request runs past either end of what is held --
// the caller draws what it gets rather than being told the window it asked for does not exist.
pub fn diag_trace(first: u64, frames: usize, v: usize, stride: usize) -> Vec<TracePoint> {
    let Ok(t) = DIAG_TRACE.lock() else { return Vec::new() };
    let base = TRACE_BASE.load(Ordering::Relaxed);
    if v > 2 || first < base {
        return Vec::new();
    }
    // Every `stride`th point. A window wide enough to hunt across is hundreds of frames, and
    // copying all of it per UI frame would move megabytes to draw the same ~940 pixels; the
    // caller picks a stride that still lands a couple of points on each pixel. Never 0.
    let stride = stride.max(1);
    let start = (first - base) as usize;
    let mut out = Vec::with_capacity(frames * TRACE_SUBS.div_ceil(stride));
    for i in 0..frames {
        let Some(f) = t.get(start + i) else { break };
        out.extend(f.pts[v].iter().step_by(stride).copied());
    }
    out
}

// Points a strided fetch returns per frame -- the caller's cycle-to-index maths needs it.
pub fn diag_trace_subs(stride: usize) -> usize {
    TRACE_SUBS.div_ceil(stride.max(1))
}

// Every SID write in that span, as (cycles from the span's start, register, value). The lane
// showing what the player did and when, which is the half of a click no chip probe can see.
pub fn diag_writes(first: u64, frames: usize) -> Vec<(u32, u8, u8)> {
    let Ok(h) = DIAG_HIST.lock() else { return Vec::new() };
    let base = DIAG_BASE.load(Ordering::Relaxed);
    if first < base {
        return Vec::new();
    }
    let start = (first - base) as usize;
    let mut out = Vec::new();
    for i in 0..frames {
        let Some(f) = h.get(start + i) else { break };
        for w in 0..f.nwrites as usize {
            out.push((
                i as u32 * CYCLES_PER_FRAME + f.cycles[w] as u32,
                f.writes[2 * w],
                f.writes[2 * w + 1],
            ));
        }
    }
    out
}

// Every captured frame's worst output step, oldest first, aligned with diag_window()'s span.
// Raw on purpose: what counts as a click depends on the material, so the threshold is the
// caller's to choose (see DIAG_STEP).
pub fn diag_steps() -> Vec<(u16, u16)> {
    DIAG_STEP.lock().map(|s| s.iter().copied().collect()).unwrap_or_default()
}

// The register file a frame ended on -- the filter and volume settings, which the per-sample
// trace does not carry because they are not per-voice.
pub fn diag_frame_regs(frame: u64) -> Option<[u8; 25]> {
    let h = DIAG_HIST.lock().ok()?;
    let base = DIAG_BASE.load(Ordering::Relaxed);
    frame.checked_sub(base).and_then(|i| h.get(i as usize)).map(|f| f.regs)
}

fn scope_thread() {
    const RATE: u32 = 44100;
    let mut sids: [Sid; 3] = [Sid::new(), Sid::new(), Sid::new()];
    for s in sids.iter_mut() {
        s.set_sampling(CLOCK_PAL, RATE);
    }
    let mut wtmp = [0i16; 4096];
    let mut otmp = [0i16; 4096];
    let max_cycles = ((wtmp.len() as u64 - 2) * CLOCK_PAL as u64 / RATE as u64) as u32;
    for s in sids.iter_mut() {
        warmup_chip(s, max_cycles);
    } // warm cold scope chips (see warmup_chip)
    let mut osc: [Vec<i16>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut wav: [Vec<i16>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut env: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    loop {
        if SCOPE_RESET.swap(false, Ordering::Relaxed) {
            for s in sids.iter_mut() {
                s.set_model(SID_MODEL.load(Ordering::Relaxed));          // see the audio path
                s.reset();
                warmup_chip(s, max_cycles); // re-warm after the hard reset (Reset Chip button)
            }
            if let Ok(mut q) = SCOPE_REGS.lock() {
                q.clear();
            }
        }
        let snap = SCOPE_REGS.lock().ok().and_then(|mut q| q.pop_front());
        let Some(regs) = snap else {
            std::thread::sleep(std::time::Duration::from_millis(4));
            continue;
        };
        let rp = &regs.regs;
        let writes: Vec<(u8, u8)> = (0..regs.nwrites as usize)
            .map(|i| (regs.writes[2 * i], regs.writes[2 * i + 1]))
            .collect();
        for v in 0..3 {
            osc[v].clear();
            wav[v].clear();
            if regs.resync & (1 << v) != 0 {
                sids[v].env_resync(v);
            }
            let used = scope_isolate_write(
                &mut sids[v], rp, &writes, regs.lead as usize, v, &mut wtmp, &mut otmp, &mut wav[v], &mut osc[v]);
            // Clock the frame in ENV_SUBS slices so the envelope can be sampled sub-frame.
            let mut delta = CYCLES_PER_FRAME - used;
            let slice = delta / ENV_SUBS as u32;
            for s in 0..ENV_SUBS {
                let mut want = if s + 1 == ENV_SUBS { delta } else { slice.min(delta) };
                while want > 0 {
                    let step = want.min(max_cycles);
                    let n = sids[v].clock_scope(step, &mut wtmp, &mut otmp, v);
                    wav[v].extend_from_slice(&wtmp[..n]);
                    osc[v].extend_from_slice(&otmp[..n]);
                    want -= step;
                    delta -= step;
                }
                env[v].push(sids[v].env(v));
            }
        }
        push_window(&SCOPE_OSC, &osc, SCOPE_LEN);
        push_window(&SCOPE_WAVE, &wav, SCOPE_LEN);
        push_window(&SPECTRUM_PCM, &wav, spectrum::LEN);
        if let Ok(mut g) = SCOPE_ENV.lock() {
            for v in 0..3 {
                g[v].extend(env[v].iter().copied());
                while g[v].len() > ENV_LEN {
                    g[v].pop_front();
                }
                env[v].clear();
            }
            *SCOPE_ENV_STATE.lock().unwrap() = std::array::from_fn(|v| sids[v].env_state(v));
        }
    }
}

// Write mono 16-bit PCM to a .wav (self-test helper).
fn write_wav(path: &str, rate: u32, samples: &[i16]) {
    let mut w = audiofile::Wav::create(std::path::Path::new(path), rate).unwrap();
    w.push(samples).unwrap();
    w.finish().unwrap();
    let (peak, level, silent) = wav_level(rate, samples);
    eprintln!("wrote {} ({} samples, peak {peak}, level {level}){}", path, samples.len(),
              if silent { " -- SILENT" } else { "" });
}

// Peak and median frame level of a render, for write_wav's report. A render that carries no
// song is indistinguishable from a working one by sample count alone, and worse: the only
// non-zero content left is the deterministic startup artefact, so any two silent renders come
// out byte-identical. Two songs rendering to one md5 therefore means "both silent", not "the
// renderer ignores the song". The median over
// frame-sized windows is what makes the number honest: that artefact peaks at 2467 and decays
// over ~12 frames, so peak alone, or a mean, still reports a comfortable level on a render
// that is silent throughout.
fn wav_level(rate: u32, samples: &[i16]) -> (i32, u64, bool) {
    let peak = samples.iter().map(|&s| (s as i32).abs()).max().unwrap_or(0);
    let win = (rate / 50).max(1) as usize;
    let ac: Vec<u64> = samples
        .chunks_exact(win)
        .map(|c| {
            let mean = c.iter().map(|&s| s as i64).sum::<i64>() / win as i64;
            (c.iter().map(|&s| (s as i64 - mean).pow(2) as u64).sum::<u64>() / win as u64).isqrt()
        })
        .collect();
    // SILENT is decided on the shape, not on the median. A median of 0 says "most frames are
    // quiet", which a one-shot is by definition: a drum hit can render 17 sounding frames out of
    // 49 at peak 4700, and by its median would be marked SILENT beside a genuinely empty song at
    // peak 2467 -- the two indistinguishable in the report, which is the same failure the marker
    // exists to prevent, one level up.
    //
    // The startup artefact is a DC step at the very first frame decaying monotonically over
    // ~22 frames (271, 88, 75, 65, ... measured on an emptied song). So a render carrying
    // nothing never exceeds its own opening frame, and anything the player actually plays does.
    // Threshold-free, and it does not care how much of the render the sound occupies.
    let first = ac.first().copied().unwrap_or(0);
    let silent = ac.iter().copied().max().unwrap_or(0) <= first;
    let mut sorted = ac;
    sorted.sort_unstable();
    (peak, sorted.get(sorted.len() / 2).copied().unwrap_or(0), silent)
}

/// The preview machine, built exactly as the editor builds it: `pack3` lowers the song up the
/// packer's retry ladder, `asm6502` assembles `player3.flat.s` around it at the preview address,
/// and `init` has run. Public because every probe outside this crate wants the machine the
/// composer hears and not a stand-in -- which is what one image means.
///
/// It returns the refusal rather than panicking: a song the packer refuses is a fact a sweep
/// over many songs reports and counts, and `probe_machine` is the panicking form for a probe
/// that has no user to report to.
pub fn preview_for(song: &Song) -> Result<Preview, String> {
    Preview::for_song(song, &Opts::for_song(song, ""))
}

// The preview machine a probe drives: the same `Preview` the audio thread runs, built from the
// same image, so a probe measures the engine the composer hears rather than a stand-in. Panics
// on a song the packer refuses -- a probe has no user to report to, and silently measuring
// nothing is worse.
fn probe_machine(song: &Song) -> Preview {
    Preview::for_song(song, &Opts::for_song(song, "")).unwrap_or_else(|e| panic!("preview image: {e}"))
}

// Like trace_regs, but from the song's first step on, and first arms the synced DAW loop from the song's
// loop_a/r/b/on -- exercises the player-owned loop the audio thread normally drives.
pub fn trace_regs_loop(song: &Song, frames: u32) -> Vec<[u8; 0x19]> {
    let mut m = probe_machine(song);
    // The loop is the host's -- two absolute ticks and a seek at the end one -- so it is set
    // on the machine and needs no seats and no ordering against `init`. `probe_machine` has
    // already inited; a loop the transport has not reached yet changes nothing before then.
    m.set_loop(song.loop_on.then_some((song.loop_r, song.loop_b)));
    m.to_tick();
    (0..frames).map(|_| { m.play_frame(); m.regs() }).collect()
}

// Per-frame SID shadow-register trace ($d400..$d418) of a song's player output, for
// A/B against a py65 trace of the source .sid. No chip emulation -- just what the
// player writes each frame.
pub fn trace_regs(song: &Song, frames: u32) -> Vec<[u8; 0x19]> {
    let mut m = probe_machine(song);
    (0..frames).map(|_| { m.play_frame(); m.regs() }).collect()
}

// One row of the 1.7 vibrato sweep: what (speed, amp) actually does, measured off the engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VibRow {
    pub speed: u8,
    pub amp: u8,
    pub period: u32,  // frames between successive peaks, 0 when it never turns around
    pub swing: u32,   // peak-to-peak, SID frequency units
    pub runaway: bool,
    pub hash: u64,    // FNV-1a over the first VIB_HASH_FRAMES offsets
}

const VIB_HASH_FRAMES: usize = 128;

// The probe song: one instrument on voice 0 playing `note`, held for the whole run. 250 steps of
// hold after the note, at the default 6 frames a tick: one trigger, 1500 frames. Long enough for
// the slowest reachable period (62 frames) to show many cycles, and for the longest delay byte
// (255) to expire well inside the run.
const VIB_PROBE_FRAMES: u32 = 1500;

fn vib_probe_song(note: u8) -> Song {
    let mut base = Song::new_empty();
    base.params.speed = 6;
    base.pool[0] = vec![0u8; 250 * 4];
    base.pool[0][0] = note;          // [note][flags][instr][glide]; note 0 on later steps = hold
    base
}

// One run of the probe song: voice 0's register rows, as the engine writes them.
fn vib_run(base: &Song, vb: u8, delay: u8, vinc: u8) -> Vec<[u8; 0x19]> {
    let mut song = base.clone();
    let i = &mut song.instruments[0..19];
    i[1] = 1;        // lane window end (exclusive): a one-row program, so the lanes are not empty
    i[3] = 0x01;     // bit 0 clear makes the pitch lane accumulate; set it so the note holds
    i[4] = 0x00;     // AD: instant attack, no decay
    i[5] = 0xf0;     // SR: full sustain, so the note is alive for the whole run
    let recs = song.instruments;
    let (lanes, refs) = song::build_pool(&recs, &[0u8; 256], &[0x11u8; 256], &[0u8; 256], &[0u8; 256]);
    song.lanes = lanes;
    song.instr_lanes = refs;
    // the 1.7 bytes load as the instrument's vibrato curve, as a CensorEd song's do; delay 0
    // still stalls the vibrato 255 frames, which the curve carries as its hold
    song.instruments[16..19].copy_from_slice(&[vb, delay, vinc]);
    song.promote_vib17();
    assert_eq!(song.instruments[16] & 0x0f, 0, "the probe's 1.7 vibrato did not become a curve");
    trace_regs(&song, VIB_PROBE_FRAMES)
}

fn vib_freq(rows: &[[u8; 0x19]]) -> Vec<i32> {
    rows.iter().map(|r| ((r[1] as i32) << 8) | r[0] as i32).collect()
}

// Sweep every (speed, amp) nibble pair through the real engine and report what each one plays.
//
// The 1.7 vibrato's rise and fall terminate on different tests, so its period and depth are not
// derivable from the bytes -- they have to be measured, which is what this is for: no closed-form
// arithmetic holds over most of the space.
//
// `delay`/`vinc` are instrument bytes 17 and 18. The (1, 0) sweep runs from the first frame with no
// speed ramp; the other axes move the period while they ramp, and `vib_traj` gives their per-frame
// trajectory instead.
//
// `note` exists so the caller can prove the sweep is note-independent: the offset is absolute, so
// both the period in frames and the swing in frequency units are the same at every note, and only
// the swing expressed in cents moves with the octave.
pub fn vib_probe(note: u8, delay: u8, vinc: u8) -> Vec<VibRow> {
    let base = vib_probe_song(note);
    let frames = VIB_PROBE_FRAMES;
    let run = |vb: u8| -> Vec<i32> { vib_freq(&vib_run(&base, vb, delay, vinc)) };

    // The centre is measured, not assumed: the same song with the vibrato off gives the note's
    // own frequency, so nothing here depends on knowing the frequency table or the note encoding.
    let flat = run(0);
    let centre = flat[frames as usize - 1];

    let mut out = Vec::new();
    for speed in 1..=15u8 {
        for amp in 1..=15u8 {
            let offs: Vec<i32> = run((speed << 4) | amp).iter().map(|f| f - centre).collect();
            // From the settled window only: the hard-restart frames ahead of the note write
            // frequency 0, which looks like an enormous excursion and is not one.
            let tail = &offs[200..];
            let (lo, hi) = (*tail.iter().min().unwrap(), *tail.iter().max().unwrap());
            // A runaway rise never turns around; it walks off and wraps. The widest reachable
            // swing is 32*15 + 16*15 = 720 units, so this cannot catch a real vibrato.
            let runaway = tail.iter().any(|o| o.abs() > 4096);
            let peaks: Vec<usize> = (1..tail.len() - 1).filter(|&i| tail[i] == hi && tail[i - 1] < hi).collect();
            let period = if peaks.len() > 1 { (peaks[1] - peaks[0]) as u32 } else { 0 };
            // Two pairs that hash alike play the identical trajectory, so a tie between them in
            // the mapping search is free rather than a judgement call.
            let mut hash = 0xcbf29ce484222325u64;
            for o in tail.iter().take(VIB_HASH_FRAMES) {
                for b in (*o as i16).to_le_bytes() {
                    hash = (hash ^ b as u64).wrapping_mul(0x100000001b3);
                }
            }
            out.push(VibRow { speed, amp, period, swing: (hi - lo) as u32, runaway, hash });
        }
    }
    out
}

// The engine's raw per-frame vibrato offset for one parameter set, from the frame voice 0 gates on
// (so frame 0 of the result is the first frame the note sounds). The sweep above digests a run
// into period/swing/hash; this hands back the trajectory itself, which is what a re-implementation
// of the vibrato has to be diffed against frame by frame.
//
// The offset is what the engine adds to the note's frequency, so it is a 16-bit quantity that
// wraps; the caller compares it modulo 65536 rather than as a signed number.
pub fn vib_traj(note: u8, vb: u8, delay: u8, vinc: u8) -> Vec<i32> {
    let base = vib_probe_song(note);
    let centre = *vib_freq(&vib_run(&base, 0, delay, vinc)).last().unwrap();
    let rows = vib_run(&base, vb, delay, vinc);
    // Ahead of the note the hard-restart window writes frequency 0; the gate bit is what says
    // where the note -- and so the vibrato's own frame count -- actually starts.
    let gate = rows.iter().position(|r| r[4] & 1 != 0).expect("the probe note never gated on");
    vib_freq(&rows[gate..]).iter().map(|f| f - centre).collect()
}

// Diagnostic: drive the chip exactly as the preview does and count gate-ons whose envelope has
// not stepped by the end of the gate-on frame -- the SID ADSR delay bug, which costs a one-frame
// noise attack entirely. Returns (gate-ons, delayed) per voice. Used to check that the preview
// reproduces what the shipped .sid does rather than masking it; the same count taken off the
// shipped file's own write cycles is directly comparable.
pub fn env_delay_probe(song: &Song, frames: u32) -> [(u32, u32); 3] {
    let mut m = probe_machine(song);
    let rate = 44100u32;
    let mut sid = Sid::new();
    sid.set_model(song.params.sid_model); // model the chip this song asks for
    sid.set_sampling(CLOCK_PAL, rate);
    let mut tmp = [0i16; 4096];
    let max_cycles = ((tmp.len() as u64 - 2) * CLOCK_PAL as u64 / rate as u64) as u32;
    warmup_chip(&mut sid, max_cycles);
    let mut out = [(0u32, 0u32); 3];
    let mut prev_ctl = [0u8; 3];
    let mut shadow = [0u8; 25];
    for _ in 0..frames {
        m.play_frame();
        let regs = m.regs();
        let mut gate_on = [false; 3];
        for v in 0..3 {
            let ctl = regs[v * 7 + 4];
            gate_on[v] = (ctl & 1) != 0 && (prev_ctl[v] & 1) == 0;
            prev_ctl[v] = ctl;
        }
        // Clock the frame the way render_writes does -- each write at its true cycle offset --
        // but sample the envelope between the slices: "did the attack start at all this frame"
        // is a question about the middle of the frame, not its end. The spacing is the same
        // arithmetic.
        let mut stepped = [false; 3];
        let mut at = 0u32;
        let base = m.frame_base();
        let mut advance = |sid: &mut Sid, to: u32, at: &mut u32, stepped: &mut [bool; 3]| {
            while *at < to {
                let step = (to - *at).min(max_cycles.max(1));
                let _ = sid.clock(step, &mut tmp);
                for v in 0..3 {
                    if sid.env(v) != 0 {
                        stepped[v] = true;
                    }
                }
                *at += step;
            }
        };
        for &(cyc, r, v) in m.bus.writes.iter() {
            let off = ((cyc - base) as u32).min(CYCLES_PER_FRAME - 1);
            advance(&mut sid, off, &mut at, &mut stepped);
            shadow[r as usize % shadow.len()] = v;
            sid.write(r, v);
        }
        advance(&mut sid, CYCLES_PER_FRAME, &mut at, &mut stepped);
        for v in 0..3 {
            if gate_on[v] {
                out[v].0 += 1;
                if !stepped[v] {
                    out[v].1 += 1;
                }
            }
        }
    }
    out
}

// How many player calls each tick actually runs for, either played continuously from the start or
// jumped to with a seek. TEMPO/SWING are sticky song state, so the two must agree: a seek that
// lands on tick N has to have seen every tempo row before N. Returns (tick, calls) pairs starting
// at `from`, the first (partial) tick after a seek dropped. A call is a frame on a single-speed
// song; at multispeed N it is 1/N of one. Counting frames would make a seek's call phase look like
// a tempo change: a seek starts its tick on a frame's first call where the played run was
// mid-frame, so a 4x song can read 6,6,7,6 frames against 7,6,6,6 at an identical 25 calls a tick.
pub fn tick_len_probe(song: &Song, from: u32, ticks: usize, seek: bool) -> Vec<(u32, u32)> {
    let mut m = probe_machine(song);
    tick_lens(&mut m, song, 0, from, ticks, seek)
}

// Where in its frame each tick begins -- the index, among the frame's `multi` calls, of the call
// that runs it -- played from the start, and after a transport seek to `from`: its jump alone
// (`Preview::jump`), whose replay of the commands before it sets the tempo. Frames are counted
// from `init` in the played run and from the seek in the sought one, which is where the audio
// callback makes a seek: between frames. The two must agree, or restarting playback from a
// location puts the grid up to N-1 calls from where the composer heard it. A single-speed song is
// 0 throughout. Returns (tick, call index) for `ticks` ticks from `from`.
pub fn tick_phase_probe(song: &Song, from: u32, ticks: usize) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let run = |seek: bool| {
        let mut m = probe_machine(song);
        let n = m.img.packed.multi.max(1) as u64;
        if seek {
            m.jump(from).expect("seek");
        }
        let (mut out, mut calls) = (Vec::new(), 0u64);
        while out.len() < ticks {
            let before = m.tick();
            m.play_call();
            if m.tick() != before && before >= from {
                out.push((before, (calls % n) as u32));
            }
            calls += 1;
            assert!(calls < 1_000_000, "no tick in a million calls after tick {before}");
        }
        out
    };
    (run(false), run(true))
}

// The synced loop's oracle: `song` with its loop stretch [r, b) pasted after b `copies` times --
// every clip cut at b, the part of each placement inside [r, b) copied along, the automation in it
// shifted with it. The rule for the wrap is that the read at the loop-back tick is "as if the
// song just continued rather than loop": so a looped machine must write exactly what this song
// writes played straight through. Nothing about the player is restated here; only the
// arrangement is.
//
// Valid only for `b` at or before every voice's last clip: past a voice's content, playback wraps
// that voice's own orderlist while the others play on, and a reference that changes where that
// happens cannot reproduce it (a voice ending at 32 under a loop at 40 differs at tick 32, before
// any wrap).
//
// The pasted song keeps its tail: [0, b), then `copies + 1` copies of [r, b), then the original
// from b on, shifted by the copies. Cutting everything after b would make the packer choose its
// rules from a fraction of the song -- a loop back to 0 over ten ticks can bind a different build,
// and the runs then differ on call 0 in the order of the filter's writes. The copy past `copies`
// is there because a voice fetches its next event a few calls before that event's tick: the last
// call compared must already have the loop's first event ahead of it, as the looped run does.
pub fn loop_reference(song: &Song, r: u32, b: u32, copies: u32) -> Song {
    let song = &split_clips(song, &[r, b]);
    let mut s = song.clone();
    let span = b - r;
    let shift = (copies + 1) * span;
    for v in 0..3 {
        let mut out: Vec<ClipInst> = Vec::new();
        for c in &song.arrangement[v] {
            let (c0, c1) = (c.start, c.start + song.played_len(c));
            // the song before b, as it is
            if c0 < b {
                out.push(ClipInst { len: c1.min(b) - c0, ..c.clone() });
            }
            // the loop stretch, pasted
            let (w0, w1) = (c0.max(r), c1.min(b));
            if w0 < w1 {
                for n in 1..=copies + 1 {
                    out.push(ClipInst { start: w0 + n * span, offset: c.offset + (w0 - c0), len: w1 - w0, ..c.clone() });
                }
            }
            // the song from b on, after the copies
            if c1 > b {
                let t0 = c0.max(b);
                out.push(ClipInst { start: t0 + shift, offset: c.offset + (t0 - c0), len: c1 - t0, ..c.clone() });
            }
        }
        out.sort_by_key(|c| c.start);
        s.arrangement[v] = out;
    }
    let tick_of = |e: &[u8; 5]| e[0] as u32 | (e[1] as u32) << 8;
    let at = |e: &[u8; 5], t: u32| {
        let t = t.min(0xffff);
        [t as u8, (t >> 8) as u8, e[2], e[3], e[4]]
    };
    for seat in 0..4 {
        let mut ev: Vec<[u8; 5]> = Vec::new();
        for e in &song.automation[seat] {
            let t = tick_of(e);
            if t < b {
                ev.push(*e);
            } else {
                ev.push(at(e, t + shift));
            }
            if t >= r && t < b {
                for n in 1..=copies + 1 {
                    ev.push(at(e, t + n * span));
                }
            }
        }
        ev.sort_by_key(|e| tick_of(e));
        s.automation[seat] = ev;
    }
    s
}

// `song` with every clip placement that crosses one of `at` cut into windows there -- the same
// steps at the same ticks. The pasted reference has clip boundaries at the loop's two ends, and
// the packer treats a clip's first step as a boundary (an instrument restated there is a SELECT
// under INS_ROUTE, a first-step gate-off or tie has its own rule), so the looped song is cut at the
// same places: the comparison is then about the wrap and not about where a clip begins.
pub fn split_clips(song: &Song, at: &[u32]) -> Song {
    let mut s = song.clone();
    for v in 0..3 {
        let mut out: Vec<ClipInst> = Vec::new();
        for c in &song.arrangement[v] {
            let (c0, c1) = (c.start, c.start + song.played_len(c));
            let mut cuts: Vec<u32> = at.iter().copied().filter(|&t| t > c0 && t < c1).collect();
            cuts.sort_unstable();
            cuts.dedup();
            let mut t0 = c0;
            for t in cuts.into_iter().chain([c1]) {
                out.push(ClipInst { start: t0, offset: c.offset + (t0 - c0), len: t - t0, ..c.clone() });
                t0 = t;
            }
        }
        s.arrangement[v] = out;
    }
    s
}

pub enum WrapCheck {
    /// every call of the looped run wrote what the reference wrote
    Match { calls: usize, wraps: u32 },
    Diverge(String),
    /// the pasted reference is past a packer cap, so there is nothing to compare against
    Refused(String),
    /// the loop has no pasted equivalent (a voice rests across its loop-back tick)
    Unrepresentable(String),
}

// The synced loop over [r, b), `copies` wraps of it, against `loop_reference` played straight
// through: the same register writes in the same order on every call, the wrap's own call included.
pub fn loop_wrap_probe(song: &Song, r: u32, b: u32, copies: u32) -> WrapCheck {
    // A loop-back tick inside a gap between clips has no pasted equivalent. The looped song is
    // mid-way through a rest that began before `r` and reads on through it -- a note ringing at the
    // loop's end rings on -- while the pasted copy starts a new rest at `r`, which the packer
    // lowers as a gate-off after the note it follows. Clips can be cut at `r`; a gap has nothing
    // to cut.
    if let Some(v) = (0..3).find(|&v| {
        let clips = &song.arrangement[v];
        !clips.is_empty() && !clips.iter().any(|c| c.start <= r && r < c.start + song.played_len(c))
    }) {
        return WrapCheck::Unrepresentable(format!("voice {v} rests across tick {r}"));
    }
    let reference = loop_reference(song, r, b, copies);
    let mut refm = match preview_for(&reference) {
        Ok(m) => m,
        Err(e) => return WrapCheck::Refused(e),
    };
    let stop = b + copies * (b - r);
    let mut want: Vec<Vec<(u8, u8)>> = Vec::new();
    while refm.tick() < stop {
        refm.play_call();
        want.push(refm.bus.writes.iter().map(|&(_, reg, v)| (reg, v)).collect());
        if want.len() > 4_000_000 {
            return WrapCheck::Diverge(format!("the reference never reached tick {stop}"));
        }
    }
    let split = split_clips(song, &[r, b]);
    let mut m = match preview_for(&split) {
        Ok(m) => m,
        Err(e) => return WrapCheck::Refused(e),
    };
    m.set_loop(Some((r, b)));
    let mut wraps = 0u32;
    for (i, w) in want.iter().enumerate() {
        let before = m.tick();
        m.play_call();
        if m.tick() < before {
            wraps += 1;
        }
        let got: Vec<(u8, u8)> = m.bus.writes.iter().map(|&(_, reg, v)| (reg, v)).collect();
        if &got != w {
            return WrapCheck::Diverge(format!("call {i} of {} (tick {before}, pass {}): wrote {got:02x?} where the song played on writes {w:02x?}",
                                              want.len(), wraps + 1));
        }
    }
    // `copies` pasted passes are `copies + 1` wraps: the reference's last call ends its last copy,
    // which is the call the looped run wraps on once more -- or a few calls later, where a late
    // note on the loop's last tick holds the wrap until its init (`loop_check`), which the
    // reference has nothing after it to compare
    for _ in 0..128 {
        if wraps == copies + 1 {
            break;
        }
        let before = m.tick();
        m.play_call();
        if m.tick() < before {
            wraps += 1;
        }
    }
    if wraps != copies + 1 {
        return WrapCheck::Diverge(format!("{wraps} wraps in {} calls, not {}", want.len(), copies + 1));
    }
    WrapCheck::Match { calls: want.len(), wraps }
}

// The same two runs with the synced loop engaged over [a, b): playback then starts at a, and a
// seek rebuilds the globals from there rather than from tick 0. Returns (played, sought).
pub fn loop_seek_probe(song: &Song, a: u32, b: u32, from: u32, ticks: usize) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let arm = || {
        let mut m = probe_machine(song);
        m.set_loop(Some((a, b)));
        m.jump(a).expect("seek to the loop start");
        m
    };
    // A machine each, rather than one disarmed and re-armed: two independent runs is what the
    // comparison is about, and sharing one would let the first leak into the second.
    let mut played_m = arm();
    let played = tick_lens(&mut played_m, song, a, from + 1, ticks, false);
    let mut sought_m = arm();
    let sought = tick_lens(&mut sought_m, song, a, from, ticks, true);
    (played, sought)
}

// The same measurement on a machine as it stands -- no re-image, no init. Playing a song a
// second time is init alone (the editor's stop/play does not rebuild), so this is what catches a
// TEMPO/VOLUME/SWING row leaking out of the first run into the second. `start` is the tick the
// player was seated at (0, or the loop's start locator when one is engaged).
fn tick_lens(m: &mut Preview, _song: &Song, start: u32, from: u32, ticks: usize, seek: bool)
    -> Vec<(u32, u32)>
{
    let mut tick = start;
    if seek {
        m.jump(from).expect("seek"); // the replay's own tempo and swing, as `tick_phase_probe`
        tick = from;
    }
    // The transport's own tick, not a per-voice seat: a tick boundary is when it moves. The host
    // owns the counter, so this is one number.
    let mut prev = m.tick();
    let (mut out, mut calls) = (Vec::new(), 0u32);
    while out.len() < ticks + seek as usize {
        m.play_call();
        calls += 1;
        // A playhead that never moves would spin here forever -- a loop range with no ticks in
        // it does exactly that (every tick reseats to the same step). No song tick is anywhere
        // near this long, so it is a broken measurement, not a slow one.
        assert!(calls < 80_000, "no tick advance in 80000 calls at tick {tick}");
        let now = m.tick();
        if now != prev {
            prev = now;
            if tick >= from {
                out.push((tick, calls));
            }
            tick += 1;
            calls = 0;
        }
    }
    if seek {
        out.remove(0); // the tick the seek landed mid-way through
    }
    out
}

// Frames per tick over the song's first `ticks` ticks, played from a fresh image and then played
// again after a bare init (what the editor's stop-then-play does). The two must agree: the second
// run starts from the song's defaults, not from wherever the first run's command rows left the
// globals.
pub fn replay_leak_probe(song: &Song, run_to: usize, ticks: usize) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let mut m = probe_machine(song);
    let first = tick_lens(&mut m, song, 0, 0, run_to, false);
    m.init();
    let second = tick_lens(&mut m, song, 0, 0, ticks, false);
    (first[..ticks].to_vec(), second)
}

/// What `walk_check` actually compared, counted rather than derived from the horizon: a walk that
/// stops early (or a voice with no orderlist) compares fewer claims than the arithmetic suggests.
#[derive(Default)]
pub struct WalkCounts {
    /// claims compared: one `wrap` and one `entry` per voice per tick
    pub claims: u64,
    /// of those, `wrap` claims made past the voice's own pass -- the half that can disagree
    pub wrapped: u64,
    /// ticks where one lowering subdivides the other's entry, which is benign (see below)
    pub subdivided: u64,
    /// ticks where the two cuts cross inside one clip instance, which is benign too
    pub crossed_in_clip: u64,
}

// How the model's entry and the index's step holding one tick relate, each as (start, span).
// A crossing is benign only inside the clip instance (or gap) the model's entry was cut from:
// both then name the same clip, which is all `playhead()` asks of the model.
#[derive(Debug, PartialEq)]
enum Cut { Same, Subdivided, CrossedInClip, Crossed }

fn cut_verdict(model: (u32, u32), index: (u32, u32), instance: (u32, u32)) -> Cut {
    let inside = |(a0, an): (u32, u32), (b0, bn): (u32, u32)| a0 >= b0 && a0 + an <= b0 + bn;
    if model == index {
        Cut::Same
    } else if inside(model, index) || inside(index, model) {
        Cut::Subdivided
    } else if inside(model, instance) && inside(index, instance) {
        Cut::CrossedInClip
    } else {
        Cut::Crossed
    }
}

/// One disagreement between the packer's host index and the song model at one tick of one voice.
/// `what` names the claim that broke, and both numbers are in ticks -- the only unit the two
/// renderings share.
pub struct WalkDiff {
    pub tick: u32,
    pub voice: usize,
    pub what: &'static str,
    pub index: u32,
    pub model: u32,
}

// Do the packer's index and the song model put tick `t` in the same place? Two independent
// renderings of one authored orderlist: `hostidx` decodes the lowered byte streams, the model
// walks its own clips. Returns the first `report` disagreements.
//
// This is the half `playhead()` leans on: the UI reads one transport tick and asks the model
// where each voice is, so a model that disagreed with the index would draw a playhead in the
// wrong clip while the song played perfectly. A register trace cannot see that.
//
// The unit is the tick. The orderlist byte the engine holds (`v_olpos`, one past a step's own
// byte, and two more again where a `$fe nn` transpose pair stands in front of it) is never equal
// to the model's entry ordinal. What the two sides do share is the tick each coordinate stands
// on, so that is what is compared:
//
//   * `wrap`  -- where a free-running host tick falls inside one pass. The index wraps at the
//                orderlist's `$ff`; a model that clamped would differ only past the end of the
//                song, and only a horizon that reaches the wrap can see it.
//   * `entry` -- the tick the model's entry covers against the tick the index's step covers.
//                Equal boundaries are what make the model's clip lookup the engine's position.
//                One lowering subdividing the other is not a disagreement -- the model splits an
//                entry at 255 steps because the packed step count is a byte, and a 256-step clip
//                is one index step against two model entries, both carrying the same clip -- so a
//                contained interval is counted and returned rather than failed. What fails is
//                boundaries that cross, which is the shape that puts a tick in the wrong clip.
//                Two cuts of one clip can also cross: the model cuts at 255 steps and the packer
//                at 255 stream bytes, so the two cut a 256-step clip carrying SF2 ties' `$b4`
//                bytes in different places. That is counted too; a crossing out of the clip
//                instance still fails.
pub fn walk_check(song: &Song, ticks: u32, report: usize) -> (Vec<WalkDiff>, WalkCounts) {
    let m = probe_machine(song);
    let idx = m.index();
    let seats = song.seats();
    let mut out = Vec::new();
    let mut n = WalkCounts::default();
    for tick in 0..ticks {
        if out.len() >= report {
            break;
        }
        for v in 0..3 {
            let Some((step, _row)) = idx.at(v, tick) else { continue };
            let Some(iw) = idx.wrap(v, tick) else { continue };
            let mw = seats.wrap_tick(v, tick);
            n.claims += 1;
            if tick >= seats.pass(v).0 {
                n.wrapped += 1;
            }
            if iw != mw && out.len() < report {
                out.push(WalkDiff { tick, voice: v, what: "wrap", index: iw, model: mw });
                continue;   // every claim below is about a tick the two already place differently
            }
            // The two intervals holding this tick, each as (start, span).
            n.claims += 1;
            let (e, within) = seats.at(v, tick);
            let (m0, mn) = (mw - within as u32, seats.spans(v).get(e as usize).copied().unwrap_or(0));
            let (i0, ins) = (step.t0, step.ticks);
            let clip = seats.instance(v, e as usize).unwrap_or((m0, mn));
            match cut_verdict((m0, mn), (i0, ins), clip) {
                Cut::Same => continue,
                Cut::Subdivided => n.subdivided += 1,
                Cut::CrossedInClip => n.crossed_in_clip += 1,
                Cut::Crossed if out.len() < report => {
                    out.push(WalkDiff { tick, voice: v, what: "entry start", index: i0, model: m0 });
                    out.push(WalkDiff { tick, voice: v, what: "entry span", index: ins, model: mn });
                }
                Cut::Crossed => {}
            }
        }
    }
    (out, n)
}

// An arrangement edit mid-playback rebuilds the image and soft re-seats (no init). Measures the
// ticks after such an edit against the same ticks played undisturbed.
pub fn repush_probe(song: &Song, at: u32, ticks: usize) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let played = tick_len_probe(song, at, ticks, false);
    let mut m = probe_machine(song);
    tick_lens(&mut m, song, 0, at, 1, false); // play up to the edit point
    let name = String::new();
    m.reload(pack3::image::build(song, &Opts::for_song(song, &name), PREVIEW_PLAYER_ADDR)
             .expect("preview image")).expect("swap");
    m.reseat_edit().expect("re-seat");
    let edited = tick_lens(&mut m, song, at + 1, at + 1, ticks - 1, false);
    (played[1..].to_vec(), edited)
}

// The command-owned globals (speed, volume, filter voice, swing) once tick `tick` has played --
// reached continuously, then by seeking. The two must agree: a seek rebuilds them by replaying
// the command rows before the tick. $d417/$d418 are deliberately not compared, since the walk
// publishes the song's own globals rather than the chip's.
pub fn global_state_probe(song: &Song, tick: u32) -> ([u8; 5], [u8; 5]) {
    // Both runs stop on the same call -- the one that runs the tick after `tick` -- since each
    // records one tick more than it reports and the seek's landing tick is the one it drops.
    let mut played_m = probe_machine(song);
    tick_lens(&mut played_m, song, 0, tick, 2, false);
    let played = globals5(&played_m);
    let mut sought_m = probe_machine(song);
    tick_lens(&mut sought_m, song, 0, tick, 1, true);
    let sought = globals5(&sought_m);
    (played, sought)
}

// The five command-owned globals, in the order this probe reports them. `Read`
// carries them by name; this is the flattening, in one place, so the probe and whatever reads it
// cannot disagree about which slot is which.
fn globals5(m: &Preview) -> [u8; 5] {
    let g = m.read().globals;
    [g.speed_counter, g.volume, g.routing, g.swing_idx, g.swing_lo]
}

// Does the curve view's playhead read continuously? It is placed by song::curve_frame_at from
// two engine values -- the lane cursor (a byte offset into the encoded rows) and the frames left
// in the current ramp row -- because the cursor alone does not move inside a row, and a row can
// run 200 frames. Steps the real player and counts how the computed frame moves.
// Returns (single-frame advances, discontinuities, program entries, the first frames voice 1 saw,
// mapping stalls). A "stall" is the frame not moving while the engine counted down inside the
// same ramp row -- the one case where it must move. Frames that hold for any other reason are
// real and must show as a held playhead: a one-row Set program is one frame long, so every frame
// of it is frame 0, and the engine parking the program in a hard-restart window holds too.
pub fn curve_head_probe(song: &Song, frames: u32, slot: usize) -> (u32, u32, u32, Vec<usize>, u32) {
    let mut m = probe_machine(song);
    let (mut steps, mut jumps, mut runs, mut stalls) = (0u32, 0u32, 0u32, 0u32);
    let mut prev = [None::<usize>; 3];
    let mut prev_raw = [(0u8, 0u8); 3];
    let mut sample: Vec<usize> = Vec::new();
    for _ in 0..frames {
        m.play_frame();
        // Whichever cursor this slot's walker publishes -- through the same `Preview::read` the
        // live publish goes through, so this covers the mapping the instrument view reads.
        let rd = m.read();
        let head = |v: usize| match slot {
            2 => rd.voices[v].pulse,
            3 => rd.filt,
            _ => rd.voices[v].vib,
        };
        // The row is the authored one already. The placement map answers it directly, where the
        // flat-table cursor minus `CURVE_LANE_BASE`, resolved against the song lane the instrument
        // names, would be a translation that has to agree with the packer's placement. And it
        // answers it for a curve the 1.7 controls generated, which has no song lane to index at
        // all: resolving through `instr_lanes` would report nothing for a song whose pulse
        // programs are all generated, and a generated curve is a curve.
        //
        // So continuity is measured on the head itself, which is the claim either way and the one
        // thing a per-frame row comparison cannot make: a correct head enters a program once per
        // note and then advances a row at a time, while one reading the wrong cursor keeps
        // falling out of its window and re-entering.
        for v in 0..3 {
            let cur = head(v).and_then(|p| p.row).map(|r| r as usize);
            let raw = (head(v).map_or(0, |p| p.raw), head(v).map_or(0, |p| p.left));
            // counting down inside one ramp row: left went N -> N-1 with the cursor unmoved
            let counted_down = raw.0 == prev_raw[v].0 && prev_raw[v].1 > 0 && raw.1 + 1 == prev_raw[v].1;
            match (prev[v], cur) {
                (Some(p), Some(c)) if c == p + 1 => steps += 1,
                (Some(p), Some(c)) if c != p => jumps += 1,
                (Some(p), Some(c)) if c == p && counted_down => stalls += 1,
                (None, Some(_)) => runs += 1,
                _ => {}
            }
            prev_raw[v] = raw;
            if v == 0 && sample.len() < 24 {
                if let Some(c) = cur { sample.push(c) }
            }
            prev[v] = cur;
        }
    }
    (steps, jumps, runs, sample, stalls)
}

// Render an arbitrary song to WAV (headless A/B against sidplayfp on the source .sid).
pub fn render_wav_song(song: &Song, path: &str, secs: u32) {
    let mut m = probe_machine(song);
    let rate = 44100u32;
    let mut sid = Sid::new();
    sid.set_model(song.params.sid_model); // render the chip this song asks for
    sid.set_sampling(CLOCK_PAL, rate);
    let mut samples: Vec<i16> = Vec::new();
    let mut tmp = [0i16; 4096];
    let max_cycles = ((tmp.len() as u64 - 2) * CLOCK_PAL as u64 / rate as u64) as u32;
    warmup_chip(&mut sid, max_cycles); // match the live path: warm the freshly reset chip
    let mut shadow = [0u8; 25];
    // init's writes ($15/$17/$18 among them) before the first frame, exactly as the audio
    // callback pushes them when it adopts an image -- without the volume the render is silent.
    push_writes(&mut sid, &m.bus.writes, &mut shadow);
    let (solo, mute) = (instr_solo(), instr_mute());
    let (mut keys, mut masks) = (Vec::new(), Vec::new());
    for _ in 0..(50 * secs) {
        // Honours instrument solo and mute, so a soloed stem can be bounced and listened to
        // headlessly -- which is how the live path's rule can be checked by ear.
        play_keyed(&mut m, &mut keys, |_| {});
        call_masks(&keys, 0, solo, mute, &mut masks);
        render_writes_keyed(&mut sid, &m.bus.writes, m.frame_base(), CYCLES_PER_FRAME, &mut tmp, max_cycles, &masks,
                            &mut shadow, |s| samples.extend_from_slice(s));
    }
    write_wav(path, rate, &samples);
}

// Render a packed .sid by emulating the shipping player image: cpu6502 executes the real 6502
// bytes, and reSIDfp is clocked between writes at their true cycle offsets. The ear A/B against
// render_wav_song, which renders a song through the preview machine.
//
// Same chip setup and warm-up as the live path, so a difference in what you hear is the
// player/timing path and not the chip state. `model` overrides the SID model; None reads
// it from the PSID header (flags bits 4-5), which is what sidplayfp does -- do not fall
// back to the process-wide preference here, or a 6581 song silently renders on an 8580.
pub fn render_sid_emulated(sid_path: &str, wav_path: &str, secs: u32, model: Option<u8>) {
    let raw = std::fs::read(sid_path).expect("read .sid");
    let rate = 44100u32;
    let mut sid = Sid::new();
    let hdr_model = if u16::from_be_bytes([raw[4], raw[5]]) >= 2 {
        // 01 = 6581, 10 = 8580; 00 (unknown) and 11 (both) leave the default alone.
        match (u16::from_be_bytes([raw[0x76], raw[0x77]]) >> 4) & 3 {
            1 => Some(SID_MODEL_6581),
            2 => Some(SID_MODEL_8580),
            _ => None,
        }
    } else {
        None
    };
    // Only re-model when it differs from what Sid::new() already applied: reSIDfp's
    // setChipModel rebuilds the DAC/filter state, so a redundant call is not a no-op and
    // perturbs the render.
    let want = model.or(hdr_model).unwrap_or_else(sid_model);
    if want != sid_model() {
        sid.set_model(want);
    }
    sid.set_sampling(CLOCK_PAL, rate);
    let mut tmp = [0i16; 4096];
    let max_cycles = ((tmp.len() as u64 - 2) * CLOCK_PAL as u64 / rate as u64) as u32;
    warmup_chip(&mut sid, max_cycles);

    // Runs the same emu_load/emu_frame the audio callback runs, so this render is a
    // faithful stand-in for the live path and not a second implementation of it.
    let mut emu = Emu {
        bus: cpu6502::Bus::new(),
        cpu: cpu6502::Cpu::default(),
        play: 0,
        calls: 1,
        ready: false,
    };
    emu_load(&mut emu, &raw, &mut sid);
    let mut samples: Vec<i16> = Vec::new();
    let mut shadow = [0u8; 25];
    for _ in 0..(50 * secs) {
        emu_frame(&mut emu, &mut sid, &mut tmp, max_cycles, 0, &mut shadow, |s| {
            samples.extend_from_slice(s)
        });
    }
    write_wav(wav_path, rate, &samples);
}

// Headless self-test of the per-voice scope path: render each isolated voice via
// the same clock_scope the scope thread uses -- <prefix>_vN.wav (waveform/mixed
// post-filter) and <prefix>_vN_osc.wav (raw oscillator tap).
pub fn render_scope_wavs(song: &Song, prefix: &str, secs: u32) {
    let mut m = probe_machine(song);
    let rate = 44100u32;
    let mut sids: [Sid; 3] = [Sid::new(), Sid::new(), Sid::new()];
    for s in sids.iter_mut() {
        s.set_sampling(CLOCK_PAL, rate);
    }
    let mut wav: [Vec<i16>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut osc: [Vec<i16>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut wtmp = [0i16; 4096];
    let mut otmp = [0i16; 4096];
    let max_cycles = ((wtmp.len() as u64 - 2) * CLOCK_PAL as u64 / rate as u64) as u32;
    for s in sids.iter_mut() {
        warmup_chip(s, max_cycles);
    } // match the live scope path
    for _ in 0..(50 * secs) {
        m.play_frame();
        let regs = m.regs();
        let mut file = [0u8; 25];
        file.copy_from_slice(&regs);
        let writes: Vec<(u8, u8)> = m.bus.writes.iter().map(|&(_, r, v)| (r, v)).collect();
        for v in 0..3 {
            let used = scope_isolate_write(
                &mut sids[v], &file, &writes, 0, v, &mut wtmp, &mut otmp, &mut wav[v], &mut osc[v]);
            let mut delta = CYCLES_PER_FRAME - used;
            while delta > 0 {
                let step = delta.min(max_cycles);
                let n = sids[v].clock_scope(step, &mut wtmp, &mut otmp, v);
                wav[v].extend_from_slice(&wtmp[..n]);
                osc[v].extend_from_slice(&otmp[..n]);
                delta -= step;
            }
        }
    }
    for v in 0..3 {
        write_wav(&format!("{prefix}_v{v}.wav"), rate, &wav[v]);
        write_wav(&format!("{prefix}_v{v}_osc.wav"), rate, &osc[v]);
    }
}

// ---- the script a preview run is driven through ------------------------------------------
// A script rather than a plain frame count because the paths that need covering most are the
// ones no song reaches by playing -- the synced loop, seek, re-seat, the play-along monitor and
// the four preview-only commands. Those need a transport to be driven, not a song to be found.
#[derive(Clone, Copy, Debug)]
pub enum EdAct {
    Play(u32),
    Seek { pos: [u8; 3], step: [u8; 3], tick: u16 },
    Reseat { pos: [u8; 3], step: [u8; 3] },
    LiveNote { v: u8, note: u8, instr: u8 },
    LiveOff(u8),
    Monitor { armed: u8, frames: u32 },
    Hush,
}

/// What a run reports: one register file per rendered frame, then the readbacks at the end.
pub struct EdTrace {
    pub frames: Vec<[u8; 0x19]>,
    /// The MARK mailbox per frame. It reaches no SID register, so without this CMD_MARK is
    /// invisible to a register comparison.
    pub sync: Vec<[u8; 3]>,
    pub playpos: ([u8; 3], [u8; 3]),
    pub globals: [u8; 5],
    pub sounding: Vec<u8>,
}

