// The fluffy editor song: the host-owned, editable working form. Rust holds it,
// edits mutate it, and edpack rebuilds the emulated preview machine's image from it.
//
// This is the pre-pack representation: per-voice arrangements of positioned clips
// (start tick + transpose + seq_index) over a shared pool of clips (un-baked 4-byte
// [note][flags][instr][glide] steps).
// Transpose is absolute per clip; pitch is applied by the walk, not baked here.
// Gaps between clips are implicit -- materialized as rest entries at lowering
// (the engine orderlist is gapless), so the fluffy form never stores rests.

const BASE: usize = 0x3a00;
pub(crate) const NUM_INSTRUMENTS: usize = 64;   // instrument-table cap
const BAR_LENGTHS: [usize; 8] = [0x0c, 0x18, 0x24, 0x30, 0x3c, 0x48, 0x54, 0x60];

// The (engine orderlist entry, step) a tick lands on in a voice's lowered entries: the
// entry whose accumulated span contains the tick, else the last entry's last step. All
// entries are <=255 steps (clips and gaps split), so the step fits a byte.
// (entry index, tick within it). The tick is u16, not u8, so this path widens with the
// hybrid encoding, which has no 255-step clip cap: truncating here would land a seek on the
// wrong tick of a long clip, and do it silently.
fn entry_at(spans: &[u32], tick: u32) -> (u8, u16) {
    let mut acc = 0u32;
    for (i, &span) in spans.iter().enumerate() {
        if tick < acc + span { return (i as u8, (tick - acc) as u16); }
        acc += span;
    }
    match spans.last() {
        Some(&span) => ((spans.len() - 1) as u8, span.saturating_sub(1) as u16),
        None => (0, 0),
    }
}

/// One voice's lowered tick geometry, and the two operations the transport's cursor is made of.
/// `pack3::hostidx` derives the same geometry from the packed orderlist bytes (`HostIndex::ticks`
/// / `loop_tick` / `wrap`); this is the model's own reading of the arrangement it lowered, and
/// `walk_check` compares the two at every tick, past the wrap.
pub struct Seats {
    spans: [Vec<u32>; 3],
    /// per voice, per entry: (start tick, span) of the clip instance or gap the entry was cut
    /// from -- the whole run the 255-step split divides
    instance: [Vec<(u32, u32)>; 3],
    /// per voice: (ticks in one pass, the tick the orderlist's `$ff` target lands on)
    wrap: [(u32, u32); 3],
}

impl Seats {
    /// (ticks in one pass, the loop target's tick) of one voice.
    pub fn pass(&self, v: usize) -> (u32, u32) {
        self.wrap[v]
    }

    /// Per engine orderlist entry of one voice, its tick span -- the model's entry boundaries.
    pub fn spans(&self, v: usize) -> &[u32] {
        &self.spans[v]
    }

    /// (start tick, span) of the clip instance or gap engine entry `e` of one voice was cut from.
    pub fn instance(&self, v: usize, e: usize) -> Option<(u32, u32)> {
        self.instance[v].get(e).copied()
    }

    /// A free-running host tick folded into one pass, the way the player's orderlist wraps:
    /// everything before the loop target plays once, everything from it repeats. A voice that
    /// cannot wrap (no entries, or a loop target at the very end) keeps the tick, and `at` then
    /// clamps as it always did.
    pub fn wrap_tick(&self, v: usize, tick: u32) -> u32 {
        let (total, lt) = self.wrap[v];
        if tick < total || total == 0 || lt >= total {
            return tick;
        }
        lt + (tick - lt) % (total - lt)
    }

    /// (engine orderlist entry, tick within it) of a playing transport's tick.
    pub fn at(&self, v: usize, tick: u32) -> (u8, u16) {
        entry_at(&self.spans[v], self.wrap_tick(v, tick))
    }
}

/// What the export plays where the loop's points are the song's own (`Song::export_cut`).
pub struct ExportCut {
    /// the song from the start point on, shifted to tick 0
    pub song: Song,
    /// the loop point and the end its voices wrap between (`pack3::Opts::song_loop`)
    pub song_loop: (u32, u32),
    /// what is in force at the start: the last sticky command of each kind before it on each voice,
    /// in the order they played, as (voice, [type, p1, p2]) (`pack3::Opts::start`)
    pub start: Vec<(u8, [u8; 3])>,
    /// ...and the ticks the swing has run since it last began (`pack3::Opts::swung`)
    pub swung: u32,
    /// the stretches of the song it plays one after the other, each as (from, to, the cut's tick it
    /// begins on)
    pub stretches: Vec<(u32, u32, u32)>,
    /// the notes a cut comes between and their instrument's last one (`pack3::Opts::held`)
    pub held: Vec<(u8, u32)>,
    /// what each voice's Note start switches are set to at the start (`pack3::Opts::switched`)
    pub switched: [u8; 3],
}

// A pattern carries no note events if every step's note byte is 0 (all holds). These
// are the 1.7 rest-filler bars (pattern 00 by convention); the editor drops them at
// import so the timeline is real clips + gaps rather than a fixed grid with fillers.
fn is_empty_pattern(p: &[u8]) -> bool {
    p.chunks(4).all(|s| s[0] == 0)
}

// Fold a clip's transpose into a step's note (for merging clips of differing transpose
// into one pattern whose own transpose is 0). Only a real pitch (1..=0x5f) that the
// engine would transpose (control bit 0x40 clear) is shifted; hold(0)/gate-off(0x60)/
// no-transpose steps pass through. A shift that would leave the pitch range (a
// degenerate case) is left raw rather than corrupt the 0/0x60 sentinels.
fn bake_note(note: u8, ctrl: u8, transpose: u8) -> u8 {
    if (1..=0x5f).contains(&note) && ctrl & 0x40 == 0 {
        let b = note.wrapping_add(transpose);
        if (1..=0x5f).contains(&b) { b } else { note }
    } else {
        note
    }
}

// A visible piece of a clip on a voice timeline (after z-order overlap painting). A
// clip yields 0 segments if fully covered, 1 normally, or 2+ if a higher clip splits
// its middle. offset = where in the clip's pattern this piece starts.
pub struct Seg {
    pub clip: usize,  // index into arrangement[v] (also the z-order: higher index = on top)
    pub start: u32,   // absolute start tick of this piece
    pub offset: u32,  // first pattern step this piece plays
    pub len: u32,     // steps in this piece
}

// The sub-ranges of [a, b) not covered by any range in `painted` (disjoint, sorted).
fn subtract(a: u32, b: u32, painted: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut cur = a;
    for &(ps, pe) in painted {
        if pe <= cur { continue; }
        if ps >= b { break; }
        if ps > cur { out.push((cur, ps.min(b))); }
        cur = cur.max(pe);
        if cur >= b { break; }
    }
    if cur < b { out.push((cur, b)); }
    out
}

// The parts of [a, b) that do fall inside `painted`.
fn intersect(a: u32, b: u32, painted: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for &(ps, pe) in painted {
        let (s, e) = (a.max(ps), b.min(pe));
        if s < e { out.push((s, e)); }
    }
    out
}

// Merge [a, b) into `painted`, keeping it disjoint and sorted by start.
fn insert_range(painted: &mut Vec<(u32, u32)>, a: u32, b: u32) {
    painted.push((a, b));
    painted.sort_by_key(|r| r.0);
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for &(s, e) in painted.iter() {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    *painted = merged;
}

// Keep the elements of `v` whose index `keep` takes, in order.
fn retain_at<T>(v: &mut Vec<T>, keep: impl Fn(usize) -> bool) {
    let mut k = 0;
    v.retain(|_| {
        k += 1;
        keep(k - 1)
    });
}

// Two names in the order a list sorted by name puts them: letters without case, and a run of
// digits by the number it spells.
fn name_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    fn digits(s: &mut std::iter::Peekable<std::str::Chars>) -> String {
        let mut n = String::new();
        while let Some(c) = s.next_if(char::is_ascii_digit) {
            n.push(c);
        }
        n.trim_start_matches('0').to_string()
    }
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (p, q) = (digits(&mut a), digits(&mut b));
                let o = p.len().cmp(&q.len()).then_with(|| p.cmp(&q));
                if o != Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

// Result of lowering the fluffy arrangement to the gapless engine orderlists.
pub(crate) struct Lowered {
    pub(crate) loops: [u8; 3],       // per voice: loop entry index
    pub(crate) entries: [Vec<(i32, u32)>; 3],   // per voice, per engine entry: (fluffy clip idx or -1 for rest, tick length)
}

fn hr_on() -> bool { true }

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Params {
    pub volume: u8,
    pub filter: u8,
    pub speed: u8,
    pub barlength: u8,
    pub filter_voice: u8,
    pub tunestart: u8,
    pub tunelength: u8,
    pub tunerestart: u8,
    pub constant: u8,
    // Packed per-tick tempo deviation (the swing word): 4 x 3-bit offsets added to `speed`,
    // plus a 1-4 set length in bits 12-15. 0 = flat tempo, which is what a song saved
    // without the field loads as.
    #[serde(default)]
    pub swing: u16,
    // Song-level hard restart: whether any instrument may hard-restart. When false the packer
    // treats every instrument as opted out (record byte 15 bit 6, `pack3` `nohr`), so the song
    // packs as if each one's own switch were off; the switches are kept for when it is on again.
    // Defaulted on, so a song saved without the field keeps hard restart.
    #[serde(default = "hr_on")]
    pub hard_restart: bool,
    // ADSR held during the hard-restart window, as the tracker-convention two-byte pair
    // (0x0F00 = AD $0F, SR $00). Composers name others -- FF00 (Jeff), 0FF0 (Randall/Jammer),
    // 0F20 (GRG), 0000 (Cadaver's "hardest"). Measured on this player they are equivalent:
    // the gate goes off in the same write batch, so only the release nibble is consulted and
    // release 0 is what matters. Exposed for experimentation.
    #[serde(default = "hr_adsr_default")]
    pub hr_adsr: u16,
    // Hard-restart window style (`pack3::hr_window_of`). 0 = HR_PARK: the window parks
    // the voice on control $08 and freezes its whole program for two frames. 1 = HR_RUN: the
    // gate is masked off and the program keeps walking, as SF2's driver does -- which keeps the
    // global cutoff sweep ($d416/$d417/$d418, published from the filter voice) moving through
    // the window and leaves a real waveform selected at the gate frame -- with the pulse held
    // (HR_PULSE_HOLD) for an origin whose player holds it, SidFactory2's and SID-Wizard's. 2 = the
    // pulse held and 3 = the pulse running, under any origin. Defaulted to 0, so a song saved
    // without the field is unchanged.
    #[serde(default)]
    pub hr_window: u8,
    // ADSR write order. 0 = cadaver's "never induce delaybug"
    // order, the player's own: the instrument's SR reaches the chip after the
    // gate, so the release rate live at the gate is the hard-restart window's $00 and the rate
    // counter is already circling the shortest period. 1 = SF2's: SR lands before the gate, so
    // the delay bug fires on purpose. Instruments authored in SF2 can depend on it: a snare can
    // be built on the bug, and sounds nothing like itself without it. Defaulted off, so a song
    // saved without the field is unchanged.
    #[serde(default)]
    pub adsr_sf2: u8,
    // write_order: the SID write order setting. 1 = delay-bug
    // safe (Cadaver's order above), 2 = envelope first (`ADSR_SF2`: SR, AD, then the gate), 3 = gate
    // first (GoatTracker's alternative order, `GATE_FIRST`: the gate, then AD, SR). 0 = the origin's
    // default, which is what `pack3::Adsr::Auto` binds; `adsr_sf2` stays read by `Adsr::Song` alone.
    #[serde(default)]
    pub write_order: u8,
    // pulse_fetch / fx_tick0: the Pulse on fetch frame and Effects on tick 0
    // settings, each 1 = skip, 2 = run, 0 = the origin's default -- run for SidFactory2's driver
    // and SID-Wizard's players, skip for GoatTracker's relocator (-O1 / -R1), whose GTUltra songs can
    // turn either optimization off in their $1f block. Low rastertime unbinds a run.
    #[serde(default)]
    pub pulse_fetch: u8,
    #[serde(default)]
    pub fx_tick0: u8,
    // arp_lane: the Arpeggio lane setting, 1 = off, 2 = on,
    // 0 = the origin's default -- on for SidFactory2's, whose T3 arpeggio it carries, and for
    // SIDbase's; off for every other. Off keeps each instrument's ARP_SLOT lane in the song and packs none of them, so the
    // player has no ARP_TAB and the editor hides the tab.
    #[serde(default)]
    pub arp_lane: u8,
    // vib_centre: the Vibrato centring setting, 1 = off,
    // 2 = on, 0 = the origin's default -- off for a GoatTracker or a SID-Wizard import, whose odd vibrato
    // legs swing one step low, on for every other song (SidFactory2's take a half step first). `VIB_CENTRE`.
    #[serde(default)]
    pub vib_centre: u8,
    // arp_first: the 1st Frame Arp setting, 1 = the arpeggio's first step as long as every other,
    // 2 = a frame shorter (SidFactory2's: driver 11 counts its first row from the speed, so at speed
    // 0 it is not heard until the loop returns to it), 0 = the origin's default -- 2 for
    // SidFactory2's, 1 for every other. `ARP_SF2`.
    #[serde(default)]
    pub arp_first: u8,
    // arp_sticky: the Sticky ARP setting, 0 = an ARP command's arpeggio is the sounding note's, the
    // next note starting from its instrument again; 1 = it is the voice's until the next ARP, which
    // costs every note start a test of the selection. `ARP_STICKY`, bound only where an ARP plays.
    #[serde(default)]
    pub arp_sticky: u8,
    // cutoff_bits: the Cutoff curves setting, 1 = 8 bits,
    // 2 = 11 bits, 0 = the origin's default -- 11 for SIDbase, SidFactory2 and SID-Wizard, 8 for every other
    // (`pack3::cutoff_bits_for`). At 11 a filter curve's fraction reaches $d415's three low bits;
    // a table and a sweep carry none, so they stay 8 bits either way. `FILT_LO`.
    #[serde(default)]
    pub cutoff_bits: u8,
    // Which SID the song is written for, in the PSID header's own encoding: 1 = MOS6581,
    // 2 = MOS8580. It is a playback property, not song data -- it picks the chip the preview
    // emulates and the model bits the exported .sid declares, and never reaches a byte of the
    // packed blob. Defaults to 8580, the chip a song saved without the field was exported for
    // and previewed on.
    #[serde(default = "sid_model_default")]
    pub sid_model: u8,
    /// Where the song came from: the importer
    /// writes it, the packer binds the origin's rules from it, the editor exposes the player
    /// options below beside it. ORIGIN_UNSET (0, a file saved without the field) leaves the
    /// packer on its presence rule (`adsr_sf2` absent = a GT import, 0 = CensorEd, 1 = SF2);
    /// `ORIGIN_NATIVE` says CensorEd explicitly, which is what a hand-made CensorEd file needs.
    /// The value is on disk: a new origin appends. ORIGIN_SIDBASE is File > New's.
    #[serde(default)]
    pub origin: u8,
    /// Calls to `play` per frame (GT's multispeed, the PSID speed word): `speed` and every
    /// tick length are in calls, the packer's `MULTI` header byte, the export's CIA timer.
    /// 1 for a file saved without the field; GT's Nx imports carry N and their tempo undivided.
    #[serde(default = "multispeed_default")]
    pub multispeed: u8,
    /// multispeed_mode: what a frame's extra calls run. 0 = the
    /// whole player -- every call plays the song, so the tempo counts calls and `multispeed` is the
    /// calls a frame (and a file saved without the field). 1 = the instruments -- the song steps once a
    /// frame, the frame's other calls step the voices' lanes at `voice_rates`, and the calls a frame
    /// are those rates' least common multiple (`multispeed` is not read).
    #[serde(default)]
    pub multispeed_mode: u8,
    /// voice_rates: under the Instruments mode, how many times a frame each voice's lanes
    /// step, 1-16 (a lane with a rate of its own keeps it). 1, 1, 1 is no multispeed at all.
    #[serde(default = "voice_rates_default")]
    pub voice_rates: [u8; 3],
    /// The player options, per song, which mimic SF2 and GT so an importer can select a source's
    /// traits at import time; each 0 = the origin's default, so a file saved without them is
    /// unchanged:
    /// filter_law: 1 = the owner voice seizes (CensorEd's rule), 2 = any voice (FILTER_ANY; SF2's
    /// rule, the routing sticky), 3 = GT's (any voice, and the SETF rows carry their program's
    /// own routing, `Lane::routing`); 0 is the origin's own (`pack3::filter_law_for`).
    #[serde(default)]
    pub filter_law: u8,
    /// cutoff_seed: 1 = CensorEd's (head: FV0 published on the seize frame), 2 = a SIDbase song's
    /// (fold: the program's first value on that frame, a curve opening on a ramp taking it from
    /// FV0), 3 = SF2's (hold: nothing on the seize frame, the program's row 0 one frame after it --
    /// driver 11's order), 4 = GT2's (none); 0 = the origin's (`pack3::cutoff_seed_for`).
    #[serde(default)]
    pub cutoff_seed: u8,
    /// glide_law: 1 = the chain (GT's toneporta, vibrato resumes on arrival), 2 = fused (the
    /// slide lowered into the vibrato curve, the player's own sound), chosen per song.
    #[serde(default)]
    pub glide_law: u8,
    /// filt_last: 1 = the filter block runs after the three channel calls (driver 11's order, so
    /// a seize is walked on the frame that made it), 2 = before them (GoatTracker's). 0 = the
    /// origin's default, which is driver 11's order for a SidFactory2 song and GoatTracker's for
    /// every other, with its own toggle in Settings and off under low rastertime.
    /// It costs +13.0 c/frame and it is what puts SidFactory2's cutoff program on the right
    /// frame; low rastertime unbinds it with the other rules, and the one-frame lag returns.
    #[serde(default)]
    pub filt_last: u8,
    /// cut_start (the Cutoff Offset setting): 1 = a cutoff command on the step of a note
    /// that restarts its cutoff program is that note's Start, and every jump of the program moves
    /// by as much (`CUT_START`); 0 = the program's own Start replaces it a frame later, as
    /// GoatTracker's does -- a song saved without the field, and a new one. Only under the head and
    /// fold seeds (`pack3::cutoff_seed_for` 1 and 2); elsewhere the packer leaves it off.
    #[serde(default)]
    pub cut_start: u8,
    /// The packing scheme, per song: choices that change the packed bytes
    /// and the player's cycles and not what the song says. They are song data rather than
    /// `pack3::Opts` flags so `Opts::for_song` can read them, and the preview and the export pack
    /// the same way. Each 0 = off, which is what a file saved without them carries.
    ///
    /// pack_freq_gen: ship zeros for the frequency table and generate it on the first call (+117 B
    /// of generator past the blob, about 55 B less crunched, moving nothing the player reads).
    /// Refused while `freq_table` selects SidFactory2's table or `tuning` moves it: the generator
    /// makes GoatTracker's as it is, and the packer refuses with a message rather than shipping the
    /// wrong tuning.
    #[serde(default)]
    pub pack_freq_gen: u8,
    /// Not here: `CMD_ESC`. It cannot be a packing-scheme setting -- the retry ladder raises it by
    /// itself when a song needs it, and a song that does not need it packs byte-identically with
    /// it on, so a checkbox for it would be a control that does nothing. What it wants, when
    /// someone wants it, is a readout of what the ladder chose.
    /// pack_fold: commands on a note step folded into instrument variants, which
    /// spends instrument records to spare command-table rows.
    #[serde(default)]
    pub pack_fold: u8,
    /// pack_clipstagger / pack_gstagger: the two measured peak levers, off by default. The clip
    /// stagger carries one voice's first event of an entry into the outgoing entry where all
    /// three resolve a boundary on one tick; the gatetimer stagger gives the voices 2/3/4 rather
    /// than one lead.
    #[serde(default)]
    pub pack_clipstagger: u8,
    #[serde(default)]
    pub pack_gstagger: u8,
    /// Low rastertime: some rules buy fidelity against the source player with cycles, and this
    /// switches the ones that are a choice off together -- `PULSE_SKIP_TICK` and `FX_ON_FETCH`
    /// (GoatTracker's), `GATE_TICK`, `PULSE_ON_FETCH`, `HR_PULSE_HOLD`, `NOHR_PULSE_HOLD` and
    /// `RT_SKIP 0` (SidFactory2's), `GATE_ON_TICK` and `NOTE_LATE` (SID-Wizard's, with the last four), and
    /// `FILT_ROW_ROUTING` (the routing half of filter rule 3).
    /// Not in it, and the distinction is the whole point: `CALCSPEED`, `INS_ROUTE`, `CMD_ESC` and
    /// `FW_KEEP` are bound by what the song's own data needs, so
    /// switching them off would change what the song can say rather than what it costs.
    #[serde(default)]
    pub low_raster: u8,
    /// freq_table: which frequency table the packed song ships -- 0 =
    /// GoatTracker's static table (the default for every origin, the one most GT songs were
    /// heard through), 1 = SidFactory2 driver 11's (62 of 96 notes a unit or more apart; the SF2
    /// importer selects it). The editor offers it as a selector.
    #[serde(default)]
    pub freq_table: u8,
    /// tuning (the Tuning setting): the cents every note of that table is moved by
    /// (`pack3::freq_table_for`), -100..=100 offered. 0 = the table as it is, which is what a song
    /// saved without the field plays.
    #[serde(default)]
    pub tuning: i16,
    /// bend_rule (the Bend lines setting): how a bend line moves
    /// between its dots. 0 = straight in frequency, one rate a call -- every SID tracker's slide and
    /// what a song saved without the field plays; 1 = straight in pitch (`CMD_BENDP`), on every line
    /// the player can hold that way, the rest still in frequency.
    #[serde(default)]
    pub bend_rule: u8,
    /// pitch_layer (the Layered pitch setting): 0 = a bend line
    /// takes the voice's effect slot and frequency while it runs, as in a song saved without the field;
    /// 1 = every line rides on top as an offset of its own (`CMD_BENDL`), and the vibrato, the effect
    /// commands and the pitch program go on under it. Bend lines' Pitch waits for its own layered
    /// code path.
    #[serde(default)]
    pub pitch_layer: u8,
    /// buffered_writes (the Buffered writes setting): 0 = the player
    /// writes each register where it computes it, as in a song saved without the field; 1 = every store
    /// lands in a 25-byte buffer and the next call copies all 25 to the chip first (`BUF_WRITES`,
    /// GoatTracker 2's full buffering), so each register is written on the same cycle every frame,
    /// one frame later, for ~350 c more a call. Off for a new song too: added rastertime is chosen.
    #[serde(default)]
    pub buffered_writes: u8,
    /// buffer_form (the row under Buffered writes): which form On
    /// takes. 0 = Full, the copy at the top of the call above, and a file saved without the field; 1 = Per
    /// voice (`BUF_VOICE`, GoatTracker 2's Buffered SID-writes): each voice's seven registers in one
    /// block once its work is done, every frame, with no latency, the filter's four where they are
    /// made. Read only while buffered_writes is 1, and kept when it is switched off.
    #[serde(default)]
    pub buffer_form: u8,
    /// note_delay (the Note delay setting): how a take places a
    /// note. 0 = on the nearest step -- a song saved without the field, and a new one; 1 = on the step
    /// it was played in, a delay of the frames after the step's start in the step's flag bits 1-3
    /// as far as the song's room allows (`pack3`'s `ndl_room`), or on the next step where
    /// that is nearer. A late note costs the player code and time (`NDL`), so it is chosen.
    #[serde(default)]
    pub note_delay: u8,
    /// time_sig (the time signature, saved with the song): (beats a bar, the note
    /// a beat is), for the editor's metronome, which marks each bar's first beat. Nothing the packer
    /// or the player reads. 4/4 for a song saved without it.
    #[serde(default = "time_sig_default")]
    pub time_sig: [u8; 2],
    /// beat_ticks: the ticks one beat of the time signature lasts -- where the
    /// metronome clicks. 4 for a song saved without it, a click at each of the ruler's numbers.
    #[serde(default = "beat_ticks_default")]
    pub beat_ticks: u8,
    /// count_in (the count-in): the bars of clicks Play gives first when it
    /// starts a take. 0, none, for a song saved without it.
    #[serde(default)]
    pub count_in: u8,
    /// count_song: what the count-in's bars hold -- 0 the clicks alone, the song held where the take
    /// starts until they are done; 1 the song's own bars before that place, clicked, and the clicks
    /// alone where there are not that many.
    #[serde(default)]
    pub count_song: u8,
    /// rec_click: 1, the metronome clicks on while a take runs; 0, it falls silent once the take has
    /// begun. 1 for a song saved without it, whose takes it clicks through.
    #[serde(default = "rec_click_default")]
    pub rec_click: u8,
    /// loop_take: what the loop's laps make of a take -- 0 a new take each lap, stacked on the last;
    /// 1 one take, which a lap played in replaces and a lap left alone keeps.
    #[serde(default)]
    pub loop_take: u8,
    /// last_clip_wins (Last clip wins): true = a voice out of
    /// clips plays empty steps to the song's end -- the last clip's end on its longest voice -- and
    /// every voice starts over from tick 0 there together; false = each voice loops at its own end,
    /// back to its own `tunerestart`th clip in time (`Song::loop_clip`), as a song saved without the
    /// field and every import does. Either way the loop's three points win where the loop is on
    /// (`Song::export_range`). On for a new song (`new_project`).
    #[serde(default)]
    pub last_clip_wins: bool,
}

pub const ORIGIN_UNSET: u8 = 0;
pub const ORIGIN_NATIVE: u8 = 1;
pub const ORIGIN_GT: u8 = 2;
pub const ORIGIN_SF2: u8 = 3;
/// SID-Wizard's number while it had CensorEd's rules: a file saved with it loads as a CensorEd song with
/// the one thing it had of its own, no head row on its cutoff programs, and so plays as it did.
const ORIGIN_SW_AS_CENSORED: u8 = 4;
/// A song made in SIDbase itself (File > New). It plays by GoatTracker's rules,
/// per-program filter routing among them, so a filter program routes the voices its
/// toggles name. ORIGIN_NATIVE stays the CensorEd songs' own.
pub const ORIGIN_SIDBASE: u8 = 5;
/// SID-Wizard's, by its own rules (`pack3::Family::Sw`).
pub const ORIGIN_SW: u8 = 6;

/// A filter control entry's low pass bit (`Lane::ctl`: (resonance << 4) | pass band, the bands as
/// $d418 bits 4-6): what a new filter program and a newly armed control start on.
pub const FILTER_LOW_PASS: u8 = 0x01;
/// The cutoff a new filter curve enters at, where the instrument has none (`assign_curve`), and
/// the one every cell of a new filter table holds (`add_program`): both clearly heard through a
/// low pass on either chip, and neither closed. A table of zeros closes the filter, and on the
/// 8580 a routed voice at cutoff 0 is silent. $30 keeps about half a held pulse's brightness on
/// both chips.
pub const FILTER_CURVE_START: u8 = 0x10;
pub const FILTER_TABLE_CUTOFF: u8 = 0x30;
/// The cutoff of a step a filter table grows by (`resize_lane`: its "+" or its grip), under a low
/// pass: a step of zeros closes the filter, and with no pass band mutes a voice routed through it.
pub const FILTER_TABLE_STEP_CUTOFF: u8 = 0x10;
/// The steps a new table program starts with, from a lane's "+" or the Filter panel's Table: one.
/// Identical steps pack into a single row the walker parks on, so several of them would draw a
/// cursor stuck on the first column however many there are, until one is changed.
pub const NEW_TABLE_STEPS: usize = 1;
fn multispeed_default() -> u8 { 1 }
fn voice_rates_default() -> [u8; 3] { [1, 1, 1] }
fn time_sig_default() -> [u8; 2] { [4, 4] }
fn beat_ticks_default() -> u8 { 4 }
fn rec_click_default() -> u8 { 1 }

impl Params {
    /// The calls a frame the song's tempo counts, and its effects run on: all of them under the
    /// Whole player multispeed, one under the Instruments mode, whose other calls step the lanes
    /// alone (`pack3::Packed::tempo_calls`).
    pub fn tempo_calls(&self) -> u8 {
        if self.multispeed_mode == 1 { 1 } else { self.multispeed.max(1) }
    }
}

// PSID flags bits 4-5: 1 = MOS6581, 2 = MOS8580.
pub const SID_MODEL_6581: u8 = 1;
pub const SID_MODEL_8580: u8 = 2;
fn sid_model_default() -> u8 { SID_MODEL_8580 }

fn hr_adsr_default() -> u16 {
    0x0F00
}

/// The pitch wheel a take played, kept with the pattern the take made for as long as the session
/// runs, so the bend dots fitted from it can be fitted again (`bendfit`): the history's snapshots
/// carry it and the save file never does, since saving it would be like saving the undo buffer
/// with the song. `samples` are (the pattern's row, its fraction the frames into it; the wheel
/// in semitones), in order; `tolerance` the cents its dots were last fitted with.
#[derive(Clone, Debug, PartialEq)]
pub struct Played {
    pub samples: Vec<(f64, f32)>,
    pub tolerance: f32,
}

/// A marker on the song's timeline (`Song::markers`): its tick, and its name, or none, which the
/// editor shows as its place among the markers.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Marker {
    pub tick: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

// One placed clip on a voice's timeline: a pool clip at an absolute start tick with
// its own transpose. Gaps between clips are implicit (rests, materialized at push).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ClipInst {
    pub start: u32,      // absolute start tick on the voice timeline (one step = one tick)
    pub transpose: u8,   // absolute transpose for this clip
    pub seq: u8,         // pool index (may change on a copy-on-write resize)
    #[serde(default)]
    pub name: String,    // optional user label; a stable identity across resizes/forks
    // The clip is a window into its stored pattern: it plays pattern steps
    // [offset, offset+len) at ticks [start, start+len). Steps outside that window are
    // stored but never played -- "inactive" editor-side data (dimmed, still editable):
    // a right-shrink hides the tail, a left-shrink hides the head, both non-destructive.
    // len == 0 is a sentinel for "the whole rest of the pattern" (full-offset); it keeps
    // old project files (which lack these fields) and un-windowed clips playing whole.
    // These are the last fields + #[serde(default)] so the positional array form in
    // to_pretty stays back-compatible (old 4-element clips -> offset 0, len 0 = whole).
    #[serde(default)]
    pub offset: u32,     // first played pattern step (window left edge)
    #[serde(default)]
    pub len: u32,        // played step count; 0 = whole pattern from offset
}

/// Where a clip of the clip list stands: placed on a voice (`arrangement[v][k]`) or kept off the
/// timeline (`kept[k]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listed {
    Placed(usize, usize),
    Kept(usize),
}

/// One row of the clip list (`Song::listed_clips`): a pattern, the clip that stands for it, how many
/// places on the timeline play it, and on which voices (bit v).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListedClip {
    pub seq: u8,
    pub at: Listed,
    pub uses: usize,
    pub voices: u8,
}

// One automation lane: a value sequence plus its walk window. `data` is the table the lane
// steps through; start/end/repeat are absolute indices into it and speed is the frame divider.
// Each instrument names LANE_SLOTS lanes by pool index
// (pitch/waveform/pulse/cutoff, then the vibrato curve), so the program counters are independent,
// where 1.7 had a single shared arp_index that co-indexed all four. Lanes
// own their data (copied), so a lane edit is local; shared lanes fork copy-on-write like clips.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Lane {
    pub start: u8,
    pub end: u8,
    pub repeat: u8,
    pub speed: u8,
    // Display/allocation length: how many steps the editor shows and the resize grip / +- buttons
    // control. Distinct from `end` (the engine loop point), so a loop can end before the lane's last
    // step without shrinking the lane. 0 on empty lanes; derived from the program extent for old
    // saves that predate the field (see normalize_lane_len).
    #[serde(default)]
    pub len: u8,
    pub data: Vec<u8>,
    // Per-step fixed-note flags (pitch lane): bit 0 = data[i] is an absolute note, not an offset
    // (`step_fixed`); bit 1 = the GoatTracker importer's mark on a step that sets the frequency
    // after a hold (`pack3::wave::pitch_values`), which an offset step carries as well.
    // Empty = all offsets (the common case + every non-pitch lane), and omitted from the saved
    // JSON.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed: Vec<u8>,
    // Per-step filter control (cutoff lane): (resonance << 4) | passband, applied to
    // $d417/$d418 as the lane walks so a filter program can change them mid-sweep.
    // Empty = leave the global filter alone, and omitted from the JSON.
    // One entry a step on a table, one a row on a curve (`FILTER_LOW_PASS` is the pass band bit).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ctl: Vec<u8>,
    /// The program's filter routing nibble (`$d417` bits 0-3), for a cutoff lane whose
    /// source carries routing per program (GoatTracker's `$8X` set rows): the packer's SETF rows
    /// use it under `params.filter_law` 3. 0 = the song's routing, and a lane saved without it.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub routing: u8,
    /// The routing nibble per curve row, where the source
    /// changes it inside one program (GoatTracker's `$8X` set rows each carry `$d417`'s low
    /// nibble, so a program can route two voices on one row and one on the next). Parallel to `rows`;
    /// empty = `routing` on every row. The packer's SETF rows take it under `filter_law` 3.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<u8>,
    /// Curve rows. Non-empty means this lane is a curve: the rows are the lane, and `data`
    /// does not describe it. Empty on every plain lane and in a file saved without curves.
    ///
    /// Deliberately not a compressed view of `data`. The unrolled form cannot hold what a
    /// curve is for -- `data` is one byte a step, so it loses the low nibble of a 12-bit
    /// width, and it caps at the 256-row flat table, which is what makes the importers
    /// decimate long ramps in time. A curve carries its 12-bit values and
    /// spends 3 bytes on a ramp of any length, so both losses go away, and a re-import
    /// should sound different from the table it replaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<CurveRow>,
    /// The composer's label. A curve is a shared, addressable object in the lane pool, so it
    /// needs an identity that survives being repointed from one instrument to
    /// another -- the same job `ClipInst::name` does for a clip.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Which slot this curve is authored for, and therefore which accumulator it is read on
    /// (`CurveDomain`): 2 pulse, 3 cutoff, VIB_SLOT vibrato. 0 on every plain table lane and on
    /// a curve whose kind is not yet known. Referenced curves get it stamped from the slot that
    /// names them (`from_save`); it exists for the ones nobody names, which have no slot to be
    /// read from.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub kind: u8,
}

impl Lane {
    /// Whether this cutoff program carries its filter control -- the rows that put its routing and
    /// pass band on the chip -- as the packer tests it: one `ctl` entry a step on a table
    /// (`curve::filt_table_frames`), one a row on a curve (`curve::place_filt`).
    pub fn filter_control_armed(&self) -> bool {
        if self.rows.is_empty() {
            !self.ctl.is_empty() && self.ctl.len() == self.data.len()
        } else {
            self.ctl.len() == self.rows.len()
        }
    }

    /// Whether pitch step `i` is a fixed note rather than an offset from the played one, as the
    /// packer reads it (`pack3::wave::frame_offsets`): bit 0 of its flag alone.
    pub fn step_fixed(&self, i: usize) -> bool {
        self.fixed.get(i).is_some_and(|&f| f & 1 != 0)
    }
}

fn is_zero_u8(v: &u8) -> bool { *v == 0 }
fn no_rates(r: &[u8; 5]) -> bool { *r == [0; 5] }
fn no_drum(d: &[u8; 3]) -> bool { *d == [0; 3] }

/// One row of a curve lane -- the polyline a GT/SF2 pulse program already is, stored as the
/// shape rather than as the frames it unrolls to. A Set is absolute and lasts one frame (it
/// re-anchors the chain), a Ramp adds
/// `d` every frame for `n` frames and wraps at the register's width. `n` is a byte because the
/// packed row spends one byte on it; a longer run splits.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum CurveRow {
    Set(u16),
    Ramp { d: i16, n: u8 },
}

/// Encode curve rows into the byte stream the player's curve walker reads. Returns the row
/// bytes without the trailing `$7f dest` loop row -- that is the marker-plus-destination the
/// packer's run placement already appends to every lane -- plus the byte offset `repeat_row`
/// lands on, which is what that destination has to be.
///
/// The packed export and the editor's preview both go through here, so the two walks are fed
/// byte-identical programs by construction rather than by agreement.
/// A row holding this is a jump and the next byte is its destination -- the player's lane
/// marker, which every lane run ends with and which is a curve's loop row.
pub const LANE_MARKER: u8 = 0x7f;
/// A wave row lasting more than one frame is prefixed by `WAVE_DWELL + (frames - 2)`,
/// so the dwell rides in the table instead of a parallel one. $F8-$FF are all four waveform
/// bits with TEST or RING -- nothing a composer means.
pub const WAVE_DWELL: u8 = 0xf2;
/// The longest run one prefix carries ($FF). A lane period of 14 makes every row 15 frames, so
/// this covers every period the packer can be handed; only a merged run longer than 15 frames
/// chains a second row.
pub const WAVE_DWELL_MAX: usize = 15;

/// Run a linear sweep until its (value, direction) state repeats, and return every frame's
/// value plus the index the cycle re-enters at. Termination is guaranteed and the answer is
/// exact: the state space is 4096x2 for the pulse and 256x3 for the cutoff, so a repeat must
/// come, and it comes at the true period.
///
/// The state is the pair, never the value alone. Two frames of a triangle can hold the same
/// width and be going opposite ways, and a period found by scanning the value series for a
/// repeat would close the loop across that -- one frame early, on the wrong leg, for ever.
fn sweep_cycle(seed: u16, dir0: u8, mut step: impl FnMut(u16, u8) -> (u16, u8))
    -> (Vec<u16>, usize)
{
    let mut seen: std::collections::HashMap<(u16, u8), usize> = std::collections::HashMap::new();
    let (mut v, mut d) = (seed, dir0);
    let mut vals: Vec<u16> = Vec::new();
    loop {
        // Keyed on the state entering this frame, mapped to the frame it is about to produce.
        if let Some(&at) = seen.get(&(v, d)) {
            return (vals, at);
        }
        seen.insert((v, d), vals.len());
        let (nv, nd) = step(v, d);
        vals.push(nv);
        v = nv;
        d = nd;
    }
}

/// The per-frame deltas of `vals` (against `seed` for frame 0), reduced modulo `width` and
/// mapped to the signed half, run-length-encoded into Ramp rows. Returns the rows and how many
/// of them are the run-in -- i.e. the row the loop re-enters at.
///
/// The run-in and the cycle body are encoded separately, and the seam index comes out of the
/// same walk that builds the rows. Deriving it a second way is how the loop point ends up one
/// row off a boundary nobody re-checked.
fn ramp_rows(vals: &[u16], at: usize, seed: u16, width: u32, scale: i32) -> (Vec<CurveRow>, usize) {
    let delta = |k: usize| -> i32 {
        let prev = if k == 0 { seed } else { vals[k - 1] } as i32;
        let d = (vals[k] as i32 - prev).rem_euclid(width as i32);
        let d = if d >= width as i32 / 2 { d - width as i32 } else { d };
        d * scale
    };
    let rle = |from: usize, to: usize, rows: &mut Vec<CurveRow>| {
        let mut k = from;
        while k < to {
            let d = delta(k);
            let mut n = 0u32;
            while k < to && delta(k) == d && n < 255 {
                k += 1;
                n += 1;
            }
            rows.push(CurveRow::Ramp { d: d as i16, n: n as u8 });
        }
    };
    let mut rows = Vec::new();
    rle(0, at, &mut rows);
    let pre = rows.len();
    rle(at, vals.len(), &mut rows);
    (rows, pre)
}

/// The 253-byte table a curve program is placed in, checked where the sweep is known so the refusal
/// names the sweep rather than a lane nobody authored. Counted on the ramp rows before any seed fold,
/// which is where the packer's own check counts them.
fn check_sweep_bytes(rows: &[CurveRow], pre: usize, kind: &str) -> Result<(), String> {
    let n = encode_curve(rows, pre).0.len();
    if n > 253 {
        return Err(format!("the {kind} sweep generates {n} curve bytes, past the 253-byte table -- it cannot be held as a curve"));
    }
    Ok(())
}

/// The Vibrato generator's curve: the Vibrato's own triangle as rows, plus the
/// one thing the Vibrato cannot do. `knobs` is [rate, depth, delay, ramp]: Rate the leg in frames
/// and Depth the step in frequency units a frame -- the Vibrato's knobs with "Depth follows the
/// note" off, since a curve adds to the frequency as it stands -- and Delay the frames before it
/// starts. Ramp is the frames it takes to reach full depth: the swing grows from nothing at the
/// Rate throughout and holds once it is there, so the rows end in a loop of exactly one period,
/// which never changes the speed. `centred` is the song's Vibrato centring
/// (`pack3::vib_centre_on`): an odd leg takes half a step first, as the Vibrato's does. Returns
/// (rows, repeat); no rows at depth 0.
pub fn vibgen_rows(knobs: [u8; 4], centred: bool) -> Result<(Vec<CurveRow>, usize), String> {
    fn run(runs: &mut Vec<(i32, i32)>, d: i32, n: i32) {
        match runs.last_mut() {
            _ if n == 0 => {}
            Some(r) if r.0 == d => r.1 += n,
            _ => runs.push((d, n)),
        }
    }
    let [rate, depth, delay, ramp] = knobs;
    if !(2..=127).contains(&rate) {
        return Err(format!("a rate of {rate} frames (the generator takes 2..127)"));
    }
    if delay > 127 {
        return Err(format!("a delay of {delay} frames (the generator takes 0..127)"));
    }
    if depth == 0 {
        return Ok((Vec::new(), 0));
    }
    let (leg, s, ramp) = (rate as i32, depth as i32, ramp as i32);
    let half = centred && leg % 2 == 1;
    // the Vibrato's turning points: half a leg up from the note, and a whole leg down from there
    let top = leg / 2 * s + if half { s >> 1 } else { 0 };
    let ends = [top, top - leg * s];
    let mut runs: Vec<(i32, i32)> = Vec::new();
    run(&mut runs, 0, delay as i32);
    // `k` is the turning point a leg reaches, `t` the frames from the start to it, `n` the leg's
    let (mut k, mut t, mut n, mut at) = (0usize, leg / 2 + half as i32, leg / 2 + half as i32, 0i32);
    if t >= ramp {
        if half {
            run(&mut runs, s >> 1, 1);
        }
        run(&mut runs, s, leg / 2);
    } else {
        loop {
            // A leg of the ramp is one straight line aimed at its turning point scaled by how far
            // the ramp has come, from where the last one actually landed, so a rounded slope never
            // builds up. The leg that reaches full depth lands on it exactly, in two runs if it must.
            let full = t >= ramp;
            let aim = if full { ends[k % 2] } else { (ends[k % 2] as f64 * t as f64 / ramp as f64).round() as i32 };
            if full {
                let (q, r) = ((aim - at).div_euclid(n), (aim - at).rem_euclid(n));
                run(&mut runs, q + 1, r);
                run(&mut runs, q, n - r);
                break;
            }
            let slope = ((aim - at) as f64 / n as f64).round() as i32;
            run(&mut runs, slope, n);
            at += slope * n;
            (k, t, n) = (k + 1, t + leg, leg);
        }
    }
    // the loop: one period from the turning point the vibrato stands on, never merged into the
    // run before it, so it starts on a row of its own
    let repeat = runs.len();
    let away = if k % 2 == 0 { -s } else { s };
    runs.extend([(away, leg), (-away, leg)]);
    let (mut rows, mut rep) = (Vec::new(), 0);
    for (j, &(d, mut n)) in runs.iter().enumerate() {
        if j == repeat {
            rep = rows.len();
        }
        let d = i16::try_from(d).map_err(|_| format!("a generated vibrato step of {d} is outside 16 bits"))?;
        while n > 0 {
            let take = n.min(VIBGEN_RUN as i32);
            rows.push(CurveRow::Ramp { d, n: take as u8 });
            n -= take;
        }
    }
    // the $7f jump closing the loop is two more bytes in the pool
    let bytes = encode_curve(&rows, rep).0.len() + 2;
    if bytes > 255 {
        return Err(format!("the ramp makes the curve {bytes} bytes, and the vibrato pool holds 255"));
    }
    Ok((rows, rep))
}

/// Whether a generator-mode vibrato's curve was written for the other Vibrato centring than
/// `centred`, the song's: only an odd leg's rows depend on it, so only an odd leg is stale.
pub fn vibgen_stale(g: [u8; 5], centred: bool) -> bool {
    g[4] & VIBGEN_ON != 0 && g[1] != 0 && g[0] % 2 == 1 && (g[4] & VIBGEN_CENTRED != 0) != centred
}

/// CensorEd 1.7's vibrato -- record bytes 16-18, the ramp `vib17_curve` simulates -- as curve rows
/// for the binding the song packs under (`pack3::compat_for_song`), or None where the bytes never
/// move the offset. What a CensorEd import's vibrato becomes: a curve, never the generator's knobs.
pub fn vib17_rows(b16: u8, b17: u8, b18: u8, compat: bool) -> Result<Option<(Vec<CurveRow>, usize)>, String> {
    let Some(c) = crate::pack3::vib17::vib17_curve(b16, b17, b18, !compat)? else { return Ok(None) };
    let (mut rows, mut repeat) = (Vec::new(), None);
    for (k, r) in c.rows.iter().enumerate() {
        let crate::pack3::curve::Row::Ramp { d, mut n } = *r else {
            return Err("the 1.7 ramp generated a Set row".into());
        };
        let d = i16::try_from(d).map_err(|_| format!("a 1.7 vibrato step of {d} is outside 16 bits"))?;
        if k == c.repeat {
            repeat = Some(rows.len());
        }
        while n > 0 {
            let take = n.min(VIBGEN_RUN);
            rows.push(CurveRow::Ramp { d, n: take as u8 });
            n -= take;
        }
    }
    // `Lane::len` is a byte, so 255 rows is the most a curve can say it has
    if rows.len() > u8::MAX as usize {
        return Err(format!("the 1.7 vibrato is {} rows; a curve holds 255", rows.len()));
    }
    let repeat = repeat.unwrap_or(rows.len());
    Ok(Some((rows, repeat)))
}

pub fn encode_curve(rows: &[CurveRow], repeat_row: usize) -> (Vec<u8>, u8) {
    let (mut out, mut rep) = (Vec::new(), 0u8);
    for (i, r) in rows.iter().enumerate() {
        if i == repeat_row {
            rep = out.len() as u8;
        }
        match *r {
            CurveRow::Set(v) => out.extend_from_slice(&[0x80 | ((v >> 8) as u8 & 0x0f), v as u8]),
            CurveRow::Ramp { d, n } => {
                // A duration byte has to stay under the $7f marker, so a longer ramp is two
                // rows of the same slope -- which plays identically, it just costs 3 bytes.
                let mut left = n as u16;
                while left > 0 {
                    let take = left.min(0x7e) as u8;
                    out.extend_from_slice(&[take, d as u8, (d >> 8) as u8]);
                    left -= take as u16;
                }
            }
        }
    }
    (out, rep)
}

/// What produced a frame's value, which is what a curve has to be drawn by: an ordinary ramp
/// step, a Set's jump (the chain re-anchoring), or the 12-bit accumulator wrapping. The Lanes
/// panel draws the same three shapes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CurveEv {
    Step,
    Set,
    Wrap,
}

/// A curve evaluated for display: the per-frame values (as `unroll_curve`), what produced each
/// one, the first frame of each row, and the value entering each row (the joint the previous row
/// left behind, which is where a row's handle sits).
pub struct CurveEval {
    pub vals: Vec<u16>,
    pub ev: Vec<CurveEv>,
    pub start: Vec<usize>,
    pub enter: Vec<u16>,
}

/// `unroll_curve` plus the drawing metadata. Kept beside it so the two cannot disagree about
/// what a row plays -- the values here are unroll_curve's, by construction.
pub fn eval_curve(rows: &[CurveRow], dom: CurveDomain) -> CurveEval {
    eval_curve_from(rows, dom, 0)
}

/// `eval_curve` from the value the player enters the program at (`Song::curve_entry`): a Ramp adds
/// to the running value, so a relative chain drawn from 0 is the curve the chip plays only where
/// the program really starts at 0.
pub fn eval_curve_from(rows: &[CurveRow], dom: CurveDomain, entry: u16) -> CurveEval {
    let m = dom.full as i32 + 1;
    let (mut vals, mut ev, mut start, mut enter) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut cur = entry;
    for r in rows {
        start.push(vals.len());
        enter.push(cur);
        match *r {
            CurveRow::Set(v) => {
                cur = dom.set_acc(v);
                vals.push(cur);
                ev.push(CurveEv::Set);
            }
            CurveRow::Ramp { d, n } => {
                for _ in 0..n {
                    // In the domain's own reading, which is the whole question: on the signed
                    // accumulator the storage rolls over at zero, so testing the raw u16 would call
                    // every ordinary dip below the centre line a wrap -- and the plot would draw
                    // each one as a break in the line, on a curve that never leaves its range.
                    let raw = dom.val(cur) + d as i32;
                    cur = raw.rem_euclid(m) as u16;
                    vals.push(cur);
                    // A wrap is the accumulator running out, not a value anyone placed -- and it
                    // is worth showing: a jagged loop point is a sound, not a bug.
                    ev.push(if dom.val(cur) != raw { CurveEv::Wrap } else { CurveEv::Step });
                }
            }
        }
    }
    if vals.is_empty() {
        vals.push(entry);
        ev.push(CurveEv::Step);
    }
    CurveEval { vals, ev, start, enter }
}

/// The loop's second lap as the walker plays it: rows `repeat..` again from the value the program
/// ended on. A loop whose ramps do not return to where it came in climbs (or falls) by the
/// difference every lap and wraps where the accumulator runs out, so the program's own values
/// replayed are not its repeat.
pub fn eval_repeat(rows: &[CurveRow], repeat: usize, dom: CurveDomain, e: &CurveEval) -> CurveEval {
    let from = e.vals.last().copied().unwrap_or(0);
    eval_curve_from(&rows[repeat.min(rows.len().saturating_sub(1))..], dom, from)
}

/// A curve as it plays, in the domain's own reading, for `n` frames: from row 0 through the
/// last row, then round again from `repeat` -- the walker's own order -- with the running value
/// carried across the loop, because a Ramp adds to it and a loop's second lap is not its first.
/// A loop that plays no frame at all holds the last value.
pub fn curve_frames(rows: &[CurveRow], repeat: usize, dom: CurveDomain, n: usize) -> Vec<i32> {
    let m = dom.full as i32 + 1;
    let (mut out, mut cur, mut r) = (Vec::with_capacity(n), 0u16, 0usize);
    let loop_plays = rows.iter().skip(repeat).any(|x| !matches!(x, CurveRow::Ramp { n: 0, .. }));
    while out.len() < n {
        if r >= rows.len() {
            if rows.is_empty() || !loop_plays {
                out.push(dom.val(cur));
                continue;
            }
            r = repeat.min(rows.len() - 1);
        }
        match rows[r] {
            CurveRow::Set(v) => {
                cur = dom.set_acc(v);
                out.push(dom.val(cur));
            }
            CurveRow::Ramp { d, n: k } => {
                for _ in 0..k {
                    if out.len() == n {
                        break;
                    }
                    cur = (dom.val(cur) + d as i32).rem_euclid(m) as u16;
                    out.push(dom.val(cur));
                }
            }
        }
        r += 1;
    }
    out
}

/// How far curve `b` plays from curve `a`: (whether they play identically, and the mean distance
/// per frame as a fraction of the domain's range). Compared frame by frame from the note's first
/// frame over the longer program plus two laps of the longer loop -- two curves agreeing that far
/// agree for ever, since from there every lap moves both by the same amount -- so a ramp split
/// into two rows is the same curve, and one that only drifts on its second lap is not.
pub fn curve_distance(a: (&[CurveRow], usize), b: (&[CurveRow], usize), dom: CurveDomain) -> (bool, f32) {
    let span = |rows: &[CurveRow], rep: usize| -> usize {
        let s = curve_row_spans(rows);
        let prog: usize = s.iter().map(|x| x.2).sum();
        let lp: usize = s.iter().skip(rep).map(|x| x.2).sum();
        prog + 2 * lp
    };
    let n = span(a.0, a.1).max(span(b.0, b.1)).clamp(1, 4096);
    let (fa, fb) = (curve_frames(a.0, a.1, dom, n), curve_frames(b.0, b.1, dom, n));
    let range = (dom.full as f32).max(1.0);
    let sum: f32 = fa.iter().zip(&fb).map(|(x, y)| (x - y).abs() as f32).sum();
    (fa == fb, sum / n as f32 / range)
}

/// Where row `row`'s handle sits, as (frame, value). A joint belongs on the last frame of the
/// previous row, holding the value entering this one -- anchoring it on the row's own first
/// frame is already one step in, and draws the curve overshooting its own joint. A Set owns two:
/// its arrival (its own value, on its own frame) and its departure (wherever the ramp before it
/// ended). `row == rows.len()` is the end handle, the program's last frame.
pub fn curve_handle(e: &CurveEval, row: usize, arrival: bool) -> (usize, u16) {
    if row >= e.start.len() {
        let last = e.vals.len() - 1;
        return (last, e.vals[last]);
    }
    let f = e.start[row];
    if row == 0 {
        return (f, e.vals[f.min(e.vals.len() - 1)]);
    }
    if arrival && e.ev.get(f) == Some(&CurveEv::Set) {
        (f, e.vals[f.min(e.vals.len() - 1)])
    } else {
        (f - 1, e.enter[row])
    }
}

/// The dead `[0, $7f, 0]` construct every lowered curve lane opens with (the packed flat
/// tables and the editor image alike), so the first row's bytes start at this offset and the
/// engine's lane cursor is an offset into that buffer.
/// That is what lets the editor turn a live cursor back into a row.
pub const CURVE_LANE_BASE: u8 = 3;

/// Where each row lands in the encoded stream and in time: (byte offset within the encoded rows,
/// first frame, frames). Derived by the same walk `encode_curve` does -- one producer, so an
/// editor playhead cannot drift from the bytes the player is actually walking.
pub fn curve_row_spans(rows: &[CurveRow]) -> Vec<(u8, usize, usize)> {
    let (mut out, mut off, mut frame) = (Vec::with_capacity(rows.len()), 0usize, 0usize);
    for r in rows {
        let (bytes, frames) = match *r {
            CurveRow::Set(_) => (2usize, 1usize),
            // encode_curve splits a ramp past the duration byte's $7e into repeats of the same
            // slope, each its own 3-byte row; a zero-length ramp emits nothing at all.
            CurveRow::Ramp { n, .. } => (3 * (n as usize).div_ceil(0x7e), n as usize),
        };
        out.push((off as u8, frame, frames));
        off += bytes;
        frame += frames;
    }
    out
}

/// Which frame of a curve a voice is playing, from the two things the engine publishes: its
/// lane cursor (`off`, a byte offset into the encoded rows, base already subtracted) and
/// `left`, the frames still to run of the current ramp row.
///
/// The cursor alone only resolves to a row, and a row can run for a hundred frames, so a
/// playhead drawn from it alone sits still and then jumps. `left` closes that: the engine
/// snapshots it before the walker runs, so it is 0 on a row's first frame and counts down
/// afterwards, making frames-done `len - left` inside the current chunk.
///
/// Chunks, because `encode_curve` splits a ramp longer than `$7e` into several 3-byte rows of
/// the same slope: the cursor names the chunk, `left` the position inside it.
///
/// And the loop row, which is why `rep_row` is needed: the walker only writes the cursor back
/// when a row completes, so after taking the `$7f` jump it leaves the cursor parked on the loop
/// row for the whole of the row it jumped to. A cursor past the last row therefore means the
/// repeat row is what is sounding -- read as "the last row" instead, the playhead would freeze
/// at the end of every loop.
pub fn curve_frame_at(rows: &[CurveRow], rep_row: usize, off: u8, left: u8) -> Option<usize> {
    let spans = curve_row_spans(rows);
    let total = encode_curve(rows, 0).0.len();
    let looped = off as usize >= total;
    let i = if looped { rep_row.min(rows.len().checked_sub(1)?) }
            else { spans.iter().rposition(|&(o, _, n)| n > 0 && o <= off)? };
    let (row_off, first, _) = spans[i];
    // Coming through the loop row, the cursor is the marker's, not this row's, and only the
    // first chunk of the destination can be in that state (completing one writes a real cursor).
    let off = if looped { row_off } else { off };
    let done = match rows[i] {
        // A Set is one frame; there is nothing to be part-way through.
        CurveRow::Set(_) => 0,
        CurveRow::Ramp { n, .. } => {
            let chunk = (off - row_off) as usize / 3;
            let before = chunk * 0x7e;
            let len = (n as usize).saturating_sub(before).min(0x7e);
            let left = left as usize;
            // `left` past this chunk's length means the voice is not walking this program: a
            // glide-prefixed note moves the instrument without re-seeding the lanes, so the
            // instrument a voice reports can differ from the lane state it is still stepping.
            // Refuse rather than place the head somewhere it is not -- the caller draws nothing.
            if len == 0 || left > len {
                return None;
            }
            before + if left == 0 { 0 } else { len - left }
        }
    };
    Some(first + done)
}

/// Frames a row list produces, in order. The definition of what a curve lane plays -- the
/// packed walker and any editor view must agree with it frame for frame.
pub fn unroll_curve(rows: &[CurveRow], dom: CurveDomain) -> Vec<u16> {
    let m = dom.full as i32 + 1;
    let (mut out, mut cur) = (Vec::new(), 0i32);
    for r in rows {
        match *r {
            CurveRow::Set(v) => {
                cur = dom.set_acc(v) as i32;
                out.push(cur as u16);
            }
            CurveRow::Ramp { d, n } => {
                for _ in 0..n {
                    cur = (cur + d as i32).rem_euclid(m);
                    out.push(cur as u16);
                }
            }
        }
    }
    out
}

// The lane slots an instrument names: pitch, waveform, pulse, cutoff, in that order, and then
// VIB_SLOT, the vibrato curve's own slot (an instrument can need a pulse curve and a vibrato
// both, so it cannot share the pulse one). Slots 0-3 correspond to the i-th global
// table (arp/wave/pulse/filt); build_pool seeds one lane per slot from that table. The vib slot
// has no global table to seed from and starts empty.
//
// ARP_SLOT is a second pitch program, walking on its own cursor and rate beside slot 0's. It
// exists because SidFactory2 runs two: driver 11's wave table carries a note column ($153e) and
// its T3 arpeggio ($14a2-$14d6) writes the voice's base frequency, and a nonzero wave note wins
// on the frames it has while the arpeggio speaks on the rest. Slot 0 is the wave table's own
// note column -- the lockstep pair `pack_wave` merges, which is what the GT importer binds
// there -- so the arpeggio cannot share it: giving it slot 0 discards the note column and
// unrolls two independently-clocked programs over their LCM, which multiplies the merged
// wave table's rows.
pub const LANE_SLOTS: usize = 6;
pub const VIB_SLOT: usize = 4;

/// A stepped program as `Song::program_key` reads it: (the walked steps, their fixed flags,
/// loop start and end from the lane's own start, speed).
pub type ProgramKey = (Vec<u8>, Vec<u8>, usize, usize, u8);
/// A new Vibrato's [rate, depth]: leg 8 following the note, depth 88 (a semitone >> 4 a frame),
/// 50 cents peak to peak over 16 frames under every rule. What the panel's Vibrato source and a new
/// set-vibrato event start from.
pub const VIB_NEW: [u8; 2] = [8 | 0x80, 88];
/// A generator's [rate, depth] the first time it is picked: `VIB_NEW` read at A-4, where a semitone
/// is 445 units and >> 4 of it is 27 -- leg 8, 50 cents peak to peak there -- since a curve cannot
/// follow the note.
pub const VIBGEN_NEW: [u8; 2] = [8, 27];
/// A new instrument's Vibrato: the Vibrato is its source, at Rate 2, Depth 0,
/// Delay 0, and a depth of 0 packs as no vibrato at all (`pack3`), so it costs nothing until a knob
/// moves.
pub const VIB_OFF: [u8; 3] = [2, 0, 0];
pub const ARP_SLOT: usize = 5;

/// `Song::instr_rates`' walker for a lane slot: Pitch and Waveform are one, as the player walks
/// them as one table, then Pulse, Cutoff, the Vibrato curve and the arpeggio.
pub fn rate_walker(slot: usize) -> usize {
    slot.saturating_sub(1).min(4)
}

/// Which way an arpeggio's steps run: up (true) where each is above the one before, down where
/// each is below; None where they turn, repeat a note, or there are fewer than two.
pub fn arp_direction(cells: &[i8]) -> Option<bool> {
    if cells.len() < 2 {
        None
    } else if cells.windows(2).all(|w| w[0] < w[1]) {
        Some(true)
    } else if cells.windows(2).all(|w| w[0] > w[1]) {
        Some(false)
    } else {
        None
    }
}

/// The chords `chord_name` knows, each as its steps from the root in root position. One of three
/// steps or more within an octave is known in every inversion too.
const CHORDS: [(&str, &[i8]); 16] = [
    ("5", &[0, 7]),
    ("maj", &[0, 4, 7]),
    ("min", &[0, 3, 7]),
    ("dim", &[0, 3, 6]),
    ("aug", &[0, 4, 8]),
    ("sus2", &[0, 2, 7]),
    ("sus4", &[0, 5, 7]),
    ("maj6", &[0, 4, 7, 9]),
    ("min6", &[0, 3, 7, 9]),
    ("dom7", &[0, 4, 7, 10]),
    ("maj7", &[0, 4, 7, 11]),
    ("min7", &[0, 3, 7, 10]),
    ("dim7", &[0, 3, 6, 9]),
    ("min7b5", &[0, 3, 6, 10]),
    ("add9", &[0, 4, 7, 14]),
    ("dom9", &[0, 4, 7, 10, 14]),
];

/// The chord an arpeggio's steps play: its name in `CHORDS`, an inversion's as "maj 1st inv". Only
/// for steps that stand on the note -- the lowest is 0 -- and run one way (`arp_direction`), so the
/// name and the way they run give every step; any other order, a note doubled an octave up, a
/// spread voicing or a chord not listed has none. Where two readings give the same steps, root
/// position comes first, then the lower inversion, then the list's order: 0 4 7 9 is maj6, not
/// min7 1st inv.
pub fn chord_name(cells: &[i8]) -> Option<String> {
    arp_direction(cells)?;
    let mut have = cells.to_vec();
    have.sort_unstable();
    for inv in 0..4 {
        for (name, steps) in CHORDS {
            let n = steps.len();
            if inv > 0 && (n < 3 || inv >= n) {
                continue;
            }
            // from the inv-th step up, the ones under it an octave higher
            let v: Vec<i8> = (inv..inv + n).map(|k| steps[k % n] + if k >= n { 12 } else { 0 } - steps[inv]).collect();
            if v == have {
                return Some(match inv {
                    0 => name.to_string(),
                    1 => format!("{name} 1st inv"),
                    2 => format!("{name} 2nd inv"),
                    _ => format!("{name} 3rd inv"),
                });
            }
        }
    }
    None
}

/// `instr_vibgen[i][4]`: generator mode -- the knobs own the instrument's vibrato curve and a knob
/// change rewrites it. Clear = curve mode, the knobs dimmed. Clear is the default on purpose: a
/// curve nothing generated (an importer's `vibcurve.convert`, a hand-edited file, a new instrument)
/// is never one a knob may overwrite.
pub const VIBGEN_ON: u8 = 0x01;
/// `instr_vibgen[i][4]`: the curve was generated for a song whose Vibrato centring is on, which
/// starts an odd leg with half a step (`vibgen_rows`). The packer refuses a generator-mode curve
/// whose bit disagrees with the song it packs, because the same knobs mean another curve. Bit 1
/// is unused; a file that predates this bit loads with it cleared.
pub const VIBGEN_CENTRED: u8 = 0x04;
/// The longest ramp row the generator writes: `encode_curve`'s own split, so a long delay lands
/// in the pool as the same bytes whether the packer or the lane cut it.
const VIBGEN_RUN: u32 = 0x7e;

/// `instr_sweepgen[i][0]` (pulse) and `[4]` (cutoff): the sweep generator owns the slot's curve,
/// so a knob change rewrites it. The Sweep source; clear with an armed lane is Table or Curve.
pub const SWEEP_GEN: u8 = 0x01;
/// The sweep's first leg runs down (the 1.7 record's byte 10 bit 4 / byte 15 bit 0).
pub const SWEEP_DOWN: u8 = 0x02;
/// Cutoff only: park at the bound instead of reversing (the 1.7 record's byte 10 bit 0).
pub const SWEEP_LATCH: u8 = 0x04;
/// Pulse only: the curve was written with the start folded into its first step, which every
/// origin but GoatTracker's plays; the packer refuses a generator curve whose bit disagrees.
pub const SWEEP_SEEDFOLD: u8 = 0x08;

/// The accumulator a curve slot's walker actually runs, which is a player fact and not a display
/// choice: the pulse curve is a 12-bit unsigned register value, the vibrato curve is the signed
/// 16-bit `vib_hi:vib_lo` note offset centred on 0. One domain
/// cannot serve both, and reading the vibrato on the pulse one is not a rounding error: a -32 step
/// evaluates to $ffe0, so it lands at the far end of a 12-bit axis and is reported as a wrap that
/// the player never performs.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CurveDomain {
    /// The accumulator's mask -- what `eval_curve`/`unroll_curve` wrap at.
    pub full: u16,
    /// Values read back as signed, centred on 0.
    pub signed: bool,
    /// A Set row stores the accumulator shifted right by this (`set_acc` / `acc_set`).
    pub set_shift: u8,
}

impl CurveDomain {
    pub fn of(slot: usize) -> Self {
        match slot {
            VIB_SLOT => Self { full: 0xffff, signed: true, set_shift: 0 },
            // The cutoff accumulator is filt_val:filt_lo -- filt_val is the byte $d416 already
            // publishes and filt_lo is pure sub-LSB fraction, so the domain is 16-bit unsigned
            // and one audible cutoff step is 256 of it. That fraction is the point: a table
            // lane's floor is one cutoff step a frame, so a slow table sweep costs a row a step.
            // A Set row is 12 bits all the same: the `$00 v` row carries the cutoff
            // byte and its low nibble the next four bits (`pack3::curve::place_filt`), which is
            // what every importer writes. Read in the ramps' units, an imported jump would draw
            // 16x low.
            3 => Self { full: 0xffff, signed: false, set_shift: 4 },
            _ => Self { full: 0xfff, signed: false, set_shift: 0 },
        }
    }

    /// A Set row's stored value as the accumulator value it plays.
    pub fn set_acc(&self, v: u16) -> u16 {
        v << self.set_shift
    }

    /// An accumulator value as a Set row stores it. Truncated, so the audible byte of a cutoff
    /// value never changes on the way in.
    pub fn acc_set(&self, acc: u16) -> u16 {
        acc >> self.set_shift
    }

    /// A stored accumulator value as the number the composer is looking at.
    pub fn val(&self, v: u16) -> i32 {
        if self.signed { v as i16 as i32 } else { v as i32 }
    }

    /// Where an unwrapped arithmetic result actually lands, and whether getting there ran the
    /// accumulator off its end (a real sound, and worth saying -- but only when it happens).
    pub fn lands(&self, raw: i32) -> (i32, bool) {
        let m = self.full as i32 + 1;
        let wrapped = self.val(raw.rem_euclid(m) as u16);
        (wrapped, wrapped != raw)
    }

    /// A dragged value as the accumulator can hold it.
    pub fn clamp_value(&self, v: i32) -> u16 {
        if self.signed { v.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16 }
        else { v.clamp(0, self.full as i32) as u16 }
    }

    /// A dragged slope. Past +/-full a delta is congruent to one inside it on a wrapping
    /// accumulator, so clamping removes nothing the format could have said -- it just stops the
    /// dot following the pointer into slopes the row cannot store.
    pub fn clamp_delta(&self, d: i32) -> i16 {
        let lim = (self.full as i32).min(i16::MAX as i32);
        d.clamp(-lim, lim) as i16
    }
}

// ---- Row editing -------------------------------------------------------------------------
//
// The gestures live here so the instrument editor's plot and row list share one statement of
// what a drag means, and so they can be tested without a UI. All of them take the eval the
// caller already drew from, and none of them touch a lane's loop fields -- that is the Song wrapper's job,
// because only it knows which lane the rows came from.

/// Vertical drag on a handle. A Set's own dot edits its value; every other dot is the end of the
/// previous ramp, so it edits that ramp's slope to land where the pointer is -- which is why an
/// early edit ripples through everything after it, until the next Set re-anchors the chain.
pub fn curve_drag_value(rows: &mut [CurveRow], e: &CurveEval, row: usize, arrival: bool,
                        target: i32, dom: CurveDomain) {
    if arrival {
        if let Some(CurveRow::Set(v)) = rows.get_mut(row) {
            *v = dom.acc_set(dom.clamp_value(target));
            return;
        }
    }
    let Some(k) = row.checked_sub(1) else { return };
    let start = match e.enter.get(k) { Some(&v) => dom.val(v), None => return };
    if let Some(CurveRow::Ramp { d, n }) = rows.get_mut(k) {
        if *n == 0 { return }
        *d = dom.clamp_delta(((target - start) as f32 / *n as f32).round() as i32);
    }
}

/// The per-frame step that takes a ramp of `n` frames closest to rising `rise`. A ramp lands only
/// to within its rounding, and the miss carries into every frame after it up to the next jump --
/// `carries`, (lowest, highest), its own landing included (`curve_carries`) -- so it rounds the way
/// that keeps those inside the register. Rounded to the nearest, a sweep that reaches the floor
/// exactly wraps to the top wherever the rounding comes up short, and the default tent under
/// GoatTracker's rules ends on 0.
pub fn fit_step(rise: i64, n: i64, carries: (i64, i64), dom: CurveDomain) -> i16 {
    let (floor, top) = if dom.signed { (i16::MIN as i64, i16::MAX as i64) } else { (0, dom.full as i64) };
    let exact = rise as f64 / n as f64;
    let (lo, hi) = (exact.floor() as i64, exact.ceil() as i64);
    let near = if exact - lo as f64 <= hi as f64 - exact { [lo, hi] } else { [hi, lo] };
    let inside = |d: i64| carries.0 + d * n - rise >= floor && carries.1 + d * n - rise <= top;
    dom.clamp_delta(near.into_iter().find(|&d| inside(d)).unwrap_or(near[0]) as i32)
}

/// Rows re-cut so ramp `k` lands exactly on `target`, by moving the dot it starts from -- the end
/// of row `k - 1` -- as little as that takes, so the end point can be set to the exact value
/// needed. A ramp climbs a whole step a
/// frame, so on its own it reaches only the values its frames divide; with the dot before it free
/// in value -- a jump's own -- or in value and frame -- the end of a ramp, which has to land on it in
/// whole steps too -- one is in reach. A frame of the dot's move weighs what 1/256 of the register
/// does, so a nudge too small to hear wins over one in time. The row count never changes. None where
/// nothing within 16 frames lands it, and for a ramp the program opens on, with no dot before it.
pub fn curve_nudge_to(rows: &[CurveRow], e: &CurveEval, k: usize, target: i32, dom: CurveDomain) -> Option<Vec<CurveRow>> {
    let j = k.checked_sub(1)?;
    let CurveRow::Ramp { n: n2, .. } = *rows.get(k)? else { return None };
    let (t, p0) = (target as i64, dom.val(*e.enter.get(k)?) as i64);
    let (lo, hi) = if dom.signed { (i16::MIN as i64, i16::MAX as i64) } else { (0, dom.full as i64) };
    let whole = |d: i64| dom.clamp_delta(d as i32) as i64 == d;
    let mut out = rows.to_vec();
    match rows[j] {
        CurveRow::Set(_) => {
            // the jump holds the value the nearest whole slope after it climbs from
            let b = n2 as i64;
            let near = ((t - p0) as f64 / b as f64).round() as i64;
            let (p, d2) = (near - 16..=near + 16)
                .map(|d2| (t - d2 * b, d2))
                .filter(|&(p, d2)| (lo..=hi).contains(&p) && whole(d2)
                        && dom.val(dom.set_acc(dom.acc_set(dom.clamp_value(p as i32)))) as i64 == p)
                .min_by_key(|&(p, _)| (p - p0).abs())?;
            out[j] = CurveRow::Set(dom.acc_set(dom.clamp_value(p as i32)));
            out[k] = CurveRow::Ramp { d: d2 as i16, n: n2 };
        }
        CurveRow::Ramp { n: n1, .. } if n1 > 0 => {
            let s = dom.val(*e.enter.get(j)?) as i64;
            let frame = (hi - lo) as f64 / 256.0;
            // (cost, ramp j's frames, its slope, ramp k's slope)
            let mut best: Option<(f64, i64, i64, i64)> = None;
            for df in -16i64..=16 {
                let (a, b) = (n1 as i64 + df, n2 as i64 - df);
                if !(1..=250).contains(&a) || !(1..=250).contains(&b) {
                    continue;
                }
                // The dot is where ramp j's whole steps up from `s` meet ramp k's down from `t`: a
                // slope of k's either side of the nearest, `a` of them, passes every residue of `a`.
                let near = ((t - p0) as f64 / b as f64).round() as i64;
                for d2 in near - a..=near + a {
                    let p = t - d2 * b;
                    if (p - s).rem_euclid(a) != 0 || !(lo..=hi).contains(&p) {
                        continue;
                    }
                    let d1 = (p - s) / a;
                    let cost = (p - p0).abs() as f64 + df.abs() as f64 * frame;
                    if whole(d1) && whole(d2) && best.is_none_or(|x| cost < x.0) {
                        best = Some((cost, a, d1, d2));
                    }
                }
            }
            let (_, a, d1, d2) = best?;
            out[j] = CurveRow::Ramp { d: d1 as i16, n: a as u8 };
            out[k] = CurveRow::Ramp { d: d2 as i16, n: (n1 as i64 + n2 as i64 - a) as u8 };
        }
        _ => return None,
    }
    Some(out)
}

/// What a miss at the end of row `j` carries into, as `rows` play (`e`): `lands`, the value the row
/// is meant to land on, and every frame after it up to the next jump, as (lowest, highest).
pub fn curve_carries(rows: &[CurveRow], e: &CurveEval, j: usize, lands: i64, dom: CurveDomain) -> (i64, i64) {
    let n = match rows[j] { CurveRow::Ramp { n, .. } => n as usize, CurveRow::Set(_) => 1 };
    let from = e.start[j] + n;
    let to = (j + 1..rows.len()).find(|&r| matches!(rows[r], CurveRow::Set(_))).map_or(e.vals.len(), |r| e.start[r]);
    e.vals.get(from..to.max(from)).unwrap_or(&[]).iter()
        .fold((lands, lands), |(a, b), &v| (a.min(dom.val(v) as i64), b.max(dom.val(v) as i64)))
}

/// Horizontal drag: the owning row's duration, as long as puts the dot -- `curve_handle`'s, for
/// `row` and `arrival` -- on `target_frame`. A Set is always one frame, so the dot at a Set's x
/// moves the ramp before it, same as every other joint. Counted from the dot and not from the
/// ramp's first frame: a joint stands on the ramp's last frame and a Set's own dot on the one after
/// it, and counting the joint's from the first would give a relative drag a frame less than the
/// pointer asks for, so the dot would jump a frame left as it is taken.
pub fn curve_drag_duration(rows: &mut [CurveRow], e: &CurveEval, row: usize, arrival: bool, target_frame: usize) {
    let Some(k) = row.checked_sub(1) else { return };
    let (at, _) = curve_handle(e, row, arrival);
    if let Some(CurveRow::Ramp { n, .. }) = rows.get_mut(k) {
        *n = (*n as i64 + target_frame as i64 - at as i64).clamp(1, 250) as u8;
    }
}

/// An absolute drag, where moving a dot in the middle does not move the ones after it: the dot
/// goes where it is dragged and every other dot keeps the frame and the value it had
/// when the drag began. A Ramp adds to wherever the row before it left off, so holding the rest
/// still means re-timing and re-sloping the two rows either side of the dot -- the one arriving at
/// it and the one leaving it -- while each keeps its whole rise, so a ramp that wrapped still
/// wraps. `frame` moves the dot in time, `value` in value. Always computed from `base`, the
/// program the drag began on, so one move's rounding never carries into the next.
///
/// A Set's two dots move the Set: its value, or its frame. The dot at a Set's departure moves the
/// ramp arriving there and nothing after, because the Set re-anchors whatever follows it. The
/// first dot of a program that opens on a Ramp has nothing to move (the caller anchors a Set, or
/// moves the cutoff Start, `Song::drag_curve_abs`).
pub fn curve_drag_abs(base: &[CurveRow], entry: u16, row: usize, arrival: bool, frame: Option<usize>,
                      value: Option<i32>, dom: CurveDomain) -> Vec<CurveRow> {
    let mut rows = base.to_vec();
    let len = base.len();
    if len == 0 || row > len || (row == 0 && !matches!(base[0], CurveRow::Set(_))) {
        return rows;
    }
    let e = eval_curve_from(base, dom, entry);
    let ramp = |j: usize| match base.get(j) {
        Some(&CurveRow::Ramp { d, n }) if n > 0 => Some((d as i64 * n as i64, n as i64)),
        _ => None,
    };
    // The first row leaving a point at `from` that has frames: a Ramp to re-slope, or nothing when a
    // Set comes first (it re-anchors) or the program ends.
    let leaving = |from: usize| (from..len).find(|&j| !matches!(base[j], CurveRow::Ramp { n: 0, .. }))
        .filter(|&j| ramp(j).is_some());
    let slope = |rise: i64, n: i64, carries: (i64, i64)| CurveRow::Ramp { d: fit_step(rise, n, carries, dom), n: n as u8 };
    // What ramp `j`'s miss carries into, as the program the drag began on plays it.
    let carries = |j: usize| {
        let lands = dom.val(e.enter[j]) as i64 + ramp(j).map_or(0, |r| r.0);
        curve_carries(base, &e, j, lands, dom)
    };
    // Which Set the dot is, if any: its own dot either side, or the joint a Set arrives on.
    let set = if row < len && matches!(base[row], CurveRow::Set(_)) {
        Some(row)
    } else if row >= 1 && arrival && matches!(base[row - 1], CurveRow::Set(_)) {
        Some(row - 1)
    } else {
        None
    };
    if let Some(t) = value {
        match set {
            // the Set's value: the row leaving it keeps where it lands
            Some(s) if arrival => {
                let CurveRow::Set(v) = base[s] else { return rows };
                // In the accumulator's units, and as the row will hold it, so the ramp leaving
                // the jump lands exactly where it did.
                let (v, v1) = (dom.set_acc(v), dom.acc_set(dom.clamp_value(t)));
                rows[s] = CurveRow::Set(v1);
                let v1 = dom.set_acc(v1);
                if let Some(j) = leaving(s + 1) {
                    let (rise, n) = ramp(j).unwrap();
                    rows[j] = slope(dom.val(v) as i64 + rise - dom.val(v1) as i64, n, carries(j));
                }
            }
            // a Set's departure: the ramp arriving there, and the Set holds everything after
            Some(s) => {
                if let (Some(k), Some((_, n))) = (s.checked_sub(1), s.checked_sub(1).and_then(ramp)) {
                    rows[k] = slope(t as i64 - dom.val(e.enter[k]) as i64, n, (t as i64, t as i64));
                }
            }
            None => {
                let k = row - 1;
                let Some((rise, n)) = ramp(k) else { return rows };
                let a = dom.val(e.enter[k]) as i64;
                // the ramp leaving the dot takes up this one's miss, so only the dot carries it
                rows[k] = slope(t as i64 - a, n, (t as i64, t as i64));
                let CurveRow::Ramp { d, .. } = rows[k] else { return rows };
                let moved = a + d as i64 * n - (a + rise);
                if let Some(j) = if row < len { leaving(row) } else { None } {
                    let (rise_j, n_j) = ramp(j).unwrap();
                    rows[j] = slope(rise_j - moved, n_j, carries(j));
                }
            }
        }
    } else if let Some(f) = frame {
        // In time: the rows either side trade frames, each keeping its rise, so the dot keeps its
        // value and every dot after it keeps its frame.
        let (at, before, after) = match set {
            Some(s) => (e.start[s] as i64 - i64::from(!arrival), s.checked_sub(1), leaving(s + 1)),
            None => (e.start.get(row).map_or(e.vals.len(), |&x| x) as i64 - 1, Some(row - 1), if row < len { leaving(row) } else { None }),
        };
        let Some((rise_a, n_a)) = before.and_then(ramp) else { return rows };
        let (lo, hi) = match after.and_then(ramp) {
            Some((_, n_b)) => ((1 - n_a).max(n_b - 250), (250 - n_a).min(n_b - 1)),
            None => (1 - n_a, 250 - n_a),
        };
        if lo > hi {
            return rows;
        }
        let dt = (f as i64 - at).clamp(lo, hi);
        let b = before.unwrap();
        let lands = dom.val(e.enter[b]) as i64 + rise_a;
        rows[b] = slope(rise_a, n_a + dt, (lands, lands));
        let CurveRow::Ramp { d: d_a, .. } = rows[b] else { return rows };
        if let Some(j) = after {
            let (rise_b, n_b) = ramp(j).unwrap();
            // Across a joint the ramp after it starts where this one landed, so it takes up this
            // one's miss; a jump between them re-anchors, and there is none to take up.
            let miss = if set.is_none() { d_a as i64 * (n_a + dt) - rise_a } else { 0 };
            rows[j] = slope(rise_b - miss, n_b - dt, carries(j));
        }
    }
    rows
}

/// Several dots moved sideways as one, `dt` frames: each dot in `sel` (as `curve_handle` names it),
/// a jump with both of its dots. Absolute (`abs`) keeps every other dot where it was: the row a run
/// of moved dots leaves from and the one after it trade the frames, a ramp keeping its rise, as a
/// dragged dot's two rows do (`curve_drag_abs`) -- and a jump after the run, which has no frames to
/// give, moves along with everything after it. Relative moves everything after the first moved dot
/// with it, the row before that dot taking the frames and a ramp keeping its slope. A jump straight
/// before a moved dot is held up to it (a ramp of 0), and a hold that comes to nothing goes. The
/// program's first dot never moves, so a selection holding it does not move at all, and `dt` is
/// clamped so no ramp runs out of frames or past 250. Answers the rows and, for each, the row of
/// `base` it came from: None for a hold it added.
pub fn curve_shift_dots(base: &[CurveRow], entry: u16, sel: &[(usize, bool)], dt: i64, abs: bool,
                        dom: CurveDomain) -> (Vec<CurveRow>, Vec<Option<usize>>) {
    let len = base.len();
    let same = || (base.to_vec(), (0..len).map(Some).collect());
    let set = |r: usize| matches!(base.get(r), Some(CurveRow::Set(_)));
    // The row edges that move: edge k is where row k starts, edge `len` the program's end. A jump
    // is one frame long, so it moves whole, and the joint after it is its own dot.
    let mut moved = vec![false; len + 1];
    for &(row, _) in sel.iter().filter(|s| s.0 <= len) {
        match if set(row) { Some(row) } else { row.checked_sub(1).filter(|&j| set(j)) } {
            Some(j) => {
                moved[j] = true;
                moved[j + 1] = true;
            }
            None => moved[row] = true,
        }
    }
    if dt == 0 || moved[0] || !moved.contains(&true) {
        return same();
    }
    if abs {
        for r in 0..len {
            if moved[r] && !moved[r + 1] && (set(r) || matches!(base[r], CurveRow::Ramp { n: 0, .. })) {
                moved[r + 1] = true;
            }
        }
    } else if let Some(first) = moved.iter().position(|&m| m) {
        moved[first..].fill(true);
    }
    // A row whose end moves and start does not grows by dt; the other way round, it shrinks by dt.
    let grow = |r: usize| moved[r + 1] as i64 - moved[r] as i64;
    let (mut lo, mut hi) = (-250i64, 250i64);
    for r in 0..len {
        match (base[r], grow(r)) {
            (_, 0) => {}
            // a jump grows by a hold after it, and has nothing to give a move the other way
            (CurveRow::Set(_), _) => lo = lo.max(0),
            (CurveRow::Ramp { d, n }, g) => {
                let (n, least) = (n as i64, if d == 0 { 0 } else { 1 });
                if g > 0 {
                    (lo, hi) = (lo.max(least - n), hi.min(250 - n));
                } else {
                    (lo, hi) = (lo.max(n - 250), hi.min(n - least));
                }
            }
        }
    }
    if lo > hi {
        return same();
    }
    let dt = dt.clamp(lo, hi);
    if dt == 0 {
        return same();
    }
    let e = eval_curve_from(base, dom, entry);
    let m = dom.full as i64 + 1;
    let short = |x: i64| {
        let w = x.rem_euclid(m);
        if w >= m / 2 { w - m } else { w }
    };
    let (mut rows, mut from) = (Vec::with_capacity(len + 2), Vec::with_capacity(len + 2));
    // Where the new rows have got to, so a re-timed ramp lands where it did from wherever the
    // rounding before it left the curve: what one misses, the next takes up.
    let mut cur = dom.val(entry) as i64;
    for r in 0..len {
        let g = grow(r) * dt;
        match base[r] {
            CurveRow::Set(v) => {
                rows.push(base[r]);
                from.push(Some(r));
                cur = dom.val(dom.set_acc(v)) as i64;
                if g > 0 {
                    rows.push(CurveRow::Ramp { d: 0, n: g as u8 });
                    from.push(None);
                }
            }
            CurveRow::Ramp { d, n } => {
                let n2 = n as i64 + g;
                if n2 == 0 {
                    continue;
                }
                let d2 = if g != 0 && abs {
                    let enter = dom.val(e.enter[r]) as i64;
                    let lands = enter + d as i64 * n as i64;
                    fit_step(lands - enter + short(enter - cur), n2, curve_carries(base, &e, r, lands, dom), dom)
                } else {
                    d
                };
                rows.push(CurveRow::Ramp { d: d2, n: n2 as u8 });
                from.push(Some(r));
                cur = dom.lands((cur + d2 as i64 * n2) as i32).0 as i64;
            }
        }
    }
    (rows, from)
}

/// Click on a segment: split that ramp in two at `frame`, same slope. Nothing changes audibly --
/// it just makes a point to grab, and a legal loop target. Returns the row the split created.
pub fn curve_insert_joint(rows: &mut Vec<CurveRow>, e: &CurveEval, frame: usize) -> Option<usize> {
    for k in 0..rows.len() {
        if let CurveRow::Ramp { d, n } = rows[k] {
            let (a, b) = (e.start[k], e.start[k] + n as usize);
            if frame > a && frame < b {
                rows[k] = CurveRow::Ramp { d, n: (frame - a) as u8 };
                rows.insert(k + 1, CurveRow::Ramp { d, n: (b - frame) as u8 });
                return Some(k + 1);
            }
        }
    }
    None
}

/// Make `frame` a jump holding the value it already plays, splitting the ramp it is in around it.
/// Silent, to a jump's resolution (a cutoff jump holds 12 bits, `CurveDomain::acc_set`), and it
/// costs no frame, so every dot keeps its frame and value -- the drag or the value that follows is
/// what makes it jump. Returns (the row the frame was in, the jump's row, how many rows the split
/// added -- 0 to 2); a frame a jump already stands on is returned as it is. None past the program.
pub fn curve_jump_at(rows: &mut Vec<CurveRow>, e: &CurveEval, frame: usize, dom: CurveDomain)
    -> Option<(usize, usize, usize)>
{
    let k = (0..rows.len()).find(|&k| {
        let n = match rows[k] { CurveRow::Set(_) => 1, CurveRow::Ramp { n, .. } => n as usize };
        frame >= e.start[k] && frame < e.start[k] + n
    })?;
    let CurveRow::Ramp { d, n } = rows[k] else { return Some((k, k, 0)) };
    let (before, after) = (frame - e.start[k], n as usize - (frame - e.start[k]) - 1);
    let mut split = Vec::with_capacity(3);
    if before > 0 {
        split.push(CurveRow::Ramp { d, n: before as u8 });
    }
    split.push(CurveRow::Set(dom.acc_set(e.vals[frame])));
    if after > 0 {
        split.push(CurveRow::Ramp { d, n: after as u8 });
    }
    let added = split.len() - 1;
    rows.splice(k..=k, split);
    Some((k, k + usize::from(before > 0), added))
}

/// The rows a filter program's control at `row` reaches, `(row, end)`: it and every row after it
/// with the same control, up to where the control next changes -- a GoatTracker set row's reach,
/// and what "from here" sets. A row past the control is its own empty span.
pub fn curve_ctl_span(ctl: &[u8], row: usize) -> (usize, usize) {
    let Some(&c) = ctl.get(row) else { return (row, row) };
    (row, row + ctl[row..].iter().take_while(|&&x| x == c).count())
}

/// A jump made into a ramp that lands where it did, in one frame: silent, and its dot and the one
/// before it stay put -- widen the slide by dragging either. Row 0 has no dot before it to slide
/// from.
///
/// A drop too big for one frame's step (past half the register -- a cutoff jump of more than $80,
/// which GoatTracker drums make) slides over two, meeting the curve on the frame after the jump:
/// the ramp after it gives that frame up and keeps its slope, so only the jump's own frame changes
/// and every later dot stays. Refused where there is no such ramp to take the frame from.
pub fn curve_jump_to_ramp(rows: &mut Vec<CurveRow>, e: &CurveEval, row: usize, dom: CurveDomain) -> bool {
    if row == 0 { return false }
    let Some(&CurveRow::Set(v)) = rows.get(row) else { return false };
    let rise = dom.val(dom.set_acc(v)) - dom.val(e.enter[row]);
    let lim = dom.clamp_delta(i32::MAX) as i32;
    if rise.abs() <= lim {
        rows[row] = CurveRow::Ramp { d: rise as i16, n: 1 };
        return true;
    }
    let Some(&CurveRow::Ramp { d: dn, n: nn }) = rows.get(row + 1) else { return false };
    let meet = rise as i64 + dn as i64;
    if nn < 2 || meet.abs() > 2 * lim as i64 { return false }
    let carries = curve_carries(rows, e, row, dom.val(e.enter[row]) as i64 + meet, dom);
    rows[row] = CurveRow::Ramp { d: fit_step(meet, 2, carries, dom), n: 2 };
    rows[row + 1] = CurveRow::Ramp { d: dn, n: nn - 1 };
    true
}

/// Whether `curve_jump_to_ramp` on `row` leaves every lap of the loop from `rep` playing as the
/// first then does. A jump puts every lap that comes to it back on its value, where a ramp adds to
/// the value it comes in at: in a loop that comes back to it at another value than the first time
/// -- a loop that sits on the jump, playing it again every frame, above all -- the slide would land
/// somewhere else every lap. And a slide over two frames takes the second from the ramp after it,
/// which the loop may start on.
pub fn curve_ramp_keeps_laps(rows: &[CurveRow], e: &CurveEval, row: usize, rep: usize, dom: CurveDomain) -> bool {
    let mut out = rows.to_vec();
    if !curve_jump_to_ramp(&mut out, e, row, dom) { return false }
    let rep = rep.min(rows.len() - 1);
    if rep > row {
        return out[rep..] == rows[rep..];
    }
    let e2 = eval_curve_from(&out, dom, e.enter[0]);
    eval_repeat(&out, rep, dom, &e2).enter[row - rep] == e2.enter[row]
}

/// Whether every lap of the loop from `rep` plays at `frame` what the first lap plays there, so a
/// jump holding that value changes no lap. A frame before the loop plays once. In it, a lap comes to
/// the frame as the first did where the curve ends where the loop goes in, or a jump in the loop
/// before the frame puts it there -- and where the second lap does, every lap does: with a jump in
/// the loop every lap after the first plays alike, and without one each moves on from the last by
/// the same amount.
pub fn curve_lap_plays_as_first(rows: &[CurveRow], e: &CurveEval, frame: usize, rep: usize, dom: CurveDomain) -> bool {
    let rep = rep.min(rows.len().saturating_sub(1));
    let Some(&first) = e.start.get(rep) else { return true };
    frame < first || eval_repeat(rows, rep, dom, e).vals.get(frame - first) == e.vals.get(frame)
}

/// The curve holds from the end of row `end_row` on: the rows after it go, and a one-frame hold the
/// loop sits on takes their place -- a one-shot, as GoatTracker's filter stop is imported. Returns
/// the hold's row, which is the new loop entry.
pub fn curve_hold_from(rows: &mut Vec<CurveRow>, end_row: usize) -> Option<usize> {
    if end_row >= rows.len() { return None }
    rows.truncate(end_row + 1);
    rows.push(CurveRow::Ramp { d: 0, n: 1 });
    Some(end_row + 1)
}

/// Whether the curve ends held: a hold the loop sits on as its last row, which is a curve standing
/// still at the value its last dot holds. That hold's end is no dot of its own, so it follows the
/// dot before it rather than pinning a second point one frame later.
pub fn curve_held_end(rows: &[CurveRow], repeat: usize) -> bool {
    rows.len() >= 2 && repeat == rows.len() - 1 && matches!(rows.last(), Some(CurveRow::Ramp { d: 0, .. }))
}

/// Switch a row between the two kinds, which is the one edit the plot cannot express as a drag:
/// a Ramp becomes the one-frame jump to wherever it was landing (so the shape keeps its
/// destination and loses the journey), and a Set becomes a one-frame hold (so the jump goes and
/// whatever the previous row left flows through). Both directions are reversible, which is what
/// makes this a toggle rather than two operations.
pub fn curve_set_type(rows: &mut [CurveRow], e: &CurveEval, row: usize, want_set: bool,
                      dom: CurveDomain) -> bool {
    match (rows.get(row), want_set) {
        (Some(&CurveRow::Ramp { d, n }), true) => {
            let lands = dom.lands(dom.val(e.enter[row]) + d as i32 * n as i32).0;
            rows[row] = CurveRow::Set(dom.acc_set(dom.clamp_value(lands)));
            true
        }
        (Some(&CurveRow::Set(_)), false) => {
            rows[row] = CurveRow::Ramp { d: 0, n: 1 };
            true
        }
        _ => false,
    }
}

/// Double-click: drop a row (`curve_remove_dots`, one dot). Row 0 anchors the program and cannot go.
pub fn curve_remove(rows: &mut Vec<CurveRow>, e: &CurveEval, row: usize, dom: CurveDomain, abs: bool) -> bool {
    match curve_remove_dots(rows, e, &[row], dom, abs) {
        Some(cut) => {
            *rows = cut.rows;
            true
        }
        None => false,
    }
}

/// What `curve_remove_dots` left.
pub struct CurveCut {
    pub rows: Vec<CurveRow>,
    /// for each row, the row of the program before whose filter control it takes
    pub keep: Vec<usize>,
    /// where each row of the program before stands now, its end as its length
    pub at: Vec<usize>,
    /// the dots its lines needed where they run longer than a ramp holds
    pub joints: usize,
}

/// Dots taken off a curve together, each by its row (as `curve_handle` names its dot). The dots
/// either side of a run of them are joined by a straight line that lands where the last row of the
/// run did, so the sound goes from the one to the other as if nothing stood between them: a joint
/// merges the ramps either side of it, so removing one between two ramps of one slope is as
/// inaudible as inserting it. A jump, under Absolute (`abs`), gives the frame it stood on to the
/// ramp after it, which then runs from the dot before the jump to where it landed, so every other
/// dot keeps its frame and its value -- a jump added and removed leaves the line it was added to;
/// under Relative, or with no ramp after it, it collapses and the ramps flow through it. A run
/// taken off at once is one line, where taken off a dot at a time each line would end at the dot
/// the last one left. A line longer than the 250 frames a drag gives a row is pieces of one slope
/// (`curve_line`). Row 0 anchors the program, and a ramp straight after a jump has the jump's dot,
/// so neither goes. None where nothing would change.
pub fn curve_remove_dots(rows: &[CurveRow], e: &CurveEval, gone: &[usize], dom: CurveDomain, abs: bool) -> Option<CurveCut> {
    let len = rows.len();
    let ramp = |r: usize| match rows.get(r) { Some(&CurveRow::Ramp { d, n }) => Some((d, n)), _ => None };
    // joined[r]: the edge between rows r - 1 and r goes, which makes them one line; dropped[r]: a
    // jump that goes with no line; dot[r]: row r's own dot went, a joint's or a jump's
    let (mut joined, mut dropped, mut dot) = (vec![false; len + 1], vec![false; len], vec![false; len]);
    for &r in gone.iter().filter(|&&r| r >= 1 && r < len) {
        match rows[r] {
            CurveRow::Ramp { .. } if ramp(r - 1).is_some() => joined[r] = true,
            CurveRow::Ramp { .. } => continue,
            CurveRow::Set(_) if abs && ramp(r + 1).is_some_and(|(_, n)| n > 0) => joined[r + 1] = true,
            CurveRow::Set(_) => dropped[r] = true,
        }
        dot[r] = true;
    }
    let frames = |r: usize| match rows[r] { CurveRow::Set(_) => 1, CurveRow::Ramp { n, .. } => n as usize };
    let mut cut = CurveCut { rows: Vec::with_capacity(len + 2), keep: Vec::with_capacity(len + 2), at: vec![0; len + 1], joints: 0 };
    let mut r = 0;
    while r < len {
        if dropped[r] {
            cut.at[r] = cut.rows.len();
            r += 1;
            continue;
        }
        let mut hi = r;
        while hi + 1 < len && joined[hi + 1] {
            hi += 1;
        }
        let total: usize = (r..=hi).map(frames).sum();
        let (Some((dh, nh)), true) = (ramp(hi), hi > r && total > 0) else {
            for k in r..=hi {
                cut.at[k] = cut.rows.len();
                cut.rows.push(rows[k]);
                cut.keep.push(k);
            }
            r = hi + 1;
            continue;
        };
        // Its whole rise, so a line that wrapped still wraps.
        let lands = dom.val(e.enter[hi]) as i64 + dh as i64 * nh as i64;
        let d = fit_step(lands - dom.val(e.enter[r]) as i64, total as i64, curve_carries(rows, e, hi, lands, dom), dom);
        let line = curve_line(d, total);
        // A loop that entered at a joint gone enters at the dot after it, or where nothing comes
        // after the line, at its start; one that entered at a row the line took, at the line.
        let first = cut.rows.len();
        let after = if hi + 1 < len { first + line.len() } else { first };
        for k in r..=hi {
            cut.at[k] = if dot[k] && joined[k] { after } else { first };
        }
        // the line takes the control of the first of its rows whose dot stays
        let keep = (r..=hi).find(|&k| !dot[k]).unwrap_or(r);
        cut.joints += line.len() - 1;
        cut.keep.extend(std::iter::repeat_n(keep, line.len()));
        cut.rows.extend(line);
        r = hi + 1;
    }
    cut.at[len] = cut.rows.len();
    (cut.rows != rows && cut.rows.len() <= 255).then_some(cut)
}

/// A straight line of `frames` frames climbing `d` a frame, as rows a drag can take: one, or past
/// the 250 frames a drag gives a row, pieces of one slope as even as they go, joined on the line.
pub fn curve_line(d: i16, frames: usize) -> Vec<CurveRow> {
    let pieces = frames.div_ceil(250).max(1);
    (0..pieces).map(|k| CurveRow::Ramp { d, n: (frames * (k + 1) / pieces - frames * k / pieces) as u8 }).collect()
}

/// `instruments[i * 19 + 15]` bit 1: GoatTracker's instrument legato
/// (gatetimer $40) -- no gate-off and no hard restart before this instrument's notes.
pub const INSTR_NO_GOFF: u8 = 0x02;

#[derive(Clone)]
pub struct Song {
    pub params: Params,
    pub instruments: [u8; NUM_INSTRUMENTS * 19],
    // Per-instrument portamento default (0 = none). A gliding note whose glide byte is 0 uses this;
    // a nonzero glide byte overrides per-note.
    pub instr_glide: [u8; NUM_INSTRUMENTS],
    /// PMIN, PMAX, PRATE, PV0 as 12-bit values: the pulse sweep generator's knobs, and PV0 the start
    /// every pulse program is seeded from. This is the only store: the 1.7 record's bytes 6-9 hold
    /// each field's top 8 bits alone, so a seed read from them loses an authored low nibble, and a
    /// record out of step with this field would move the whole sweep. A file
    /// without the field derives it from those bytes (`pw12_from_record`) and the load zeroes them.
    pub instr_pw12: [[u16; 4]; NUM_INSTRUMENTS],
    // Per-instrument gatetimer: the hard-restart lead in ticks'
    // frames (calls), 1..tick-1; 0 = auto, the voice's header default. GT-imported `& $3f`.
    pub instr_gt: [u8; NUM_INSTRUMENTS],
    // Per-instrument firstwave: the raw `$d404` byte of the note-init frame;
    // 0 = not authored, the packer derives it from the wave lane. GT-imported raw
    // (`$fe`/`$ff` = gate only, keep the waveform).
    pub instr_fw: [u8; NUM_INSTRUMENTS],
    // The instrument's Vibrato: [leg 2..127 | follows << 7, depth,
    // delay 0..127], leg 0 = none; the packer's fx 1. The values, not a speed-table index:
    // `from_save` upgrades an older file's `instr_vib` through its entry. Beside the generator
    // below, which writes the same triangle as a curve.
    pub instr_vibrato: [[u8; 3]; NUM_INSTRUMENTS],
    /// The vibrato generator: [rate, depth, delay, ramp, flags] -- the Vibrato's
    /// knobs with a ramp (`vibgen_rows`). Host-side: no packed column reads them. `vib_generate`
    /// writes the curve in the instrument's VIB_SLOT from them, and the packer plays that curve like
    /// any other; flags are `VIBGEN_ON` and `VIBGEN_CENTRED`. An older file whose fields hold
    /// CensorEd 1.7's [speed, depth, delay, ramp] loads with them cleared (`from_save`).
    pub instr_vibgen: [[u8; 5]; NUM_INSTRUMENTS],
    /// The 1.7 linear sweeps' generators: [pulse flags, cutoff min, cutoff max, cutoff
    /// rate, cutoff flags]. The pulse's min/max/rate are `instr_pw12`; both starts stay where the
    /// packer reads them (PV0 byte 8, cutoff byte 13), because every program is seeded from them.
    /// `sweep_generate` writes the slot's curve; flags are the `SWEEP_*` bits.
    pub instr_sweepgen: [[u8; 5]; NUM_INSTRUMENTS],
    /// The rates its walkers step at under the Instruments multispeed,
    /// indexed by `rate_walker`: [Waveform and Pitch, Pulse, Cutoff, Vibrato curve, Arpeggio], each
    /// 1-16 times a frame, 0 = the voice's rate. The instrument's, not the program's: instruments
    /// sharing a program keep their own.
    pub instr_rates: [[u8; 5]; NUM_INSTRUMENTS],
    /// The clip editor's drum view: [percussive, the note its notes are drawn on there, auto], each
    /// switch 1 or 0, and the note kept while either is off, so switching back finds it. Host-side, as
    /// the names are: the player never sees it. Read through `drum_rows`.
    pub instr_drum: [[u8; 3]; NUM_INSTRUMENTS],
    // The speed table -- GoatTracker's STBL pairs as they are: a vibrato entry is
    // [compare value, speed] (bit 7 of the first = note-relative depth), a portamento or
    // toneporta entry a 16-bit rate [high, low] (bit 7 of the high = note-relative). Named by a
    // 1-based index from CMD_FX slide rows and glide steps with flag $20; a vibrato names none
    // (an older file's vibrato entries stay here, unnamed).
    pub speeds: Vec<[u8; 2]>,
    // The lane pool (source of truth for the effect tables; replaces the four shared arp/wave/
    // filt/pulse tables). instr_lanes[snd] = the LANE_SLOTS pool indices this instrument seeds
    // from.
    pub lanes: Vec<Lane>,
    pub instr_lanes: [[u16; LANE_SLOTS]; NUM_INSTRUMENTS],
    pub pool: Vec<Vec<u8>>,          // each = one clip, 4 bytes/step [note][flags][instr][glide]; length is the clip's own (variable)
    pub cmds: Vec<Vec<u8>>,          // parallel command lane (type,p1,p2 per step); 0 = none
    // The pitch wheel a take played, by the pattern it made (`Played`), for this session only:
    // `SaveFile` has no such field. Shorter than the pool where no pattern from there on has one.
    pub played: Vec<Option<std::sync::Arc<Played>>>,
    pub arrangement: [Vec<ClipInst>; 3], // per voice: positioned clips on a tick timeline
    // Clips the composer keeps off the timeline, as GoatTracker keeps a pattern no order list
    // plays: the clip list shows them, and one dragged onto the timeline is placed from here. Each
    // is a clip as it would stand placed, its `start` unused; a pattern placed and kept is one clip.
    // Host-only, as the names are: the packer packs what plays.
    pub kept: Vec<ClipInst>,
    // Instrument names (host-only; the player never sees them). len() is the count of
    // instruments the composer has created; instrument i is instruments[i*19..]. Empty
    // string = unnamed (the UI falls back to the hex slot).
    pub names: Vec<String>,
    // DAW timeline loop: start (loop_a), loop-back point (loop_r), end (loop_b), all in ticks, plus
    // whether it is engaged. The intro loop_a..loop_r plays once, then loop_r..loop_b repeats (the
    // 1.7 start/end/loop model). Editor/preview state (the packed player has no synced loop yet);
    // persisted with the project so it survives a reload.
    pub loop_a: u32,
    pub loop_r: u32,
    pub loop_b: u32,
    pub loop_on: bool,
    /// The record range, drawn red above the ruler: a take records only inside
    /// it, from its start to its end, and its clip spans it. None: the loop does both where it is on.
    /// Editor state, saved with the song as the loop is.
    pub rec_range: Option<(u32, u32)>,
    /// The markers on the timeline's Markers row, in time order, one to a tick. Editor state, saved
    /// with the song as the loop is; an audio export writes them as its cue points.
    pub markers: Vec<Marker>,
    /// How the song exports (see `ExportSettings`); saved with it, read by the exports alone.
    pub export: ExportSettings,
    /// Automation events per seat: 0-2 are the voices, 3 the song-anchored global lane.
    /// One event is [tick_lo, tick_hi, type, p1, p2] --
    /// an absolute song tick and the command that lands on it.
    ///
    /// Absolute: a timeline lane draws at a position, and authoring "bar 17" as a sum of every
    /// delta before it is not something a composer can do. The packer places each event on its
    /// tick, as a command on that tick's voice.
    pub automation: [Vec<[u8; 5]>; 4],
}

impl Song {
    /// The 12-bit pulse fields a song without them implies: its 1.7 bytes, x16. That is what
    /// those bytes play -- the 8-bit value fills the register's top 8 bits -- so defaulting this
    /// way keeps such a song identical.
    pub fn pw12_from_record(instruments: &[u8]) -> [[u16; 4]; NUM_INSTRUMENTS] {
        let mut out = [[0u16; 4]; NUM_INSTRUMENTS];
        for (i, row) in out.iter_mut().enumerate() {
            let b = i * 19;
            if b + 19 > instruments.len() {
                break;
            }
            // record bytes 6/7/9/8 = PMIN, PMAX, PRATE, PV0
            for (k, &src) in [6usize, 7, 9, 8].iter().enumerate() {
                row[k] = (instruments[b + src] as u16) << 4;
            }
        }
        out
    }

    /// The row each instrument's notes are drawn on in the drum view, None for one that is not
    /// percussive: its drum note, or with auto on the note the clips strike it at most as they play
    /// -- the lowest of several struck as often, and its drum note where they strike it nowhere.
    pub fn drum_rows(&self) -> [Option<u8>; NUM_INSTRUMENTS] {
        let mut count = vec![[0u32; 0x60]; NUM_INSTRUMENTS];
        if self.instr_drum.iter().any(|d| d[0] != 0 && d[2] != 0) {
            for c in self.arrangement.iter().flatten() {
                let Some(p) = self.pool.get(c.seq as usize) else { continue };
                // the instrument latches as the clip editor's notes take it: on a step that is not a glide
                let mut instr = 0usize;
                let o = c.offset as usize;
                for row in o..(o + self.played_len(c) as usize).min(p.len() / 4) {
                    let (note, ctrl) = (p[row * 4], p[row * 4 + 1]);
                    if note == 0 || note == 0x60 {
                        continue;
                    }
                    if ctrl & 0x10 == 0 {
                        instr = p[row * 4 + 2] as usize;
                    }
                    if let Some(n) = count.get_mut(instr).and_then(|k| k.get_mut(note as usize)) {
                        *n += 1;
                    }
                }
            }
        }
        std::array::from_fn(|i| {
            let [perc, note, auto] = self.instr_drum[i];
            let k = &count[i];
            let struck = (1..0x60u8).filter(|&n| k[n as usize] > 0).max_by_key(|&n| (k[n as usize], std::cmp::Reverse(n)));
            (perc != 0).then(|| if auto != 0 { struck.unwrap_or(note) } else { note }.clamp(1, 0x5f))
        })
    }

    /// Write one field of an instrument's 12-bit pulse sweep (0 PMIN, 1 PMAX, 2 PRATE, 3 PV0).
    pub fn set_pw_sweep(&mut self, instr: usize, field: usize, val12: u16) {
        if instr < NUM_INSTRUMENTS && field < 4 {
            self.instr_pw12[instr][field] = val12 & 0xfff;
        }
    }

    /// The nearest free tick at or after `want` on this seat, within `radius`, or None if the
    /// whole window is taken. One tick carries at most one event per seat, and a voice plays at
    /// most two commands a tick, its clip step's included -- so every authoring path asks before
    /// it places, rather than leaving a clash for the packer to refuse.
    pub fn seat_free_tick(&self, seat: usize, want: u16, radius: u16) -> Option<u16> {
        let taken: std::collections::HashSet<u16> = self.automation[seat]
            .iter()
            .map(|e| u16::from_le_bytes([e[0], e[1]]))
            .collect();
        (0..=radius)
            .filter_map(|d| want.checked_add(d))
            .find(|t| !taken.contains(t))
    }
}

// Number of instruments in use: highest slot with any non-zero byte, + 1 (0 if none).
pub fn used_instr_count(instruments: &[u8]) -> usize {
    (0..NUM_INSTRUMENTS)
        .rev()
        .find(|&i| instruments[i * 19..i * 19 + 19].iter().any(|&b| b != 0))
        .map(|i| i + 1)
        .unwrap_or(0)
}

// Build the deduped lane pool from the co-indexed representation (instrument bytes 0-3 =
// {EFFSTART, EFFEND, EFFREPEAT, EFFSPEED} shared across the four columns + the four global
// tables). Each instrument yields four lanes -- one per slot over its matching table -- all
// sharing that one program window, so lane-seeded playback is frame-identical to the co-indexed
// walk. Deduped by (slot, window)
// so instruments with the same program share a lane. This is the only co-index -> lane lowering;
// once stored, lanes are edited directly and can diverge per slot.
pub(crate) fn build_pool(instruments: &[u8], arp: &[u8], wave: &[u8], filt: &[u8], pulse: &[u8]) -> (Vec<Lane>, [[u16; LANE_SLOTS]; NUM_INSTRUMENTS]) {
    // pitch, waveform, pulse, cutoff -- and the vib and arp slots, which no co-indexed song has
    // a table for, so they key empty below and every instrument shares the one empty lane.
    let slot_table: [&[u8]; LANE_SLOTS] = [arp, wave, pulse, filt, &[], &[]];
    // Index 0 is reserved empty: the packer reads it as "no lane" (pack3 `lane_at`), and unreserved
    // it would go to instrument 0's pitch program, which would then show in the editor and never ship.
    let mut pool: Vec<Lane> = vec![Lane::default()];
    let mut dedup: std::collections::HashMap<(usize, u8, u8, u8, u8, bool), u16> = std::collections::HashMap::new();
    let mut refs = [[0u16; LANE_SLOTS]; NUM_INSTRUMENTS];
    for snd in 0..NUM_INSTRUMENTS {
        let b = snd * 19;
        let (start, end, repeat) = (instruments[b], instruments[b + 1], instruments[b + 2]);
        let speed = instruments[b + 3] & 0xf0;
        let flags = instruments[b + 15];
        for slot in 0..LANE_SLOTS {
            // A lane with no program is stored empty -- the editor shows a "+" to add one, and it is
            // parity-safe because the engine does not read the lane in exactly these cases:
            // pitch/wave when the effect window is empty (end==0);
            // pulse unless PULSEWAVE_ON (flags 0x10); cutoff unless FILTERWAVE_ON (flags 0x20).
            // Pitch also when its window is all zeros: a CensorEd 0 means "nothing here", and
            // 1.7's one window covers arp and wave alike, so an instrument that wanted only a
            // waveform has a pitch lane of zeros. Wave the same, but only when nothing runs
            // alongside it: a wave of 0 under a live cutoff program is a silent voice that drives
            // the filter, and the editor ties a cutoff to its waveform.
            let zeros = |t: &[u8]| t.get(start.min(repeat) as usize..end as usize).map_or(false, |w| !w.is_empty() && w.iter().all(|&v| v == 0));
            let empty = match slot {
                0 => end == 0 || zeros(arp),
                1 => end == 0 || (zeros(wave) && zeros(arp) && flags & 0x20 == 0),
                2 => flags & 0x10 == 0,
                3 => flags & 0x20 == 0,
                _ => true,          // the vib slot: nothing co-indexed can fill it
            };
            // Empty lanes carry no window, so key them together (all share one pool entry per slot).
            let key = if empty { (slot, 0, 0, 0, 0, true) } else { (slot, start, end, repeat, speed, false) };
            let idx = *dedup.entry(key).or_insert_with(|| {
                let i = pool.len() as u16;
                let lane = if empty {
                    Lane::default()
                } else {
                    // EFFEND is the engine's exclusive wrap point (the walker wraps as its cursor
                    // reaches end, so index `end` never plays). Store the inclusive last-played column
                    // so the editor's loop bar and length line up with what's audible; the lowering
                    // sends end+1 back, keeping the engine byte-identical.
                    let disp_end = end - 1;
                    let len = disp_end.saturating_sub(start.min(repeat)).saturating_add(1);
                    Lane { start, end: disp_end, repeat, speed, len, data: slot_table[slot].to_vec(), ..Lane::default() }
                };
                pool.push(lane);
                i
            });
            refs[snd][slot] = idx;
        }
    }
    (pool, refs)
}

/// How this song exports: the PSID's text fields and the layout choices,
/// kept in the song file so they do not have to be retyped after another song was open in
/// between. None of it reaches the preview or the blob -- it is read by the `.sid` and raw
/// exports alone (`pack3::export::Layout::from`), so a change here re-packs nothing.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    /// PSID `name`; empty is the exported file's own name.
    pub title: String,
    /// PSID `author` and `released`, 31 characters each as the header holds them.
    pub author: String,
    pub released: String,
    /// The compact layout: one block, about a tenth smaller. On by default; off is the
    /// preview's own page-aligned image.
    pub compact: bool,
    /// Bytes the compact layout's placement search may spend (`Layout::search`); 0 is none.
    pub search: u16,
    /// Where the player loads; `None` is the preview's address.
    pub base: Option<u16>,
    /// player3's zero-page pointer; `None` is `$fc/$fd`.
    pub zp: Option<u8>,
    /// Whether File > Export writes the manifest beside the `.sid`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub manifest: bool,
    /// What File > Export's audio makes (`sidcore::render`); out of the file while it is the default.
    #[serde(skip_serializing_if = "AudioExport::is_default")]
    pub audio: AudioExport,
    /// What File > Export's MIDI file holds (`sidcore::midifile`); out of the file while it is the
    /// default.
    #[serde(skip_serializing_if = "MidiExport::is_default")]
    pub midi: MidiExport,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings { title: String::new(), author: String::new(), released: String::new(),
                         compact: true, search: 16, base: None, zp: None, manifest: false, audio: AudioExport::default(),
                         midi: MidiExport::default() }
    }
}

/// The MIDI file File > Export writes: the beat it counts the song in, and how it writes an
/// arpeggio.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MidiExport {
    /// The time signature and the ticks a beat the file counts in, for the file alone; `None` is
    /// the song's own, as Settings has them.
    pub time_sig: Option<[u8; 2]>,
    pub beat_ticks: Option<u8>,
    /// An arpeggio as its note is written (0), its steps a note each as the player steps them (1),
    /// or the notes it steps through as a chord (2) (`midifile::ARPS_*`).
    pub arps: u8,
}

impl MidiExport {
    pub fn is_default(&self) -> bool {
        *self == MidiExport::default()
    }
}

/// The audio File > Export renders: the files it makes, how long and at what pace the song plays
/// in them, and which image plays.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AudioExport {
    /// FLAC rather than WAV.
    pub flac: bool,
    /// Samples a second.
    pub rate: u32,
    /// A file of every voice and instrument.
    pub mix: bool,
    /// A file a voice, for each voice set (bit v).
    pub voices: u8,
    /// The song's instruments chosen (bit i): one file of them together, or a file each.
    pub instruments: u64,
    pub each: bool,
    /// Every file -- the mix and the stems -- less what the chip makes with every voice muted; off,
    /// they keep the chip's own noise.
    pub minus_chip: bool,
    /// What the chip makes with every voice muted, written as a file of its own.
    pub noise_file: bool,
    /// How many more times the song's loop plays after the song.
    pub passes: u32,
    /// Only what lies between the locators -- the start point and the end point -- once, rather than
    /// the song.
    pub between_locators: bool,
    /// Seconds the chip runs on after the end, and the seconds the end fades out over.
    pub tail: f32,
    pub fade: f32,
    /// An exact BPM the song is paced to, its tempo commands keeping their ratios to it; `None` is
    /// the song's own.
    pub bpm: Option<f32>,
    /// The `.sid`'s image, laid out as the export lays it, rather than the preview's.
    pub export_image: bool,
}

impl Default for AudioExport {
    fn default() -> Self {
        AudioExport { flac: false, rate: 44_100, mix: true, voices: 0, instruments: 0, each: false, minus_chip: false,
                      noise_file: false, passes: 0, between_locators: false, tail: 2.0, fade: 0.0, bpm: None, export_image: false }
    }
}

impl AudioExport {
    pub fn is_default(&self) -> bool {
        *self == AudioExport::default()
    }
}

// The on-disk project file (JSON): the fluffy Song, losslessly. Versioned so the
// format can grow. Fixed arrays become Vecs for serde.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SaveFile {
    pub version: u32,
    pub params: Params,
    pub instruments: Vec<u8>,
    #[serde(default)]
    pub instr_glide: Vec<u8>,
    /// 12-bit pulse fields (PMIN, PMAX, PRATE, PV0). Absent from an older file, which loads them
    /// as the 1.7 bytes x16 -- what those bytes play.
    #[serde(default)]
    pub instr_pw12: Vec<[u16; 4]>,
    // An older file can hold `instr_model` and `instr_params`, which nothing reads; serde
    // ignores the keys, so a song saved with them loads unchanged.
    /// The per-instrument gatetimer and firstwave (see `Song`); absent = 0 = auto / not authored.
    #[serde(default)]
    pub instr_gt: Vec<u8>,
    #[serde(default)]
    pub instr_fw: Vec<u8>,
    /// The instrument Vibrato's values (see `Song`); absent = none, or an older file's `instr_vib`.
    #[serde(default)]
    pub instr_vibrato: Vec<[u8; 3]>,
    /// Read, never written: an older file's [speed-table index, delay as GoatTracker
    /// counts it], which `from_save` turns into `instr_vibrato` through the entry it names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instr_vib: Vec<[u8; 2]>,
    /// The vibrato generator's knobs (see `Song`). Absent from an older file, whose
    /// record bytes 16-18 `from_save` promotes.
    #[serde(default)]
    pub instr_vibgen: Vec<[u8; 5]>,
    /// The sweep generators' knobs (see `Song`). Absent from an older file, whose
    /// record bytes `from_save` promotes.
    #[serde(default)]
    pub instr_sweepgen: Vec<[u8; 5]>,
    /// The walkers' multispeed rates (see `Song`); absent = every walker at its voice's rate.
    #[serde(default)]
    pub instr_rates: Vec<[u8; 5]>,
    /// The drum view's marks (see `Song`); absent = no instrument percussive.
    #[serde(default)]
    pub instr_drum: Vec<[u8; 3]>,
    #[serde(default)]
    pub speeds: Vec<[u8; 2]>,
    // v3+ stores the lane pool; a lane owns its data. The four table fields
    // below are v2 legacy -- present only when loading an old file, empty on a v3 save; from_save
    // rebuilds the pool from them when `lanes` is absent.
    #[serde(default)]
    pub lanes: Vec<Lane>,
    /// One row per instrument, LANE_SLOTS pool indices wide. A Vec per row rather than a fixed
    /// array because a row written before the vibrato curve got its own slot is 4 wide and must
    /// still load -- serde rejects a short array outright. from_save pads; to_save always writes
    /// the full width.
    #[serde(default)]
    pub instr_lanes: Vec<Vec<u16>>,
    #[serde(default)]
    pub arp: Vec<u8>,
    #[serde(default)]
    pub wave: Vec<u8>,
    #[serde(default)]
    pub filt: Vec<u8>,
    #[serde(default)]
    pub pulse: Vec<u8>,
    pub pool: Vec<Vec<u8>>,
    pub cmds: Vec<Vec<u8>>,
    pub arrangement: Vec<Vec<ClipInst>>,
    #[serde(default)]
    pub kept: Vec<ClipInst>,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub loop_a: u32,
    #[serde(default)]
    pub loop_r: u32,
    #[serde(default)]
    pub loop_b: u32,
    #[serde(default)]
    pub loop_on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rec_range: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    // Per-song editor state, opaque to the backend -- the editor owns its shape (the voices muted
    // and soloed and the instruments soloed and muted, app.rs `song_ui_json`). Optional for
    // back-compat.
    #[serde(default)]
    pub ui: Option<serde_json::Value>,
    /// The import the song came from (`import::Record`), for the import page. Kept beside the song
    /// as `ui` is, and absent -- not even a null -- on a song made here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<crate::import::Record>,
    /// Per-seat automation, seats 0-2 the voices and 3 the global lane. Defaulted, so a song
    /// saved without it loads with none.
    #[serde(default)]
    pub automation: Vec<Vec<[u8; 5]>>,
    /// Absent from an older file, which then exports by the defaults.
    #[serde(default)]
    pub export: ExportSettings,
}

/// One instrument as a value that can leave its song: everything its slot
/// indexes, and its programs by value rather than as pool indices, which mean nothing in another
/// song. `Song::instr_data` takes one out and `Song::put_instr` puts one over any slot of any song;
/// a `.sidins` file is a list of these.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct InstrData {
    #[serde(default)]
    pub name: String,
    pub record: Vec<u8>,
    #[serde(default)]
    pub glide: u8,
    #[serde(default)]
    pub pw12: [u16; 4],
    #[serde(default)]
    pub gt: u8,
    #[serde(default)]
    pub fw: u8,
    #[serde(default)]
    pub vibrato: [u8; 3],
    #[serde(default)]
    pub vibgen: [u8; 5],
    #[serde(default)]
    pub sweepgen: [u8; 5],
    /// The walkers' multispeed rates (`Song::instr_rates`); absent from a file written without any.
    #[serde(default, skip_serializing_if = "no_rates")]
    pub rates: [u8; 5],
    /// The drum view's mark (`Song::instr_drum`); absent from a file written without one.
    #[serde(default, skip_serializing_if = "no_drum")]
    pub drum: [u8; 3],
    /// A program a slot (`LANE_SLOTS`: pitch, waveform, pulse, filter, vibrato, arp), None for none.
    #[serde(default)]
    pub lanes: Vec<Option<Lane>>,
}

impl InstrData {
    /// Why this value cannot go into a song, or None. A file is a door the song's own edits never
    /// came through, so every shape the editor and the packer index by is checked here: a program
    /// window outside its data, a column of the wrong length, a curve where only a table can be.
    pub fn refusal(&self) -> Option<String> {
        if self.record.len() != 19 {
            return Some(format!("its record is {} bytes, not 19", self.record.len()));
        }
        if self.lanes.len() > LANE_SLOTS {
            return Some(format!("it has {} programs; an instrument has {LANE_SLOTS}", self.lanes.len()));
        }
        if let Some(r) = self.rates.iter().find(|&&r| r > 16) {
            return Some(format!("it steps a program {r} times a frame; the player takes 16 at most"));
        }
        for (s, l) in self.lanes.iter().enumerate() {
            let Some(l) = l else { continue };
            if let Some(why) = l.slot_refusal(s) {
                return Some(format!("its {} program {why}", SLOT_NAMES[s]));
            }
        }
        None
    }
}

/// What each instrument slot's program is called in a refusal.
pub const SLOT_NAMES: [&str; LANE_SLOTS] = ["pitch", "waveform", "pulse", "filter", "vibrato", "arp"];

impl Lane {
    /// Why this program cannot stand in slot `s` (`LANE_SLOTS`), or None: a loop outside its steps
    /// or rows, a column of the wrong length, a curve where only a table can be.
    pub fn slot_refusal(&self, s: usize) -> Option<&'static str> {
        let l = self;
        if l.rows.is_empty() {
            if s == VIB_SLOT {
                return Some("is a table; that slot takes a curve");
            }
            let (st, en, rp) = (l.start as usize, l.end as usize, l.repeat as usize);
            if l.data.is_empty() || st > en || rp < st || rp > en || en >= l.data.len() {
                return Some("has a loop outside its steps");
            }
            if !l.fixed.is_empty() && l.fixed.len() != l.data.len() {
                return Some("has fixed-note flags for another number of steps");
            }
            if !l.ctl.is_empty() && l.ctl.len() != l.data.len() {
                return Some("has filter control for another number of steps");
            }
        } else {
            if !matches!(s, 2 | 3 | VIB_SLOT) {
                return Some("is a curve; that slot takes a table");
            }
            if l.kind != 0 && l.kind as usize != s {
                return Some("is a curve made for another slot");
            }
            let n = l.rows.len();
            if n > u8::MAX as usize || l.repeat as usize >= n {
                return Some("has a loop outside its rows");
            }
            if (!l.ctl.is_empty() && l.ctl.len() != n) || (!l.routes.is_empty() && l.routes.len() != n) {
                return Some("has filter control for another number of rows");
            }
        }
        None
    }
}

// The on-disk format version. It is written on save and checked on load (SaveFile::check_version,
// called by lib.rs::load_file). Written and never read, it would be silent corruption of the
// composer's own songs whenever the format breaks: `from_save` is deliberately length-tolerant
// (pad/truncate) and the v2-vs-v3 distinction is inferred from field presence, so a stale file
// loads, looks plausible, and is wrong -- a v2-shape writer, for one, looks fine and silently
// loses every independent lane.
//
// Bump this on any change that makes an older file load wrongly, in the same commit, and add the
// version to KNOWN_SAVE_VERSIONS with either a migration or a refusal. Adding a field that
// `#[serde(default)]` fills correctly is not such a change. Each version is a step of
// `cmds::MOVES` too (empty where no command moved), and an importer and the editor's clipboard
// text write this one.
// 2: the commands that never played left and the rest were renumbered.
// 3: the vibrato generator's knobs are the Vibrato's and a ramp, no longer CensorEd
// 1.7's; an older file's load with them cleared and their curves kept.
// 4: a SIDbase song's Arpeggio lane is on at the origin's default; an older one holding an
// arpeggio loads with the lane off, as it played.
pub const SAVE_VERSION: u32 = 4;

// Versions this build can load. A file outside it is refused rather than guessed at: too new
// means it was written by a build that knows something this one does not, too old means a
// migration has to exist and be named here.
const KNOWN_SAVE_VERSIONS: &[u32] = &[1, 2, 3, 4];

impl SaveFile {
    /// Refuse a project file this build cannot load correctly. Call before `Song::from_save`,
    /// which is length-tolerant by design and will happily pad, truncate and infer its way
    /// through a file it does not understand.
    pub fn check_version(&self) -> Result<(), String> {
        if KNOWN_SAVE_VERSIONS.contains(&self.version) {
            return Ok(());
        }
        Err(if self.version > SAVE_VERSION {
            format!("project file version {} was written by a newer build (this one knows up to \
                     {SAVE_VERSION}) -- it is refused rather than half-read", self.version)
        } else {
            format!("project file version {} predates this build and has no migration (known: \
                     {KNOWN_SAVE_VERSIONS:?})", self.version)
        })
    }

    // Human-readable JSON: one logical row per line (serde's to_string_pretty puts
    // every single number on its own line -- 1216 lines for the instruments alone).
    // This differs from serde only in whitespace, so it is still standard JSON that
    // serde_json parses straight back on load.
    pub fn to_pretty(&self) -> String {
        let nums = |v: &[u8]| v.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
        // an outer array printed one inner-row-per-line, or "[]" when empty
        let block = |rows: Vec<String>| -> String {
            if rows.is_empty() { "[]".to_string() } else { format!("[\n{}\n  ]", rows.join(",\n")) }
        };
        let mut s = String::from("{\n");
        s += &format!("  \"version\": {},\n", self.version);
        s += &format!("  \"params\": {},\n", serde_json::to_string(&self.params).unwrap());
        // written only where a composer moved it, so a song that never did keeps the file it had
        if self.export != ExportSettings::default() {
            s += &format!("  \"export\": {},\n", serde_json::to_string(&self.export).unwrap());
        }
        // the import the song came from, only where it came from one
        if let Some(rec) = &self.import {
            s += &format!("  \"import\": {},\n", serde_json::to_string(rec).unwrap());
        }

        // instruments: a flat array, but wrapped every 19 -> 64 lines, one per sound
        let instr: Vec<String> = self.instruments.chunks(19).map(|c| format!("    {}", nums(c))).collect();
        s += &format!("  \"instruments\": {},\n", block(instr));

        // per-instrument portamento default: a compact array on one line (the packer/.sid export
        // read it, so it must survive a save/load)
        s += &format!("  \"instr_glide\": [{}],\n", nums(&self.instr_glide));
        // 12-bit pulse sweep: its only store (the record's bytes 6-9 are not read)
        if self.instr_pw12.iter().any(|r| *r != [0; 4]) {
            let rows: Vec<String> = self.instr_pw12.iter()
                .map(|r| format!("[{},{},{},{}]", r[0], r[1], r[2], r[3])).collect();
            s += &format!("  \"instr_pw12\": [{}],\n", rows.join(","));
        }

        // the per-instrument gatetimer and firstwave, one line each like instr_glide
        s += &format!("  \"instr_gt\": [{}],\n", nums(&self.instr_gt));
        s += &format!("  \"instr_fw\": [{}],\n", nums(&self.instr_fw));
        let ivib: Vec<String> = self.instr_vibrato.iter().map(|r| format!("[{},{},{}]", r[0], r[1], r[2])).collect();
        s += &format!("  \"instr_vibrato\": [{}],\n", ivib.join(","));
        // written only where a generator is set, so a song with none keeps the file it had
        if self.instr_vibgen.iter().any(|r| *r != [0; 5]) {
            let gen: Vec<String> = self.instr_vibgen.iter()
                .map(|r| format!("[{},{},{},{},{}]", r[0], r[1], r[2], r[3], r[4])).collect();
            s += &format!("  \"instr_vibgen\": [{}],\n", gen.join(","));
        }
        if self.instr_sweepgen.iter().any(|r| *r != [0; 5]) {
            let gen: Vec<String> = self.instr_sweepgen.iter()
                .map(|r| format!("[{},{},{},{},{}]", r[0], r[1], r[2], r[3], r[4])).collect();
            s += &format!("  \"instr_sweepgen\": [{}],\n", gen.join(","));
        }
        if self.instr_rates.iter().any(|r| *r != [0; 5]) {
            let rates: Vec<String> = self.instr_rates.iter()
                .map(|r| format!("[{},{},{},{},{}]", r[0], r[1], r[2], r[3], r[4])).collect();
            s += &format!("  \"instr_rates\": [{}],\n", rates.join(","));
        }
        if self.instr_drum.iter().any(|d| *d != [0; 3]) {
            let drums: Vec<String> = self.instr_drum.iter().map(|d| format!("[{},{},{}]", d[0], d[1], d[2])).collect();
            s += &format!("  \"instr_drum\": [{}],\n", drums.join(","));
        }
        let spd: Vec<String> = self.speeds.iter().map(|r| format!("[{},{}]", r[0], r[1])).collect();
        s += &format!("  \"speeds\": [{}],\n", spd.join(","));

        // instrument names: a compact JSON string array on one line
        s += &format!("  \"names\": {},\n", serde_json::to_string(&self.names).unwrap());

        // lane pool: one lane per line (window params + its data table). Compact map form so
        // it round-trips through serde with no positional fragility.
        let lanes: Vec<String> = self.lanes.iter().map(|l| format!("    {}", serde_json::to_string(l).unwrap())).collect();
        s += &format!("  \"lanes\": {},\n", block(lanes));
        // instr_lanes: one instrument's lane indices per line
        let ilanes: Vec<String> = self.instr_lanes.iter().map(|r| format!("    {}", serde_json::to_string(r).unwrap())).collect();
        s += &format!("  \"instr_lanes\": {},\n", block(ilanes));
        // pool + cmds: one bar per line (these are genuinely nested arrays)
        for (k, bars) in [("pool", &self.pool), ("cmds", &self.cmds)] {
            let rows: Vec<String> = bars.iter().map(|b| format!("    [{}]", nums(b))).collect();
            s += &format!("  \"{}\": {},\n", k, block(rows));
        }

        // arrangement: one voice per line, its [start, transpose, seq, "name", offset, len]
        // clips inline (positional -- field order must match ClipInst for serde's seq deser)
        let arr: Vec<String> = self.arrangement.iter().map(|v| {
            let clips = v.iter().map(|c| {
                format!("[{}, {}, {}, {}, {}, {}]", c.start, c.transpose, c.seq, serde_json::to_string(&c.name).unwrap(), c.offset, c.len)
            }).collect::<Vec<_>>().join(", ");
            format!("    [{}]", clips)
        }).collect();
        s += &format!("  \"arrangement\": {},\n", block(arr));
        // the clips kept off the timeline, the same way, only where there are any
        if !self.kept.is_empty() {
            let kept = self.kept.iter().map(|c| {
                format!("[{}, {}, {}, {}, {}, {}]", c.start, c.transpose, c.seq, serde_json::to_string(&c.name).unwrap(), c.offset, c.len)
            }).collect::<Vec<_>>().join(", ");
            s += &format!("  \"kept\": [{kept}],\n");
        }

        // DAW timeline loop range + engaged flag
        s += &format!("  \"loop_a\": {},\n", self.loop_a);
        s += &format!("  \"loop_r\": {},\n", self.loop_r);
        s += &format!("  \"loop_b\": {},\n", self.loop_b);
        s += &format!("  \"loop_on\": {},\n", self.loop_on);
        // the record range, only where one is set, so a song with none keeps the file it had
        if let Some([a, b]) = self.rec_range {
            s += &format!("  \"rec_range\": [{a}, {b}],\n");
        }
        // and the markers, only where there are any
        if !self.markers.is_empty() {
            s += &format!("  \"markers\": {},\n", serde_json::to_string(&self.markers).unwrap());
        }

        // The four automation seats, one line each, written only when a song has any -- so a
        // song nobody has automated keeps the file it had. This writer is the save path: serde
        // derives to_save, but this hand-rolled pretty-printer is what actually reaches disk, so
        // a field it does not print is lost on save.
        if self.automation.iter().any(|s| !s.is_empty()) {
            let rows: Vec<String> = self.automation.iter()
                .map(|seat| format!("    [{}]", seat.iter()
                    .map(|e| format!("[{}, {}, {}, {}, {}]", e[0], e[1], e[2], e[3], e[4]))
                    .collect::<Vec<_>>().join(", ")))
                .collect();
            s += &format!("  \"automation\": {},\n", block(rows));
        }

        // per-project UI blob (opaque JSON): compact on its own line, or null when absent
        let ui = self.ui.as_ref().map(|v| serde_json::to_string(v).unwrap()).unwrap_or_else(|| "null".into());
        s += &format!("  \"ui\": {}\n", ui);

        s += "}\n";
        s
    }
}

impl Song {
    pub fn to_save(&self) -> SaveFile {
        SaveFile {
            version: SAVE_VERSION,
            params: self.params,
            instruments: self.instruments.to_vec(),
            instr_glide: self.instr_glide.to_vec(),
            instr_pw12: self.instr_pw12.to_vec(),
            instr_gt: self.instr_gt.to_vec(),
            instr_fw: self.instr_fw.to_vec(),
            instr_vibrato: self.instr_vibrato.to_vec(),
            instr_vib: Vec::new(),
            instr_vibgen: self.instr_vibgen.to_vec(),
            instr_sweepgen: self.instr_sweepgen.to_vec(),
            instr_rates: self.instr_rates.to_vec(),
            instr_drum: self.instr_drum.to_vec(),
            speeds: self.speeds.clone(),
            lanes: self.lanes.clone(),
            instr_lanes: self.instr_lanes.iter().map(|r| r.to_vec()).collect(),
            // v2 legacy tables: never written on a v3 save (the pool is the source of truth).
            arp: Vec::new(),
            wave: Vec::new(),
            filt: Vec::new(),
            pulse: Vec::new(),
            pool: self.pool.clone(),
            cmds: self.cmds.clone(),
            arrangement: self.arrangement.iter().cloned().collect(),
            kept: self.kept.clone(),
            names: self.names.clone(),
            loop_a: self.loop_a,
            loop_r: self.loop_r,
            loop_b: self.loop_b,
            loop_on: self.loop_on,
            rec_range: self.rec_range.map(|(a, b)| [a, b]),
            markers: self.markers.clone(),
            automation: self.automation.iter().cloned().collect(),
            export: self.export.clone(),
            ui: None, // the editor's, set by save_file from `song_ui`; the Song model has no UI state
            import: None, // beside the song as `ui` is: save_file sets it from `song_import`
        }
    }

    // Rebuild a Song from a loaded file (length-tolerant: pad/truncate so a slightly-off or
    // future file still loads sanely). v3+ carries the lane pool directly; a v2 file (no `lanes`)
    // is upgraded by rebuilding the pool from its four legacy tables + the co-indexed bytes 0-3.
    pub fn from_save(s: SaveFile) -> Song {
        let version = s.version;
        let fill = |v: &[u8], n: usize| -> Vec<u8> {
            let mut a = vec![0u8; n];
            let m = v.len().min(n);
            a[..m].copy_from_slice(&v[..m]);
            a
        };
        let to256 = |v: &[u8]| -> [u8; 256] { let mut a = [0u8; 256]; a.copy_from_slice(&fill(v, 256)); a };
        let mut instruments = [0u8; NUM_INSTRUMENTS * 19];
        instruments.copy_from_slice(&fill(&s.instruments, NUM_INSTRUMENTS * 19));
        let mut instr_glide = [0u8; NUM_INSTRUMENTS];
        instr_glide.copy_from_slice(&fill(&s.instr_glide, NUM_INSTRUMENTS));
        let mut instr_pw12 = Song::pw12_from_record(&instruments);
        for (i, row) in s.instr_pw12.iter().take(NUM_INSTRUMENTS).enumerate() {
            instr_pw12[i] = *row;   // an authored 12-bit field wins over the derived default
        }
        let mut instr_gt = [0u8; NUM_INSTRUMENTS];
        instr_gt.copy_from_slice(&fill(&s.instr_gt, NUM_INSTRUMENTS));
        let mut instr_fw = [0u8; NUM_INSTRUMENTS];
        instr_fw.copy_from_slice(&fill(&s.instr_fw, NUM_INSTRUMENTS));
        let mut instr_vibrato = [[0u8; 3]; NUM_INSTRUMENTS];
        for (i, r) in s.instr_vibrato.iter().take(NUM_INSTRUMENTS).enumerate() {
            instr_vibrato[i] = *r;
        }
        let old_vib = s.instr_vib.clone();
        // Before version 3 the generator's knobs were CensorEd 1.7's, which it reads no longer: the
        // curve they wrote stays in the slot and plays as it did, and the instrument loads in curve
        // mode with its knobs at rest, as an imported vibrato is a curve.
        let mut instr_vibgen = [[0u8; 5]; NUM_INSTRUMENTS];
        for (i, r) in s.instr_vibgen.iter().take(NUM_INSTRUMENTS).enumerate().filter(|_| version >= 3) {
            instr_vibgen[i] = *r;
        }
        let mut instr_sweepgen = [[0u8; 5]; NUM_INSTRUMENTS];
        for (i, r) in s.instr_sweepgen.iter().take(NUM_INSTRUMENTS).enumerate() {
            instr_sweepgen[i] = *r;
        }
        let mut instr_rates = [[0u8; 5]; NUM_INSTRUMENTS];
        for (i, r) in s.instr_rates.iter().take(NUM_INSTRUMENTS).enumerate() {
            instr_rates[i] = *r;
        }
        let mut instr_drum = [[0u8; 3]; NUM_INSTRUMENTS];
        for (i, d) in s.instr_drum.iter().take(NUM_INSTRUMENTS).enumerate() {
            instr_drum[i] = *d;
        }
        let speeds = s.speeds.clone();
        let mut arrangement: [Vec<ClipInst>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for (i, v) in s.arrangement.into_iter().enumerate().take(3) {
            arrangement[i] = v;
        }
        // v1 files have no names; seed one empty name per in-use instrument slot.
        let names = if s.names.is_empty() { vec![String::new(); used_instr_count(&instruments)] } else { s.names };
        // A v2 file has no lane pool: it is rebuilt from the legacy co-indexed tables, which
        // still carry the raw arp-constant escape ($7f). That has to be folded to a fixed-note row
        // exactly as the .mzk import does -- see the bake below.
        let legacy_pool = s.lanes.is_empty();
        let (mut lanes, instr_lanes) = if legacy_pool {
            build_pool(&instruments, &to256(&s.arp), &to256(&s.wave), &to256(&s.filt), &to256(&s.pulse))
        } else {
            let mut lanes = s.lanes;
            let mut refs = [[0u16; LANE_SLOTS]; NUM_INSTRUMENTS];
            // A row narrower than LANE_SLOTS predates the vibrato curve's own slot. Its missing
            // slots cannot be padded with 0: lane 0 is a real, usually non-empty lane in every
            // imported song, and pointing the vib slot at it would place that lane's rows in the
            // vib flat table. One appended empty lane is what "no program here" is spelled as.
            let narrow = s.instr_lanes.len() < NUM_INSTRUMENTS
                || s.instr_lanes.iter().any(|r| r.len() < LANE_SLOTS);
            if narrow {
                let pad = lanes.len() as u16;
                lanes.push(Lane::default());
                for r in refs.iter_mut() {
                    r[VIB_SLOT] = pad;
                }
            }
            for (i, r) in s.instr_lanes.iter().enumerate().take(NUM_INSTRUMENTS) {
                for (slot, &li) in r.iter().enumerate().take(LANE_SLOTS) {
                    refs[i][slot] = li;
                }
            }
            // Lanes are stored self-contained (built trimmed), so load them as-is -- do not re-trim
            // by `end`, which would drop any tail steps a resize placed past the loop end.
            (lanes, refs)
        };
        // Backfill `len` for saves that predate the field (len defaults to 0): a non-empty lane's
        // display length is its imported program extent [min(start,repeat)..=end].
        for l in lanes.iter_mut() {
            if l.len == 0 && !l.data.is_empty() {
                l.len = l.end.saturating_sub(l.start.min(l.repeat)).saturating_add(1);
            }
        }
        // Stamp each curve's kind from the slot that names it, for a save without the field.
        // Safe to take the first reference: a lane named from two different slots would be read
        // on two accumulators, which the domains forbid anyway. A curve nobody names keeps kind 0
        // and is offered to any slot.
        for (i, r) in instr_lanes.iter().enumerate().take(NUM_INSTRUMENTS) {
            if instruments[i * 19..i * 19 + 19].iter().all(|&b| b == 0) { continue }
            for slot in [2, 3, VIB_SLOT] {
                if let Some(l) = lanes.get_mut(r[slot] as usize) {
                    if l.kind == 0 && !l.rows.is_empty() { l.kind = slot as u8; }
                }
            }
        }
        // Bake the $7f arp-constant escape only when the pool came from v2 legacy tables (below);
        // a v3 file's lanes are already in the per-step model and re-baking would make load
        // non-idempotent. Without this a v2 song's pitch lane keeps a literal $7f, which reads as
        // a +127 offset while the packer folds it at pack time, so the editor pool must be folded
        // too or preview and export disagree.
        let mut song = Song {
            params: s.params,
            instruments,
            instr_glide,
            instr_pw12,
            instr_gt,
            instr_fw,
            instr_vibrato,
            instr_vibgen,
            instr_sweepgen,
            instr_rates,
            instr_drum,
            speeds,
            lanes,
            instr_lanes,
            pool: s.pool,
            cmds: s.cmds,
            played: Vec::new(),
            arrangement,
            kept: s.kept,
            names,
            loop_a: s.loop_a,
            loop_r: s.loop_r,
            loop_b: s.loop_b,
            loop_on: s.loop_on,
            rec_range: s.rec_range.map(|[a, b]| (a, b)).filter(|&(a, b)| a < b),
            // in time order and one to a tick, whatever a hand-edited file says
            markers: {
                let mut m = s.markers;
                m.sort_by_key(|k| k.tick);
                m.dedup_by_key(|k| k.tick);
                m
            },
            export: s.export,
            // Exactly four seats whatever the file carried: a song saved without automation
            // has none, and a hand-edited one with three seats must not silently make
            // the global lane the third voice's.
            automation: std::array::from_fn(|i| s.automation.get(i).cloned().unwrap_or_default()),
        };
        if legacy_pool {
            song.bake_legacy_arp_fixed();
        }
        if song.params.origin == ORIGIN_SW_AS_CENSORED {
            song.params.origin = ORIGIN_NATIVE;
            if song.params.cutoff_seed == 0 {
                song.params.cutoff_seed = 4;
            }
        }
        // before anything below reads a command by its number
        song.upgrade_commands(version);
        if version < 4 && song.params.origin == ORIGIN_SIDBASE && song.params.arp_lane == 0 && song.holds_arps() {
            song.params.arp_lane = 1;
        }
        song.promote_vib_index(&old_vib);
        song.promote_vib17();
        song.promote_sweeps();
        song
    }
    // Parse a 1.7 .mzk into the fluffy form: its regions, one pattern per raw bar, and an
    // absolute cumulative transpose per orderlist entry.
    pub fn from_mzk(bytes: &[u8]) -> Song {
        let body = &bytes[2..];
        let region = |live: usize, n: usize| -> Vec<u8> {
            let o = live - BASE;
            let mut out = vec![0u8; n];
            if o < body.len() {
                let avail = (body.len() - o).min(n);
                out[..avail].copy_from_slice(&body[o..o + avail]);
            }
            out
        };
        let p = |a: usize| -> u8 { body[a - BASE] };

        let params = Params {
            volume: p(0x3bf0),
            filter: p(0x3bf1),
            speed: p(0x3bf2),
            barlength: p(0x3bf3),
            filter_voice: p(0x3bf4),
            swing: 0,          // 1.7 has no per-tick tempo deviation
            tunestart: p(0x3bf5),
            tunelength: p(0x3bf6),
            tunerestart: p(0x3bf7),
            constant: p(0x3bf8),
            hard_restart: true,        // 1.6/1.7 imports keep the HR window (editable per song)
            hr_adsr: 0x0F00,
            hr_window: 0,              // 1.6/1.7 predate HR_RUN; the park window is their sound
            adsr_sf2: 0,
            write_order: 0,
            pulse_fetch: 0,
            fx_tick0: 0,
            arp_lane: 0,
            vib_centre: 0,
            arp_first: 0,
            arp_sticky: 0,
            cutoff_bits: 0,
            sid_model: SID_MODEL_8580,
            origin: ORIGIN_NATIVE,     // a 1.6/1.7 import is a native song
            multispeed: 1,
            multispeed_mode: 0,
            voice_rates: [1, 1, 1],
            filter_law: 0,
            cutoff_seed: 0,
            glide_law: 0,
            filt_last: 0,
            cut_start: 0,
            freq_table: 0,
            tuning: 0,
            bend_rule: 0,
            pitch_layer: 0,
            buffered_writes: 0,
            buffer_form: 0,
            note_delay: 0,
            // The packing scheme's levers and the low-rastertime cluster are off for an import,
            // as they are for a song saved without them: an import's job is to sound like
            // what it came from, and each of these trades something for cycles or bytes.
            pack_freq_gen: 0,
            pack_fold: 0,
            pack_clipstagger: 0,
            pack_gstagger: 0,
            low_raster: 0,
            time_sig: time_sig_default(),
            beat_ticks: beat_ticks_default(),
            count_in: 0,
            count_song: 0,
            rec_click: rec_click_default(),
            loop_take: 0,
            last_clip_wins: false,     // an import keeps each voice looping
        };
        assert_eq!(params.tunestart, params.tunerestart, "intro/loop not handled");

        let mut instruments = [0u8; NUM_INSTRUMENTS * 19];
        instruments[..16 * 19].copy_from_slice(&body[0..16 * 19]);   // a .mzk carries 16 sounds; rest stay empty
        let arp = region(0x3c00, 256);
        let wave = region(0x3d00, 256);
        let filt = region(0x3e00, 256);
        let trk = [region(0x3f00, 256), region(0x4100, 256), region(0x4300, 256)];
        let tp = [region(0x4000, 256), region(0x4200, 256), region(0x4400, 256)];
        let bars = region(0x4500, 8 * 256);

        let bar_bytes = BAR_LENGTHS[params.barlength as usize - 1];
        let steps_per_bar = bar_bytes / 3;
        // Import-fold: an instrument's glide default is its most-common
        // gliding-note rate; notes at that rate drop their glide byte to 0 (fall back to the
        // default), others keep it as a per-note override. First-seen order + first-max on ties
        // (Rust's max_by_key would take the last).
        let mut glide_hist: Vec<Vec<(u8, u32)>> = vec![Vec::new(); NUM_INSTRUMENTS];
        for v in 0..3 {
            for k in 0..(params.tunelength as usize) {
                let off = trk[v][k] as usize * bar_bytes;
                for i in 0..steps_per_bar {
                    let (n, ctrl, gl) = (bars[off + 3 * i], bars[off + 3 * i + 1], bars[off + 3 * i + 2]);
                    if n > 0 && n < 0x60 && ctrl & 0x10 != 0 {
                        let h = &mut glide_hist[(ctrl & 0x0f) as usize];
                        match h.iter_mut().find(|(r, _)| *r == gl) {
                            Some(e) => e.1 += 1,
                            None => h.push((gl, 1)),
                        }
                    }
                }
            }
        }
        let mut instr_glide = [0u8; NUM_INSTRUMENTS];
        for (s, h) in glide_hist.iter().enumerate() {
            let mut best: Option<(u8, u32)> = None;
            for &(rate, count) in h {
                if best.map_or(true, |(_, bc)| count > bc) { best = Some((rate, count)); }
            }
            if let Some((rate, _)) = best { instr_glide[s] = rate; }
        }
        // The importer's step is 4 bytes [note][control-flags][instrument][glide]: the 1.7
        // instrument nibble (control & 0x0f) is split into its own byte so it is no longer
        // capped at 16. This is the .mzk reader's own intermediate -- `lower()` turns it into
        // clips like any other source.
        let raw_bar = |bar: usize| -> Vec<u8> {
            let off = bar * bar_bytes;
            let src = &bars[off..off + steps_per_bar * 3];
            let mut out = Vec::with_capacity(steps_per_bar * 4);
            for s in src.chunks(3) {
                let (note, ctl) = (s[0], s[1]);
                let glide = if note > 0 && note < 0x60 && ctl & 0x10 != 0 && s[2] == instr_glide[(ctl & 0x0f) as usize] { 0 } else { s[2] };
                out.extend_from_slice(&[note, ctl & 0xf0, ctl & 0x0f, glide]);
            }
            out
        };

        // Key the pool by original 1.7 bar number -- no content dedup. The editor
        // addresses patterns by bar number (dedup is an export-time concern, and
        // un-shared patterns keep edits local).
        let tunelen = params.tunelength as usize;
        let mut max_bar = 0usize;
        for v in 0..3 {
            for k in 0..tunelen {
                max_bar = max_bar.max(trk[v][k] as usize);
            }
        }
        let pool: Vec<Vec<u8>> = (0..=max_bar).map(|b| raw_bar(b)).collect();
        // Lay clips out on the timeline, but drop empty (all-holds) bars -- they are
        // the 1.7 rest filler; here they become gaps. `start` still advances over them
        // so the real clips keep their original tick positions. Note: a gap gate-offs
        // (chosen rest semantics), so a note that sustains across an empty bar in 1.7
        // releases there -- a deliberate divergence from strict 1.7.
        let mut arrangement: [Vec<ClipInst>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for v in 0..3 {
            let mut tr: u8 = 0;
            let mut start: u32 = 0;
            for k in 0..tunelen {
                tr = tr.wrapping_add(tp[v][k]);
                let seq = trk[v][k];
                let len = (pool[seq as usize].len() / 4) as u32;
                if !is_empty_pattern(&pool[seq as usize]) {
                    arrangement[v].push(ClipInst { start, transpose: tr, seq, name: String::new(), offset: 0, len: 0 });
                }
                start += len; // advance across empties too -> they leave a gap
            }
        }
        assert!(pool.len() <= 256, "bar count > 256 (seq-ref is a byte)");

        let cmds = pool.iter().map(|_| vec![0u8; steps_per_bar * 3]).collect(); // 1.7 has no commands; lane is 3/step
        // .mzk has no pulse table; the pool's pulse lanes step through zeros (matches 1.7).
        let (lanes, instr_lanes) = build_pool(&instruments, &arp, &wave, &filt, &[0u8; 256]);
        let mut song = Song {
            params,
            instr_pw12: Song::pw12_from_record(&instruments),
            instruments,
            instr_glide,
            instr_gt: [0u8; NUM_INSTRUMENTS],
            instr_fw: [0u8; NUM_INSTRUMENTS],
            instr_vibrato: [[0u8; 3]; NUM_INSTRUMENTS],
            instr_vibgen: [[0u8; 5]; NUM_INSTRUMENTS],
            instr_sweepgen: [[0u8; 5]; NUM_INSTRUMENTS],
            instr_rates: [[0u8; 5]; NUM_INSTRUMENTS],
            instr_drum: [[0u8; 3]; NUM_INSTRUMENTS],
            speeds: Vec::new(),
            lanes,
            instr_lanes,
            pool,
            cmds,
            played: Vec::new(),
            arrangement,
            kept: Vec::new(),
            names: vec![String::new(); used_instr_count(&instruments)],
            loop_a: 0,
            loop_r: 0,
            loop_b: 16,
            loop_on: false,
            rec_range: None,
            markers: Vec::new(),
            export: ExportSettings::default(),
            automation: Default::default(),
        };
        song.bake_legacy_arp_fixed();
        song.promote_vib17();
        song.promote_sweeps();
        song
    }

    // The empty song: default params, an empty lane pool (four zeroed
    // lanes -- all instruments seed from them), and one empty 16-step bar per voice (separate
    // patterns so editing one voice never touches another). Enough to push/play safely. File > New
    // is `new_project`: this plus the init sound on instrument 0.
    pub fn new_empty() -> Song {
        let bar = 16usize;
        let clip = |seq: u8| ClipInst { start: 0, transpose: 0, seq, name: String::new(), offset: 0, len: 0 };
        let instruments = [0u8; NUM_INSTRUMENTS * 19];
        let (lanes, instr_lanes) = build_pool(&instruments, &[0u8; 256], &[0u8; 256], &[0u8; 256], &[0u8; 256]);
        Song {
            params: Params { volume: 15, filter: 0, speed: 6, barlength: 4, filter_voice: 0, tunestart: 0, tunelength: 1, tunerestart: 0, constant: 0, swing: 0, hard_restart: true, hr_adsr: 0x0F00, hr_window: 0, adsr_sf2: 0, write_order: 0, pulse_fetch: 0, fx_tick0: 0, arp_lane: 0, vib_centre: 0, arp_first: 0, arp_sticky: 0, cutoff_bits: 0, sid_model: SID_MODEL_8580, origin: ORIGIN_NATIVE, multispeed: 1, multispeed_mode: 0, voice_rates: [1, 1, 1], filter_law: 0, cutoff_seed: 0, glide_law: 0, filt_last: 0, cut_start: 0, pack_freq_gen: 0, pack_fold: 0, pack_clipstagger: 0, pack_gstagger: 0, low_raster: 0, freq_table: 0, tuning: 0, bend_rule: 0, pitch_layer: 0, buffered_writes: 0, buffer_form: 0, note_delay: 0, time_sig: time_sig_default(), beat_ticks: beat_ticks_default(), count_in: 0, count_song: 0, rec_click: rec_click_default(), loop_take: 0, last_clip_wins: false },
            instruments,
            instr_glide: [0u8; NUM_INSTRUMENTS],
            instr_pw12: [[0u16; 4]; NUM_INSTRUMENTS],
            instr_gt: [0u8; NUM_INSTRUMENTS],
            instr_fw: [0u8; NUM_INSTRUMENTS],
            instr_vibrato: std::array::from_fn(|i| if i == 0 { VIB_OFF } else { [0; 3] }),
            instr_vibgen: [[0u8; 5]; NUM_INSTRUMENTS],
            instr_sweepgen: [[0u8; 5]; NUM_INSTRUMENTS],
            instr_rates: [[0u8; 5]; NUM_INSTRUMENTS],
            instr_drum: [[0u8; 3]; NUM_INSTRUMENTS],
            speeds: Vec::new(),
            lanes,
            instr_lanes,
            pool: (0..3).map(|_| vec![0u8; bar * 4]).collect(),
            cmds: (0..3).map(|_| vec![0u8; bar * 3]).collect(),
            played: Vec::new(),
            arrangement: [vec![clip(0)], vec![clip(1)], vec![clip(2)]],
            kept: Vec::new(),
            names: vec![String::new(); 1],
            loop_a: 0,
            loop_r: 0,
            loop_b: 16,
            loop_on: false,
            rec_range: None,
            markers: Vec::new(),
            export: ExportSettings::default(),
            automation: Default::default(),
        }
    }

    /// File > New: the empty song with the init sound on instrument 0, so the default first
    /// instrument makes a noise from the start, made in SIDbase and so of the SIDbase origin --
    /// GoatTracker's rules, per-program filter routing among them. `new_empty` stays a
    /// CensorEd-origin empty song.
    ///
    /// Filter voice 1 states what 0 already meant (`pack3`: the owner is `max(1) - 1`): the
    /// Settings field's range starts at 1 and would write the 0 over on its first draw, recording
    /// an undo step nobody made. Last clip wins is a new song's alone, and so is the HR window
    /// Running, the programs walking on through it as GoatTracker's do (1, the origin's own: what
    /// the Settings row writes for Running here).
    pub fn new_project() -> Song {
        let mut s = Self::new_empty();
        s.params.origin = ORIGIN_SIDBASE;
        s.params.filter_voice = 1;
        s.params.last_clip_wins = true;
        s.params.hr_window = 1;
        s.seed_init_sound(0);
        s
    }

    /// The init sound, at both doors a new instrument comes through -- `new_project`'s instrument 0
    /// and `add_instrument` -- and one function so they cannot drift. A square lead that sounds as
    /// it is made and is one control away from anything else:
    ///
    /// - AD $00, SR $F8: a held key is a tone, the release a short tail;
    /// - a waveform program of a `$41` first cell and one walked `$41` step, the loop on the step,
    ///   under a first frame of its own, `$09`: the test bit with the gate, so every note starts its
    ///   oscillator from the top, which the hard-restart window does only where it is Stopped. Own
    ///   rather than the program's first cell, so a "-" that leaves the program one cell leaves the
    ///   `$41` that sounds. The matrix draws the first frame as a narrow column apart, Test and Gate
    ///   lit, and the step beside it, Pulse and Gate, and a step added is only ever a step. One cell
    ///   looping on itself would draw as two columns, the first -- the one a click lands on -- the
    ///   first frame alone, 20 ms of the note: a new instrument starts in the shape "+" makes of
    ///   that one cell;
    /// - pulse Start $800 -- a pulse at width 0 is silent, and with no pulse lane the packer lowers
    ///   the Start to a one-row Set -- inside a $200..$E00 range with the rate at 0, so the Pulse
    ///   panel reads a square and its Rate knob is the one turn to a PWM sweep.
    ///
    /// A zero record is silent three independent ways (sustain 0; control byte 0 with no waveform
    /// program, so the gate never opens; width 0), and the page would open on the one lane that
    /// cannot make a sound. Hard restart, the gate lead and the Vibrato (2/0/0) are already the
    /// defaults. Nothing is named: naming is a conscious act once a sound has emerged.
    pub fn seed_init_sound(&mut self, i: usize) {
        if i >= NUM_INSTRUMENTS {
            return;
        }
        let b = i * 19;
        self.instruments[b + 4] = 0x00;
        self.instruments[b + 5] = 0xf8;
        // Its pitch program does not accumulate (record byte 3 bit 0, "no old_note latch"): a looping
        // arpeggio repeats its chord rather than climbing a step every lap, as it does under every
        // origin but CensorEd, whose 1.7 behaviour a CensorEd song keeps.
        if self.params.origin != ORIGIN_NATIVE {
            self.instruments[b + 3] |= 1;
        }
        self.instr_pw12[i] = [0x200, 0xe00, 0, 0x800];
        self.instr_vibrato[i] = VIB_OFF;
        self.resize_lane(i, 1, 1);
        let wr = self.instr_lanes[i][1] as usize;
        self.lanes[wr].data[0] = 0x41;
        self.set_lane_loop(i, 1, 0, 0, 0);
        // grown, the one cell splits into the first frame and a step, as "+" splits it
        self.resize_lane(i, 1, 2);
        self.instr_fw[i] = 0x09;
    }

    // Stored steps in a pool pattern (4 bytes/step) -- the full length, inactive tail
    // included. The clip's played length (played_len) may be shorter.
    fn clip_len(&self, seq: u8) -> u32 {
        self.pool.get(seq as usize).map(|p| (p.len() / 4) as u32).unwrap_or(0)
    }

    // The clip's played step count: its window width, resolving the len==0 "whole
    // pattern from offset" sentinel against the stored length.
    /// The longest an instrument's lanes are ever walked without being re-seeded, in frames.
    /// `None` when the arrangement never plays the instrument. This is the raw budget behind
    /// `lane_reach`, and the unit a curve lane is drawn in.
    ///
    /// Two uses, one mechanism. Imported songs recycle instruments, so a converted lane is
    /// often far longer than any of its notes lives to walk -- there is nothing wrong with the
    /// data, but the playhead never gets near the end and that reads as a bug. And when a demo
    /// or game coder asks for the song to be smaller, this is exactly the question the composer
    /// needs answered: which rows can I cut without changing what I hear?
    ///
    /// Only a plain note restarts a lane. A tie/retake or a glide returns from `trigger_note`
    /// before any lane is seeded, and a rest or gate-off does not touch the cursor either -- so a
    /// run is measured between consecutive plain notes on the voice, however many of those pass
    /// in between.
    ///
    /// A tick's length is the tempo in force there, not the longest the song can produce: the
    /// maximum over every `CMD_TEMPO`/`CMD_SWING` in the song would overstate every run the groove
    /// plays faster than that, so `prefix_frames` walks the real timeline. What remains
    /// conservative is the wrap: a voice's last run is measured on past the arrangement's end to
    /// its first note.
    pub fn note_run_frames(&self, instr: usize) -> Option<u32> {
        let song_end = (0..3).flat_map(|v| self.arrangement[v].iter())
            .map(|c| c.start + self.played_len(c)).max().unwrap_or(0) as usize;
        let cum = self.prefix_frames(song_end);
        let frames_between = |a: u32, b: u32| {
            cum[(b as usize).min(song_end)].saturating_sub(cum[(a as usize).min(song_end)])
        };
        let mut best = 0u32;
        let mut plays = false;
        for v in 0..3 {
            // every plain note on this voice, in tick order: those are the restarts
            let mut ev: Vec<(u32, u8)> = Vec::new();
            for c in &self.arrangement[v] {
                let (o, pl) = (c.offset as usize, self.played_len(c) as usize);
                let pool = &self.pool[c.seq as usize];
                for k in 0..pl {
                    let b = match pool.get((o + k) * 4..(o + k) * 4 + 4) { Some(b) => b, None => break };
                    if b[0] != 0 && b[0] != 0x60 && b[1] & 0x90 == 0 {
                        ev.push((c.start + k as u32, b[2]));
                    }
                }
            }
            ev.sort_by_key(|e| e.0);
            if ev.is_empty() { continue; }
            // the arrangement loops, so the last run continues past the wrap to the first
            // restart on this voice -- the longer, and therefore safe, reading
            let span = ev.last().unwrap().0 + 1;
            for i in 0..ev.len() {
                if ev[i].1 as usize != instr { continue; }
                plays = true;
                let run = if i + 1 < ev.len() {
                    frames_between(ev[i].0, ev[i + 1].0)
                } else {
                    // over the wrap: to the voice's own end, then the restart's opening ticks
                    frames_between(ev[i].0, span) + frames_between(0, ev[0].0)
                };
                best = best.max(run);
            }
        }
        if !plays { return None; }
        Some(best)
    }

    /// Frames elapsed at the start of each tick, `0..=end`, walked the way the player walks the
    /// song: `swing_tick` reloads the counter at every tick boundary, and a `CMD_TEMPO`/`CMD_SWING`
    /// reloads it again for the row it sits on, so such a row
    /// consumes two groove entries. Commands are global -- any voice's lane retimes the song --
    /// so they are merged in tick order, voice 0 first, as the engine reads them.
    // Incomplete, knowingly: this collects TEMPO and SWING from the clip command lanes only. The
    // automation seats carry both as well, so a song that sets its tempo from a seat gets the
    // wrong runway here, and everything downstream -- note_run_frames, lane_reach, the editor's
    // lane shading -- is wrong with it. Left as it is: the shading is a visual aid and blocks
    // nothing. Whatever replaces this machinery has to account for the seats; the fix here is to
    // merge the seat events into `cmds` before the sort, on the ticks the packer places them.
    fn prefix_frames(&self, end: usize) -> Vec<u32> {
        let mut cmds: Vec<(u32, usize, [u8; 3])> = Vec::new();
        for v in 0..3 {
            for c in &self.arrangement[v] {
                let (o, pl) = (c.offset as usize, self.played_len(c) as usize);
                let lane = &self.cmds[c.seq as usize];
                for k in 0..pl {
                    let b = match lane.get((o + k) * 3..(o + k) * 3 + 3) { Some(b) => b, None => break };
                    if b[0] == crate::cmds::TEMPO || b[0] == crate::cmds::SWING {
                        cmds.push((c.start + k as u32, v, [b[0], b[1], b[2]]));
                    }
                }
            }
        }
        cmds.sort_by_key(|&(t, v, _)| (t, v));
        // swing_unpack: `n` entries of 3 bits each, capped at the engine's SWING_STEPS
        let unpack = |w: u16| -> Vec<u8> {
            (0..((w >> 12) as usize).min(4)).map(|i| ((w >> (3 * i)) & 7) as u8).collect()
        };
        // swing_tick: the entry at the cursor, then the cursor moves on (and wraps at 0 when
        // there is no groove at all, which is what leaves a flat tempo un-swung)
        fn swing_tick(speed: u32, tab: &[u8], idx: &mut usize) -> u32 {
            let l = speed + tab.get(*idx).copied().unwrap_or(0) as u32;
            *idx = if *idx + 1 < tab.len() { *idx + 1 } else { 0 };
            l
        }
        let (mut speed, mut tab, mut idx) = (self.params.speed as u32, unpack(self.params.swing), 0usize);
        let (mut cum, mut acc, mut ci) = (Vec::with_capacity(end + 1), 0u32, 0usize);
        for t in 0..end {
            cum.push(acc);
            let mut len = swing_tick(speed, &tab, &mut idx);
            while let Some(&(ct, _, c)) = cmds.get(ci).filter(|&&(ct, _, _)| ct as usize <= t) {
                if ct as usize == t {
                    match c[0] {
                        crate::cmds::TEMPO => speed = c[1] as u32,
                        _ => { tab = unpack(c[1] as u16 | ((c[2] as u16) << 8)); idx = 0; }
                    }
                    len = swing_tick(speed, &tab, &mut idx);
                }
                ci += 1;
            }
            acc += len;
        }
        cum.push(acc);
        cum
    }

    /// How far into an instrument's four lanes playback actually gets, in rows -- the row unit
    /// each lane is drawn in, so it is a lane-length answer ("which rows can I cut"). `None` for
    /// a lane the instrument never reaches; see `note_run_frames` for the budget it divides up.
    pub fn lane_reach(&self, instr: usize) -> [Option<u32>; LANE_SLOTS] {
        let mut out = [None; LANE_SLOTS];
        let Some(frames) = self.note_run_frames(instr) else { return out };
        for slot in 0..LANE_SLOTS {
            let l = match self.lanes.get(self.instr_lanes[instr][slot] as usize) { Some(l) => l, None => continue };
            // A curve row carries its own frame count and the walker runs it every frame
            // (the curve walker has no speed divider), so neither `speed` nor `len`
            // says anything about its timing -- count the rows the budget actually opens.
            if !l.rows.is_empty() {
                out[slot] = Some(curve_row_spans(&l.rows).iter()
                    .filter(|&&(_, first, n)| n > 0 && (first as u32) < frames).count() as u32);
                continue;
            }
            if l.len == 0 { continue; }
            let per_row = (l.speed >> 4) as u32 + 1;
            out[slot] = Some(((frames + per_row - 1) / per_row).min(l.len as u32));
        }
        out
    }

    /// The reach of a lane rather than of an instrument: the furthest any instrument that names
    /// this lane in this slot walks into it.
    ///
    /// This is the question the editor's shaded tail actually asks -- "which rows of this lane can
    /// I cut" -- and `lane_reach(the open instrument)` is a different one. A lane is a pool object:
    /// several instruments share it, they live for different runs, and the shortest-lived one's
    /// answer is not a fact about the lane. The users of a shared lane can disagree by orders of
    /// magnitude, so cutting on the open instrument's number can silence another instrument.
    ///
    /// `None` where no instrument that names it reaches it at all, which is `lane_reach`'s `None`
    /// carried forward rather than a zero: "never reached" and "reaches row 0" are different
    /// answers and the caller draws them differently.
    pub fn lane_reach_shared(&self, lane: usize, slot: usize) -> Option<u32> {
        (0..self.instr_lanes.len())
            .filter(|&i| self.instr_lanes[i][slot] as usize == lane)
            .filter_map(|i| self.lane_reach(i)[slot])
            .max()
    }


    /// What an operand may be set to in this song. `cmds::param_range` is what the opcode takes
    /// -- a fact about the command, the same in every song -- and this narrows it by the tables a
    /// value names, which no `(ctype, which)` pair can state: a speed entry, a pool lane, a row of
    /// that lane. Every editor of an operand reads this one (the clip mark's own rows, the clip
    /// gutter, the automation box, the raw event table), so the four cannot come to disagree.
    ///
    /// `p` is the event's own operands, because a range can depend on its sibling: CMD_VIBRATO's
    /// row is a row of the lane its `p1` names.
    ///
    /// It narrows and never widens -- the opcode's own rule still holds -- and where a table is
    /// empty it leaves the floor standing rather than inverting the range: the packer's refusal
    /// is then the honest answer ("the song has 0 entries"), and a field that offered nothing at
    /// all could not say why. Without it, a drag across CMD_FX's speed index walks through indexes
    /// the song has no entry for.
    pub fn operand_range(&self, ctype: u8, which: usize, p: (u8, u8)) -> (u8, u8) {
        let (lo, hi) = crate::cmds::param_range(ctype, which);
        let cap = |n: usize, floor: u8| (n.min(255) as u8).max(floor);
        match (ctype, which) {
            // 1-based into the speed table (`pack3`'s `spd_index` hands back `len()`), so 0 names
            // nothing at all.
            (crate::cmds::FX, 1) => (1, cap(self.speeds.len(), 1)),
            // A pool lane. 0 is "stop this program", which is a real value for the pulse and
            // filter kinds -- `lane_at` reserves index 0 and the packer refuses it for the wave.
            (crate::cmds::RPT, 1) | (crate::cmds::VIBRATO, 0) | (crate::cmds::ARP, 0) =>
                (lo, cap(self.lanes.len().saturating_sub(1), lo)),
            // A row of the lane p1 names; an unnamed lane leaves the opcode's own range.
            (crate::cmds::VIBRATO, 1) => match self.lanes.get(p.0 as usize) {
                Some(l) if !l.data.is_empty() => (lo, cap(l.data.len() - 1, lo)),
                _ => (lo, hi),
            },
            _ => (lo, hi),
        }
    }

    /// The operands a new event of `ctype` starts from, wherever one is added: the low end of
    /// `operand_range` where the packer takes it, and a value it does take where it would not --
    /// so a command is never put down in a state the song then refuses to play. At the low end a
    /// Vibrato would have a leg of 0, a Tempo a one-frame tick and an RPT a wave program with no
    /// lane.
    pub fn new_operands(&self, ctype: u8) -> (u8, u8) {
        use crate::cmds;
        match ctype {
            // The song's own tick: no new speed, so it never mixes with a SWING either.
            cmds::TEMPO => (self.params.speed.clamp(2, cmds::param_range(cmds::TEMPO, 0).1), 0),
            cmds::VIBSET => (VIB_NEW[0], VIB_NEW[1]),
            // The pulse program, stopped: a wave program cannot stop, and which lane to re-point
            // one at is the composer's to choose.
            cmds::RPT => (2, 0),
            // The song's first vibrato curve. A song with none has nothing for one to enter, and is
            // offered none (`cmd_unavailable`).
            cmds::VIBRATO => self.vbc_curve().map_or((0, 0), |li| (li, 0)),
            // The pulse curve running on: with no switch set, a new one would do nothing.
            cmds::NST => (cmds::NST_PULSE, 0),
            // The song's first arpeggio, so a new ARP is heard; with none, the empty ARP.
            cmds::ARP => self.arp_programs().iter().find_map(|(lanes, _)| lanes.iter().find(|&&l| l <= 255))
                .map_or((0, 0), |&li| (li as u8, 0)),
            _ => {
                let p1 = self.operand_range(ctype, 0, (0, 0)).0;
                (p1, self.operand_range(ctype, 1, (p1, 0)).0)
            }
        }
    }

    /// Whether a command of `ctype` can stand in this song with the operands `p`: within what its
    /// fields offer here, and naming something of its kind where they name a table.
    pub fn plays_operands(&self, ctype: u8, p: (u8, u8)) -> bool {
        use crate::cmds;
        let within = |which: usize, v: u8| {
            let (lo, hi) = self.operand_range(ctype, which, p);
            (lo..=hi).contains(&v)
        };
        within(0, p.0) && within(1, p.1) && match ctype {
            cmds::VIBRATO => self.vbc_curves().contains(&p.0),
            cmds::ARP => p.0 == 0 || self.arp_programs().iter().any(|(lanes, _)| lanes.contains(&(p.0 as usize))),
            cmds::RPT => (p.1 == 0 && p.0 != 1) || self.rpt_programs(p.0).contains(&p.1),
            _ => true,
        }
    }

    /// The vibrato curves a VBC can be pointed at, in pool order.
    pub fn vbc_curves(&self) -> Vec<u8> {
        self.lanes.iter().enumerate().take(256)
            .filter(|(_, l)| l.kind == VIB_SLOT as u8 && !l.rows.is_empty())
            .map(|(li, _)| li as u8)
            .collect()
    }

    fn vbc_curve(&self) -> Option<u8> {
        self.vbc_curves().first().copied()
    }

    // Every re-point in the song, clip steps and automation lanes alike, as (program kind, lane).
    fn rpt_targets(&self) -> impl Iterator<Item = (u8, u8)> + '_ {
        let steps = self.cmds.iter().flat_map(|c| c.chunks_exact(3)).filter(|e| e[0] == crate::cmds::RPT).map(|e| (e[1], e[2]));
        steps.chain(self.automation.iter().flatten().filter(|e| e[2] == crate::cmds::RPT).map(|e| (e[3], e[4])))
    }

    /// The programs an RPT of `kind` can point at, in pool order: 1 a waveform program, a lane an
    /// instrument plays its waveform from -- the pitch comes with that instrument, so two lanes
    /// holding one waveform are two programs here; 2 a pulse curve; 3 a filter program, a cutoff
    /// curve or table. A curve or table no instrument plays has no kind of its own (`Lane::kind`),
    /// and counts where an RPT of this kind already points at it.
    pub fn rpt_programs(&self, kind: u8) -> Vec<u8> {
        let plays = |li: usize, slot: usize| self.lane_users(li).iter().any(|&(_, s)| s == slot);
        let pointed = |li: usize| self.rpt_targets().any(|(k, l)| k == kind && l as usize == li);
        self.lanes.iter().enumerate().take(256).skip(1).filter(|&(li, l)| {
            let (curve, table) = (!l.rows.is_empty(), l.rows.is_empty() && !l.data.is_empty());
            match kind {
                1 => table && plays(li, 1),
                2 => curve && (l.kind == 2 || (l.kind == 0 && pointed(li))),
                3 => (curve && l.kind == 3) || (table && plays(li, 3)) || ((curve || table) && l.kind == 0 && pointed(li)),
                _ => false,
            }
        }).map(|(li, _)| li as u8).collect()
    }

    /// Why this song has no place for a new command of `ctype`, wherever it would go: a VBC with
    /// no curve to enter is one the song refuses to play, so the lists that put a command down draw
    /// it and do not offer it, saying this.
    pub fn cmd_unavailable(&self, ctype: u8) -> Option<&'static str> {
        (ctype == crate::cmds::VIBRATO && self.vbc_curve().is_none()).then_some(
            "VBC enters one of the song's vibrato curves, and this song has none. Give an instrument \
             one first: Curve or Generator in its VIBRATO panel.")
    }

    pub fn played_len(&self, c: &ClipInst) -> u32 {
        if c.len == 0 { self.clip_len(c.seq).saturating_sub(c.offset) } else { c.len }
    }

    // The clip's played bytes: the note + command lanes over the window [offset,
    // offset+played_len). Used when a clip's actual content (not its stored pattern) is
    // copied/merged/split -- so inactive head/tail data is not carried along.
    pub(crate) fn clip_content(&self, c: &ClipInst) -> (Vec<u8>, Vec<u8>) {
        let (o, pl) = (c.offset as usize, self.played_len(c) as usize);
        let note = self.pool[c.seq as usize].get(o * 4..(o + pl) * 4).map(<[u8]>::to_vec).unwrap_or_default();
        let cmd = self.cmds[c.seq as usize].get(o * 3..(o + pl) * 3).map(<[u8]>::to_vec).unwrap_or_default();
        (note, cmd)
    }

    /// The wheel a take played into pattern `seq`, while the session lasts (`Played`).
    pub fn played(&self, seq: usize) -> Option<&Played> {
        self.played.get(seq)?.as_deref()
    }

    pub fn set_played(&mut self, seq: usize, p: Option<Played>) {
        if self.played.len() <= seq {
            self.played.resize(seq + 1, None);
        }
        self.played[seq] = p.map(std::sync::Arc::new);
    }

    // Pattern `from`'s wheel over its rows `keep`, moved `by` rows: what a copy, a head trimmed or
    // prepended, or a clip split or merged takes with its rows. The value the wheel held as `keep`
    // begins stands at its start, since a value holds until the next.
    fn played_rows(&self, from: usize, keep: std::ops::Range<f64>, by: f64) -> Option<Played> {
        let p = self.played(from)?;
        let i = p.samples.partition_point(|s| s.0 < keep.start);
        let mut samples: Vec<(f64, f32)> = i.checked_sub(1).map(|j| (keep.start + by, p.samples[j].1)).into_iter().collect();
        samples.extend(p.samples[i..].iter().take_while(|s| s.0 < keep.end).map(|&(r, v)| (r + by, v)));
        (!samples.is_empty()).then_some(Played { samples, tolerance: p.tolerance })
    }

    // Copy-on-write a clip's pattern if more than one clip references it, so a structural
    // edit (growing the stored length) stays local; returns the seq the clip now owns.
    fn fork_if_shared(&mut self, v: usize, index: usize) -> u8 {
        let seq = self.arrangement[v][index].seq;
        let refs = self.arrangement.iter().flatten().filter(|c| c.seq == seq).count();
        if refs > 1 {
            let note = self.pool[seq as usize].clone();
            let cmd = self.cmds[seq as usize].clone();
            let ns = self.pool.len() as u8;
            self.pool.push(note);
            self.cmds.push(cmd);
            let played = self.played_rows(seq as usize, f64::NEG_INFINITY..f64::INFINITY, 0.0);
            self.set_played(ns as usize, played);
            self.arrangement[v][index].seq = ns;
            ns
        } else {
            seq
        }
    }

    // Put instr/slot on a private pool copy of its lane unconditionally, and return the new index.
    // This is the Clone gesture's engine half: the one way a shared lane splits.
    pub fn fork_lane(&mut self, instr: usize, slot: usize) -> usize {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS {
            return 0;
        }
        let mut l = self.lanes[self.instr_lanes[instr][slot] as usize].clone();
        // a named arpeggio's copy is a new chord until it is named, so one name never stands for two
        if slot == ARP_SLOT {
            l.name.clear();
        }
        let ni = self.lanes.len() as u16;
        self.lanes.push(l);
        self.instr_lanes[instr][slot] = ni;
        ni as usize
    }

    // The pool index an edit to instr/slot lands on. A shared lane is not forked: a lane is a
    // pooled object the composer points instruments at, so an edit is meant to reach every one of
    // them and `Clone` is the explicit way out -- for curves and table lanes alike. Cell edits
    // (`write_lane`) and resize/loop/speed/clear all go through here, so one view gives one answer
    // to "who does this reach".
    //
    // Pool index 0 is the one forced fork: it is "no lane" to the packer (pack3 `lane_at`), so a
    // program written there shows in the editor and reaches no image.
    fn lane_target(&mut self, instr: usize, slot: usize) -> usize {
        match self.instr_lanes[instr][slot] {
            0 => self.fork_lane(instr, slot),
            ri => ri as usize,
        }
    }

    // Grow/shrink instr/slot's lane to `new_len` steps for the right-edge resize handle. Makes the
    // lane self-contained -- trims the (possibly shared 256-byte import) table down to its own
    // program window, rebased to 0 -- so growing appends its own steps instead of revealing a
    // neighbour program's bytes further down the old table. Reaches every instrument on the lane:
    // the window and the markers are the lane's, so they move for all of them together.
    // New steps are zeroed (blank; a wave step of 0 is gate-off), but a filter table's open a low
    // pass at `FILTER_TABLE_STEP_CUTOFF`. Rebasing makes
    // min(start,repeat)==0, so the lane editor's existing [min(start,repeat)..=end] window shows
    // the whole self-contained lane.
    pub fn resize_lane(&mut self, instr: usize, slot: usize, new_len: usize) {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS { return; }
        // A 1-step lane is fine in every slot, wave included. Its end==0 does not collide with the
        // engine's "no waveform program" sentinel: the stored `end` is the inclusive last column
        // and the lowering sends end+1, so a 1-step lane reaches the engine as wave_end==1, not 0,
        // and asking for one step shrinks the program rather than deleting it.
        // 0 still means "clear" for the wave lane, which is the editor's "+" state.
        let new_len = if slot == 1 {
            new_len.min(255)
        } else {
            new_len.clamp(1, 255)
        };
        // Taking the program away is a Clear: this instrument lets go of the lane and every other
        // one on it keeps it.
        if new_len == 0 {
            let _ = self.clear_lane(instr, slot);
            return;
        }
        // A one-cell pitch or waveform program grown is split (see the end); on the pitch lane,
        // whose init cell the view hides, by one cell more, so a step still appears.
        let single = matches!(slot, 0 | 1) && new_len >= 2
            && self.lanes.get(self.instr_lanes[instr][slot] as usize).map_or(false, |l| l.len == 1 && !l.data.is_empty());
        let new_len = if single && slot == 0 { (new_len + 1).min(255) } else { new_len };
        // An empty lane is forked whatever its index, not only index 0: `build_pool` keys every
        // unprogrammed slot of a new song to one shared empty entry per slot (indices 1-6 in a new
        // project), and growing that entry in place would hand the program to all 64 instruments
        // at once, every instrument added afterwards included. There is nothing shared to keep in
        // step in an empty lane.
        let ri = match self.instr_lanes[instr][slot] as usize {
            0 => self.fork_lane(instr, slot),
            cur if self.lanes[cur].data.is_empty() && self.lanes[cur].rows.is_empty() => self.fork_lane(instr, slot),
            cur => cur,
        };
        let (data, fixed_src, ctl_src, ls, le, lr, llen) = {
            let l = &self.lanes[ri];
            (l.data.clone(), l.fixed.clone(), l.ctl.clone(), l.start, l.end, l.repeat, l.len as usize)
        };
        // Copy the current display window (len steps from lo, not end -- end is the loop point
        // and may sit short of the length). Both parallel columns ride the same transform: the
        // pitch lane's fixed-note flags and the cutoff lane's per-row filter control. A parallel
        // column left at the old length fails the length test both walks make (the packer then
        // drops the control), so the program silently loses its resonance/passband on the
        // next resize -- with no UI signal at all.
        let win_of = |src: &[u8], lo: usize, hi: usize, fill: u8| -> Vec<u8> {
            if src.len() != data.len() { return Vec::new(); }
            let mut w = src[lo..=hi].to_vec();
            w.resize(new_len, fill);
            w
        };
        let (mut win, mut fixw, mut ctlw, lo, oe, orp) = if data.is_empty() {
            (vec![0u8; new_len], Vec::new(), Vec::new(), 0, 0, 0)
        } else {
            let lo = ls.min(lr) as usize;
            let win_len = llen.max(1);
            let hi = (lo + win_len - 1).min(data.len() - 1);
            let mut w = data[lo..=hi].to_vec();
            // grows with blank steps (gate-off), a filter table's heard; shrinks by truncation
            w.resize(new_len, if slot == 3 { FILTER_TABLE_STEP_CUTOFF } else { 0 });
            let (f, c) = (win_of(&fixed_src, lo, hi, 0), win_of(&ctl_src, lo, hi, FILTER_LOW_PASS));
            // Loop markers relative to lo, clamped to the old window.
            (w, f, c, lo, (le as usize).saturating_sub(lo).min(win_len - 1), (lr as usize).saturating_sub(lo).min(win_len - 1))
        };
        win.truncate(new_len);
        fixw.truncate(new_len);
        ctlw.truncate(new_len);
        let old_win = (llen.max(1)) - 1;
        let l = &mut self.lanes[ri];
        l.len = new_len as u8;
        l.start = (ls as usize).saturating_sub(lo).min(new_len - 1) as u8;
        l.repeat = orp.min(new_len - 1) as u8;
        // Sticky loop end: if it covered the whole old lane, grow it with the lane; else keep it
        // (clamped). So a default full-loop lane extends on grow, a custom loop stays put.
        l.end = if oe == old_win { (new_len - 1) as u8 } else { oe.min(new_len - 1) as u8 };
        l.data = win;
        l.fixed = fixw;
        l.ctl = ctlw;
        // The one cell was the note's first frame and the step the loop came back to. Grown as it
        // stood, the loop would keep coming back to it -- a shape the view draws as two plain steps
        // and no loop drag can return to once the loop start leaves it. So the
        // first frame keeps the cell, a copy of it is the first step, and the loop starts there:
        // the first-frame column stands apart at once, and a grow by one step sounds as the cell did.
        if single {
            l.data[1] = l.data[0];
            if l.fixed.len() > 1 {
                l.fixed[1] = l.fixed[0];
            }
            l.start = 0;
            l.repeat = 1;
        }
    }

    /// Take the step at `at`, an index into lane `ri`'s data inside its window, out of the lane: the
    /// steps after it close up, the parallel columns with them, and the loop's start, return and end
    /// keep to the steps they stand on -- one on the step taken goes to the one that takes its place,
    /// or to the step before where it was the last. Every instrument on the lane plays the shorter
    /// one, as any edit of its steps reaches them all. A table lane of one step keeps it.
    pub fn delete_lane_step(&mut self, ri: usize, at: usize) {
        let Some(l) = self.lanes.get_mut(ri).filter(|l| ri != 0 && l.rows.is_empty() && !l.data.is_empty()) else { return };
        let lo = l.start.min(l.repeat) as usize;
        let n = (l.len as usize).max(1).min(l.data.len().saturating_sub(lo));
        if n < 2 || !(lo..lo + n).contains(&at) {
            return;
        }
        let whole = l.data.len();
        l.data.remove(at);
        for col in [&mut l.fixed, &mut l.ctl] {
            if col.len() == whole {
                col.remove(at);
            }
        }
        l.len = (n - 1) as u8;
        let last = lo + n - 2;
        let keep = |m: u8| (if m as usize > at { m as usize - 1 } else { m as usize }).min(last) as u8;
        (l.start, l.repeat, l.end) = (keep(l.start), keep(l.repeat), keep(l.end));
    }

    // Set the loop window (repeat + end, absolute indices into the lane data) for the loop-region
    // drag in the lane editor. Reaches every instrument on the lane (`lane_target`). end clamps to the data
    // length; repeat clamps to [0, end]; start is pulled in if it would fall outside the new end.
    pub fn set_lane_loop(&mut self, instr: usize, slot: usize, start: usize, repeat: usize, end: usize) {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS { return; }
        let ri = self.lane_target(instr, slot);
        let l = &mut self.lanes[ri];
        if l.data.is_empty() { return; }
        // Clamp to the display window [lo, lo+len-1], never the data length: the markers move within
        // the lane's own steps and do not resize it (len is untouched here). Enforce start<=repeat<=end.
        let lo = l.start.min(l.repeat) as usize;
        let hi = (lo + (l.len as usize).max(1) - 1).min(l.data.len() - 1);
        let end = end.clamp(lo, hi);
        let repeat = repeat.clamp(lo, end);
        let start = start.clamp(lo, repeat);
        l.start = start as u8;
        l.end = end as u8;
        l.repeat = repeat as u8;
    }

    // Set a lane's advance rate (the "arp speed"). `nibble` is 0-15; the engine stores it in the
    // high nibble (the walker counts in 0x10 units). Reaches every instrument on the lane.
    pub fn set_lane_speed(&mut self, instr: usize, slot: usize, nibble: u8) {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS {
            return;
        }
        let ri = self.lane_target(instr, slot);
        if self.lanes[ri].data.is_empty() {
            return;
        }
        self.lanes[ri].speed = (nibble & 0x0f) << 4;
    }

    /// The rate instrument `instr` steps `slot`'s program at under the Instruments multispeed: 1-16
    /// times a frame its own, 0 its voice's. Pitch and Waveform read one.
    pub fn lane_rate(&self, instr: usize, slot: usize) -> u8 {
        self.instr_rates.get(instr).map_or(0, |r| r[rate_walker(slot)])
    }

    /// Why a lane can take no rate of its own on this song, or None: under the Whole player
    /// multispeed at more than one call a frame, where switching to Instruments would re-time it.
    pub fn rate_refusal(&self) -> Option<String> {
        let p = &self.params;
        (p.multispeed_mode != 1 && p.multispeed > 1).then(|| format!(
            "the song calls the whole player {} times a frame (Settings, Multispeed), and a lane's own \
             rate steps under Instruments: switching would re-time the song", p.multispeed))
    }

    /// Set it, 0 back to the voice's. On a Whole player song at one call a frame a rate switches
    /// the song to Instruments in the same edit (`rates_take_instruments`).
    pub fn set_lane_rate(&mut self, instr: usize, slot: usize, rate: u8) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS {
            return Err(format!("no lane {slot} on instrument {instr:02X}"));
        }
        if rate > 16 {
            return Err(format!("a lane steps 1 to 16 times a frame, not {rate}"));
        }
        if rate != 0 {
            if let Some(why) = self.rate_refusal() {
                return Err(why);
            }
        }
        self.instr_rates[instr][rate_walker(slot)] = rate;
        if rate != 0 {
            self.rates_take_instruments();
        }
        Ok(())
    }

    /// A rate arriving on a Whole player song at one call a frame takes the song to Instruments,
    /// its voices at 1x: at one call the two modes are the same song, and only Instruments steps a
    /// rate. At more calls the song stays as it is (`rate_refusal`).
    pub(crate) fn rates_take_instruments(&mut self) {
        let p = &mut self.params;
        if p.multispeed_mode != 1 && p.multispeed <= 1 {
            p.multispeed_mode = 1;
            p.voice_rates = [1; 3];
        }
    }

    /// The cutoff program's own filter routing -- which voices its SETF rows send into the filter.
    /// The packer bakes it only under filter rule 3, and under rule 2 on a SidFactory2 song
    /// (`pack3::lane_routing`); otherwise the song's own routing stands and this changes nothing.
    ///
    /// A table lane goes through `lane_target`, as `set_lane_speed` does for the other whole-lane
    /// property. A curve is a first-class pooled object whose edits are meant to reach
    /// every instrument referencing it, with `Clone` as the explicit fork, so it is edited where it
    /// stands. Bit 3 (the external input) is preserved rather than masked away -- an
    /// importer may have authored it, and this control only offers the three voices.
    pub fn set_lane_routing(&mut self, instr: usize, slot: usize, bits: u8) {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS {
            return;
        }
        let cur = self.instr_lanes[instr][slot] as usize;
        let ri = match self.lanes.get(cur) {
            Some(l) if l.rows.is_empty() => self.lane_target(instr, slot),
            Some(_) => cur,
            None => return,
        };
        self.lanes[ri].routing = (self.lanes[ri].routing & 0x08) | (bits & 0x07);
    }

    fn lane_empty(&self, instr: usize, slot: usize) -> bool {
        self.lanes[self.instr_lanes[instr][slot] as usize].data.is_empty()
    }

    /// Whether instrument `instr` plays a vibrato of its own, as the packer reads it: the Vibrato
    /// with a depth, or, where no Vibrato is set, a vibrato curve.
    pub fn plays_vibrato(&self, instr: usize) -> bool {
        match self.instr_vibrato[instr] {
            [0, ..] => self.instr_lanes[instr][VIB_SLOT] != 0 && !self.lane_empty(instr, VIB_SLOT),
            [_, depth, _] => depth != 0,
        }
    }

    /// Append an instrument (the list's "+"). Its slot was left empty by construction or by
    /// `remove_instrument`; it starts as the init sound (`seed_init_sound`), like a new project's
    /// instrument 0. A full list adds nothing: a 65th name has no slot, and a removal indexes
    /// every array by the name count.
    pub fn add_instrument(&mut self) -> usize {
        let n = self.names.len();
        if n >= NUM_INSTRUMENTS {
            return n;
        }
        self.names.push(String::new());
        self.seed_init_sound(n); // refuses a slot past the cap itself
        n
    }

    // Delete instrument `i`, shifting the higher instruments down one slot and renumbering every
    // reference: note steps using a higher instrument decrement, ones using `i` fall back to the
    // empty sound 0. Every per-slot array shifts with it, and the vacated top slot is zeroed in
    // each. (Arrangement clips reference sequences, not instruments -- untouched.)
    pub fn remove_instrument(&mut self, i: usize) {
        let n = self.names.len();
        if i >= n {
            return;
        }
        self.instruments.copy_within((i + 1) * 19..n * 19, i * 19);
        for b in &mut self.instruments[(n - 1) * 19..n * 19] {
            *b = 0;
        }
        for k in i..n - 1 {
            self.instr_lanes[k] = self.instr_lanes[k + 1];
            self.instr_gt[k] = self.instr_gt[k + 1];
            self.instr_fw[k] = self.instr_fw[k + 1];
            self.instr_vibrato[k] = self.instr_vibrato[k + 1];
            self.instr_vibgen[k] = self.instr_vibgen[k + 1];
            self.instr_sweepgen[k] = self.instr_sweepgen[k + 1];
            self.instr_rates[k] = self.instr_rates[k + 1];
            self.instr_drum[k] = self.instr_drum[k + 1];
            // Without glide and pw12 here, every instrument from the deleted one on would keep
            // its old neighbour's portamento rate and 12-bit pulse width, and the only symptom
            // would be a re-rated slide and a moved sweep after a delete.
            self.instr_glide[k] = self.instr_glide[k + 1];
            self.instr_pw12[k] = self.instr_pw12[k + 1];
        }
        self.instr_lanes[n - 1] = [0; LANE_SLOTS];
        self.instr_gt[n - 1] = 0;
        self.instr_fw[n - 1] = 0;
        self.instr_vibrato[n - 1] = [0; 3];
        self.instr_vibgen[n - 1] = [0; 5];
        self.instr_sweepgen[n - 1] = [0; 5];
        self.instr_rates[n - 1] = [0; 5];
        self.instr_drum[n - 1] = [0; 3];
        self.instr_glide[n - 1] = 0;
        self.instr_pw12[n - 1] = [0; 4];
        self.names.remove(i);
        for seq in &mut self.pool {
            let steps = seq.len() / 4;
            for s in 0..steps {
                let ins = seq[s * 4 + 2] as usize;
                if ins > i {
                    seq[s * 4 + 2] -= 1;
                } else if ins == i {
                    seq[s * 4 + 2] = 0;
                }
            }
        }
    }

    /// Clear detaches the program from the instrument: this slot lets go of it, and the lane stays
    /// in the pool as it was for every other instrument playing it -- a curve stays in the
    /// library, a shared table keeps its users. Emptying the lane itself would wipe the program
    /// out from under every instrument sharing it, since tables do not fork on edit.
    ///
    /// What goes with the reference is what would otherwise describe a program that is no longer
    /// there: the pulse/cutoff arming bit, and a generator's amount knob. A pulse rate or a cutoff
    /// generator left standing is a sweep the packer refuses ("has no curve behind it"), and a
    /// vibrato generator's depth is read by `regen_bindings`, which would write the curve back on
    /// the next origin change. Each goes to what its panel reads as "none", so the panel says what
    /// plays. The waveform does not take pitch and cutoff with it: player3 walks a pitch program
    /// under a note with no waveform program like any other (`wave::wave_values`).
    pub fn clear_lane(&mut self, instr: usize, slot: usize) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS {
            return Err(format!("no slot {slot} on instrument {instr:02X}"));
        }
        if let Some(why) = self.clear_refusal(instr, slot) {
            return Err(why);
        }
        self.instr_lanes[instr][slot] = 0;
        let b = instr * 19;
        match slot {
            2 => {
                self.instruments[b + 15] &= !0x10;
                self.instr_pw12[instr][2] = 0;
            }
            3 => {
                self.instruments[b + 15] &= !0x20;
                self.instr_sweepgen[instr][3] = 0;
                // a latch is refused under the generator whatever the rate
                self.instr_sweepgen[instr][4] &= !SWEEP_GEN;
            }
            VIB_SLOT if self.instr_vibgen[instr][4] & VIBGEN_ON != 0 => self.instr_vibgen[instr][1] = 0,
            _ => {}
        }
        Ok(())
    }

    /// Why `clear_lane` would leave a song the packer refuses, or None. Only a wave re-point
    /// (`CMD_RPT` kind 1) can be stranded: the packer finds its program through an instrument
    /// carrying the lane, and its pitch half through that instrument's pitch slot. The pulse and
    /// filter kinds and `CMD_VIBRATO` name their lane directly, and a Clear
    /// leaves the lane in the pool.
    pub fn clear_refusal(&self, instr: usize, slot: usize) -> Option<String> {
        if instr >= NUM_INSTRUMENTS || !matches!(slot, 0 | 1) {
            return None;
        }
        let w = self.instr_lanes[instr][1];
        if w == 0 || !self.wave_repoint_targets().contains(&(w as usize)) {
            return None;
        }
        let others: Vec<usize> = (0..NUM_INSTRUMENTS).filter(|&k| k != instr && self.instr_lanes[k][1] == w).collect();
        if slot == 1 && others.is_empty() {
            return Some("a wave re-point in the song jumps to this program, and this is the only instrument \
                         that has it".into());
        }
        if slot == 0 && self.instr_lanes[instr][0] != 0 && others.iter().any(|&k| self.instr_lanes[k][0] != 0) {
            return Some("a wave re-point jumps into this instrument's waveform program beside a pitch program, \
                         and clearing this one would leave it guessing which to play".into());
        }
        None
    }

    /// Remove refuses what Clear refuses on the waveform slot, the last carrier of a program a wave
    /// re-point jumps to. Only that: the instrument leaves whole, so it leaves no pitch partner
    /// behind to guess between. The list's "unused" wash counts only notes, so it marks such a
    /// carrier, and a removal it invites would leave the packer refusing the song.
    pub fn remove_refusal(&self, instr: usize) -> Option<String> {
        self.clear_refusal(instr, 1).map(|_| {
            "a wave re-point in the song jumps to its waveform program, and no other instrument has it".into()
        })
    }

    /// Instrument `i` as a value that can leave the song (`InstrData`), or None past the list.
    pub fn instr_data(&self, i: usize) -> Option<InstrData> {
        if i >= NUM_INSTRUMENTS || i >= self.names.len() {
            return None;
        }
        let lanes = (0..LANE_SLOTS).map(|s| {
            let li = self.instr_lanes[i][s] as usize;
            // index 0 and an empty lane are both "no program"
            self.lanes.get(li).filter(|l| li != 0 && !(l.data.is_empty() && l.rows.is_empty())).cloned()
        }).collect();
        Some(InstrData {
            name: self.names[i].clone(),
            record: self.instruments[i * 19..i * 19 + 19].to_vec(),
            glide: self.instr_glide[i],
            pw12: self.instr_pw12[i],
            gt: self.instr_gt[i],
            fw: self.instr_fw[i],
            vibrato: self.instr_vibrato[i],
            vibgen: self.instr_vibgen[i],
            sweepgen: self.instr_sweepgen[i],
            rates: self.instr_rates[i],
            drum: self.instr_drum[i],
            lanes,
        })
    }

    /// Why `put_instr` would not put `d` over instrument `i`, or None.
    pub fn put_refusal(&self, i: usize, d: &InstrData) -> Option<String> {
        if i >= NUM_INSTRUMENTS {
            return Some(format!("a song holds {NUM_INSTRUMENTS} instruments"));
        }
        if i > self.names.len() {
            return Some(format!("instrument {i:02X} is past the end of the list"));
        }
        if let Some(why) = d.refusal() {
            return Some(why);
        }
        if self.lanes.len() + d.lanes.iter().flatten().count() > u16::MAX as usize {
            return Some("the song's program pool is full".into());
        }
        // it replaces the instrument whole, as a removal takes it out
        (i < self.names.len()).then(|| self.remove_refusal(i)).flatten()
    }

    /// Paste and Load, GoatTracker's way: put `d` over instrument `i`, or after
    /// the last at `i == names.len()`, replacing everything the slot held, so every note playing it
    /// plays the new sound. Its programs come in as private copies -- editing it reaches no other
    /// instrument, and the instruments sharing the slot's old programs keep them -- and a curve
    /// whose name the song already uses takes a fresh one, so the gallery never lists two curves
    /// under one name. A generated vibrato or sweep is generated again for this song's origin, as
    /// an origin change does (`regen_bindings`). Nothing changes on a refusal (`put_refusal`).
    pub fn put_instr(&mut self, i: usize, d: &InstrData) -> Result<(), String> {
        if let Some(why) = self.put_refusal(i, d) {
            return Err(why);
        }
        let mut refs = [0u16; LANE_SLOTS];
        for (s, l) in d.lanes.iter().enumerate() {
            let Some(l) = l else { continue };
            let l = self.lane_in(s, l);
            refs[s] = self.lanes.len() as u16;
            self.lanes.push(l);
        }
        if i == self.names.len() {
            self.names.push(String::new());
        }
        self.names[i] = d.name.clone();
        self.instruments[i * 19..i * 19 + 19].copy_from_slice(&d.record);
        self.instr_glide[i] = d.glide;
        self.instr_pw12[i] = d.pw12;
        self.instr_gt[i] = d.gt;
        self.instr_fw[i] = d.fw;
        self.instr_vibrato[i] = d.vibrato;
        self.instr_vibgen[i] = d.vibgen;
        self.instr_sweepgen[i] = d.sweepgen;
        self.instr_rates[i] = d.rates;
        self.instr_drum[i] = d.drum;
        self.instr_lanes[i] = refs;
        let (compat, gt) = (crate::pack3::compat_for_song(self), crate::pack3::width_runs_on_for_song(self));
        self.regen_instr(i, compat, gt);
        if d.rates != [0; 5] {
            self.rates_take_instruments();
        }
        Ok(())
    }

    /// Delete: the curve leaves the song. Every slot playing it is cleared as
    /// `clear_lane` clears one, and the pool entry is emptied in place rather than removed, so no
    /// other index moves under the instruments and commands that name one.
    pub fn delete_curve(&mut self, lane: usize) -> Result<(), String> {
        if let Some(why) = self.delete_refusal(lane) {
            return Err(why);
        }
        for i in 0..NUM_INSTRUMENTS {
            for s in 0..LANE_SLOTS {
                if self.instr_lanes[i][s] as usize == lane {
                    self.clear_lane(i, s)?;
                }
            }
        }
        self.lanes[lane] = Lane::default();
        Ok(())
    }

    /// Why `delete_curve` cannot take this curve out of the song, or None: it is not a curve, or
    /// a command names it -- a re-point or a `CMD_VIBRATO`, which the packer would then refuse and
    /// which the composer put there on purpose.
    pub fn delete_refusal(&self, lane: usize) -> Option<String> {
        if lane == 0 || self.lanes.get(lane).map_or(true, |l| l.rows.is_empty()) {
            return Some("not a curve".into());
        }
        let clips = self.cmds.iter().flat_map(|c| c.chunks_exact(3)).map(|c| (c[0], c[1], c[2]));
        let seats = self.automation.iter().flatten().map(|e| (e[2], e[3], e[4]));
        let n = clips.chain(seats)
            .filter(|&(op, p1, p2)| (op == crate::cmds::RPT && p2 as usize == lane)
                                    || (op == crate::cmds::VIBRATO && p1 as usize == lane))
            .count();
        if n > 0 {
            return Some(format!("{n} Re-point or Vibrato curve command(s) in the song jump to this curve; \
                                 take them out to delete it"));
        }
        (0..NUM_INSTRUMENTS).flat_map(|i| (0..LANE_SLOTS).map(move |s| (i, s)))
            .filter(|&(i, s)| self.instr_lanes[i][s] as usize == lane)
            .find_map(|(i, s)| self.clear_refusal(i, s))
    }

    // Every command the song holds, as (op, p1, p2): each pattern's, a leftover one's included, and
    // every automation seat's.
    fn all_commands(&self) -> impl Iterator<Item = (u8, u8, u8)> + '_ {
        let clips = self.cmds.iter().flat_map(|c| c.chunks_exact(3)).map(|c| (c[0], c[1], c[2]));
        clips.chain(self.automation.iter().flatten().map(|e| (e[2], e[3], e[4])))
    }

    /// The pool lanes nothing keeps: no slot of any instrument, no RPT, Vibrato curve or ARP, and
    /// no name in the chord library (a named arpeggio, `arp_programs`). Lane 0 is "no lane" and
    /// always stays. A use counts wherever it is written, a leftover pattern included, so taking
    /// those out first (`clean_patterns`) can leave more lanes unused.
    pub fn unused_lanes(&self) -> Vec<usize> {
        let mut used = vec![false; self.lanes.len()];
        let mut mark = |li: usize| if let Some(u) = used.get_mut(li) { *u = true };
        mark(0);
        for &li in self.instr_lanes.iter().flatten() {
            mark(li as usize);
        }
        for (op, p1, p2) in self.all_commands() {
            match op {
                crate::cmds::RPT => mark(p2 as usize),
                crate::cmds::VIBRATO | crate::cmds::ARP => mark(p1 as usize),
                _ => {}
            }
        }
        for (li, l) in self.lanes.iter().enumerate() {
            if l.kind as usize == ARP_SLOT && !l.name.is_empty() {
                mark(li);
            }
        }
        (0..used.len()).filter(|&li| !used[li]).collect()
    }

    /// Take the unused lanes out (`unused_lanes`) and close the pool up, renumbering every slot,
    /// RPT, Vibrato curve and ARP -- which name a lane by one byte, so this is what gives the
    /// first 255 back. Returns where each old lane went, None for one taken out.
    pub fn clean_lanes(&mut self) -> Vec<Option<u16>> {
        let gone = self.unused_lanes();
        let mut next = 0u16;
        let map: Vec<Option<u16>> = (0..self.lanes.len()).map(|li| {
            gone.binary_search(&li).is_err().then(|| {
                next += 1;
                next - 1
            })
        }).collect();
        if gone.is_empty() {
            return map;
        }
        retain_at(&mut self.lanes, |li| map[li].is_some());
        // a slot naming a lane past the pool names none, here as everywhere a lane is looked up
        let to = |li: usize| map.get(li).copied().flatten().unwrap_or(0);
        for r in self.instr_lanes.iter_mut().flatten() {
            *r = to(*r as usize);
        }
        let fix = |c: &mut [u8]| match c[0] {
            crate::cmds::RPT => c[2] = to(c[2] as usize) as u8,
            crate::cmds::VIBRATO | crate::cmds::ARP => c[1] = to(c[1] as usize) as u8,
            _ => {}
        };
        for c in self.cmds.iter_mut().flat_map(|c| c.chunks_exact_mut(3)) {
            fix(c);
        }
        for e in self.automation.iter_mut().flatten() {
            fix(&mut e[2..5]);
        }
        map
    }

    /// The instruments no note names, in any pattern, that a removal would take: `remove_refusal`
    /// keeps the last one holding a program a wave re-point jumps to.
    pub fn unplayed_instruments(&self) -> Vec<usize> {
        let mut named = [false; NUM_INSTRUMENTS];
        for st in self.pool.iter().flat_map(|p| p.chunks_exact(4)) {
            if (1..=0x5f).contains(&st[0]) {
                if let Some(n) = named.get_mut(st[2] as usize) {
                    *n = true;
                }
            }
        }
        // `remove_refusal` asks only of a waveform program a re-point jumps to, and its set is
        // built once here rather than once an instrument
        let jumped = self.wave_repoint_targets();
        (0..self.names.len().min(NUM_INSTRUMENTS))
            .filter(|&i| !named[i] && (!jumped.contains(&(self.instr_lanes[i][1] as usize)) || self.remove_refusal(i).is_none()))
            .collect()
    }

    /// Remove the instruments `which` names (`remove_instrument`), the highest first, so every
    /// index still names the instrument it was given for -- each asked `remove_refusal` again as
    /// it goes, since two holding one re-pointed program pass it alone and not together. Returns
    /// those removed, the highest first.
    pub fn remove_instruments(&mut self, which: &[usize]) -> Vec<usize> {
        let mut w = which.to_vec();
        w.sort_unstable_by(|a, b| b.cmp(a));
        w.dedup();
        w.retain(|&i| i < self.names.len() && self.remove_refusal(i).is_none() && {
            self.remove_instrument(i);
            true
        });
        w
    }

    /// The instruments in name order, as the number each one has now: A to Z without case, a run
    /// of digits read as the number it spells ("Bass 2" before "Bass 10"), the unnamed after the
    /// named, and instruments named alike in the order they stand.
    pub fn name_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.names.len().min(NUM_INSTRUMENTS)).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (self.names[a].trim(), self.names[b].trim());
            x.is_empty().cmp(&y.is_empty()).then_with(|| name_cmp(x, y))
        });
        order
    }

    /// Number the instruments in name order (`name_order`). Every per-slot array moves with its
    /// instrument and every note keeps the instrument it plays. Returns where each instrument
    /// went, by its old number.
    pub fn sort_instruments_by_name(&mut self) -> Vec<usize> {
        fn permute<T: Copy, const N: usize>(a: &mut [T; N], order: &[usize]) {
            let was = *a;
            for (new, &old) in order.iter().enumerate() {
                a[new] = was[old];
            }
        }
        let order = self.name_order();
        let mut map: Vec<usize> = (0..order.len()).collect();
        for (new, &old) in order.iter().enumerate() {
            map[old] = new;
        }
        let was = self.instruments;
        for (new, &old) in order.iter().enumerate() {
            self.instruments[new * 19..new * 19 + 19].copy_from_slice(&was[old * 19..old * 19 + 19]);
        }
        permute(&mut self.instr_lanes, &order);
        permute(&mut self.instr_gt, &order);
        permute(&mut self.instr_fw, &order);
        permute(&mut self.instr_vibrato, &order);
        permute(&mut self.instr_vibgen, &order);
        permute(&mut self.instr_sweepgen, &order);
        permute(&mut self.instr_rates, &order);
        permute(&mut self.instr_drum, &order);
        permute(&mut self.instr_glide, &order);
        permute(&mut self.instr_pw12, &order);
        let names = std::mem::take(&mut self.names);
        self.names = order.iter().map(|&old| names[old].clone()).collect();
        for st in self.pool.iter_mut().flat_map(|p| p.chunks_exact_mut(4)) {
            // a note's instrument, and one typed on a step with no note; an empty step's 0 is no
            // instrument's
            if (1..=0x5f).contains(&st[0]) || st[2] != 0 {
                if let Some(&new) = map.get(st[2] as usize) {
                    st[2] = new as u8;
                }
            }
        }
        map
    }

    /// The patterns neither the timeline nor the clip list has, which a merge, a delete or a copy
    /// leaves behind: nothing plays or shows them, and each counts against the 256 a clip names.
    pub fn leftover_patterns(&self) -> Vec<usize> {
        let mut live = vec![false; self.pool.len()];
        for c in self.arrangement.iter().flatten().chain(&self.kept) {
            if let Some(l) = live.get_mut(c.seq as usize) {
                *l = true;
            }
        }
        (0..live.len()).filter(|&k| !live[k]).collect()
    }

    /// Take the leftover patterns out (`leftover_patterns`), but those `keep` names -- what a clip
    /// clipboard holds -- and close the pool up, renumbering every clip. Returns where each old
    /// pattern went, None for one taken out.
    pub fn clean_patterns(&mut self, keep: &[u8]) -> Vec<Option<u8>> {
        let gone: Vec<usize> = self.leftover_patterns().into_iter().filter(|&k| !keep.contains(&(k as u8))).collect();
        let mut next = 0u8;
        let map: Vec<Option<u8>> = (0..self.pool.len()).map(|k| {
            gone.binary_search(&k).is_err().then(|| {
                next = next.wrapping_add(1);
                next.wrapping_sub(1)
            })
        }).collect();
        if gone.is_empty() {
            return map;
        }
        let kept = |k: usize| map.get(k).map_or(true, |m| m.is_some());
        retain_at(&mut self.pool, kept);
        retain_at(&mut self.cmds, kept);
        retain_at(&mut self.played, kept);
        for c in self.arrangement.iter_mut().flatten().chain(self.kept.iter_mut()) {
            if let Some(&Some(n)) = map.get(c.seq as usize) {
                c.seq = n;
            }
        }
        map
    }

    /// The clip patterns in the order of their names in the clip list (`listed_clips`): A to Z, a
    /// number in a name read as a number, then the unnamed, then what no clip plays or keeps; ties
    /// as they are numbered now.
    pub fn pattern_name_order(&self) -> Vec<usize> {
        let mut names: Vec<Option<&str>> = vec![None; self.pool.len()];
        for l in self.listed_clips() {
            if let (Some(n), Some(c)) = (names.get_mut(l.seq as usize), self.listed(l.at)) {
                *n = Some(c.name.trim());
            }
        }
        let mut order: Vec<usize> = (0..self.pool.len()).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (names[a], names[b]);
            x.is_none().cmp(&y.is_none())
                .then_with(|| x.is_some_and(str::is_empty).cmp(&y.is_some_and(str::is_empty)))
                .then_with(|| name_cmp(x.unwrap_or(""), y.unwrap_or("")))
        });
        order
    }

    /// The clip patterns in the order the timeline first plays them: by where each is first placed,
    /// the earliest, the lowest voice of two that start together; then those kept off the timeline,
    /// then what no clip plays or keeps; ties as they are numbered now.
    pub fn pattern_timeline_order(&self) -> Vec<usize> {
        let mut first = vec![(2u8, 0u32, 0usize); self.pool.len()];
        for (v, a) in self.arrangement.iter().enumerate() {
            for c in a {
                if let Some(f) = first.get_mut(c.seq as usize) {
                    *f = (*f).min((0, c.start, v));
                }
            }
        }
        for c in &self.kept {
            if let Some(f) = first.get_mut(c.seq as usize) {
                *f = (*f).min((1, 0, 0));
            }
        }
        let mut order: Vec<usize> = (0..self.pool.len()).collect();
        order.sort_by_key(|&k| first[k]);
        order
    }

    /// Number the clip patterns as `order` has them -- each old number once, the first taking 0 --
    /// every clip following its pattern, so the song plays as it did. Returns where each pattern
    /// went, by its old number.
    pub fn renumber_patterns(&mut self, order: &[usize]) -> Vec<u8> {
        let mut map = vec![0u8; self.pool.len()];
        for (new, &old) in order.iter().enumerate() {
            map[old] = new as u8;
        }
        let (pool, cmds) = (std::mem::take(&mut self.pool), std::mem::take(&mut self.cmds));
        self.pool = order.iter().map(|&o| pool[o].clone()).collect();
        self.cmds = order.iter().map(|&o| cmds.get(o).cloned().unwrap_or_default()).collect();
        let played = std::mem::take(&mut self.played);
        self.played = order.iter().map(|&o| played.get(o).cloned().flatten()).collect();
        while self.played.last().is_some_and(Option::is_none) {
            self.played.pop();
        }
        for c in self.arrangement.iter_mut().flatten().chain(self.kept.iter_mut()) {
            if let Some(&n) = map.get(c.seq as usize) {
                c.seq = n;
            }
        }
        map
    }

    /// The speed-table entries no glide step and no FX names (`speed_users`), 0-based.
    pub fn unused_speeds(&self) -> Vec<usize> {
        self.speed_users().iter().enumerate().filter(|(_, u)| u[0] + u[1] == 0).map(|(k, _)| k).collect()
    }

    /// Take the unused speed-table entries out and close the table up, renumbering every glide
    /// step and FX that names one. Returns how many went.
    pub fn clean_speeds(&mut self) -> usize {
        let gone = self.unused_speeds();
        if gone.is_empty() {
            return 0;
        }
        // by the 1-based number every name of an entry is
        let mut next = 0usize;
        let map: Vec<usize> = (0..=self.speeds.len()).map(|n| match n {
            0 => 0,
            n if gone.binary_search(&(n - 1)).is_ok() => 0,
            _ => {
                next += 1;
                next
            }
        }).collect();
        let to = |b: u8| match map.get(b as usize) {
            Some(&n) if n != 0 => n as u8,
            _ => b,
        };
        retain_at(&mut self.speeds, |k| gone.binary_search(&k).is_err());
        for st in self.pool.iter_mut().flat_map(|p| p.chunks_exact_mut(4)) {
            if st[1] & 0x30 == 0x30 {
                st[3] = to(st[3]);
            }
        }
        for c in self.cmds.iter_mut().flat_map(|c| c.chunks_exact_mut(3)) {
            if c[0] == crate::cmds::FX {
                c[2] = to(c[2]);
            }
        }
        for e in self.automation.iter_mut().flatten() {
            if e[2] == crate::cmds::FX {
                e[4] = to(e[4]);
            }
        }
        gone.len()
    }

    // Fold the legacy `$7f` arp escape (play the song-wide `constant` note) into the per-step fixed
    // model: each `$7f` in a pitch lane becomes a fixed step whose note is that constant. Frame-
    // identical (the engine plays the same absolute note either way, since `constant` == the value
    // `$7f` resolved to), and it removes the confusing second "fixed" concept -- every fixed pitch
    // step reads through one mechanism (the lock row + note name), never a bare "FIX".
    pub fn bake_legacy_arp_fixed(&mut self) {
        let note = self.params.constant.min(95);
        let pitch: std::collections::HashSet<u16> = self.instr_lanes.iter().map(|r| r[0]).collect();
        for li in pitch {
            let l = &mut self.lanes[li as usize];
            if l.data.iter().any(|&b| b == 0x7f) {
                if l.fixed.len() != l.data.len() {
                    l.fixed = vec![0u8; l.data.len()];
                }
                for i in 0..l.data.len() {
                    if l.data[i] == 0x7f {
                        l.data[i] = note;
                        l.fixed[i] = 1;
                    }
                }
            }
        }
    }

    // Toggle a pitch step between offset and fixed (absolute-note) mode. On switching to fixed the
    // step's value becomes a note index (defaults to `note`, e.g. the resolved pitch); switching
    // back to offset zeroes it (unison). Reaches every instrument on the lane. Slot 0 only.
    pub fn set_step_fixed(&mut self, instr: usize, slot: usize, step: usize, fixed: bool, note: u8) {
        if slot != 0 {
            return;
        }
        let ri = self.lane_target(instr, slot);
        let n = self.lanes[ri].data.len();
        if step >= n {
            return;
        }
        let l = &mut self.lanes[ri];
        if l.fixed.len() != n {
            l.fixed = vec![0u8; n];
        }
        // bit 0 alone: an imported step keeps its mark (`Lane::fixed`)
        l.fixed[step] = (l.fixed[step] & !1) | fixed as u8;
        l.data[step] = if fixed { note.min(95) } else { 0 };
    }

    // Arm / disarm the cutoff lane's per-row filter control (the "+ filter control" affordance).
    // Structural on purpose: whether the array exists is what the packer tests
    // (`Lane::filter_control_armed`), so arming it changes whether the walk writes $d417/$d418 at
    // all. One entry a step on a table, one a row on a curve -- the packer's own test for both
    // (`curve.rs`).
    // Armed rows start at low pass, resonance 0. A 0 there, no pass band, is a routed voice made
    // silent: the one outcome nobody arms a filter control for.
    pub fn set_lane_ctl_armed(&mut self, instr: usize, slot: usize, armed: bool) {
        if slot != 3 {
            return;
        }
        let ri = self.lane_target(instr, slot);
        let l = &mut self.lanes[ri];
        let n = if l.rows.is_empty() { l.data.len() } else { l.rows.len() };
        l.ctl = if armed && n != 0 { vec![FILTER_LOW_PASS; n] } else { Vec::new() };
    }

    /// The `mask` bits of the control byte of rows `from..to` set to `value`'s, each row keeping its
    /// other bits: a curve's pass band (mask 7) or resonance (mask $f0) for a span of it
    /// (`curve_ctl_span`) or for the whole program (`0..usize::MAX`), where a table sets them step
    /// by step. Reaches every instrument on the lane. No-op on an unarmed program, which has no
    /// control to set.
    pub fn set_lane_ctl_bits(&mut self, instr: usize, slot: usize, from: usize, to: usize, mask: u8, value: u8) {
        let Some(&refs) = self.instr_lanes.get(instr) else { return };
        match self.lanes.get_mut(refs[slot] as usize) {
            Some(l) if slot == 3 && l.filter_control_armed() => {
                let to = to.min(l.ctl.len());
                for c in l.ctl.get_mut(from.min(to)..to).into_iter().flatten() {
                    *c = (*c & !mask) | (value & mask);
                }
            }
            _ => {}
        }
    }

    // One step of that control byte: (resonance << 4) | passband bits (1 LP, 2 BP, 4 HP, as
    // $d418 bits 4-6). Reaches every instrument on the lane. No-op on an unarmed lane --
    // the UI arms first, so a stray drag cannot grow the array.
    pub fn set_lane_ctl(&mut self, instr: usize, slot: usize, step: usize, value: u8) {
        if slot != 3 {
            return;
        }
        let ri = self.lane_target(instr, slot);
        let n = self.lanes[ri].data.len();
        let l = &mut self.lanes[ri];
        if l.ctl.len() != n || step >= n {
            return;
        }
        l.ctl[step] = value;
    }

    // Add a program to an empty lane (the "+" affordance): seed `len` blank steps + set the engine
    // read-flag for pulse/cutoff. Pitch and cutoff only run when the instrument has a waveform
    // program (the engine gates them on wave_end != 0), so adding either auto-adds a default wave
    // program if none exists -- something for the pitch/cutoff to actually apply to (the resize
    // cascade above is the inverse). Pulse is independent of the waveform.
    //
    // A pitch program gets its note-init cell as a cell of its own in front of the `len` steps,
    // with the loop on the first step. Nothing reads that cell (`encode_wave` emits rows for frames
    // 1..) and the lane view hides it, so the steps a composer sees are the ones walked, in order.
    // Seeded as `len` cells looping back to their own first one, that first cell would be drawn
    // while the loop returned to it -- and walked last, from lap 2 -- and would vanish from the
    // grid, with no explanation, the moment the loop start was dragged off it.
    pub fn add_program(&mut self, instr: usize, slot: usize, len: usize) {
        if instr >= NUM_INSTRUMENTS || slot >= LANE_SLOTS { return; }
        let fresh = self.lane_empty(instr, slot);
        if slot == 0 {
            self.resize_lane(instr, slot, len + 1);
            self.set_lane_loop(instr, slot, 0, 1, len);
        } else {
            self.resize_lane(instr, slot, len);
        }
        let b = instr * 19;
        match slot {
            // A new waveform program sounds: a table of zeros is no waveform and no gate.
            1 if fresh => {
                let li = self.instr_lanes[instr][1] as usize;
                self.lanes[li].data.fill(0x11);
            }
            2 => self.instruments[b + 15] |= 0x10, // PULSEWAVE_ON
            3 => {
                self.instruments[b + 15] |= 0x20; // FILTERWAVE_ON
                let li = self.instr_lanes[instr][3] as usize;
                if fresh {
                    self.lanes[li].data.fill(FILTER_TABLE_CUTOFF);
                }
                self.seed_filter_control(li);
            }
            _ => {}
        }
        if (slot == 0 || slot == 3) && self.lane_empty(instr, 1) {
            self.resize_lane(instr, 1, len);
            // Seed an audible default, triangle + gate: a triangle needs no pulse width, so it
            // sounds whatever the instrument's Start holds. (Record byte 2 is the table loop-restart
            // index, not a base waveform.)
            let wf = 0x11;
            let wr = self.instr_lanes[instr][1] as usize;
            for x in self.lanes[wr].data.iter_mut() {
                *x = wf;
            }
        }
    }

    /// Learn chord: `instr`'s Pitch program -- or its Arp program -- becomes
    /// `offs`, the semitones from a chord's first key to each key in the order they were pressed,
    /// looping over all of them, whatever the lane held before. On the Pitch lane the note-init cell
    /// stands in front, as `add_program` puts it, so the first offset is what frame 1 plays; the Arp
    /// lane has no such cell, its walk counting its first step from frame 1 -- a whole step, or a
    /// frame less under 1st Frame Arp's SidFactory2 rule, which at speed 0 hears it from lap 2 only
    /// (`params.arp_first`). An empty slot takes a program first, and the Pitch lane a waveform
    /// with it; the speed stays the lane's and every step is relative. A Pitch program that
    /// accumulates climbs a lap at a time rather than repeating the chord, so learning one switches
    /// that off.
    pub fn learn_chord(&mut self, instr: usize, slot: usize, offs: &[i8]) {
        if instr >= NUM_INSTRUMENTS || !(slot == 0 || slot == ARP_SLOT) || offs.is_empty() {
            return;
        }
        if self.lane_empty(instr, slot) {
            self.add_program(instr, slot, 1);
        }
        let ri = self.lane_target(instr, slot);
        let lead = usize::from(slot == 0);
        let n = offs.len().min(255 - lead);
        let l = &mut self.lanes[ri];
        // -64..+63, the grid's range: a relative row keeps 7 bits, and +127 would be the Arp
        // pool's jump marker
        l.data = std::iter::repeat(0).take(lead).chain(offs[..n].iter().map(|&o| o.clamp(-64, 63) as u8)).collect();
        l.fixed.clear();
        l.start = 0;
        l.repeat = lead as u8;
        l.end = (lead + n - 1) as u8;
        l.len = (lead + n) as u8;
        if slot == 0 {
            self.instruments[instr * 19 + 3] |= 1; // byte 3 bit 0 set: no old_note latch
        }
    }

    /// Seed a curve program on instr/slot: rows, not a per-step table. The sibling of
    /// `add_program`, and it exists as its own entry point because a curve is a different kind of
    /// lane rather than a differently-shaped one -- `data` cannot describe it (`Lane::rows`), and
    /// the packer lowers the two by different paths.
    ///
    /// Only where the player has a curve walker: the pulse, the vibrato and the cutoff. Offering
    /// it anywhere else would author rows that the player ignores and the exporter faithfully
    /// packs, a dead code path.
    ///
    /// The default has to be audible: a flat curve is indistinguishable from no curve at all and
    /// reads as a broken button. So all three
    /// defaults are the plain symmetric shape their destination is usually asked for -- a PWM
    /// sweep around mid-width, a gentle triangle vibrato of about a fifth of a semitone at note
    /// 48 (480 units peak-to-peak is 1.92 semitones there), and a slow cutoff sweep of +/-96
    /// steps, the shape a long cutoff table usually spells one byte a frame.
    ///
    /// A cutoff curve's Set is player3's `$00 v`, the whole cutoff byte, and holds 12 bits of the
    /// accumulator (`CurveDomain::set_acc`).
    pub fn add_curve_program(&mut self, instr: usize, slot: usize) {
        let Some(li) = self.new_curve(slot) else { return };
        self.assign_curve(instr, slot, li);
    }

    /// A fresh curve in the pool, referenced by nobody, with the seed program its kind opens
    /// with. The library's create: `add_curve_program` is this plus an assignment, so a curve
    /// made from an instrument slot and one made from the library are the same object.
    ///
    /// Always a new pool entry, never an overwrite of whatever the slot pointed at. Every
    /// unprogrammed slot in a song shares one empty lane (`build_pool` keys them together), so
    /// seeding in place would hand a curve to every silent instrument at once.
    pub fn new_curve(&mut self, kind: usize) -> Option<usize> {
        if !matches!(kind, 2 | 3 | VIB_SLOT) || self.lanes.len() >= u16::MAX as usize { return None }
        let rows = Self::curve_seed(kind);
        let n = rows.len();
        let name = self.fresh_curve_name(kind);
        self.lanes.push(Lane { start: 0, end: (n - 1) as u8, repeat: 0, speed: 0, len: n as u8,
                               rows, name, kind: kind as u8, ..Lane::default() });
        let li = self.lanes.len() - 1;
        if kind == 3 {
            self.seed_filter_control(li);
        }
        Some(li)
    }

    /// Whether a filter program's own routing reaches the chip in this song: the song's filter
    /// rule as the packer resolves it (`pack3::filter_rule_of`).
    pub fn filter_programs_route(&self) -> bool {
        let (law, family) = crate::pack3::filter_rule_of(self);
        crate::pack3::program_routes(law, family)
    }

    /// A new filter program's control, where its own routing is what reaches the chip: low pass
    /// at resonance 0 on every row, routed to V1, the default play-along
    /// voice -- heard the moment it exists, and V1/V2/V3 move it. Bare, a program there writes no
    /// routing and no pass band at all, so its V1/V2/V3 would reach nothing, a curve could never
    /// get them, and a voice routed with no pass band is silent. Where the song's routing stands,
    /// the program stays bare: its control would set the song's resonance and pass
    /// band every time it starts.
    fn seed_filter_control(&mut self, li: usize) {
        if !self.filter_programs_route() { return }
        let l = &mut self.lanes[li];
        let n = if l.rows.is_empty() { l.data.len() } else { l.rows.len() };
        if n == 0 { return }
        l.ctl = vec![FILTER_LOW_PASS; n];
        l.routing = (l.routing & 0x08) | 0x01;   // bit 3, the external input, stays the importer's
    }

    /// The program a new curve of each kind opens with. Never flat: a flat curve is
    /// indistinguishable from no curve and reads as a broken button.
    fn curve_seed(kind: usize) -> Vec<CurveRow> {
        match kind {
            2 => vec![CurveRow::Set(0x800), CurveRow::Ramp { d: 0x40, n: 16 },
                      CurveRow::Ramp { d: -0x40, n: 16 }],
            // Up then down by the same amount, so the loop returns to the cutoff it entered at.
            // 512 accumulator units is 2 cutoff steps a frame, a typical table sweep's rate.
            3 => vec![CurveRow::Ramp { d: 512, n: 48 }, CurveRow::Ramp { d: -512, n: 48 }],
            // Starts and ends at 0 so the loop is seamless and the note is not detuned on entry.
            _ => vec![CurveRow::Ramp { d: 24, n: 2 }, CurveRow::Ramp { d: -24, n: 4 },
                      CurveRow::Ramp { d: 24, n: 2 }],
        }
    }

    /// What a curve of this kind is called, and what an unnamed one is displayed as. Imported
    /// curves carry no name, and generating one for each at load
    /// would rewrite every song file, so the fallback is derived rather than stored.
    pub fn curve_kind_name(kind: u8) -> &'static str {
        match kind as usize { 2 => "Pulse", 3 => "Cutoff", VIB_SLOT => "Vibrato", _ => "Curve" }
    }

    pub fn curve_label(&self, lane: usize) -> String {
        match self.lanes.get(lane) {
            Some(l) if !l.name.is_empty() => l.name.clone(),
            Some(l) => format!("{} {}", Self::curve_kind_name(l.kind), lane),
            None => String::new(),
        }
    }

    /// Program `l`, from outside the song, as it comes into slot `s`'s use here: a curve's window
    /// its rows, a table's length its loop's where it has none, and a name the song's curves or
    /// arpeggios already have made fresh or taken off, so the gallery never lists two under one.
    pub(crate) fn lane_in(&self, s: usize, l: &Lane) -> Lane {
        let mut l = l.clone();
        if !l.rows.is_empty() {
            let n = l.rows.len();
            (l.start, l.end, l.len, l.kind) = (0, (n - 1) as u8, n as u8, s as u8);
            if !l.name.is_empty() && self.lanes.iter().any(|x| x.name == l.name) {
                l.name = self.fresh_curve_name(s);
            }
        } else if l.len == 0 {
            l.len = l.end.saturating_sub(l.start.min(l.repeat)).saturating_add(1);
        }
        // a named arpeggio whose name the song already has comes in unnamed, as a Clone does
        if s == ARP_SLOT && !l.name.is_empty() && self.lanes.iter().any(|x| x.name == l.name) {
            l.name.clear();
        }
        l
    }

    fn fresh_curve_name(&self, kind: usize) -> String {
        let stem = Self::curve_kind_name(kind as u8);
        // Counts named curves only: an unnamed one displays as "Pulse <pool index>", which is a
        // different namespace and cannot collide with "Pulse 1".
        (1..).map(|n| format!("{stem} {n}"))
            .find(|c| !self.lanes.iter().any(|l| l.name == *c))
            .unwrap_or_default()
    }

    /// Point one instrument slot at an existing pool curve. The instrument's own arming flags go
    /// with it -- a curve nothing reads is the same as no curve.
    pub fn assign_curve(&mut self, instr: usize, slot: usize, lane: usize) -> bool {
        if instr >= NUM_INSTRUMENTS || !matches!(slot, 2 | 3 | VIB_SLOT) { return false }
        // Kind is the accumulator the curve is read on (CurveDomain), not a label: a vibrato
        // curve's -32 step reads as $ffe0 on the pulse slot's 12-bit axis. Refuse the mismatch
        // rather than draw a shape nobody authored. Kind 0 is a curve whose kind is not yet known
        // (an older file's, or an orphan no slot ever named); the first assignment stamps it.
        match self.lanes.get(lane) {
            Some(l) if l.rows.is_empty() => return false,
            Some(l) if l.kind != 0 && l.kind as usize != slot => return false,
            Some(_) => {}
            None => return false,
        }
        self.lanes[lane].kind = slot as u8;
        self.instr_lanes[instr][slot] = lane as u16;
        // A curve the composer picked is theirs, not the generator's: a knob must not overwrite it.
        self.hand_to_composer(instr, slot);
        // The pulse lane is only read when PULSEWAVE is armed and the cutoff lane when
        // FILTERWAVE is; the vibrato slot needs no flag at all (the packer selects the curve's
        // code path from the lane itself). Byte-15 bits 7 and 3 are
        // derived by the packer too -- never written here.
        match slot {
            2 => self.instruments[instr * 19 + 15] |= 0x10,
            3 => {
                self.instruments[instr * 19 + 15] |= 0x20;
                // The curve ramps from the instrument's cutoff start, so the start decides whether
                // the default is heard at all. $10 puts its sweep at $10-$70, where a low pass
                // takes a held pulse from 30% of its unfiltered brightness to 71% on the 8580
                // and 29%-79% on the 6581. A start of $80 would sweep $80-$e0, 74%-88% on the
                // 8580, and read as a filter that does nothing.
                if self.instruments[instr * 19 + 13] == 0 { self.instruments[instr * 19 + 13] = FILTER_CURVE_START; }
            }
            _ => {}
        }
        true
    }

    /// A copy of `lane` as its own pool entry, referenced by nobody. This is how a shared curve
    /// gets broken apart, since an edit does not fork it silently.
    pub fn duplicate_curve(&mut self, lane: usize) -> Option<usize> {
        if self.lanes.len() >= u16::MAX as usize { return None }
        let src = self.lanes.get(lane).filter(|l| !l.rows.is_empty())?.clone();
        let name = self.fresh_curve_name(src.kind as usize);
        self.lanes.push(Lane { name, ..src });
        Some(self.lanes.len() - 1)
    }

    /// Put one instrument slot on a private copy of the curve it currently plays, leaving the
    /// other users on the original. One operation rather than duplicate-then-assign, so it is one
    /// undo step -- half a fork (a copy nobody plays, or a slot pointing at nothing) is not a
    /// state the composer should be able to land on with a single Ctrl+Z.
    pub fn fork_curve(&mut self, instr: usize, slot: usize) -> Option<usize> {
        if instr >= NUM_INSTRUMENTS || !matches!(slot, 2 | 3 | VIB_SLOT) { return None }
        let li = self.duplicate_curve(self.instr_lanes[instr][slot] as usize)?;
        // a private copy of what the slot already plays is not a new choice of curve
        let mode = (self.instr_vibgen[instr][4], self.instr_sweepgen[instr]);
        let ok = self.assign_curve(instr, slot, li);
        (self.instr_vibgen[instr][4], self.instr_sweepgen[instr]) = mode;
        ok.then_some(li)
    }

    /// The composer took `slot`'s curve (drew on it, or picked one): its generator lets go, so no
    /// later knob turn overwrites it.
    fn hand_to_composer(&mut self, instr: usize, slot: usize) {
        match slot {
            // and the Vibrato lets go too, keeping its delay as `set_vib_source` does: it plays
            // instead of the curve, so a drawing under it would never be heard
            VIB_SLOT => {
                self.instr_vibgen[instr][4] &= !VIBGEN_ON;
                self.instr_vibrato[instr] = [0, 0, self.instr_vibrato[instr][2]];
            }
            2 => self.instr_sweepgen[instr][0] &= !SWEEP_GEN,
            3 => self.instr_sweepgen[instr][4] &= !SWEEP_GEN,
            _ => {}
        }
    }

    /// Write instrument `instr`'s vibrato curve from its generator knobs (`instr_vibgen`, through
    /// `vibgen_rows`) for the song's Vibrato centring, which is recorded in `VIBGEN_CENTRED`.
    /// Depth 0 leaves the slot with no rows.
    ///
    /// The curve is the generator's own: one another slot also names is left to its other users
    /// and the instrument gets a new one, so turning a knob never reshapes a second instrument's
    /// vibrato. The mode bit is not consulted -- the caller decides that a knob changed.
    pub fn vib_generate(&mut self, instr: usize) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS { return Err(format!("no instrument {instr:02X}")) }
        let g = self.instr_vibgen[instr];
        let centred = crate::pack3::vib_centre_for_song(self);
        let (rows, repeat) = vibgen_rows([g[0], g[1], g[2], g[3]], centred)?;
        self.instr_vibgen[instr][4] = (g[4] & !VIBGEN_CENTRED) | if centred { VIBGEN_CENTRED } else { 0 };
        self.write_generated_curve(instr, VIB_SLOT, rows, repeat)
    }

    /// Put a generator's rows in the instrument's `slot`. The lane is overwritten in place only when
    /// it is the generator's own -- named by no other slot and holding no table -- and otherwise
    /// the rows go in a new lane the slot is pointed at, so a generator never reshapes another
    /// instrument's program or writes over a table a composer drew. No rows and a slot that already
    /// plays nothing writes nothing at all.
    fn write_generated_curve(&mut self, instr: usize, slot: usize, rows: Vec<CurveRow>, repeat: usize) -> Result<(), String> {
        let li = self.instr_lanes[instr][slot] as usize;
        let shared = (0..NUM_INSTRUMENTS).any(|k| (0..LANE_SLOTS).any(|s| {
            (k, s) != (instr, slot) && self.instr_lanes[k][s] as usize == li
        }));
        // Never index 0, which is "no lane" to the packer, and which a Clear leaves a slot on
        // alone in a song whose empty slots `build_pool` keyed elsewhere.
        let (li, fresh) = if li != 0 && self.lanes.get(li).map_or(false, |l| l.data.is_empty()) && !shared {
            (li, false)
        } else if rows.is_empty() && self.lanes.get(li).map_or(false, |l| l.rows.is_empty() && l.data.is_empty()) {
            return Ok(());
        } else {
            if self.lanes.len() >= u16::MAX as usize { return Err("the lane pool is full".into()) }
            self.lanes.push(Lane::default());
            self.instr_lanes[instr][slot] = (self.lanes.len() - 1) as u16;
            (self.lanes.len() - 1, true)
        };
        self.lanes[li].rows = rows;
        self.lanes[li].kind = slot as u8;
        self.curve_renumber(li, repeat);
        // A generated cutoff sweep is a filter program like any other: new, it takes the seeded
        // control; regenerated, an armed one keeps it at the new row count -- one control for the
        // whole program, since the generator's rows are all one sweep.
        if slot == 3 {
            let n = self.lanes[li].rows.len();
            match self.lanes[li].ctl.first().copied() {
                _ if fresh => self.seed_filter_control(li),
                Some(c) => self.lanes[li].ctl = vec![c; n],
                None => {}
            }
        }
        Ok(())
    }

    /// Turn the generator's knobs [speed, depth, delay, ramp] and regenerate the curve for the
    /// song's binding. A setting no lane can hold is refused whole: the knobs stay where they were,
    /// so they never describe a curve the lane does not have.
    pub fn set_vibgen(&mut self, instr: usize, knobs: [u8; 4]) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS { return Err(format!("no instrument {instr:02X}")) }
        let was = self.instr_vibgen[instr];
        self.instr_vibgen[instr][..4].copy_from_slice(&knobs);
        let res = self.vib_generate(instr);
        if res.is_err() {
            self.instr_vibgen[instr] = was;
        }
        res
    }

    /// Who names each speed-table entry, as [glide steps, FX slide rows] per entry: a clip step
    /// with both glide bits set (its glide byte is the index) and a CMD_FX's p2 on a clip or an
    /// automation seat. A vibrato names none; `instr_glide` is not one either -- it
    /// is a raw rate the packer interns as its own (0, rate) pair.
    pub fn speed_users(&self) -> Vec<[usize; 2]> {
        let n = self.speeds.len();
        let mut u = vec![[0usize; 2]; n];
        let mut bump = |k: u8, which: usize| {
            if k >= 1 && k as usize <= n {
                u[k as usize - 1][which] += 1;
            }
        };
        for clip in self.pool.iter() {
            for st in clip.chunks_exact(4) {
                if st[1] & 0x30 == 0x30 {
                    bump(st[3], 0);
                }
            }
        }
        for seq in self.cmds.iter() {
            for c in seq.chunks_exact(3) {
                if c[0] == crate::cmds::FX {
                    bump(c[2], 1);
                }
            }
        }
        for e in self.automation.iter().flatten() {
            if e[2] == crate::cmds::FX {
                bump(e[4], 1);
            }
        }
        u
    }

    /// Set instrument `instr`'s Vibrato, [leg | follows << 7, depth, delay]. The values are the
    /// instrument's own, so there is nothing to share and nothing to fork. A leg outside 2..127
    /// is refused here, as
    /// the packer would refuse it; leg 0 is "none".
    pub fn set_instr_vibrato(&mut self, instr: usize, v: [u8; 3]) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS { return Err(format!("no instrument {instr:02X}")) }
        let leg = v[0] & 0x7f;
        if v[0] != 0 && leg < 2 {
            return Err(format!("a leg of {leg} frames (the Vibrato takes 2..127)"));
        }
        if v[2] > 127 {
            return Err(format!("a delay of {} frames (the Vibrato takes 0..127)", v[2]));
        }
        self.instr_vibrato[instr] = v;
        Ok(())
    }

    /// An instrument's vibrato source: 0 the generator, 1 its drawn curve, 2 the Vibrato
    /// (`instr_vibrato`), which the packer plays instead of the curve. Leaving the Vibrato keeps
    /// its delay alone; entering it with no leg gives one the song's rule can play -- 50 cents peak
    /// to peak over 16 frames, following the note, under either rule (leg 8, depth 88: a semitone
    /// >> 4 a frame), with the delay kept. Entering a generator whose knobs never turned starts it
    /// at the same vibrato read at A-4 (`VIBGEN_NEW`), with the delay kept, and writes its curve
    /// where the slot holds none. A drawn curve is never touched, and knobs that turned are kept.
    pub fn set_vib_source(&mut self, instr: usize, src: usize) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS { return Err(format!("no instrument {instr:02X}")) }
        if src == 2 {
            if self.instr_vibrato[instr][0] == 0 {
                let delay = self.instr_vibrato[instr][2];
                self.set_instr_vibrato(instr, [VIB_NEW[0], VIB_NEW[1], delay])?;
            }
        } else {
            self.instr_vibrato[instr] = [0, 0, self.instr_vibrato[instr][2]];
            let f = &mut self.instr_vibgen[instr][4];
            *f = if src == 1 { *f & !VIBGEN_ON } else { *f | VIBGEN_ON };
            if src == 0 && self.instr_vibgen[instr][..4] == [0; 4] {
                let delay = self.instr_vibrato[instr][2].min(127);
                self.instr_vibgen[instr][..4].copy_from_slice(&[VIBGEN_NEW[0], VIBGEN_NEW[1], delay, 0]);
                let li = self.instr_lanes[instr][VIB_SLOT] as usize;
                if li == 0 || self.lanes.get(li).map_or(true, |l| l.rows.is_empty()) {
                    self.vib_generate(instr)?;
                }
            }
        }
        Ok(())
    }

    /// Regenerate every generator-mode vibrato whose curve was written for the other Vibrato
    /// centring -- what a settings change that moves the centring, or the origin whose default it
    /// is, does. Returns how many moved; a curve-mode instrument keeps its curve, as a drawn curve
    /// does.
    ///
    /// The pulse sweep is bound the same way, to whether its start is folded into the first step
    /// (every origin but GoatTracker's and SID-Wizard's); the cutoff sweep's rows depend on no origin.
    pub fn regen_bindings(&mut self) -> usize {
        let centred = crate::pack3::vib_centre_for_song(self);
        let gt = crate::pack3::width_runs_on_for_song(self);
        (0..NUM_INSTRUMENTS).map(|i| self.regen_instr(i, centred, gt)).sum()
    }

    // `regen_bindings` for one instrument, which is all an instrument arriving from another song
    // can have bound for the other origin.
    fn regen_instr(&mut self, i: usize, centred: bool, gt: bool) -> usize {
        let mut moved = 0;
        if vibgen_stale(self.instr_vibgen[i], centred) && self.vib_generate(i).is_ok() {
            moved += 1;
        }
        let p = self.instr_sweepgen[i][0];
        if p & SWEEP_GEN != 0 && self.instruments[i * 19 + 15] & 0x10 != 0 && (p & SWEEP_SEEDFOLD == 0) != gt
            && self.sweep_generate(i, 2, gt).is_ok() {
            moved += 1;
        }
        moved
    }

    /// Turn an older file's speed-table vibratos into values: `instr_vib` [index, delay]
    /// into `instr_vibrato`, and every `CMD_FX` kind-4 row on a clip or a seat into a set-vibrato
    /// (`cmds::VIBSET`), each through the entry it names and the rule of the song's origin
    /// (`pack3::vib_knobs`) -- the same resolution the packer made at pack time for such a file,
    /// so the image does not move. An entry the values cannot hold (and a row naming no entry)
    /// becomes a leg of 1, which the packer refuses as it refused the entry, rather than a load
    /// quietly dropping the vibrato. The entries stay in `speeds`, unnamed.
    // An older file's commands in this build's numbering (`cmds::MOVES`): a command that moved
    // takes its new number, and one that left is taken off -- its step's command cleared, its
    // automation event removed.
    fn upgrade_commands(&mut self, version: u32) {
        for seq in self.cmds.iter_mut() {
            for c in seq.chunks_exact_mut(3) {
                match crate::cmds::upgrade(c[0], version) {
                    Some(op) => c[0] = op,
                    None => c.fill(0),
                }
            }
        }
        for seat in self.automation.iter_mut() {
            seat.retain_mut(|e| match crate::cmds::upgrade(e[2], version) {
                Some(op) => {
                    e[2] = op;
                    true
                }
                None => false,
            });
        }
    }

    pub fn promote_vib_index(&mut self, old: &[[u8; 2]]) {
        let family = crate::pack3::Opts::for_song(self, "").family;
        let speeds = self.speeds.clone();
        let knobs = |k: u8, delay: u8| -> Option<(u8, u8, u8)> {
            let e = speeds.get((k as usize).checked_sub(1)?)?;
            crate::pack3::vib_knobs(family, (e[0], e[1]), delay).ok()
        };
        for (i, r) in old.iter().take(NUM_INSTRUMENTS).enumerate() {
            if r[0] == 0 { continue }
            self.instr_vibrato[i] = match knobs(r[0], r[1]) {
                Some((rate, depth, delay)) => [(rate + 2) | (delay & 0x80), depth, delay & 0x7f],
                None => [1, 0, 0],
            };
        }
        let row = |p2: u8| -> (u8, u8) {
            match knobs(p2, 1) {
                Some((rate, depth, delay)) => ((rate + 2) | (delay & 0x80), depth),
                None => (1, 0),
            }
        };
        for seq in self.cmds.iter_mut() {
            for c in seq.chunks_exact_mut(3) {
                if c[0] == crate::cmds::FX && c[1] == 4 {
                    let (p1, p2) = row(c[2]);
                    c.copy_from_slice(&[crate::cmds::VIBSET, p1, p2]);
                }
            }
        }
        for e in self.automation.iter_mut().flatten() {
            if e[2] == crate::cmds::FX && e[3] == 4 {
                let (p1, p2) = row(e[4]);
                e[2] = crate::cmds::VIBSET;
                e[3] = p1;
                e[4] = p2;
            }
        }
    }

    /// Turn record bytes 16-18 -- the 1.7 vibrato, as a CensorEd import and an older file store
    /// it -- into each instrument's vibrato curve (`vib17_rows`) and zero the
    /// bytes. Returns how many moved. The instrument stays in curve mode: the generator's knobs
    /// are the Vibrato's, not CensorEd's, so an import arrives as a curve.
    ///
    /// Only a nonzero amplitude (byte 16's low nibble) moves: that is the packer's own test, and
    /// a `(0, 1, 0)` triple is an importer's delay floor on no vibrato at all, so it is dropped.
    /// The binding comes off the song's own origin, as the editor
    /// packs it; a file whose origin is unset is read the way `Opts::for_song` reads it, which is
    /// why the editor's load door (`with_origin`) settles the origin first.
    ///
    /// A triple whose curve no lane can hold (over 255 rows: 3099 of the 368640 settings with
    /// delay in {0, 1, 255}, every one past the 255-byte vibrato pool the packer already refused
    /// them on) keeps its bytes, so the packer still refuses the song rather than a load quietly
    /// dropping its vibrato.
    pub fn promote_vib17(&mut self) -> usize {
        let compat = crate::pack3::compat_for_song(self);
        let mut moved = 0;
        for i in 0..NUM_INSTRUMENTS {
            let b = i * 19;
            let (b16, b17, b18) = (self.instruments[b + 16], self.instruments[b + 17], self.instruments[b + 18]);
            if b16 & 0x0f == 0 {
                self.instruments[b + 16..b + 19].fill(0);
                continue;
            }
            match vib17_rows(b16, b17, b18, compat) {
                Err(_) => continue,
                Ok(None) => {}
                Ok(Some((rows, repeat))) => {
                    if self.write_generated_curve(i, VIB_SLOT, rows, repeat).is_err() {
                        continue;
                    }
                }
            }
            self.instruments[b + 16..b + 19].fill(0);
            moved += 1;
        }
        moved
    }

    pub fn rename_curve(&mut self, lane: usize, name: String) {
        if let Some(l) = self.lanes.get_mut(lane) { l.name = name; }
    }

    /// Every instrument slot that names this lane -- the "used by" list, and the reason an edit
    /// to a shared lane is not a surprise. Curves and stepped tables alike: sharing is a property
    /// of the pool entry, not of what kind of program sits in it.
    pub fn lane_users(&self, lane: usize) -> Vec<(usize, usize)> {
        (0..NUM_INSTRUMENTS)
            .flat_map(|i| (0..LANE_SLOTS).map(move |s| (i, s)))
            .filter(|&(i, s)| self.instr_lanes[i][s] as usize == lane)
            .filter(|&(i, _)| !self.instruments[i * 19..i * 19 + 19].iter().all(|&b| b == 0))
            .collect()
    }

    /// A stepped program as a composer hears it: the steps the walker stands on (and their fixed
    /// flags), where the loop returns, where it ends, and its rate. The lane's first cell is not
    /// a step -- it is the note's first frame, which each instrument decides for itself -- unless
    /// the loop returns to it, where the walker does stand on it from lap 2. None for a curve or
    /// an empty lane.
    pub fn program_key(&self, lane: usize) -> Option<ProgramKey> {
        let l = self.lanes.get(lane)?;
        if l.data.is_empty() || !l.rows.is_empty() {
            return None;
        }
        let (st, en, rp) = (l.start as usize, l.end as usize, l.repeat as usize);
        if st > en || rp < st || rp > en || en >= l.data.len() {
            return None;
        }
        let from = if rp == st { st } else { st + 1 };
        let fixed = if l.fixed.len() == l.data.len() { l.fixed[from..=en].to_vec() } else { Vec::new() };
        Some((l.data[from..=en].to_vec(), fixed, rp - st, en - st, l.speed))
    }

    /// Every waveform program the song's instruments play, each as (the pool lanes holding it,
    /// the instruments playing it), in the order its first lane sits in the pool. Several lanes
    /// holding one program is what the waveform picker says as "identical to N others".
    pub fn wave_programs(&self) -> Vec<(Vec<usize>, Vec<usize>)> {
        self.slot_programs(1, |li| self.program_key(li))
    }

    /// An arp program as the packer places it: the cells from the earlier of its start and its loop
    /// to its end, where it starts and loops among them, and its speed. Unlike `program_key` the
    /// start cell counts, since the arp walker stands on it. None for an empty lane or a curve.
    pub fn arp_key(&self, lane: usize) -> Option<(Vec<u8>, usize, usize, u8)> {
        let l = self.lanes.get(lane)?;
        if l.data.is_empty() || !l.rows.is_empty() {
            return None;
        }
        let (st, en, rp) = (l.start as usize, l.end as usize, l.repeat as usize);
        if st > en || rp > en || en >= l.data.len() {
            return None;
        }
        let lo = st.min(rp);
        Some((l.data[lo..=en].to_vec(), st - lo, rp - lo, l.speed >> 4))
    }

    /// Every arp program the song's instruments play, as `wave_programs` lists the waveform ones,
    /// with the name part of what tells two apart -- and every one no instrument plays that an ARP
    /// plays or that is NAMED, with no users: a named arpeggio is the song's chord library and stays
    /// until it is deleted.
    pub fn arp_programs(&self) -> Vec<(Vec<usize>, Vec<usize>)> {
        let key = |li: usize| self.arp_key(li).map(|k| (k, self.lanes[li].name.clone()));
        let mut out = self.slot_programs(ARP_SLOT, key);
        let played: std::collections::BTreeSet<usize> = self.arp_cmds().collect();
        for (li, l) in self.lanes.iter().enumerate().skip(1) {
            let kept = (l.kind as usize == ARP_SLOT && !l.name.is_empty()) || played.contains(&li);
            if !kept || out.iter().any(|g| g.0.contains(&li)) {
                continue;
            }
            let Some(k) = key(li) else { continue };
            match out.iter_mut().find(|g| key(g.0[0]).as_ref() == Some(&k)) {
                Some(g) => {
                    g.0.push(li);
                    g.0.sort();
                }
                None => out.push((vec![li], Vec::new())),
            }
        }
        out.sort_by_key(|g| g.0[0]);
        out
    }

    fn slot_programs<K: Clone + Eq + std::hash::Hash>(&self, slot: usize, key: impl Fn(usize) -> Option<K>)
                                                      -> Vec<(Vec<usize>, Vec<usize>)> {
        let mut by: std::collections::BTreeMap<usize, (K, Vec<usize>, Vec<usize>)> = Default::default();
        let mut first_lane: std::collections::HashMap<K, usize> = Default::default();
        for i in 0..NUM_INSTRUMENTS {
            if self.instruments[i * 19..i * 19 + 19].iter().all(|&b| b == 0) {
                continue;
            }
            let li = self.instr_lanes[i][slot] as usize;
            let Some(k) = (li != 0).then(|| key(li)).flatten() else { continue };
            let at = *first_lane.entry(k.clone()).or_insert(li);
            let g = by.entry(at).or_insert_with(|| (k, Vec::new(), Vec::new()));
            if !g.1.contains(&li) {
                g.1.push(li);
            }
            g.2.push(i);
        }
        let mut out: Vec<(Vec<usize>, Vec<usize>)> = by.into_values().map(|(_, mut l, i)| { l.sort(); (l, i) }).collect();
        out.sort_by_key(|g| g.0[0]);
        out
    }

    /// The pool lanes a wave re-point (`CMD_RPT` kind 1) names, in a clip or on an automation seat.
    fn wave_repoint_targets(&self) -> std::collections::BTreeSet<usize> {
        let clips = self.cmds.iter().flat_map(|c| c.chunks_exact(3)).map(|c| (c[0], c[1], c[2]));
        let seats = self.automation.iter().flatten().map(|e| (e[2], e[3], e[4]));
        clips.chain(seats)
            .filter(|&(op, kind, lane)| op == crate::cmds::RPT && kind == 1 && lane != 0)
            .map(|(_, _, lane)| lane as usize)
            .collect()
    }

    /// Which of `lanes` -- the pool lanes holding one waveform program -- instrument `instr`
    /// should join, and the byte it must take as its own first frame (moving to Own) so its first
    /// frame does not change; or, in words, why it cannot join any of them.
    ///
    /// Two things can stop it. A first frame that no Own byte can hold (`$00`, or `$fe`/`$ff`,
    /// which as an Own byte mean Carry) when every candidate's first cell differs. And a lane a
    /// wave re-point names, carried beside a different pitch program: the packer finds a
    /// re-point's pitch half through the instrument carrying the lane, so a second pitch partner
    /// makes the re-point play whichever it meets first.
    pub fn wave_join(&self, instr: usize, lanes: &[usize]) -> Result<(usize, Option<u8>), String> {
        if instr >= NUM_INSTRUMENTS {
            return Err("no such instrument".into());
        }
        let old = self.instr_lanes[instr][1] as usize;
        // Own and Carry keep their own first frame whatever lane they join; Shared takes the
        // lane's first cell, so that is the byte to keep
        let first = (self.instr_fw[instr] == 0)
            .then(|| self.lanes.get(old).and_then(|l| l.data.get(l.start as usize).copied()))
            .flatten();
        let pitch = self.instr_lanes[instr][0];
        let targets = self.wave_repoint_targets();
        let partners = |li: usize| -> Vec<u16> {
            self.lane_users(li).into_iter().filter(|&(i, s)| s == 1 && i != instr)
                .map(|(i, _)| self.instr_lanes[i][0]).collect()
        };
        let mut best: Option<(u8, usize, Option<u8>)> = None;
        let mut why = String::from("no lane holds this program");
        for &li in lanes {
            let p = partners(li);
            if targets.contains(&li) && p.iter().any(|&x| x != pitch) {
                why = "a wave re-point jumps into this program beside another pitch program, and a \
                       second one would leave it guessing which to play".into();
                continue;
            }
            let cell0 = self.lanes.get(li).and_then(|l| l.data.get(l.start as usize).copied());
            let (keep, cost) = match first {
                None => (None, 0),
                Some(f) if Some(f) == cell0 => (None, 0),
                Some(f) if (1..=0xfd).contains(&f) => (Some(f), 2),
                Some(f) => {
                    why = format!("this instrument's first frame ${f:02x} cannot be its own byte, and \
                                   the program starts on another");
                    continue;
                }
            };
            // prefer keeping the first frame without a mode change, then the lane already
            // beside this instrument's own pitch program
            let score = cost + u8::from(!p.contains(&pitch));
            if best.map_or(true, |b| score < b.0) {
                best = Some((score, li, keep));
            }
        }
        best.map(|(_, li, keep)| (li, keep)).ok_or(why)
    }

    /// Point `instr`'s waveform slot at `lane`, taking `fw` as its own first frame when given --
    /// one operation, so one undo step (`wave_join` says which lane and which byte).
    pub fn join_wave(&mut self, instr: usize, lane: usize, fw: Option<u8>) {
        if instr >= NUM_INSTRUMENTS || lane == 0 || lane >= self.lanes.len() {
            return;
        }
        self.instr_lanes[instr][1] = lane as u16;
        if let Some(f) = fw {
            self.instr_fw[instr] = f;
        }
    }

    /// Point `instr`'s arp slot at `lane`. The speed comes with the lane; the rate stays the
    /// instrument's own.
    pub fn join_arp(&mut self, instr: usize, lane: usize) {
        if instr >= NUM_INSTRUMENTS || lane == 0 || lane >= self.lanes.len() {
            return;
        }
        self.instr_lanes[instr][ARP_SLOT] = lane as u16;
    }

    /// Name an arp program. The kind it is stamped with is what keeps it listed (`arp_programs`)
    /// once no instrument plays it, since a table lane says nothing else about its slot.
    pub fn name_arp(&mut self, lane: usize, name: String) {
        if let Some(l) = self.lanes.get_mut(lane).filter(|l| lane != 0 && l.rows.is_empty()) {
            l.name = name;
            l.kind = ARP_SLOT as u8;
        }
    }

    /// The arpeggio a recorded chord plays: `cells`, semitones from the note, from the first and
    /// looping on the first, a step every `speed`+1 frames. One of the song's arpeggios with those
    /// steps and that speed, whatever its name -- never another slot's program holding the same
    /// bytes -- or else a new one, unnamed. None where an ARP's byte has no room to name a new one.
    pub fn arp_lane_for(&mut self, cells: &[i8], speed: u8) -> Option<u8> {
        let want = (cells.iter().map(|&c| c as u8).collect::<Vec<u8>>(), 0, 0, speed);
        let arps: std::collections::BTreeSet<usize> = self.arp_programs().into_iter().flat_map(|g| g.0)
            .chain((1..self.lanes.len()).filter(|&li| self.lanes[li].kind as usize == ARP_SLOT))
            .collect();
        if let Some(li) = arps.into_iter().find(|&li| li <= 0xff && self.arp_key(li).as_ref() == Some(&want)) {
            return Some(li as u8);
        }
        if cells.is_empty() || self.lanes.len() > 0xff {
            return None;
        }
        let n = cells.len() as u8;
        self.lanes.push(Lane { data: want.0, start: 0, repeat: 0, end: n - 1, len: n, speed: speed << 4, kind: ARP_SLOT as u8,
                               ..Default::default() });
        Some((self.lanes.len() - 1) as u8)
    }

    /// Why `delete_arp` cannot take an arp program held in `lanes` out of the song, or None: an
    /// ARP command plays it, which the packer would then refuse and which the composer put there
    /// on purpose -- `delete_refusal`'s rule for a curve a command jumps to.
    pub fn arp_delete_refusal(&self, lanes: &[usize]) -> Option<String> {
        let n = self.arp_cmd_count(lanes);
        (n > 0).then(|| format!("{n} ARP command(s) in the song play this arpeggio; take them out to delete it"))
    }

    /// How many ARP commands in the song play one of `lanes`.
    pub fn arp_cmd_count(&self, lanes: &[usize]) -> usize {
        self.arp_cmds().filter(|li| lanes.contains(li)).count()
    }

    /// The lane of every ARP in the song that names one, in its clips and on its voices' seats.
    fn arp_cmds(&self) -> impl Iterator<Item = usize> + '_ {
        let clips = self.cmds.iter().flat_map(|c| c.chunks_exact(3)).map(|c| (c[0], c[1]));
        let seats = self.automation.iter().flatten().map(|e| (e[2], e[3]));
        clips.chain(seats).filter(|&(op, p1)| op == crate::cmds::ARP && p1 != 0).map(|(_, p1)| p1 as usize)
    }

    /// Whether the song holds anything the Arpeggio lane setting decides on -- an instrument's Arp
    /// lane with steps, or an ARP, the empty one too -- which is what the packer drops with it off.
    fn holds_arps(&self) -> bool {
        let lane = |li: u16| li != 0 && self.lanes.get(li as usize).is_some_and(|l| !l.data.is_empty());
        self.instr_lanes.iter().any(|r| lane(r[ARP_SLOT]))
            || self.cmds.iter().flat_map(|c| c.chunks_exact(3)).any(|c| c[0] == crate::cmds::ARP)
            || self.automation.iter().flatten().any(|e| e[2] == crate::cmds::ARP)
    }

    /// Delete: the arp program leaves the song, as `delete_curve` takes a curve -- every slot
    /// playing it cleared and the pool entry emptied in place. An ARP that plays it refuses it
    /// (`arp_delete_refusal`), which the caller asks first.
    pub fn delete_arp(&mut self, lane: usize) {
        if lane == 0 || self.lanes.get(lane).is_none_or(|l| !l.rows.is_empty()) {
            return;
        }
        for i in 0..NUM_INSTRUMENTS {
            for s in 0..LANE_SLOTS {
                if self.instr_lanes[i][s] as usize == lane {
                    let _ = self.clear_lane(i, s);
                }
            }
        }
        self.lanes[lane] = Lane::default();
    }

    /// The pool curves a slot of this kind may be pointed at, in pool order. Kind 0 curves are
    /// offered to every slot: their kind is not yet known, and the assignment is what types them.
    pub fn curves_of_kind(&self, kind: usize) -> Vec<usize> {
        self.lanes.iter().enumerate()
            .filter(|(_, l)| !l.rows.is_empty() && (l.kind == 0 || l.kind as usize == kind))
            .map(|(i, _)| i)
            .collect()
    }

    /// The lane a curve gesture lands on, with the domain and the eval the gesture was aimed at.
    /// None if the slot holds no curve.
    ///
    /// Does not fork. A curve is a shared object the composer picks by name, so an edit is meant
    /// to reach every instrument that references it; `duplicate_curve` is how you get a private
    /// copy. Forking here would split the curve off silently on every gesture, so sharing could
    /// never be authored: a PWM read by dozens of instruments would gain another copy with the
    /// first drag on any of them.
    fn curve_target(&mut self, instr: usize, slot: usize) -> Option<(usize, CurveDomain, CurveEval)> {
        if instr >= NUM_INSTRUMENTS || !matches!(slot, 2 | 3 | VIB_SLOT) { return None }
        let li = self.instr_lanes[instr][slot] as usize;
        if self.lanes.get(li)?.rows.is_empty() { return None }
        // Every caller is a gesture that rewrites rows. Drawing on a generated curve makes it the
        // composer's, so the next knob turn cannot silently throw the drawing away.
        self.hand_to_composer(instr, slot);
        let dom = CurveDomain::of(slot);
        // Aimed at the curve as it is drawn, from its entry, or a joint dragged to a value lands
        // the slope that reaches it from 0 instead.
        let e = eval_curve_from(&self.lanes[li].rows, dom, self.curve_entry(instr, slot).unwrap_or(0));
        Some((li, dom, e))
    }

    /// Where the player enters instrument `instr`'s curve in `slot`, in the curve's own units, when
    /// that is known: a cutoff curve under a seed that publishes the instrument's Start (head,
    /// fold) ramps from Start << 8. None elsewhere -- under the hold and none seeds a cutoff curve
    /// enters at whatever the chip holds, and the other kinds are drawn from 0. Drawn from 0 where
    /// the entry is known, a cutoff curve entering at $80 would sweep $80-$e0 behind a drawing of
    /// $00-$60.
    pub fn curve_entry(&self, instr: usize, slot: usize) -> Option<u16> {
        if slot != 3 || instr >= NUM_INSTRUMENTS {
            return None;
        }
        let family = crate::pack3::family_of_origin(self.params.origin);
        match crate::pack3::cutoff_seed_for(&self.params, family) {
            1 | 2 => Some((self.instruments[instr * 19 + 13] as u16) << 8),
            _ => None,
        }
    }

    /// Whether instrument `instr`'s filter Start reaches the chip outside a sweep. The head plays it
    /// ahead of any program; folded, only a curve that opens on a ramp starts from it, a table or
    /// an opening jump having a first value of its own; and nothing reads it under hold or none.
    pub fn filter_start_live(&self, instr: usize) -> bool {
        let family = crate::pack3::family_of_origin(self.params.origin);
        match crate::pack3::cutoff_seed_for(&self.params, family) {
            1 => true,
            2 => self.instr_lanes.get(instr).and_then(|l| self.lanes.get(l[3] as usize))
                .is_some_and(|l| matches!(l.rows.first(), Some(CurveRow::Ramp { .. }))),
            _ => false,
        }
    }

    /// The 11-bit cutoff instrument `instr` sets a note off at: the Start where that reaches the
    /// chip, otherwise its filter program's own first value, and the Start where it has neither.
    pub fn filter_first_cutoff(&self, instr: usize) -> u16 {
        let start = (self.instruments.get(instr * 19 + 13).copied().unwrap_or(0) as u16) << 3;
        if self.filter_start_live(instr) {
            return start;
        }
        let Some(l) = self.instr_lanes.get(instr).and_then(|l| self.lanes.get(l[3] as usize)) else { return start };
        match l.rows.first() {
            Some(&CurveRow::Set(v)) => (v >> 1) & 0x7ff,
            Some(_) => start,
            None => crate::pack3::curve::filt_table_frames(l).ok()
                .and_then(|f| f.0.first().map(|&v| (v as u16) << 3)).unwrap_or(start),
        }
    }

    /// A curve lane's own bookkeeping after a row was added or dropped. `end` and `len` are not
    /// the loop window they are on a table lane: both walkers play a curve from row 0 and loop
    /// from `repeat` to the last row (every row is encoded, in both images),
    /// so the program's end is the only end there is.
    fn curve_renumber(&mut self, li: usize, repeat: usize) {
        let n = self.lanes[li].rows.len();
        let l = &mut self.lanes[li];
        l.repeat = repeat.min(n.saturating_sub(1)) as u8;
        l.end = n.saturating_sub(1) as u8;
        l.len = n as u8;
        l.start = 0;
    }

    /// A row added at `at` of an armed cutoff curve takes the filter control the row at `from`
    /// had before the insert (the row it was split from, or detached in front of). The packer reads
    /// a curve as armed only while the control has one entry a row, so a joint added to an armed
    /// curve without one would silently drop its routing and pass band -- and an imported curve
    /// can be armed row by row, so the entry has to land at the row's own index.
    /// `Lane::routes`, the per-row routing an import can carry beside it, follows the same way.
    /// `added` rows at once: a jump split into the middle of a ramp adds two.
    fn ctl_row_inserted(&mut self, li: usize, at: usize, from: usize, added: usize) {
        let l = &mut self.lanes[li];
        let n = l.rows.len();
        for col in [&mut l.ctl, &mut l.routes] {
            if col.len() + added == n {
                if let Some(&c) = col.get(from) {
                    for _ in 0..added {
                        col.insert(at.min(col.len()), c);
                    }
                }
            }
        }
    }

    /// A jump made at `frame` (`curve_jump_at`), with the lane's bookkeeping: the rows the split
    /// added take the filter control of the row they were split from, and a loop that entered after
    /// that row still enters where it did. One that entered at it enters at its first piece -- the
    /// ramp's first part, or the jump itself when the jump took the row's first frame.
    fn jump_at_row(&mut self, li: usize, e: &CurveEval, frame: usize, dom: CurveDomain) -> Option<usize> {
        let (k, set, added) = curve_jump_at(&mut self.lanes[li].rows, e, frame, dom)?;
        self.ctl_row_inserted(li, k, k, added);
        let rep = self.lanes[li].repeat as usize;
        self.curve_renumber(li, if rep > k { rep + added } else { rep });
        Some(set)
    }

    /// A jump on the frame after the jump on `frame`, holding its value for the caller to move: the
    /// rows after it play a frame later, and a loop entering at that jump or before it enters where
    /// it did, so the new row joins it.
    fn jump_after(&mut self, li: usize, e: &CurveEval, frame: usize) -> Option<usize> {
        let rows = &self.lanes[li].rows;
        let k = (0..rows.len()).find(|&k| e.start[k] == frame && matches!(rows[k], CurveRow::Set(_)))?;
        if rows.len() >= 255 { return None }
        let jump = rows[k];
        self.lanes[li].rows.insert(k + 1, jump);
        self.ctl_row_inserted(li, k + 1, k, 1);
        let rep = self.lanes[li].repeat as usize;
        self.curve_renumber(li, if rep > k { rep + 1 } else { rep });
        Some(k + 1)
    }

    /// A jump on `frame`, past the program's end: the curve holds where it ends up to that frame, and
    /// a held end stays its end, after the jump. The loop enters where it did, so what is added joins
    /// it, as a table lane's loop takes the steps added after it. The jump holds the curve's last
    /// value for the caller to move.
    fn jump_past_end(&mut self, li: usize, e: &CurveEval, frame: usize, dom: CurveDomain) -> Option<usize> {
        let l = &self.lanes[li];
        let rep = l.repeat as usize;
        let at = l.rows.len() - usize::from(curve_held_end(&l.rows, rep));
        let ends = e.start.get(at).copied().unwrap_or(e.vals.len());
        let last = *e.vals.get(ends.checked_sub(1)?)?;
        let mut add = Vec::new();
        let mut gap = frame.checked_sub(ends)?;
        while gap > 0 {
            let n = gap.min(250);
            add.push(CurveRow::Ramp { d: 0, n: n as u8 });
            gap -= n;
        }
        add.push(CurveRow::Set(dom.acc_set(last)));
        let added = add.len();
        if l.rows.len() + added > 255 { return None }
        self.lanes[li].rows.splice(at..at, add);
        self.ctl_row_inserted(li, at, at - 1, added);
        self.curve_renumber(li, if rep >= at { rep + added } else { rep });
        Some(at + added - 1)
    }

    pub fn drag_curve_value(&mut self, instr: usize, slot: usize, row: usize, arrival: bool, target: i32) {
        let Some((li, dom, e)) = self.curve_target(instr, slot) else { return };
        // A cutoff curve that opens on a ramp has no row at its first dot: that dot is its entry,
        // the instrument's Start, the same byte the Filter panel's Start knob turns. The dot is
        // drawn on the first frame, a step past the Start, so the Start lands a step short of the
        // pointer. One that opens on a jump moves the jump, as every other slot's does.
        if slot == 3 && row == 0 && self.curve_entry(instr, slot).is_some() {
            if let Some(&CurveRow::Ramp { d, .. }) = self.lanes[li].rows.first() {
                self.instruments[instr * 19 + 13] = ((target - d as i32) as f64 / 256.0).round().clamp(0.0, 255.0) as u8;
                return;
            }
        }
        curve_drag_value(&mut self.lanes[li].rows, &e, row, arrival, target, dom);
    }

    /// `rows` without a held end (`curve_held_end`), and that hold, to put back after an edit. An
    /// absolute edit re-slopes the rows either side of the dot it moves, and the hold after a held
    /// curve's last dot would be re-sloped into a one-frame spike back to where that dot was.
    fn strip_held_end(rows: &[CurveRow], repeat: usize) -> (Vec<CurveRow>, Option<CurveRow>) {
        if curve_held_end(rows, repeat) {
            (rows[..rows.len() - 1].to_vec(), rows.last().copied())
        } else {
            (rows.to_vec(), None)
        }
    }

    /// An absolute drag on instr/slot (`curve_drag_abs`), from the program the drag began on and the
    /// cutoff Start it had then. A cutoff curve's first dot moves its Start as the relative drag does,
    /// and the first row re-slopes to land where it did: the dot, drawn a step past the Start, stays
    /// under the pointer, and the joint after it stays put. A held end follows the dot before it.
    #[allow(clippy::too_many_arguments)]
    pub fn drag_curve_abs(&mut self, instr: usize, slot: usize, base: &[CurveRow], base_start: u8, row: usize,
                          arrival: bool, frame: Option<usize>, value: Option<i32>) {
        let Some((li, dom, _)) = self.curve_target(instr, slot) else { return };
        let entry = self.curve_entry(instr, slot).map(|_| (base_start as u16) << 8);
        if slot == 3 && row == 0 && entry.is_some() && matches!(base.first(), Some(CurveRow::Ramp { .. })) {
            let (Some(t), Some(&CurveRow::Ramp { d, n })) = (value, base.first()) else { return };
            let land = ((base_start as i64) << 8) + d as i64 * n as i64;
            // The dot is Start + d and the joint Start + n d: solve both, then round the Start to
            // the byte it is and re-slope from there. A one-frame first row has its joint on the dot.
            let d1 = if n > 1 { (land - t as i64) as f64 / (n - 1) as f64 } else { d as f64 };
            let start = ((t as f64 - d1) / 256.0).round().clamp(0.0, 255.0) as u8;
            self.instruments[instr * 19 + 13] = start;
            let mut rows = base.to_vec();
            if n > 1 {
                let rise = (land - ((start as i64) << 8)) as f64;
                rows[0] = CurveRow::Ramp { d: dom.clamp_delta((rise / n as f64).round() as i32), n };
            }
            self.lanes[li].rows = rows;
            return;
        }
        let (base, held) = Self::strip_held_end(base, self.lanes[li].repeat as usize);
        let mut rows = curve_drag_abs(&base, entry.unwrap_or(0), row, arrival, frame, value, dom);
        rows.extend(held);
        self.lanes[li].rows = rows;
    }

    /// Several dots moved as one, from `base` -- the lane the gesture began on, its loop and filter
    /// control with it -- and the cutoff Start it had, both put back before every move, so one move's
    /// rounding never carries into the next. Up or down, `dv`: each dot in `sel` takes the value it
    /// had plus `dv`, one after the other as a drag of it sets it, so Absolute leaves every other dot
    /// where it was and Relative moves the dots after each with it. Sideways, `dt`:
    /// `curve_shift_dots`, a held end staying the end. Answers the dots where they now stand.
    #[allow(clippy::too_many_arguments)]
    pub fn move_curve_dots(&mut self, instr: usize, slot: usize, base: &Lane, base_start: u8,
                           sel: &[(usize, bool)], dt: i64, dv: i32, abs: bool) -> Vec<(usize, bool)> {
        let Some((li, dom, _)) = self.curve_target(instr, slot) else { return sel.to_vec() };
        self.lanes[li] = base.clone();
        self.instruments[instr * 19 + 13] = base_start;
        let entry = self.curve_entry(instr, slot).unwrap_or(0);
        if dv != 0 {
            let e = eval_curve_from(&base.rows, dom, entry);
            let mut order = sel.to_vec();
            order.sort_unstable();
            for (row, arrival) in order.into_iter().filter(|s| s.0 <= base.rows.len()) {
                let target = dom.val(curve_handle(&e, row, arrival).1) + dv;
                if abs {
                    let (rows, start) = (self.lanes[li].rows.clone(), self.instruments[instr * 19 + 13]);
                    self.drag_curve_abs(instr, slot, &rows, start, row, arrival, None, Some(target));
                } else {
                    self.drag_curve_value(instr, slot, row, arrival, target);
                }
            }
            return sel.to_vec();
        }
        let (rows, held) = Self::strip_held_end(&base.rows, base.repeat as usize);
        let (mut new, from) = curve_shift_dots(&rows, entry, sel, dt, abs, dom);
        if new.len() + usize::from(held.is_some()) > 255 {
            return sel.to_vec();
        }
        // where a row of `base` stands now: its own place, or for a hold that went, the next row's
        let n = new.len();
        let at = |old: usize| from.iter().position(|f| f.is_some_and(|o| o >= old)).unwrap_or(n);
        let rep = if held.is_some() { n } else { at(base.repeat as usize) };
        let l = &mut self.lanes[li];
        for col in [&mut l.ctl, &mut l.routes] {
            if col.len() == base.rows.len() {
                let mut c: Vec<u8> = Vec::with_capacity(n + 1);
                for f in &from {
                    // an added hold takes the control of the jump before it
                    let v = f.map_or_else(|| c.last().copied().unwrap_or(0), |o| col[o]);
                    c.push(v);
                }
                c.extend(held.map(|_| col[col.len() - 1]));
                *col = c;
            }
        }
        new.extend(held);
        l.rows = new;
        self.curve_renumber(li, rep);
        sel.iter().map(|&(row, arrival)| (at(row), arrival)).collect()
    }

    /// A dot set to a value rather than dragged there -- the curve menu's "Set to the loop's value":
    /// moved as a drag of it moves it, `abs` or not, and then landed exactly by
    /// nudging the dot before it (`curve_nudge_to`) where the ramp's whole steps fall short -- a loop's
    /// end a step off where the loop goes in is no seamless loop, since a ramp's loop climbs by the
    /// miss every lap. Under `abs` the dots after it stay where the drag left them, to within the
    /// slopes' rounding as a drag does.
    pub fn set_curve_dot(&mut self, instr: usize, slot: usize, row: usize, arrival: bool, target: i32, abs: bool) {
        let Some((li, _, _)) = self.curve_target(instr, slot) else { return };
        if abs {
            let (base, start) = (self.lanes[li].rows.clone(), self.instruments[instr * 19 + 13]);
            self.drag_curve_abs(instr, slot, &base, start, row, arrival, None, Some(target));
        } else {
            self.drag_curve_value(instr, slot, row, arrival, target);
        }
        let Some((li, dom, e)) = self.curve_target(instr, slot) else { return };
        if row == 0 || dom.val(curve_handle(&e, row, arrival).1) == target {
            return;
        }
        if let Some(rows) = curve_nudge_to(&self.lanes[li].rows, &e, row - 1, target, dom) {
            self.lanes[li].rows = rows;
        }
    }

    pub fn drag_curve_duration(&mut self, instr: usize, slot: usize, row: usize, arrival: bool, frame: usize) {
        let Some((li, _, e)) = self.curve_target(instr, slot) else { return };
        curve_drag_duration(&mut self.lanes[li].rows, &e, row, arrival, frame);
    }

    pub fn insert_curve_joint(&mut self, instr: usize, slot: usize, frame: usize) {
        let Some((li, _, e)) = self.curve_target(instr, slot) else { return };
        let Some(i) = curve_insert_joint(&mut self.lanes[li].rows, &e, frame) else { return };
        self.ctl_row_inserted(li, i, i - 1, 1);
        // The split's tail is the new row, so anything that pointed past the split still does.
        let rep = self.lanes[li].repeat as usize;
        self.curve_renumber(li, if rep >= i { rep + 1 } else { rep });
    }

    /// True if the program now opens with a Set -- i.e. its first dot is worth dragging. Its first
    /// frame becomes a jump holding the value it already plays (`curve_jump_at`): inaudible, and it
    /// costs no frame, so the drag that follows is what moves the start. Without it the first frame
    /// is wherever the leading ramp's slope happens to put it, and a chain that is relative has
    /// nothing else to anchor to: "the curve starts too low" has no answer until an absolute row
    /// exists to drag. A loop that re-entered at the program's start re-enters at the jump.
    pub fn anchor_curve_start(&mut self, instr: usize, slot: usize) -> bool {
        let Some((li, dom, e)) = self.curve_target(instr, slot) else { return false };
        if !matches!(self.lanes[li].rows.first(), Some(CurveRow::Ramp { .. })) { return false }
        self.jump_at_row(li, &e, 0, dom).is_some()
    }

    pub fn set_curve_row_type(&mut self, instr: usize, slot: usize, row: usize, want_set: bool) {
        let Some((li, dom, e)) = self.curve_target(instr, slot) else { return };
        curve_set_type(&mut self.lanes[li].rows, &e, row, want_set, dom);
    }

    /// The plot's "Add a jump" (and, with no value, "Make it a jump"): `frame` becomes a jump, and
    /// with `value` it jumps there -- `abs` as a drag of that dot would, so an absolute one leaves
    /// every other dot where it was. On a jump's own frame the new one goes on the frame after it,
    /// and past the program's end the curve goes on to `frame` (`jump_past_end`). With no value the
    /// jump is to change nothing, so not where a lap of the loop plays another value on that frame
    /// (`curve_lap_plays_as_first`). The jump's row.
    pub fn add_curve_jump(&mut self, instr: usize, slot: usize, frame: usize, value: Option<i32>, abs: bool) -> Option<usize> {
        let (li, dom, e) = self.curve_target(instr, slot)?;
        if value.is_none() && !curve_lap_plays_as_first(&self.lanes[li].rows, &e, frame, self.lanes[li].repeat as usize, dom) {
            return None;
        }
        let set = match value {
            Some(_) if frame >= e.vals.len() => self.jump_past_end(li, &e, frame, dom)?,
            Some(_) if e.ev.get(frame) == Some(&CurveEv::Set) => self.jump_after(li, &e, frame)?,
            _ => self.jump_at_row(li, &e, frame, dom)?,
        };
        let Some(v) = value else { return Some(set) };
        if abs {
            let entry = self.curve_entry(instr, slot).unwrap_or(0);
            let (base, held) = Self::strip_held_end(&self.lanes[li].rows, self.lanes[li].repeat as usize);
            let mut rows = curve_drag_abs(&base, entry, set, true, None, Some(v), dom);
            rows.extend(held);
            self.lanes[li].rows = rows;
        } else {
            let e = eval_curve_from(&self.lanes[li].rows, dom, self.curve_entry(instr, slot).unwrap_or(0));
            curve_drag_value(&mut self.lanes[li].rows, &e, set, true, v, dom);
        }
        Some(set)
    }

    /// The plot's "Make it a ramp" (`curve_jump_to_ramp`), where every lap of the loop plays as it
    /// did (`curve_ramp_keeps_laps`).
    pub fn ramp_curve_jump(&mut self, instr: usize, slot: usize, row: usize) -> bool {
        let Some((li, dom, e)) = self.curve_target(instr, slot) else { return false };
        let l = &mut self.lanes[li];
        curve_ramp_keeps_laps(&l.rows, &e, row, l.repeat as usize, dom) && curve_jump_to_ramp(&mut l.rows, &e, row, dom)
    }

    /// The plot's "Hold from here" (`curve_hold_from`): the curve holds from the end of `end_row`,
    /// and the loop sits on the hold. The hold takes the filter control of the row before it.
    pub fn hold_curve_from(&mut self, instr: usize, slot: usize, end_row: usize) -> bool {
        let Some((li, _, _)) = self.curve_target(instr, slot) else { return false };
        let n = self.lanes[li].rows.len();
        let Some(hold) = curve_hold_from(&mut self.lanes[li].rows, end_row) else { return false };
        let l = &mut self.lanes[li];
        for col in [&mut l.ctl, &mut l.routes] {
            if col.len() == n {
                col.truncate(end_row + 1);
                col.push(col[end_row]);
            }
        }
        self.curve_renumber(li, hold);
        true
    }

    /// Double-click, and the plot's "Remove" (`remove_curve_rows`, one dot).
    pub fn remove_curve_row(&mut self, instr: usize, slot: usize, row: usize, abs: bool) -> Option<usize> {
        self.remove_curve_rows(instr, slot, &[row], abs)
    }

    /// Dots taken off together, each by its row (`curve_remove_dots`; `abs` is the drag switch): the
    /// filter control and the loop go with the rows. A held curve's last dot is its end, as the end
    /// dot of any other curve is, and does not go. The dots its lines needed where they run longer
    /// than a ramp holds, or None where no dot went.
    pub fn remove_curve_rows(&mut self, instr: usize, slot: usize, rows: &[usize], abs: bool) -> Option<usize> {
        let (li, dom, e) = self.curve_target(instr, slot)?;
        let rep = self.lanes[li].repeat as usize;
        let (base, held) = Self::strip_held_end(&self.lanes[li].rows, rep);
        let cut = curve_remove_dots(&base, &e, rows, dom, abs)?;
        if cut.rows.len() + usize::from(held.is_some()) > 255 {
            return None;
        }
        let l = &mut self.lanes[li];
        let n = l.rows.len();
        for col in [&mut l.ctl, &mut l.routes] {
            if col.len() == n {
                let mut c: Vec<u8> = cut.keep.iter().map(|&k| col[k]).collect();
                c.extend(held.map(|_| col[n - 1]));
                *col = c;
            }
        }
        let rep = if held.is_some() { cut.rows.len() } else { cut.at[rep.min(base.len())] };
        l.rows = cut.rows;
        l.rows.extend(held);
        self.curve_renumber(li, rep);
        Some(cut.joints)
    }

    /// Where the loop re-enters the program. The one loop field a curve has -- see curve_renumber.
    pub fn set_curve_repeat(&mut self, instr: usize, slot: usize, row: usize) {
        let Some((li, _, _)) = self.curve_target(instr, slot) else { return };
        self.curve_renumber(li, row);
    }

    // Drop an all-empty inactive tail so an expand-then-shrink leaves no stale overflow: if
    // every stored step past the clip's window has no note event and no command, truncate
    // the pattern to the window's end. Only trims a pattern this clip alone owns (a shared
    // pattern's "tail" may be another placement's played data).
    fn trim_tail(&mut self, v: usize, index: usize) {
        let (seq, keep) = {
            let c = &self.arrangement[v][index];
            (c.seq as usize, (c.offset + self.played_len(c)) as usize)
        };
        let refs = self.arrangement.iter().flatten().filter(|x| x.seq as usize == seq).count();
        if refs > 1 { return; }
        let full = self.pool[seq].len() / 4;
        if keep >= full { return; }
        let empty = {
            let (note, cmd) = (&self.pool[seq], &self.cmds[seq]);
            (keep..full).all(|r| note[r * 4] == 0 && cmd[r * 3] == 0)
        };
        if empty {
            self.pool[seq].truncate(keep * 4);
            self.cmds[seq].truncate(keep * 3);
        }
    }

    // Mirror of trim_tail for the front: drop an all-empty inactive head so an expand-
    // then-contract from the left leaves no stale prepended holds. Expanding left has to
    // prepend holds (there is no stored head to reveal); without this, contracting back
    // only re-hides them via offset -- the pattern stays bloated and the window sits at a
    // phantom offset. If every stored step before the window [0, offset) has no note and
    // no command, remove those rows and pull the window back to step 0. Sole-owner only,
    // and never removes head steps that carry data (those stay hidden + revealable).
    fn trim_head(&mut self, v: usize, index: usize) {
        let (seq, offset) = {
            let c = &self.arrangement[v][index];
            (c.seq as usize, c.offset as usize)
        };
        if offset == 0 { return; }
        let refs = self.arrangement.iter().flatten().filter(|x| x.seq as usize == seq).count();
        if refs > 1 { return; }
        let empty = {
            let (note, cmd) = (&self.pool[seq], &self.cmds[seq]);
            (0..offset).all(|r| note[r * 4] == 0 && cmd[r * 3] == 0)
        };
        if empty {
            self.pool[seq].drain(0..offset * 4);
            self.cmds[seq].drain(0..offset * 3);
            self.arrangement[v][index].offset = 0;
            if self.played(seq).is_some() {
                let played = self.played_rows(seq, offset as f64..f64::INFINITY, -(offset as f64));
                self.set_played(seq, played);
            }
        }
    }

    // Resize a clip by moving its window over the stored pattern -- non-destructive, no
    // content rebuild. The UI passes (new_start, new_len); which edge moved is read from
    // new_start:
    //   * right edge (new_start == old start): change played len only. A shrink hides the
    //     tail as inactive stored data; a grow reveals it, appending holds past the end.
    //   * left edge (new_start != old start; the right tick stays fixed by the UI): shift
    //     offset + start. A shrink hides the head; a grow reveals stored head, prepending
    //     holds past the front. This is what makes a shrink-then-grow restore the notes.
    // Growth forks copy-on-write if the pattern is shared (fork_if_shared), so other
    // placements are never disturbed; a prepend forks too (it renumbers steps).
    pub fn resize_clip(&mut self, v: usize, index: usize, new_start: u32, new_len: u32) {
        if v >= 3 || index >= self.arrangement[v].len() { return; }
        let new_len = new_len.max(1);
        let (old_start, offset) = {
            let c = &self.arrangement[v][index];
            (c.start, c.offset)
        };
        let full = self.clip_len(self.arrangement[v][index].seq);
        if new_start == old_start {
            let need = offset + new_len;                 // stored steps the window needs
            if need > full {
                let seq = self.fork_if_shared(v, index);
                let add = (need - full) as usize;
                self.pool[seq as usize].extend(std::iter::repeat(0).take(add * 4));
                self.cmds[seq as usize].extend(std::iter::repeat(0).take(add * 3));
                // Holds only. A gate-off at the former end would keep an open last note stopping
                // where the gap's rest stopped it, but it would stay behind at an edge that no
                // longer exists, cutting short whatever is drawn before it. An open note
                // carries on into the new steps, as its tail in the roll says.
            }
            self.arrangement[v][index].len = new_len;
        } else {
            let new_off = offset as i64 + (new_start as i64 - old_start as i64);
            if new_off < 0 {
                // grow past the stored front: prepend holds; the window starts at step 0
                let add = (-new_off) as usize;
                let seq = self.fork_if_shared(v, index);
                let mut note = vec![0u8; add * 4];
                note.extend_from_slice(&self.pool[seq as usize]);
                self.pool[seq as usize] = note;
                let mut cmd = vec![0u8; add * 3];
                cmd.extend_from_slice(&self.cmds[seq as usize]);
                self.cmds[seq as usize] = cmd;
                if self.played(seq as usize).is_some() {
                    let played = self.played_rows(seq as usize, f64::NEG_INFINITY..f64::INFINITY, add as f64);
                    self.set_played(seq as usize, played);
                }
                self.arrangement[v][index].offset = 0;
            } else {
                self.arrangement[v][index].offset = new_off as u32;
            }
            self.arrangement[v][index].len = new_len;
            self.arrangement[v][index].start = new_start;
        }
        self.trim_head(v, index); // a left-contract past an empty prepended head -> reclaim it
        self.trim_tail(v, index); // a shrink that leaves an empty overflow -> reclaim it
    }

    // Paste rows into a clip's stored pattern at pattern step `start`, lane-aware. `notes`
    // (4 bytes/step) and/or `cmds` (3 bytes/step) carry the clipboard lanes; an empty vec
    // means that lane is skipped. The clip's played length is left unchanged (Cubase
    // behavior): rows past the played window land in the inactive tail, growing the stored
    // pattern (fork-if-shared) when needed.
    pub fn paste_pattern(&mut self, v: usize, index: usize, start: usize, notes: Vec<u8>, cmds: Vec<u8>) {
        if v >= 3 || index >= self.arrangement[v].len() { return; }
        let nrows = (notes.len() / 4).max(cmds.len() / 3);
        if nrows == 0 { return; }
        let end = start + nrows;                          // stored steps needed
        let full = self.clip_len(self.arrangement[v][index].seq) as usize;
        let seq = if end > full {
            // pin the played length first so a whole-pattern (sentinel) clip does not
            // auto-extend into the pasted overflow -- the overflow must stay inactive.
            let pl = self.played_len(&self.arrangement[v][index]);
            self.arrangement[v][index].len = pl;
            let seq = self.fork_if_shared(v, index);
            let add = end - full;
            self.pool[seq as usize].extend(std::iter::repeat(0).take(add * 4));
            self.cmds[seq as usize].extend(std::iter::repeat(0).take(add * 3));
            seq
        } else {
            self.arrangement[v][index].seq
        };
        for i in 0..(end - start) {
            let row = start + i;
            if notes.len() >= (i + 1) * 4 {
                self.pool[seq as usize][row * 4..row * 4 + 4].copy_from_slice(&notes[i * 4..i * 4 + 4]);
            }
            if cmds.len() >= (i + 1) * 3 {
                self.cmds[seq as usize][row * 3..row * 3 + 3].copy_from_slice(&cmds[i * 3..i * 3 + 3]);
            }
        }
    }

    // Insert (down) or delete (up) a row at pattern step `at`, shifting the given lane(s)
    // within the stored pattern (length unchanged). Insert clears row `at` and pushes the
    // rows below down one (the last stored row falls off); delete pulls them up and clears
    // the last row. Operates over the whole stored pattern, so content flows through the
    // inactive tail rather than being lost until it reaches the stored end. Edits in place
    // (like write_step) -- a shared pattern shifts for all its placements.
    pub fn shift_rows(&mut self, v: usize, index: usize, at: usize, down: bool, note: bool, cmd: bool) {
        if v >= 3 || index >= self.arrangement[v].len() { return; }
        let seq = self.arrangement[v][index].seq as usize;
        let n = self.pool[seq].len() / 4;
        if at >= n { return; }
        if down {
            for r in (at + 1..n).rev() {
                if note { self.pool[seq].copy_within((r - 1) * 4..r * 4, r * 4); }
                if cmd { self.cmds[seq].copy_within((r - 1) * 3..r * 3, r * 3); }
            }
            if note { self.pool[seq][at * 4..at * 4 + 4].fill(0); }
            if cmd { self.cmds[seq][at * 3..at * 3 + 3].fill(0); }
        } else {
            for r in at..n - 1 {
                if note { self.pool[seq].copy_within((r + 1) * 4..(r + 2) * 4, r * 4); }
                if cmd { self.cmds[seq].copy_within((r + 1) * 3..(r + 2) * 3, r * 3); }
            }
            if note { self.pool[seq][(n - 1) * 4..n * 4].fill(0); }
            if cmd { self.cmds[seq][(n - 1) * 3..n * 3].fill(0); }
        }
        // the wheel a take played moves with the command lane, where its dots are
        if let (true, Some(p)) = (cmd, self.played(seq).cloned()) {
            let a = at as f64;
            let samples = if down {
                p.samples.iter().map(|&(r, v)| (if r >= a { r + 1.0 } else { r }, v)).collect()
            } else {
                let mut s: Vec<(f64, f32)> = p.samples.iter().copied().take_while(|x| x.0 < a).collect();
                s.extend(p.samples.iter().take_while(|x| x.0 < a + 1.0).last().map(|x| (a, x.1)));
                s.extend(p.samples.iter().filter(|x| x.0 >= a + 1.0).map(|&(r, v)| (r - 1.0, v)));
                s
            };
            self.set_played(seq, Some(Played { samples, ..p }));
        }
    }

    pub fn delete_clip(&mut self, v: usize, index: usize) {
        if v < 3 && index < self.arrangement[v].len() { self.arrangement[v].remove(index); }
    }

    // A clip's played content + metadata, for the clipboard (cut/copy) -- the window only,
    // so inactive head/tail data is not carried into the pasted copy.
    pub fn clip_data(&self, v: usize, index: usize) -> Option<(Vec<u8>, Vec<u8>, u8, String)> {
        let c = self.arrangement.get(v)?.get(index)?;
        let (note, cmd) = self.clip_content(c);
        Some((note, cmd, c.transpose, c.name.clone()))
    }

    // Paste clipboard content as a new clip at `start` (copy-on-write: a fresh pattern
    // played whole -- offset 0, len 0 = the sentinel for "the whole pattern").
    // A song full of patterns takes none: the 257th would be numbered 0 and play the first's notes.
    pub fn paste_clip(&mut self, v: usize, start: u32, note: Vec<u8>, cmd: Vec<u8>, transpose: u8, name: String) {
        if v >= 3 || note.is_empty() || self.pool.len() >= 256 { return; }
        let seq = self.pool.len() as u8;
        self.pool.push(note);
        self.cmds.push(cmd);
        self.arrangement[v].push(ClipInst { start, transpose, seq, name, offset: 0, len: 0 });
    }

    // Add a new empty (all-holds) clip of `len` steps at `start` on a voice -- a
    // placeholder to fill in later. New pattern appended; transpose 0, no name.
    pub fn add_clip(&mut self, v: usize, start: u32, len: u32) {
        if v >= 3 { return; }
        let len = len.max(1) as usize;
        let seq = self.pool.len() as u8;
        self.pool.push(vec![0u8; len * 4]);
        self.cmds.push(vec![0u8; len * 3]);
        self.arrangement[v].push(ClipInst { start, transpose: 0, seq, name: String::new(), offset: 0, len: 0 });
    }

    pub fn name_clip(&mut self, v: usize, index: usize, name: String) {
        if let Some(c) = self.arrangement.get_mut(v).and_then(|a| a.get_mut(index)) {
            c.name = name;
        }
    }

    /// The clips the clip list shows, one to a pattern, in pattern order: each the timeline plays,
    /// standing for it where it is first placed -- the earliest, the lowest voice of two that start
    /// together -- with how many places play it and on which voices; then each kept off the
    /// timeline (`kept`) that none plays.
    pub fn listed_clips(&self) -> Vec<ListedClip> {
        let mut out: Vec<(ListedClip, (u32, usize))> = Vec::new();
        for v in 0..3 {
            for (k, c) in self.arrangement[v].iter().enumerate() {
                match out.iter_mut().find(|l| l.0.seq == c.seq) {
                    Some((l, at)) => {
                        l.uses += 1;
                        l.voices |= 1 << v;
                        if (c.start, v) < *at {
                            (l.at, *at) = (Listed::Placed(v, k), (c.start, v));
                        }
                    }
                    None => out.push((ListedClip { seq: c.seq, at: Listed::Placed(v, k), uses: 1, voices: 1 << v }, (c.start, v))),
                }
            }
        }
        for (k, c) in self.kept.iter().enumerate() {
            if !out.iter().any(|l| l.0.seq == c.seq) {
                out.push((ListedClip { seq: c.seq, at: Listed::Kept(k), uses: 0, voices: 0 }, (u32::MAX, 0)));
            }
        }
        out.sort_by_key(|l| l.0.seq);
        out.into_iter().map(|l| l.0).collect()
    }

    /// The clip a listed clip stands for.
    pub fn listed(&self, at: Listed) -> Option<&ClipInst> {
        match at {
            Listed::Placed(v, k) => self.arrangement.get(v)?.get(k),
            Listed::Kept(k) => self.kept.get(k),
        }
    }

    /// A copy of the listed clip at `at`, kept off the timeline: a pattern of its own holding what
    /// the clip plays, under its name and transpose. Refused where the song holds as many patterns
    /// as a clip can name.
    pub fn duplicate_listed(&mut self, at: Listed) -> Result<u8, String> {
        let c = self.listed(at).ok_or("no such clip")?.clone();
        self.keep_copy_of(&c)
    }

    /// A copy of clip `c`, kept off the timeline: a pattern of its own holding what `c` plays, under
    /// its name and transpose.
    pub fn keep_copy_of(&mut self, c: &ClipInst) -> Result<u8, String> {
        let seq = self.new_pattern(c)?;
        self.kept.push(ClipInst { start: 0, seq, offset: 0, len: 0, ..c.clone() });
        Ok(seq)
    }

    // A new pattern holding what clip `c` plays.
    fn new_pattern(&mut self, c: &ClipInst) -> Result<u8, String> {
        if self.pool.len() >= 256 {
            return Err("a song holds 256 clip patterns".into());
        }
        let (note, cmd) = self.clip_content(c);
        self.pool.push(note);
        self.cmds.push(cmd);
        Ok((self.pool.len() - 1) as u8)
    }

    /// Take the listed clip of pattern `seq` off the timeline, every place that plays it, keeping it
    /// in the list; one the timeline does not play, out of the song.
    pub fn delete_listed(&mut self, seq: u8) {
        let Some(at) = self.listed_clips().into_iter().find(|l| l.seq == seq).map(|l| l.at) else { return };
        if let Some(c) = self.listed(at).cloned().filter(|_| matches!(at, Listed::Placed(..))) {
            for a in self.arrangement.iter_mut() {
                a.retain(|x| x.seq != seq);
            }
            self.keep_unplaced(&c);
        } else {
            self.kept.retain(|x| x.seq != seq);
        }
    }

    /// Keep clip `c` in the list where the timeline no longer plays its pattern and the list has it
    /// nowhere else: a clip taken off the timeline stays in the clip list until it is deleted there.
    pub fn keep_unplaced(&mut self, c: &ClipInst) {
        if !self.arrangement.iter().flatten().chain(&self.kept).any(|x| x.seq == c.seq) {
            self.kept.push(ClipInst { start: 0, ..c.clone() });
        }
    }

    /// Name the listed clip of pattern `seq`, everywhere it stands: a name follows the pattern.
    pub fn rename_listed(&mut self, seq: u8, name: &str) {
        for c in self.arrangement.iter_mut().flatten().chain(self.kept.iter_mut()).filter(|c| c.seq == seq) {
            c.name = name.to_string();
        }
    }

    /// Put the listed clip at `at` on voice `v` at tick `start`, on top: its own pattern -- a linked
    /// copy of a placed one, a kept one placed -- or, with `copy`, a pattern of its own.
    pub fn place_listed(&mut self, at: Listed, v: usize, start: u32, copy: bool) -> Result<(), String> {
        let c = self.listed(at).ok_or("no such clip")?.clone();
        if v >= 3 {
            return Err("no such voice".into());
        }
        let c = if copy { ClipInst { seq: self.new_pattern(&c)?, offset: 0, len: 0, ..c } } else { c };
        self.arrangement[v].push(ClipInst { start, ..c });
        Ok(())
    }

    // Merge two sequential (non-overlapping) clips on a voice into one new pattern
    // spanning the earlier clip's start to the later's end, the gap filled with holds -- no
    // gate-off is written for it. `bake` = auto-transpose: fold each source clip's transpose
    // into its notes so the merged clip (transpose 0) plays identically. `!bake` = merge notes as-is:
    // keep the bytes and use the earlier clip's transpose (the later clip's pitch then
    // shifts). New pattern appended (copy-on-write); the earlier clip's name is kept.
    pub fn merge_clips(&mut self, v: usize, ia: usize, ib: usize, bake: bool) {
        let n = self.arrangement.get(v).map_or(0, |a| a.len());
        if v >= 3 || ia >= n || ib >= n || ia == ib { return; }
        let (fi, si) = if self.arrangement[v][ia].start <= self.arrangement[v][ib].start { (ia, ib) } else { (ib, ia) };
        let f = self.arrangement[v][fi].clone();
        let s = self.arrangement[v][si].clone();
        let (f_note, f_cmd) = self.clip_content(&f); // played windows only
        let (s_note, s_cmd) = self.clip_content(&s);
        let (f_len, s_len) = (f_note.len() / 4, s_note.len() / 4);
        let f_end = f.start + f_len as u32;
        if s.start < f_end { return; } // overlapping -> not a sequential merge
        let new_len = (s.start + s_len as u32 - f.start) as usize;
        let mut note = vec![0u8; new_len * 4];
        let mut cmd = vec![0u8; new_len * 3];
        let place = |dst: &mut [u8], dcmd: &mut [u8], src: &[u8], scmd: &[u8], off: usize, tr: u8| {
            for k in 0..src.len() / 4 {
                let d = (off + k) * 4;
                dst[d] = if bake { bake_note(src[k * 4], src[k * 4 + 1], tr) } else { src[k * 4] };
                dst[d + 1..d + 4].copy_from_slice(&src[k * 4 + 1..k * 4 + 4]);
                dcmd[(off + k) * 3..(off + k) * 3 + 3].copy_from_slice(&scmd[k * 3..k * 3 + 3]);
            }
        };
        place(&mut note, &mut cmd, &f_note, &f_cmd, 0, f.transpose);
        place(&mut note, &mut cmd, &s_note, &s_cmd, (s.start - f.start) as usize, s.transpose);
        // each clip's played wheel over the rows it plays, where it plays them in the merge -- and
        // the wheel at rest over one that had none, rather than the other's held on into it
        let rows = |c: &ClipInst, len: usize, at: u32| -> Option<Played> {
            let o = c.offset as f64;
            self.played_rows(c.seq as usize, o..o + len as f64, (at - f.start) as f64 - o)
        };
        let (pf, ps) = (rows(&f, f_len, f.start), rows(&s, s_len, s.start));
        let played = (pf.is_some() || ps.is_some()).then(|| {
            let rest = |at: u32| Played { samples: vec![((at - f.start) as f64, 0.0)], tolerance: 0.0 };
            let (a, b) = (pf.unwrap_or_else(|| rest(f.start)), ps.unwrap_or_else(|| rest(s.start)));
            Played { tolerance: a.tolerance.max(b.tolerance), samples: a.samples.into_iter().chain(b.samples).collect() }
        });
        let new_seq = self.pool.len() as u8;
        self.pool.push(note);
        self.cmds.push(cmd);
        self.set_played(new_seq as usize, played);
        self.arrangement[v][fi].seq = new_seq;
        self.arrangement[v][fi].offset = 0; // the merged pattern is played whole
        self.arrangement[v][fi].len = 0;
        self.arrangement[v][fi].transpose = if bake { 0 } else { f.transpose };
        self.arrangement[v].remove(si);
    }

    // Split a clip into two at an absolute tick (strictly inside it): the first half
    // keeps [start, tick), a new clip takes [tick, end). Both are new patterns (copy-
    // on-write) and inherit the clip's transpose + name; playback is unchanged.
    pub fn split_clip(&mut self, v: usize, index: usize, tick: u32) {
        let n = self.arrangement.get(v).map_or(0, |a| a.len());
        if v >= 3 || index >= n { return; }
        let c = self.arrangement[v][index].clone();
        let len = self.played_len(&c);
        if tick <= c.start || tick >= c.start + len { return; } // must land strictly inside
        let cut = (tick - c.start) as usize;
        let (note, cmd) = self.clip_content(&c); // split the played window (drops inactive data)
        let (o, mid, end) = (c.offset as f64, (c.offset as usize + cut) as f64, (c.offset + len) as f64);
        let (pa, pb) = (self.played_rows(c.seq as usize, o..mid, -o), self.played_rows(c.seq as usize, mid..end, -mid));
        let a_seq = self.pool.len() as u8;
        self.pool.push(note[..cut * 4].to_vec());
        self.cmds.push(cmd[..cut * 3].to_vec());
        self.set_played(a_seq as usize, pa);
        let b_seq = self.pool.len() as u8;
        self.pool.push(note[cut * 4..].to_vec());
        self.cmds.push(cmd[cut * 3..].to_vec());
        self.set_played(b_seq as usize, pb);
        self.arrangement[v][index].seq = a_seq; // first half; start/transpose/name unchanged
        self.arrangement[v][index].offset = 0;  // both halves are played whole
        self.arrangement[v][index].len = 0;
        let b = ClipInst { start: tick, transpose: c.transpose, seq: b_seq, name: c.name.clone(), offset: 0, len: 0 };
        self.arrangement[v].insert(index + 1, b);
    }

    // Z-order for painting, top first: arrangement-vector order, later = more recently
    // moved = on top. (Empty bars are dropped at import, so there is no pattern-00
    // special case; an empty clip a composer makes is just an ordinary clip.)
    fn paint_order(&self, v: usize) -> Vec<usize> {
        (0..self.arrangement[v].len()).rev().collect()
    }

    // Paint a voice's clips into visible segments, top-down (see paint_order). The top
    // clip wins its whole range; lower clips keep only the parts no higher clip covers
    // -- so a dragged clip cuts its neighbours on either side, and can split one whose
    // middle it lands in. Non-destructive: pattern data is untouched. Sorted by start.
    pub fn segments(&self, v: usize) -> Vec<Seg> {
        let clips = &self.arrangement[v];
        let mut painted: Vec<(u32, u32)> = Vec::new();
        let mut segs: Vec<Seg> = Vec::new();
        for idx in self.paint_order(v) {           // top of z-order first
            let c = &clips[idx];
            let pl = self.played_len(c);            // timeline extent = the played window
            if pl == 0 { continue; }
            for (s, e) in subtract(c.start, c.start + pl, &painted) {
                // pattern step of this piece = the clip's window offset + the tick into it
                segs.push(Seg { clip: idx, start: s, offset: c.offset + (s - c.start), len: e - s });
            }
            insert_range(&mut painted, c.start, c.start + pl);
        }
        segs.sort_by_key(|s| s.start);
        segs
    }

    // Ranges on a voice's timeline where a clip is hidden under a higher one (data
    // present but not playing) -- for the arrangement's "something underneath" cue.
    // Same top-down walk as segments(); collects each clip's already-covered parts.
    pub fn occluded(&self, v: usize) -> Vec<(u32, u32)> {
        let clips = &self.arrangement[v];
        let mut painted: Vec<(u32, u32)> = Vec::new();
        let mut hidden: Vec<(u32, u32)> = Vec::new();
        for idx in self.paint_order(v) {
            let c = &clips[idx];
            let pl = self.played_len(c);
            if pl == 0 { continue; }
            for h in intersect(c.start, c.start + pl, &painted) { hidden.push(h); }
            insert_range(&mut painted, c.start, c.start + pl);
        }
        let mut merged: Vec<(u32, u32)> = Vec::new();
        hidden.sort_by_key(|r| r.0);
        for (s, e) in hidden {
            match merged.last_mut() {
                Some(last) if s <= last.1 => last.1 = last.1.max(e),
                _ => merged.push((s, e)),
            }
        }
        merged
    }

    /// Where the last clip on the song's longest voice ends: past it the song has nothing.
    pub fn clips_end(&self) -> u32 {
        self.arrangement.iter().flat_map(|a| a.iter().map(|k| k.start + self.played_len(k))).max().unwrap_or(0)
    }

    /// The loop's three points where the loop is on, whatever Last clip wins says, as (start, loop
    /// point, end): the export plays from the start to the end and goes back to the loop point, every
    /// voice together. None where the export plays from the top to the last clip's end.
    pub fn export_range(&self) -> Option<(u32, u32, u32)> {
        (self.loop_on && self.loop_r < self.loop_b && self.loop_a < self.loop_b)
            .then_some((self.loop_a, self.loop_r, self.loop_b))
    }

    /// Every voice plays to one end and goes back with the others, a voice out of clips playing empty
    /// steps to it: under Last clip wins, and wherever the loop is on. Otherwise each voice loops at
    /// its own end.
    pub fn voices_together(&self) -> bool {
        self.params.last_clip_wins || self.export_range().is_some()
    }

    /// Where voice `v` goes back to when it loops on its own: its `tunerestart`th clip in time, as an
    /// index into its arrangement, which keeps the order the clips were placed in.
    pub fn loop_clip(&self, v: usize) -> Option<usize> {
        let a = &self.arrangement[v];
        let mut by_time: Vec<usize> = (0..a.len()).collect();
        by_time.sort_by_key(|&k| a[k].start);
        by_time.get(self.params.tunerestart as usize).copied()
    }

    /// The song as exported under `export_range`: from the start point to the end point, shifted to
    /// tick 0 -- a placement crossing either keeping the part inside, and one crossing the loop point
    /// cut there, so each voice has an orderlist entry beginning on it to go back to. Where the loop
    /// point lies before the start, the stretch from it to the end is pasted after the end, so the
    /// export plays start to end and then loop point to end, over and over.
    pub fn export_cut(&self) -> Option<ExportCut> {
        let (a, r, b) = self.export_range()?;
        // what plays, as stretches of the song's ticks and the tick each lands on
        let mut stretches = vec![(a, b, 0u32)];
        if r < a {
            stretches.push((r, b, b - a));
        }
        let back = if r < a { b - a } else { r - a };
        let end = stretches.iter().map(|&(f, t, at)| at + t - f).max().unwrap_or(0);
        let mut s = self.clone();
        for v in 0..3 {
            let mut out: Vec<ClipInst> = Vec::new();
            for c in &self.arrangement[v] {
                let (c0, c1) = (c.start, c.start + self.played_len(c));
                for &(f, t, at) in &stretches {
                    let (mut t0, p1) = (c0.max(f), c1.min(t));
                    // never a piece of no steps: a `len` of 0 is the whole pattern
                    for cut in [r, p1] {
                        if cut > t0 && cut <= p1 {
                            out.push(ClipInst { start: at + t0 - f, offset: c.offset + (t0 - c0), len: cut - t0, ..c.clone() });
                            t0 = cut;
                        }
                    }
                }
            }
            s.arrangement[v] = out;
        }
        for (seat, evs) in s.automation.iter_mut().enumerate() {
            *evs = self.automation[seat].iter().flat_map(|e| {
                let t = u16::from_le_bytes([e[0], e[1]]) as u32;
                stretches.iter().filter(move |&&(f, to, _)| f <= t && t < to)
                    .filter_map(move |&(f, _, at)| u16::try_from(at + t - f).ok())
                    .map(move |n| { let [lo, hi] = n.to_le_bytes(); [lo, hi, e[2], e[3], e[4]] })
            }).collect();
        }
        let (start, swung) = self.in_force_at(a);
        let held = stretches.iter().flat_map(|&(f, t, at)| {
            self.held_at(&[a, r]).into_iter().filter(move |x| f <= x.1 && x.1 < t).map(move |(v, n)| (v, at + n - f))
        }).collect();
        Some(ExportCut { song: s, song_loop: (back, end), start, swung, stretches, held, switched: self.switched_at(a) })
    }

    /// The notes that play with the instrument of the note before them in their clip where one of the ticks
    /// `at` comes between the two, as (voice, tick).
    pub fn held_at(&self, at: &[u32]) -> Vec<(u8, u32)> {
        let mut out = Vec::new();
        for v in 0..3 {
            for g in self.segments(v) {
                let Some(st) = self.arrangement[v].get(g.clip).and_then(|c| self.pool.get(c.seq as usize)) else { continue };
                // (tick, instrument) of the segment's notes
                let notes: Vec<(u32, u8)> = (0..g.len)
                    .filter_map(|i| st.get(4 * (g.offset + i) as usize..).and_then(|s| s.get(..4)).map(|s| (g.start + i, s)))
                    .filter(|(_, s)| crate::pack3::is_note(s[0])).map(|(t, s)| (t, s[2])).collect();
                out.extend(notes.windows(2).filter(|w| w[0].1 == w[1].1 && at.iter().any(|&c| w[0].0 < c && c <= w[1].0)).map(|w| (v as u8, w[1].0)));
            }
        }
        out
    }

    /// What the song's sticky commands have in force at `tick`, as the editor's seek replays them
    /// (`edpack3`'s `replay_walk`): the last of each kind before it on each voice, in the order they
    /// played -- the tempo and the swing, the volume, the filter, its cutoff and the filter program a
    /// re-point starts, a voice's filter routing and, under Sticky ARP, its selected arpeggio -- and
    /// the ticks the swing has run since it last began.
    pub fn in_force_at(&self, tick: u32) -> (Vec<(u8, [u8; 3])>, u32) {
        use crate::cmds as c;
        let evs = self.commands_before(tick, |k| matches!(k[0], c::TEMPO | c::VOLUME | c::SWING) || (k[0] == c::ARP && self.params.arp_sticky != 0));
        let swung = tick - evs.iter().filter(|e| e.3[0] == c::SWING).map(|e| e.0).last().unwrap_or(0);
        let key = |e: &(u32, u8, u8, [u8; 3])| (e.1, e.3[0]);
        let last = evs.iter().enumerate()
            .filter(|&(i, e)| !evs[i + 1..].iter().any(|x| key(x) == key(e)))
            .map(|(_, e)| (e.1, e.3))
            .collect();
        (last, swung)
    }

    /// What each voice's Note start switches are set to at `tick` (`pack3::nst`), played to it from the top.
    pub fn switched_at(&self, tick: u32) -> [u8; 3] {
        self.commands_before(tick, |k| k[0] == crate::cmds::NST).iter().fold([0; 3], |mut s, e| {
            s[e.1 as usize] = crate::pack3::nst::Op::of(e.3[1], e.3[2]).on(s[e.1 as usize]);
            s
        })
    }

    // The commands `want` takes that play before `tick`, in the order they play, as (tick, voice, its
    // order within the tick, the command): a step's on an automation lane before its clip's, and the
    // global lane's on voice 1, ahead of both, as the packer places them.
    fn commands_before(&self, tick: u32, want: impl Fn(&[u8; 3]) -> bool) -> Vec<(u32, u8, u8, [u8; 3])> {
        let mut evs: Vec<(u32, u8, u8, [u8; 3])> = Vec::new();
        for v in 0..3 {
            for g in self.segments(v) {
                let Some(cl) = self.arrangement[v].get(g.clip).and_then(|k| self.cmds.get(k.seq as usize)) else { continue };
                for i in 0..g.len.min(tick.saturating_sub(g.start)) {
                    let o = 3 * (g.offset + i) as usize;
                    if let Some(k) = cl.get(o..o + 3).map(|k| [k[0], k[1], k[2]]).filter(|k| want(k)) {
                        evs.push((g.start + i, v as u8, 2, k));
                    }
                }
            }
        }
        for (seat, list) in self.automation.iter().enumerate() {
            for e in list {
                let (t, k) = (u16::from_le_bytes([e[0], e[1]]) as u32, [e[2], e[3], e[4]]);
                if t < tick && want(&k) {
                    evs.push(if seat == 3 { (t, 0, 0, k) } else { (t, seat as u8, 1, k) });
                }
            }
        }
        evs.sort_by_key(|e| (e.0, e.1, e.2));
        evs
    }

    // Lower the positioned arrangement into the gapless engine orderlists. Pure (no
    // FFI) so it is unit-testable. Returns per-voice (transpose, seq) pair bytes + the
    // loop entry index, plus generated sequences to append to the pool (gap rests and
    // overlap-clipped copies), appended in this order after the real pool (indices
    // start right after it). A contiguous, overlap-free arrangement yields zero extras
    // and the exact raw 1.7 orderlist.
    // ---- the sweep generators -------------------------------------------------------------------
    // Every linear sweep -- the 1.7 pulse triangle (PMIN/PMAX/PRATE/PV0/dir) and the cutoff one
    // (FMIN/FMAX/FRATE/FV0/dir/latch) -- lowered to curve rows by running the player's own
    // arithmetic frame by frame and run-length-encoding the per-frame deltas. This is the
    // generator behind the Sweep source, and its rows are the slot's own curve, which the packer
    // plays like any.
    //
    // Ramp-only, both kinds: both accumulators are seeded absolutely at the trigger (the pulse
    // from PV0, the cutoff from byte 13), so ramps off that seed are all a sweep needs -- except
    // that the pulse seed is folded into the first step where the origin plays it that way.

    /// The pulse sweep's rows for `instr`'s knobs, or None when the rate is 0 and there is no
    /// sweep. With `seed_fold` the start is folded into the first step exactly as the packer folds
    /// it for a generated curve (`seed_first_step`), which every origin but GoatTracker and SID-Wizard
    /// plays: a `Set` at the first stepped value, then the rest of the ramp.
    fn pulse_sweep_rows(&self, instr: usize, seed_fold: bool) -> Result<Option<(Vec<CurveRow>, usize)>, String> {
        let [pmin, pmax, prate, pv0] = self.instr_pw12[instr].map(|v| v & 0xfff);
        if prate == 0 {
            return Ok(None);
        }
        let down = self.instr_sweepgen[instr][0] & SWEEP_DOWN != 0;
        let (vals, at) = sweep_cycle(pv0, down as u8, |v, d| {
            // the 1.7 pulse sweep, componentwise, 12-bit
            if d == 0 {
                let v = (v + prate) & 0xfff;
                (v, if v >= pmax { 1 } else { 0 })
            } else {
                let v = (v.wrapping_sub(prate)) & 0xfff;
                (v, if v < pmin { 0 } else { 1 })
            }
        });
        let (rows, pre) = ramp_rows(&vals, at, pv0, 0x1000, 1);
        check_sweep_bytes(&rows, pre, "pulse")?;
        if !seed_fold {
            return Ok(Some((rows, pre)));
        }
        use crate::pack3::curve::Row;
        let seed = pv0 as u32;
        let r: Vec<Row> = rows.iter().map(|&r| r.into()).collect();
        let (r2, p2) = crate::pack3::curve::seed_first_step(&r, pre, seed);
        let rows = r2.into_iter().map(|r| match r {
            Row::Set(v) => CurveRow::Set(v as u16),
            Row::Ramp { d, n } => CurveRow::Ramp { d: d as i16, n: n as u8 },
        }).collect();
        Ok(Some((rows, p2)))
    }

    /// The cutoff sweep's rows for `instr`'s knobs, or None when there is no rate and no latch.
    /// A latch with no rate still sweeps -- it parks at a peak -- so it still generates.
    fn cutoff_sweep_rows(&self, instr: usize) -> Result<Option<(Vec<CurveRow>, usize)>, String> {
        let g = self.instr_sweepgen[instr];
        let (fmin, fmax, frate, fv0) = (g[1], g[2], g[3], self.instruments[instr * 19 + 13]);
        let latch = g[4] & SWEEP_LATCH != 0;
        if frate == 0 && !latch {
            return Ok(None);
        }
        let (vals, at) = sweep_cycle(fv0 as u16, (g[4] & SWEEP_DOWN != 0) as u8, |v, d| {
            // the 1.7 cutoff sweep, 8-bit. dir 2 is the latch: parked at a peak for good, which is a curve
            // that stops -- the state repeats immediately and the cycle is one frame of zero
            // delta, i.e. a park row.
            if d == 2 {
                return (v, 2);
            }
            if d == 0 {
                let nv = (v as u8).wrapping_add(frate) as u16;
                if nv >= fmax as u16 {
                    if latch { (fmax as u16, 2) } else { (nv, 1) }
                } else { (nv, 0) }
            } else {
                let nv = (v as u8).wrapping_sub(frate) as u16;
                if nv < fmin as u16 {
                    if latch { (fmin as u16, 2) } else { (nv, 0) }
                } else { (nv, 1) }
            }
        });
        let (rows, pre) = ramp_rows(&vals, at, fv0 as u16, 0x100, 256);
        check_sweep_bytes(&rows, pre, "cutoff")?;
        Ok(Some((rows, pre)))
    }

    /// Write instrument `instr`'s pulse (`slot` 2) or cutoff (3) curve from its sweep knobs and arm
    /// the slot, or disarm it when the knobs make no sweep. `gt` is whether the song packs under
    /// GoatTracker's rule for the width a note starts on (`pack3::width_runs_on_for_song`), which decides
    /// the pulse seed fold and is recorded in `SWEEP_SEEDFOLD`. The mode bit is not consulted -- the caller decides that a
    /// knob changed. Nothing is written when the knobs make a curve too long to hold.
    pub fn sweep_generate(&mut self, instr: usize, slot: usize, gt: bool) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS || !matches!(slot, 2 | 3) {
            return Err(format!("no sweep in instrument {instr:02X} slot {slot}"));
        }
        let (rows, arm) = if slot == 2 { (self.pulse_sweep_rows(instr, !gt)?, 0x10) } else { (self.cutoff_sweep_rows(instr)?, 0x20) };
        if slot == 2 {
            let f = &mut self.instr_sweepgen[instr][0];
            *f = (*f & !SWEEP_SEEDFOLD) | if gt { 0 } else { SWEEP_SEEDFOLD };
        }
        let b = instr * 19 + 15;
        match rows {
            Some((rows, pre)) => {
                self.write_generated_curve(instr, slot, rows, pre)?;
                self.instruments[b] |= arm;
            }
            // Disarmed, and the lane left where it is: it may be a table the composer drew, and
            // an unarmed lane plays nothing either way.
            None => self.instruments[b] &= !arm,
        }
        Ok(())
    }

    /// The source a pulse (`slot` 2) or cutoff (3) panel shows: 0 Sweep, 1 Table, 2 Curve. Sweep
    /// is the generator's mode or a slot with no armed lane at all -- there is nothing a knob
    /// could overwrite there, so no instrument needs a stored default.
    pub fn sweep_source(&self, instr: usize, slot: usize) -> usize {
        let (arm, g) = if slot == 2 { (0x10, self.instr_sweepgen[instr][0]) } else { (0x20, self.instr_sweepgen[instr][4]) };
        if g & SWEEP_GEN != 0 || self.instruments[instr * 19 + 15] & arm == 0 {
            return 0;
        }
        let rows = self.lanes.get(self.instr_lanes[instr][slot] as usize).map_or(false, |l| !l.rows.is_empty());
        if rows { 2 } else { 1 }
    }

    /// Flip a pulse or cutoff slot's source. Sweep writes no program, as the vibrato's does not:
    /// it takes the mode bit and the binding, and whatever the slot holds keeps
    /// playing until a knob moves. Table and Curve play the slot's program when it is of that kind
    /// and otherwise start one, on an empty lane and over the other kind alike, so the switch never
    /// does nothing. The program replaced is left
    /// as it is -- a curve stays in the gallery, a table with any other instrument playing it --
    /// and the flip is one undo step.
    ///
    /// The pulse has no Table: player3 plays a pulse program only as a curve and the packer refuses
    /// a pulse table, so the panel does not offer one. `src` 1 there arms the lane as it stands,
    /// which is what an imported pulse table arrives as, and Curve over it is the way back to a
    /// song that plays.
    pub fn set_sweep_source(&mut self, instr: usize, slot: usize, src: usize) {
        if instr >= NUM_INSTRUMENTS || !matches!(slot, 2 | 3) { return }
        let (arm, fi) = if slot == 2 { (0x10u8, 0usize) } else { (0x20u8, 4usize) };
        if src == 0 {
            self.instr_sweepgen[instr][fi] |= SWEEP_GEN;
            if slot == 2 {
                let gt = crate::pack3::width_runs_on_for_song(self);
                let f = &mut self.instr_sweepgen[instr][0];
                *f = (*f & !SWEEP_SEEDFOLD) | if gt { 0 } else { SWEEP_SEEDFOLD };
            }
            return;
        }
        self.instr_sweepgen[instr][fi] &= !SWEEP_GEN;
        let (table, curve) = self.lanes.get(self.instr_lanes[instr][slot] as usize)
            .map_or((false, false), |l| (!l.data.is_empty(), !l.rows.is_empty()));
        match src {
            2 if !curve => self.add_curve_program(instr, slot),
            // detached first: `add_program` grows the lane the slot points at, which is the curve
            1 if slot == 3 && !table => {
                self.instr_lanes[instr][slot] = 0;
                self.add_program(instr, slot, NEW_TABLE_STEPS);
            }
            _ => {}
        }
        self.instruments[instr * 19 + 15] |= arm;
    }

    /// Turn a sweep's knobs and, in Sweep mode, regenerate its curve. `knobs` is [min, max, rate,
    /// start] -- 12-bit for the pulse (`instr_pw12`), 8-bit for the cutoff -- and `flags` the
    /// SWEEP_DOWN / SWEEP_LATCH bits. A setting no curve can hold is refused whole.
    pub fn set_sweep(&mut self, instr: usize, slot: usize, knobs: [u16; 4], flags: u8) -> Result<(), String> {
        if instr >= NUM_INSTRUMENTS || !matches!(slot, 2 | 3) { return Err(format!("no sweep in instrument {instr:02X} slot {slot}")) }
        let was = (self.instr_pw12[instr], self.instr_sweepgen[instr], self.instruments[instr * 19..instr * 19 + 19].to_vec(),
                   self.lanes.len(), self.instr_lanes[instr]);
        let generator = self.sweep_source(instr, slot) == 0;
        let keep = SWEEP_DOWN | SWEEP_LATCH;
        if slot == 2 {
            for (k, v) in knobs.iter().enumerate() {
                self.set_pw_sweep(instr, k, *v & 0xfff);
            }
            let f = &mut self.instr_sweepgen[instr][0];
            *f = (*f & !SWEEP_DOWN) | (flags & SWEEP_DOWN);
        } else {
            let g = &mut self.instr_sweepgen[instr];
            g[1] = knobs[0] as u8;
            g[2] = knobs[1] as u8;
            g[3] = knobs[2] as u8;
            g[4] = (g[4] & !keep) | (flags & keep);
            self.instruments[instr * 19 + 13] = knobs[3] as u8;
        }
        if !generator {
            return Ok(());
        }
        let fi = if slot == 2 { 0 } else { 4 };
        self.instr_sweepgen[instr][fi] |= SWEEP_GEN;
        let res = self.sweep_generate(instr, slot, crate::pack3::width_runs_on_for_song(self));
        if res.is_err() {
            self.instr_pw12[instr] = was.0;
            self.instr_sweepgen[instr] = was.1;
            self.instruments[instr * 19..instr * 19 + 19].copy_from_slice(&was.2);
            self.lanes.truncate(was.3);
            self.instr_lanes[instr] = was.4;
        }
        res
    }

    /// Move the 1.7 record's sweep fields -- the pulse's 8-bit forms (bytes 6-9, whose 12-bit field
    /// `from_save` has already derived), the cutoff's min/max/rate (bytes 11, 12, 14), both
    /// directions (byte 10 bit 4, byte 15 bit 0) and the latch (byte 10 bit 0) -- into
    /// `instr_sweepgen`, zero them in the record, and generate the curve of every sweep the record
    /// played. The pulse's min/max/rate already live in `instr_pw12`. Returns how many generated.
    ///
    /// A sweep played when its lane was not armed and it had a rate (or, for the cutoff, a latch):
    /// the packer's own two tests. Idempotent -- a second pass finds the record fields zero and the
    /// sweeps armed. A sweep whose curve cannot be held keeps the mode bit with nothing armed,
    /// which the packer refuses by name rather than a load quietly dropping it.
    pub fn promote_sweeps(&mut self) -> usize {
        let gt = crate::pack3::width_runs_on_for_song(self);
        let mut moved = 0;
        for i in 0..NUM_INSTRUMENTS {
            let b = i * 19;
            if self.instruments[b..b + 19].iter().all(|&x| x == 0) { continue }
            let r = self.instruments[b..b + 19].to_vec();
            if r[10] & 0x10 != 0 { self.instr_sweepgen[i][0] |= SWEEP_DOWN; }
            if r[11] | r[12] | r[14] != 0 || r[10] & 1 != 0 || r[15] & 1 != 0 {
                let g = &mut self.instr_sweepgen[i];
                g[1] = r[11];
                g[2] = r[12];
                g[3] = r[14];
                g[4] = (g[4] & !(SWEEP_DOWN | SWEEP_LATCH))
                    | if r[15] & 1 != 0 { SWEEP_DOWN } else { 0 }
                    | if r[10] & 1 != 0 { SWEEP_LATCH } else { 0 };
            }
            self.instruments[b + 6..b + 10].fill(0);   // the pulse's 8-bit forms: `instr_pw12` holds them
            self.instruments[b + 10] &= !0x11;
            self.instruments[b + 11] = 0;
            self.instruments[b + 12] = 0;
            self.instruments[b + 14] = 0;
            self.instruments[b + 15] &= !1;
            let g = self.instr_sweepgen[i];
            if r[15] & 0x10 == 0 && self.instr_pw12[i][2] & 0xfff != 0 && g[0] & SWEEP_GEN == 0 {
                self.instr_sweepgen[i][0] |= SWEEP_GEN;
                if self.sweep_generate(i, 2, gt).is_ok() { moved += 1; }
            }
            if r[15] & 0x20 == 0 && (g[3] != 0 || g[4] & SWEEP_LATCH != 0) && g[4] & SWEEP_GEN == 0 {
                self.instr_sweepgen[i][4] |= SWEEP_GEN;
                if self.sweep_generate(i, 3, gt).is_ok() { moved += 1; }
            }
        }
        moved
    }

    pub(crate) fn lower(&self) -> Lowered {
        let mut loops = [0u8; 3];
        let mut entries: [Vec<(i32, u32)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        // Last clip wins, or the loop on: every voice plays to the song's end and they go back to
        // tick 0 together
        let end = self.voices_together().then(|| self.clips_end());
        for v in 0..3 {
            let loop_clip = self.loop_clip(v);
            let mut cursor: u32 = 0;
            let mut loop_set = false;
            for seg in self.segments(v) {
                if seg.start > cursor {            // gap -> rest sequence(s)
                    // split into <=255-step chunks (the packed step count is a byte).
                    let mut gap = seg.start - cursor;
                    while gap > 0 {
                        let chunk = gap.min(255);
                        entries[v].push((-1, chunk));
                        gap -= chunk;
                    }
                }
                if Some(seg.clip) == loop_clip && !loop_set { loops[v] = entries[v].len() as u8; loop_set = true; }
                // Same <=255-step split as the gap above, and for the same reason: the packed step
                // count is a byte. A 256-step clip pushed as one entry would become a zero-step
                // sequence and the engine would walk straight past it -- the whole clip silently
                // skipped in one tick. Consecutive entries carrying
                // the same transpose play identically to one long entry.
                let mut done: u32 = 0;
                loop {
                    let chunk = (seg.len - done).min(255);
                    entries[v].push((seg.clip as i32, chunk));
                    done += chunk;
                    if done >= seg.len { break; }  // a 0-length segment still emits its entry
                }
                cursor = seg.start + seg.len;
            }
            if let Some(end) = end.filter(|_| !entries[v].is_empty()) {
                // ...a voice out of clips playing empty steps to it, as a gap between clips does
                let mut gap = end - cursor;
                while gap > 0 {
                    let chunk = gap.min(255);
                    entries[v].push((-1, chunk));
                    gap -= chunk;
                }
                loops[v] = 0;
            }
            if entries[v].is_empty() {
                // A voice with no clips still needs an orderlist: an empty one leaves the engine
                // loading entry 0 out of a store nothing ever wrote, which is sequence 0, so the
                // empty voice would play another voice's pattern. One
                // looping rest is silence, and putting it here (not in a walk) is what keeps the
                // preview and the packed export playing the same thing.
                entries[v].push((-1, 1));
            }
        }
        Lowered { loops, entries }
    }

    // Map an engine playhead (orderlist entry index within a voice + step within that
    // entry) to (fluffy clip index or -1 when in a gap/rest, absolute tick on the
    // voice timeline). This is the rest-aware remap: the engine orderlist includes
    // rests, so its entry index is not the fluffy clip index once gaps exist.
    pub fn playhead_map(&self, v: usize, ol_pos: u8, step: u16) -> (i32, u32) {
        let entries = &self.lower().entries[v];
        let tick: u32 = entries.iter().take(ol_pos as usize).map(|e| e.1).sum();
        let clip = entries.get(ol_pos as usize).map(|e| e.0).unwrap_or(-1);
        (clip, tick + step as u32)
    }

    // Inverse of playhead_map: for a target tick, each voice's (engine orderlist entry,
    // step within it). Per voice because each has its own rest-filled orderlist. A tick
    // in a gap lands on the rest entry (voice stays silent); past the end clamps to the
    // last entry's last step.
    pub fn seek_map(&self, tick: u32) -> [(u8, u16); 3] {
        self.seek_map_ticks([tick; 3])
    }

    // The lowered arrangement's tick geometry, captured once: per voice the entry spans and the
    // (one pass, loop target tick) pair the player's orderlist wrap is made of. `seek_map_wrapped`
    // is one call of this; a caller inverting thousands of ticks captures it once rather than
    // lowering the song per tick.
    pub fn seats(&self) -> Seats {
        let lo = self.lower();
        let spans: [Vec<u32>; 3] = std::array::from_fn(|v| lo.entries[v].iter().map(|e| e.1).collect());
        // A run of entries naming one clip is one segment's chunks, and a run of rests is one
        // gap's: `lower` emits a gap only before a segment, and the same clip twice in a row only
        // when overlap painting splits it, which puts another clip between the two.
        let instance = std::array::from_fn(|v| {
            let es = &lo.entries[v];
            let mut out = Vec::with_capacity(es.len());
            let (mut i, mut t) = (0usize, 0u32);
            while i < es.len() {
                let j = i + es[i..].iter().take_while(|e| e.0 == es[i].0).count();
                let span: u32 = es[i..j].iter().map(|e| e.1).sum();
                out.extend(std::iter::repeat((t, span)).take(j - i));
                t += span;
                i = j;
            }
            out
        });
        let wrap = std::array::from_fn(|v| {
            let total: u32 = spans[v].iter().sum();
            let lt: u32 = spans[v].iter().take(lo.loops[v] as usize).sum();
            (total, lt)
        });
        Seats { spans, instance, wrap }
    }

    // `seek_map` for a playing transport: each voice folded into its own pass first. seek_map
    // clamps past the end, which is right for a seek target (where the composer asked to go) and
    // wrong for a cursor (where the player is): the player wraps each voice's orderlist at its own
    // end and the host's tick counter does not, so a clamped playhead would freeze at the end of
    // the song while the audio loops on.
    pub fn seek_map_wrapped(&self, tick: u32) -> [(u8, u16); 3] {
        let seats = self.seats();
        std::array::from_fn(|v| seats.at(v, tick))
    }

    // Like seek_map but each voice seeks to its own tick -- used to re-seat playback
    // after a seamless re-push (arrangement edit): capture each voice's tick, re-push,
    // seek each back to it.
    pub fn seek_map_ticks(&self, ticks: [u32; 3]) -> [(u8, u16); 3] {
        // The same spans `Seats` captures, inverted without its wrap: a seek target past the end
        // is the end.
        let seats = self.seats();
        std::array::from_fn(|v| entry_at(seats.spans(v), ticks[v]))
    }

}

