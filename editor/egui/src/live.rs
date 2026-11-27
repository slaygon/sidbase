// The play-along keys -- the computer's, the drawn pianos' and the MIDI inputs' -- and the voices they
// sound on: one allocator for them all, behind one lock that a MIDI input's own thread takes as the
// UI's does. A MIDI key that only plays is played the moment its message arrives, so it waits for no
// frame, and a window that draws none (minimized, or on macOS covered or on another Space) still
// plays. What the allocator follows -- the voices armed, the instrument and octave, the clip's
// transpose, the keys a controller has learned onto a control -- is the UI's, published after every
// frame and before every change of the keys the UI makes itself.

use super::{midi, Held};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Where a voice's keys come from: every source no voice is given (the default), the computer's
/// keys and the drawn pianos, or one controller, by its place in `Set::ports`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Source {
    #[default]
    Any,
    Computer,
    Ctl(u8),
}

/// What the keys follow, as the UI last published it.
#[derive(Clone)]
pub struct Set {
    pub voices: u8,
    pub legato: u8,
    pub instr: [u8; 3],
    pub oct: [u8; 3],
    pub from: [Source; 3],
    // the keys of its controller each voice takes, lowest and highest
    pub range: [(u8, u8); 3],
    pub transpose: i32,
    // the voices a running take records
    pub take: u8,
    // Learn chord, or a learn waiting for a key: every MIDI key is the UI's
    pub to_ui: bool,
    pub ports: Vec<Port>,
    pub bend_range: u8,
    pub bend_strip: bool,
    // the voices in Arp mode, and each one's order -- 0 up, 1 down, 2 as played -- and speed,
    // frames-1 a step
    pub arp: u8,
    pub arp_order: [u8; 3],
    pub arp_speed: [u8; 3],
    // The keys an Arp voice gets within this many ms of the first are one strike, the chord a take
    // writes on its step; and whether the song's Arpeggio lane is on, without which a take writes
    // each chord's first note alone.
    pub strike_ms: u16,
    pub arp_lane: bool,
}

/// A controller: whether its keys play, and the keys learned onto a control -- its own and those
/// every controller shares -- which play nothing.
#[derive(Clone)]
pub struct Port {
    pub name: String,
    pub notes: bool,
    pub bound: Vec<(u8, u8)>,
}

/// A take's note or bend, for the UI to put into the take. `arp`: an Arp voice's chord, as semitones
/// from `note` in the order its arpeggio plays them, and its speed, frames-1 a step. `seq`: the count
/// its post took (`sidcore::live_seq_next`), which finds where it landed and so where it was heard
/// (`sidcore::take_resolve`) -- None for one placed where `pos` says, a chord sounding as a take
/// begins; `pos` and `late` place it by its key, `at`, where its landing cannot be found.
pub enum Log {
    Note { v: usize, pos: f64, late: u8, note: u8, instr: u8, tie: bool, arp: Option<(Vec<i8>, u8)>, seq: Option<u32>, at: Instant },
    Bent { at: Instant, semis: f32, mask: u8, seq: Option<u32> },
}

pub struct Keys {
    // in the order they went down
    pub held: Vec<Held>,
    pub voice_key: [Option<Held>; 3],
    // the instrument each voice's key was played with (a tie keeps it)
    pub voice_ins: [u8; 3],
    // the voices MIDI keys played last: what the wheel bends, a note's release included
    pub midi_voices: u8,
    // the wheel's position, or the drawn strip's: -8192..8191
    pub bend: i16,
    bend_sent: (u8, f32),
    pub set: Set,
    pub log: Vec<Log>,
    pub played: Option<u8>,
    // A key's note the UI posts in its next frame, with when its key came: its instrument has no
    // record in the image yet, and only the UI may rebuild the image to give it one.
    pub ui_post: [Option<(u8, u8, bool, Instant)>; 3],
    // SB_DEBUG: ms from each of the last MIDI keys' arrival to its hand-off to the audio
    pub waits: Vec<f32>,
    // An Arp voice's chord as it sounds, in the order its arpeggio plays it, and the note it was
    // struck with, which the cells count from.
    pub voice_chord: [Vec<Held>; 3],
    voice_struck: [u8; 3],
    voice_speed: [u8; 3],
    // An Arp voice's strike: when it came, its keys as they stood when the strike window closed (or
    // stand while it is open), and the note a take writes for it -- the lowest, which later changes
    // tie onto. Then what a take has still to write, the strike or a change: when its first key came,
    // its place in the take, its instrument and whether it is a change -- written once the strike
    // window after that first key has closed, with the chord as it stands then.
    voice_at: [Option<Instant>; 3],
    voice_window: [Vec<Held>; 3],
    voice_written: [u8; 3],
    voice_pending: [Option<(Instant, f64, u8, u8, bool, Option<u32>)>; 3],
    // SB_DEBUG: ms from each of the last Arp strikes' first key to its last, counting the keys that
    // went down within SPREAD_SPAN of the first before any was let go; and the strike measured now.
    pub spreads: Vec<f32>,
    voice_spread: [Option<(Instant, Instant)>; 3],
    // When a controller's key that plays last went down or up, and how many phrases of them there
    // have been (`midi_key`).
    midi_at: Option<Instant>,
    pub midi_phrase: u32,
}

const SPREAD_SPAN: Duration = Duration::from_millis(250);

/// How long a controller's keys stay quiet before what they played counts as ended: longer than
/// the gap a fast arpeggio leaves between two notes, as it lets go of its key every step, and the
/// half second a learned knob's turn waits before it is one undo step.
pub const MIDI_QUIET: Duration = Duration::from_millis(500);

static KEYS: Mutex<Keys> = Mutex::new(Keys {
    held: Vec::new(),
    voice_key: [None; 3],
    voice_ins: [0; 3],
    midi_voices: 0,
    bend: 0,
    bend_sent: (0, 0.0),
    set: Set {
        voices: 0,
        legato: 0,
        instr: [0; 3],
        oct: [4; 3],
        from: [Source::Any; 3],
        range: [(0, 127); 3],
        transpose: 0,
        take: 0,
        to_ui: false,
        ports: Vec::new(),
        bend_range: 2,
        bend_strip: false,
        arp: 0,
        arp_order: [0; 3],
        arp_speed: [0; 3],
        strike_ms: 40,
        arp_lane: true,
    },
    log: Vec::new(),
    played: None,
    ui_post: [None; 3],
    waits: Vec::new(),
    voice_chord: [Vec::new(), Vec::new(), Vec::new()],
    voice_struck: [0; 3],
    voice_speed: [0; 3],
    voice_at: [None; 3],
    voice_window: [Vec::new(), Vec::new(), Vec::new()],
    voice_written: [0; 3],
    voice_pending: [None; 3],
    spreads: Vec::new(),
    voice_spread: [None; 3],
    midi_at: None,
    midi_phrase: 0,
});

/// The keys, locked. Not reentrant: a guard held while calling anything that locks them again
/// deadlocks, and a MIDI input's thread waits on it, so hold it no longer than the change.
pub fn keys() -> MutexGuard<'static, Keys> {
    KEYS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The note a held key plays at octave `oct`: a computer key by the Input tab's note keys, a MIDI key
/// as its own number moved by the octave's distance from 4 (at 4, MIDI 60 is C-4, and the field moves
/// a controller keyboard an octave a step), a drawn piano's key as the note it stands for.
pub fn note_of(h: Held, oct: u8) -> u8 {
    match h {
        Held::Key(k) => {
            let (semi, oct_delta) = super::note_key(k).unwrap_or((0, 0));
            super::key_note(oct, semi, oct_delta).clamp(1, 0x5e) as u8
        }
        Held::Midi(_, n) => (n as i32 - 11 + (oct as i32 - 4) * 12).clamp(1, 0x5e) as u8,
        Held::Mouse(n) => n.clamp(1, 0x5e),
    }
}

impl Keys {
    /// A controller's key that plays went down (`down`) or up at `at`, told before `held` takes it.
    /// A key down while none plays (`midi_quiet_in`) starts a phrase.
    pub fn midi_key(&mut self, down: bool, at: Instant) {
        if down && self.midi_quiet_in(at).is_none() {
            self.midi_phrase = self.midi_phrase.wrapping_add(1);
        }
        self.midi_at = Some(at);
    }

    /// While a controller's keys play -- one is down, or the last went down or up under
    /// `MIDI_QUIET` before `now` -- the longest they can go on with no more; None once they stop.
    pub fn midi_quiet_in(&self, now: Instant) -> Option<Duration> {
        if self.held.iter().any(|h| matches!(h, Held::Midi(..))) {
            return Some(MIDI_QUIET);
        }
        let left = MIDI_QUIET.saturating_sub(now.saturating_duration_since(self.midi_at?));
        (!left.is_zero()).then_some(left)
    }

    pub fn note(&self, h: Held, v: usize) -> u8 {
        note_of(h, self.set.oct[v])
    }

    // Whether voice `v` takes key `h`: a source given to voices plays those alone -- a controller
    // within each one's range of its keys -- and a source given to none plays the voices left on Any.
    pub fn takes(&self, v: usize, h: Held) -> bool {
        let src = match h {
            Held::Midi(c, _) => Source::Ctl(c),
            Held::Key(_) | Held::Mouse(_) => Source::Computer,
        };
        if self.set.from.contains(&src) {
            let (lo, hi) = self.set.range[v];
            self.set.from[v] == src && !matches!(h, Held::Midi(_, n) if n < lo || n > hi)
        } else {
            self.set.from[v] == Source::Any
        }
    }

    // The key each armed voice is to play: the newest keys sound, as many as the voices taking them
    // can hold (a fresh key steals the oldest note once every voice it may go to is busy --
    // last-note priority); then as many voices as can keep the key they hold do, so they are not
    // struck again; then the oldest key goes to the lowest voice. A voice can only ever be given one
    // of the newest keys it takes, as many as there are voices -- an older one would leave one of
    // those free, and the newer is always the better -- so with three voices at most, every way of
    // handing those out is tried.
    fn spread(&self, voices: &[usize], claimed: &[bool]) -> [Option<Held>; 3] {
        let n = voices.len();
        let cands: Vec<Vec<usize>> = voices.iter()
            .map(|&v| (0..self.held.len()).rev().filter(|&i| !claimed[i] && self.takes(v, self.held[i])).take(n).collect())
            .collect();
        let rank = |pick: &[Option<usize>]| {
            let mut sounding: Vec<usize> = pick.iter().flatten().copied().collect();
            sounding.sort_unstable_by(|a, b| b.cmp(a));
            let kept = voices.iter().zip(pick).filter(|&(&v, p)| p.is_some_and(|i| self.voice_key[v] == Some(self.held[i]))).count();
            let order: Vec<usize> = pick.iter().map(|p| p.unwrap_or(usize::MAX)).collect();
            (sounding, kept, std::cmp::Reverse(order))
        };
        let sizes: Vec<usize> = cands.iter().map(|c| c.len() + 1).collect();
        let mut best = None;
        for code in 0..sizes.iter().product() {
            let mut rest = code;
            let pick: Vec<Option<usize>> = (0..n).map(|j| {
                let c = rest % sizes[j];
                rest /= sizes[j];
                (c > 0).then(|| cands[j][c - 1])
            }).collect();
            let mut used: Vec<usize> = pick.iter().flatten().copied().collect();
            used.sort_unstable();
            if used.windows(2).any(|w| w[0] == w[1]) {
                continue;
            }
            let r = rank(&pick);
            if best.as_ref().is_none_or(|(b, _)| r > *b) {
                best = Some((r, pick));
            }
        }
        let mut desired = [None; 3];
        if let Some((_, pick)) = best {
            for (j, &v) in voices.iter().enumerate() {
                desired[v] = pick[j].map(|i| self.held[i]);
            }
        }
        desired
    }

    // Spread the held keys across the armed voices that take them (`spread`), one note per voice,
    // and drive the engine to match. `at` is when the change came, which a take places it by; `ui`,
    // whether this is the UI's thread, the one that may rebuild the image for an instrument with no
    // record yet.
    pub fn reassign(&mut self, at: Instant, ui: bool) {
        let voices: Vec<usize> = (0..3).filter(|&v| self.set.voices & (1 << v) != 0).collect();
        // An armed Arp voice takes as one chord every key it would take -- a key two would take
        // goes to the lower -- and the other voices share the rest.
        let arps: Vec<usize> = voices.iter().copied().filter(|&v| self.set.arp & (1 << v) != 0).collect();
        let mut claimed = vec![false; self.held.len()];
        let mut chords: [Vec<Held>; 3] = Default::default();
        for &v in &arps {
            for i in 0..self.held.len() {
                if !claimed[i] && self.takes(v, self.held[i]) {
                    claimed[i] = true;
                    chords[v].push(self.held[i]);
                }
            }
            match self.set.arp_order[v] {
                0 => chords[v].sort_by_key(|&h| self.note(h, v)),
                1 => chords[v].sort_by_key(|&h| std::cmp::Reverse(self.note(h, v))),
                // as played, but the keys of one strike go up from the lowest: which of them came
                // first is chance
                _ => {
                    let (open, strike) = (self.strike_open(v, at), &self.voice_window[v]);
                    chords[v].sort_by_key(|&h| if open || strike.contains(&h) { (0, self.note(h, v)) } else { (1, 0) });
                }
            }
        }
        let plain: Vec<usize> = voices.iter().copied().filter(|v| !arps.contains(v)).collect();
        let desired = self.spread(&plain, &claimed);
        // Only the voices that changed, disarmed ones included: wanting nothing, they let go.
        for v in 0..3 {
            if arps.contains(&v) {
                let chord = std::mem::take(&mut chords[v]);
                self.arp_voice(v, chord, at, ui);
                continue;
            }
            self.voice_chord[v].clear();
            if self.voice_key[v] == desired[v] {
                continue;
            }
            let instr = self.set.instr[v];
            let note = desired[v].map(|k| self.note(k, v));
            // Legato: a voice going from one key straight to another -- pressed over a held one, or
            // a held one taken back when the newer lets go -- ties, as a tied row would. Only where
            // no other armed voice takes its key (a chord re-attacks), and only on the instrument it
            // sounds, since a tie selects none.
            let alone = desired[v].is_some_and(|k| voices.iter().all(|&u| u == v || !self.takes(u, k)));
            let tie = alone && self.set.legato & (1 << v) != 0 && self.voice_key[v].is_some() && self.voice_ins[v] == instr;
            // the count the post below takes, now or -- waiting for the UI (`ui_post`) -- when it is made
            let seq = sidcore::live_seq_next(v);
            self.log_note(v, note.map(|n| (n, instr)), at, tie, seq);
            self.ui_post[v] = None;
            match (desired[v], note) {
                (Some(k), Some(note)) => {
                    self.played = Some(note);
                    let sound = (note as i32 + self.set.transpose).clamp(1, 0x5e) as u8;
                    sidcore::set_live_arp(v, None, false);
                    if ui {
                        if tie {
                            sidcore::live_tie(v, sound, instr);
                        } else {
                            sidcore::live_note(v, sound, instr);
                        }
                    } else if !sidcore::live_note_ready(v, sound, instr, tie) {
                        self.ui_post[v] = Some((sound, instr, tie, at));
                    }
                    self.voice_ins[v] = instr;
                    if matches!(k, Held::Midi(..)) {
                        self.midi_voices |= 1 << v;
                    } else {
                        self.midi_voices &= !(1 << v);
                    }
                }
                _ => sidcore::live_off(v),
            }
            self.voice_key[v] = desired[v];
        }
        self.send_bend();
    }

    // A take's note on voice `v`, or its release with None, posted under count `seq`.
    fn log_note(&mut self, v: usize, note: Option<(u8, u8)>, at: Instant, tie: bool, seq: u32) {
        if self.set.take & (1 << v) != 0 {
            let (pos, late) = sidcore::take_pos(at);
            let (note, instr) = note.unwrap_or((0x60, 0));
            self.log.push(Log::Note { v, pos, late, note, instr, tie, arp: None, seq: Some(seq), at });
        }
    }

    // An Arp voice's strike is open while the voice is silent -- the next chord is one -- and for
    // the strike window after it came.
    fn strike_open(&self, v: usize, at: Instant) -> bool {
        self.voice_key[v].is_none()
            || self.voice_at[v].is_some_and(|s| at.saturating_duration_since(s) <= Duration::from_millis(self.set.strike_ms as u64))
    }

    // What an Arp voice's take has still to write, written: the strike from the chord's lowest note,
    // which the changes after it tie onto, or a change as a tie on that note -- each with the chord
    // as it stands.
    fn arp_log_pending(&mut self, v: usize) {
        let Some((at, pos, late, instr, tie, seq)) = self.voice_pending[v].take() else { return };
        let notes: Vec<u8> = self.voice_chord[v].iter().map(|&h| self.note(h, v)).collect();
        let Some(&low) = notes.iter().min() else { return };
        if !tie {
            self.voice_written[v] = low;
        }
        let w = self.voice_written[v];
        let cells = notes.iter().map(|&n| (n as i32 - w as i32).clamp(-64, 63) as i8).collect();
        self.log.push(Log::Note { v, pos, late, note: w, instr, tie, arp: Some((cells, self.voice_speed[v])), seq, at });
    }

    // Whether what voice `v`'s take has still to write is within its strike window at `at`.
    fn pending_open(&self, v: usize, at: Instant) -> bool {
        self.voice_pending[v].is_some_and(|p| at.saturating_duration_since(p.0) <= Duration::from_millis(self.set.strike_ms as u64))
    }

    /// What the Arp voices' takes have still to write, written where its strike window has closed by
    /// `now` -- with None, all of it, as the take ends.
    pub fn arp_strikes_due(&mut self, now: Option<Instant>) {
        for v in 0..3 {
            if now.is_none_or(|n| !self.pending_open(v, n)) {
                self.arp_log_pending(v);
            }
        }
    }

    /// An Arp voice sounding as a take begins at `pos`: its strike goes into the take as struck there,
    /// once its strike window closes, and it returns true. False where the voice is no Arp voice
    /// sounding, or the song's Arpeggio lane is off, for the caller to write its key as a note.
    pub fn arp_take_start(&mut self, v: usize, pos: f64) -> bool {
        if self.set.arp & (1 << v) == 0 || !self.set.arp_lane || self.voice_key[v].is_none() {
            return false;
        }
        let now = Instant::now();
        self.voice_pending[v] = Some((self.voice_at[v].unwrap_or(now), pos, 0, self.voice_ins[v], false, None));
        if !self.pending_open(v, now) {
            self.arp_log_pending(v);
        }
        true
    }

    // SB_DEBUG: an Arp strike's spread, from its first key to the last that went down within
    // SPREAD_SPAN of it before any was let go, kept once the strike is done growing.
    fn measure_spread(&mut self, v: usize, chord: &[Held], at: Instant) {
        let was = self.voice_chord[v].len();
        let grows = chord.len() > was && self.voice_key[v].is_some();
        match self.voice_spread[v] {
            None if !chord.is_empty() && self.voice_key[v].is_none() => self.voice_spread[v] = Some((at, at)),
            Some((first, _)) if grows && at.saturating_duration_since(first) <= SPREAD_SPAN => self.voice_spread[v] = Some((first, at)),
            Some((first, last)) if chord.len() < was || at.saturating_duration_since(first) > SPREAD_SPAN => {
                self.spreads.push(last.saturating_duration_since(first).as_secs_f32() * 1e3);
                if self.spreads.len() > 8 {
                    self.spreads.remove(0);
                }
                self.voice_spread[v] = None;
            }
            _ => {}
        }
    }

    // An Arp voice's chord. Where the voice is silent it is struck from its first note, the
    // arpeggio's cells the chord's notes counted from that one; where it sounds, the chord changes
    // under the note, counted from the note it was struck with, and nothing is struck again; with
    // the last key let go, so is the note. A take gets the strike once its window closes, as the
    // chord stood then, and each change after it as a tie onto the note it wrote -- or, where the
    // song's Arpeggio lane is off, the struck note alone.
    fn arp_voice(&mut self, v: usize, chord: Vec<Held>, at: Instant, ui: bool) {
        self.measure_spread(v, &chord, at);
        let open = self.strike_open(v, at);
        let Some(&first) = chord.first() else {
            // a change the chord's last key ends within its window was the hand letting go
            match self.voice_pending[v] {
                Some(p) if p.4 && self.pending_open(v, at) => self.voice_pending[v] = None,
                _ => self.arp_log_pending(v),
            }
            if self.voice_key[v].is_some() {
                self.log_note(v, None, at, false, sidcore::live_seq_next(v));
                sidcore::live_off(v);
                self.voice_key[v] = None;
            }
            self.voice_chord[v].clear();
            self.voice_window[v].clear();
            self.voice_at[v] = None;
            return;
        };
        let speed = self.set.arp_speed[v];
        let notes: Vec<u8> = chord.iter().map(|&h| self.note(h, v)).collect();
        let cells = |from: u8| notes.iter().map(|&n| (n as i32 - from as i32).clamp(-64, 63) as i8).collect::<Vec<i8>>();
        if chord.iter().any(|h| matches!(h, Held::Midi(..))) {
            self.midi_voices |= 1 << v;
        } else {
            self.midi_voices &= !(1 << v);
        }
        if self.voice_key[v].is_some() {
            if chord != self.voice_chord[v] || speed != self.voice_speed[v] {
                // what the take has still to write takes this change into its chord while its window is
                // open; past it, it is written as the chord stood, and this change begins the next
                if !self.pending_open(v, at) {
                    self.arp_log_pending(v);
                    if self.set.arp_lane && self.set.take & (1 << v) != 0 {
                        let (pos, late) = sidcore::take_pos(at);
                        self.voice_pending[v] = Some((at, pos, late, self.voice_ins[v], true, Some(sidcore::live_seq_next(v))));
                    }
                }
                sidcore::set_live_arp(v, Some((&cells(self.voice_struck[v]), speed)), true);
                if open {
                    self.voice_window[v] = chord.clone();
                }
                self.voice_chord[v] = chord;
                self.voice_speed[v] = speed;
            }
            return;
        }
        let (struck, instr) = (notes[0], self.set.instr[v]);
        let seq = sidcore::live_seq_next(v);
        if !self.set.arp_lane {
            self.log_note(v, Some((struck, instr)), at, false, seq);
        } else if self.set.take & (1 << v) != 0 {
            let (pos, late) = sidcore::take_pos(at);
            self.voice_pending[v] = Some((at, pos, late, instr, false, Some(seq)));
        }
        sidcore::set_live_arp(v, Some((&cells(struck), speed)), false);
        let sound = (struck as i32 + self.set.transpose).clamp(1, 0x5e) as u8;
        self.ui_post[v] = None;
        self.played = Some(struck);
        if ui {
            sidcore::live_note(v, sound, instr);
        } else if !sidcore::live_note_ready(v, sound, instr, false) {
            self.ui_post[v] = Some((sound, instr, false, at));
        }
        self.voice_ins[v] = instr;
        self.voice_key[v] = Some(first);
        self.voice_window[v] = chord.clone();
        self.voice_chord[v] = chord;
        self.voice_struck[v] = struck;
        self.voice_speed[v] = speed;
        self.voice_at[v] = Some(at);
    }

    // The wheel bends the voices MIDI keys are playing; the drawn strip bends every voice a key
    // holds, whichever keyboard it came from. Whether it posted a bend.
    pub fn send_bend(&mut self) -> bool {
        let semis = self.bend as f32 / 8192.0 * self.set.bend_range as f32;
        let live = (0..3).filter(|&v| self.voice_key[v].is_some()).fold(0u8, |m, v| m | 1 << v);
        let mask = self.midi_voices | if self.set.bend_strip { live } else { 0 };
        let moved = (mask, semis) != self.bend_sent;
        if moved {
            sidcore::set_live_bend(mask, semis);
            self.bend_sent = (mask, semis);
        }
        moved
    }

    pub fn wait(&mut self, at: Instant) {
        self.waits.push(at.elapsed().as_secs_f32() * 1e3);
        if self.waits.len() > 30 {
            self.waits.remove(0);
        }
    }
}

/// A MIDI input's message, on that input's own thread as it arrives. A key that plays along, and the
/// wheel, are acted on here, returning true; the rest -- a learn, a key or a controller learned onto
/// a control, the transport -- is the UI's, in its next frame.
pub fn midi_in(port: &str, m: midi::Msg, at: Instant) -> bool {
    let mut k = keys();
    let key = match m {
        midi::Msg::NoteOn(ch, n) | midi::Msg::NoteOff(ch, n) => Some((ch, n)),
        _ => None,
    };
    let Some(ci) = k.set.ports.iter().position(|p| p.name == port) else {
        return false;
    };
    let p = &k.set.ports[ci];
    let plays = p.notes && key.is_none_or(|key| !p.bound.contains(&key));
    let ci = ci as u8;
    match m {
        midi::Msg::NoteOn(_, n) | midi::Msg::NoteOff(_, n) => {
            if k.set.to_ui || !plays {
                return false;
            }
            let on = matches!(m, midi::Msg::NoteOn(..));
            k.midi_key(on, at);
            if !on {
                k.held.retain(|&h| h != Held::Midi(ci, n));
            } else if !k.held.contains(&Held::Midi(ci, n)) {
                k.held.push(Held::Midi(ci, n));
            }
            k.reassign(at, false);
            // handed to the audio here, unless it waits for the UI (`ui_post`), which counts it then
            if on && super::SB_DEBUG.load(Ordering::Relaxed)
                && (0..3).any(|v| k.voice_key[v] == Some(Held::Midi(ci, n)) && k.ui_post[v].is_none()) {
                k.wait(at);
            }
            true
        }
        midi::Msg::Bend(_, b) => {
            k.bend = b;
            let seq = sidcore::live_seq_next(sidcore::LAND_WHEEL);
            if k.send_bend() && k.set.take != 0 {
                let (semis, mask) = (b as f32 / 8192.0 * k.set.bend_range as f32, k.midi_voices);
                k.log.push(Log::Bent { at, semis, mask, seq: Some(seq) });
            }
            true
        }
        _ => false,
    }
}

/// A note no key plays -- the clip editor's ear, the ARP list's try-out -- on voice `v` where no key
/// holds it, since the keys come first; true where it sounds. The UI's thread only: the instrument
/// may need the image rebuilt.
pub fn audition(v: usize, note: u8, instr: u8) -> bool {
    let k = keys();
    let free = k.voice_key[v].is_none();
    if free {
        sidcore::set_live_arp(v, None, false);
        sidcore::live_note(v, note, instr);
    }
    free
}

/// ...and its end, which leaves alone a voice a key has taken since.
pub fn audition_off(v: usize) {
    let k = keys();
    if k.voice_key[v].is_none() {
        sidcore::live_off(v);
    }
}

/// A note posted on voice `v` whatever holds it -- Retro's entry, the signal path's button, Learn
/// chord's chord, the instrument picker's try-out -- and a voice let go: under the lock all the
/// same, so neither lands between the halves of a MIDI input's post to the same voice.
pub fn post(v: usize, note: u8, instr: u8) {
    let _k = keys();
    sidcore::set_live_arp(v, None, false);
    sidcore::live_note(v, note, instr);
}

pub fn off(v: usize) {
    let _k = keys();
    sidcore::live_off(v);
}

/// Every key let go and every voice silenced: the song is about to be swapped out.
pub fn release_all() {
    let mut k = keys();
    for v in 0..3 {
        sidcore::live_off(v);
    }
    k.held.clear();
    k.voice_key = [None; 3];
    k.voice_chord = [Vec::new(), Vec::new(), Vec::new()];
    k.ui_post = [None; 3];
    k.voice_at = [None; 3];
    k.voice_window = [Vec::new(), Vec::new(), Vec::new()];
    k.voice_pending = [None; 3];
    k.voice_spread = [None; 3];
}

