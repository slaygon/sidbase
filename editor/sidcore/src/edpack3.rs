//! The preview machine on the packed image.
//!
//! `player3.s` has no host API built into it and needs none: the host owns the 6502 and its
//! 64 K, so a readback is a RAM read at a name the player already declares and a seek is the host
//! walking its own index. What is left for a machine to do is call `init` and `play`, keep the
//! register file, and swap an image without the composer hearing it.
//!
//! ## The swap, and the three classes of self-modified operand
//!
//! `player3.s` keeps some of its state inside its own code, as the immediate of an instruction.
//! A swap replaces the code, so anything living there is replaced with whatever the assembler
//! emitted. Reading every `sta <label>+1/+2` in the player sorts them into three classes, and
//! only the first is a host-side list:
//!
//! * **Live state** -- written by the walkers and read on the next frame. The cutoff cursor and
//!   its timer, the three published filter bytes, the volume, the swing table pointer and its
//!   length, and the seven operands `FILT_PAGES` re-pages (`play.r1/r2/r3/r5/fnext/fset/fjump`,
//!   the high byte of each of the cutoff walker's own reads). These are snapshotted by name
//!   before the swap and restored by name after it. A swap without the seven sends a page-1
//!   cutoff program's walker into page 0.
//! * **The song's constants** -- the hard-restart ADSR pair, the `FIRSTNOHR` compares, the filter
//!   owner, all assembled in place. These must come from the new image rather than a snapshot (a
//!   snapshot would carry the old song's value) -- and nothing here restates them: the body that
//!   lands is the new image's own, after the player's `init` has run on a scratch copy of it, so
//!   the rule is stated once and in the player. A second statement of where the operands are
//!   would be a second thing to get wrong.
//! * **Scratch** -- written and consumed inside one call: the effect slot's `jmp` (`.fxj+1`) and
//!   the command dispatch's (`.cj`, `.cj2`, `.cj3`, `.j`). These are not state, and carrying
//!   them would be harmless but untrue.
//!
//! No symbol cache survives a swap: a pack3 image is assembled per song around that song's own
//! code paths, so a player-option edit that binds a code path moves every label after it. The
//! entries are therefore re-resolved on every swap, and the operand snapshot is keyed by name for
//! the same reason.

use std::collections::HashMap;

use crate::cpu6502::{Bus, Cpu};
use crate::pack3::image::{self, Image3};
use crate::pack3::{Opts, StartNeed};
use crate::song::Song;

/// Where the preview assembles the player. The preview needs no relocation -- it runs at
/// addresses the host owns -- so this is a constant, and `choose_base` is the export's alone.
pub const PREVIEW_PLAYER_ADDR: u16 = 0x0800;

/// The self-modified operands that are state, as (label, offset from it). Absence is a fact about
/// the song's code paths, not an error: a song with no filter has no `play.fstep`. `Preview::smc_len`
/// reports how many were found, so the count can be checked rather than trusted.
pub const LIVE_SMC: [(&str, u16); 16] = [
    ("play.fstep", 1),   // the cutoff program's cursor
    ("play.ftime", 1),   // frames left in its current row
    ("play.fcut", 1),    // $d416, published every frame
    ("play.fctl", 1),    // $d417
    ("play.ftype", 1),   // the passband bits
    ("play.fvol", 1),    // $d418's low nibble
    ("play.swld", 1),    // the swing table's low byte (or, under TEMPO_IMM, the tick length)
    ("play.swlen", 1),   // its length
    // FILT_PAGES: the page of the cutoff pool the walker is reading, as the high byte of each of
    // its seven reads. Patched at the seize and by CMD_RPT's filter code path.
    ("play.r1", 2),
    ("play.r2", 2),
    ("play.r3", 2),
    ("play.r5", 2),
    ("play.fnext", 2),
    ("play.fset", 2),
    ("play.fjump", 2),
    ("play.r6", 2),                     // FILT_LO: the Set row's low byte, paged like .r3
];

/// The part of `LIVE_SMC` that is the cutoff walker's position rather than a level: what an edit
/// re-seat keeps from the live machine even after a replayed command has moved it.
const WALKER_SMC: [&str; 11] = ["play.fstep", "play.ftime", "play.fcut", "play.r1", "play.r2",
                                "play.r3", "play.r5", "play.fnext", "play.fset", "play.fjump",
                                "play.r6"];

/// The cutoff program's bytes in the state region, and the operands of `LIVE_SMC` that are not its own:
/// the volume's and the tempo's, which a seek's replay of the commands before it sets.
const FILTER_STATE: [&str; 5] = ["filt_lo", "foff", "flt_last", "ms_fv", "ms_fc"];
const REPLAYED_SMC: [&str; 3] = ["play.fvol", "play.swld", "play.swlen"];

/// Where a voice reads next and what its fetch has decoded there, which a seat sets; the gatetimer with
/// them, which says when that fetch comes.
const DECODER: [&str; 23] = ["v_olpos", "v_ollo", "v_olhi", "v_seqlo", "v_seqhi", "v_pattptr", "v_dur", "v_newdur", "v_trans",
                             "v_instr", "v_newnote", "v_newflags", "v_newglide", "v_newcmd", "v_newcmd2", "v_newacc",
                             "v_newgate", "v_goff", "v_newins", "v_nst", "v_ndl", "v_ndlg", "v_gt"];

/// What playing a song from its start leaves the player right before the call that begins `tick`,
/// which is what a seek there puts under the transport (`Preview::take_over`). Read off a `RunUp`.
#[derive(Clone)]
pub struct There {
    pub tick: u32,
    /// voices the image only holds, for the keys to play on: nothing in here is theirs
    pub held: u8,
    /// the image's `shape`
    shape: u64,
    /// the state region, from `lo` on, and the operands of `LIVE_SMC` the image has, at their addresses
    lo: u16,
    state: Vec<u8>,
    smc: Vec<(u16, u8)>,
    /// the registers on the chip
    regs: [u8; 0x19],
    parked: [u16; 3],
    /// Carried through an image swap (`Preview::reload`): where the voices read next is the machine's own.
    swapped: bool,
}

impl There {
    /// The byte in here of address `a`.
    fn byte(&mut self, a: u16) -> Option<&mut u8> {
        match a.checked_sub(self.lo).filter(|&k| (k as usize) < self.state.len()) {
            Some(k) => self.state.get_mut(k as usize),
            None => self.smc.iter_mut().find(|x| x.0 == a).map(|x| &mut x.1),
        }
    }
}

/// A song played from its start with no chip, keeping `There` for every tick it has reached. It plays
/// on as far as it is asked, so a place it has passed costs nothing.
pub struct RunUp {
    m: Preview,
    at: Vec<There>,
}

impl RunUp {
    pub fn new(img: Image3) -> Result<Self, String> {
        let mut m = Preview::new(img)?;
        m.init();
        Ok(RunUp { m, at: Vec::new() })
    }

    /// None where a tick never comes: no tempo the player takes reaches 256 frames.
    pub fn at(&mut self, tick: u32) -> Option<There> {
        let mut idle = 0u32;
        while self.at.len() <= tick as usize {
            idle += 1;
            if self.m.ticks_next() {
                self.at.push(self.m.here());
                idle = 0;
            } else if idle > 256 * self.m.img.packed.multi.max(1) as u32 {
                return None;
            }
            self.m.play_call();
        }
        Some(self.at[tick as usize].clone())
    }

    /// Where an export begins that starts at `tick`, whose player fetches its first notes on frames of their own
    /// (`START_LEAD`): the machine as the call finds it that leaves the tick that many off. `lead` says how many, given the
    /// longest gatetimer a note of the tick is fetched by. And the voices that fetch nothing there, in the middle of
    /// what they play.
    pub fn ahead(&self, tick: u32, lead: impl Fn(u8) -> u8) -> Option<(There, [bool; 3], u8)> {
        let mut m = Preview::new(self.m.img.clone()).ok()?;
        m.init();
        while m.tick < tick {
            m.play_call();
        }
        let at = |m: &Preview, a: u16| [0, 1, 2].map(|v| m.bus.ram[a as usize + v * VSTRIDE]);
        let (held, gates) = (at(&m, m.img.sym("v_dur")?).map(|d| d != 0), at(&m, m.reads.gt));
        let lead = lead((0..3).filter(|&v| !held[v]).map(|v| gates[v]).max().unwrap_or(0));
        while m.tick == tick {
            let there = m.here();
            m.play_call();
            if m.bus.ram[m.reads.speed_counter as usize] == lead {
                return Some((there, held, lead));
            }
        }
        None
    }
}

/// Where a byte of an export's start state goes (`pack3::StartState`): from the state region's start, from
/// `play`, or a register of the chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartAt {
    State(u8),
    Play(u8),
    Chip(u8),
}

/// A byte an export that starts past the song's top has to put in to stand where the song played there
/// does, and whose it is: a voice's, 0 to 2, or the filter's, 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StartByte {
    pub at: StartAt,
    pub to: u8,
    pub of: usize,
}

/// An export's own machine as its `init` leaves it, and what it lacks (`Preview::started`): the bytes, and
/// what its image has not for them, as `StartByte::of` counts whose.
pub(crate) struct Started {
    pub own: Preview,
    pub bytes: Vec<StartByte>,
    pub absent: [Vec<StartNeed>; 4],
}

/// What the machine's state holds addresses and offsets into: the state region's labels, the blob's
/// sections where they sit -- the blob ladder moves the blob a page when a code path grows the player
/// into it, every offset staying as it was -- and each sequence's own start (`seq_lo`/`seq_hi`).
/// Between two images of one shape a state is as good in the one as in the other.
fn shape(img: &Image3) -> Result<u64, String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let g = |n: &str| img.sym(n).ok_or_else(|| format!("the player has no `{n}`"));
    let (lo, hi) = (g("state_begin")?, g("state_end")?);
    let mut labels: Vec<(u16, &str)> = img.sym.iter().filter(|(_, &a)| a >= lo && a < hi).map(|(n, &a)| (a, n.as_str())).collect();
    labels.sort_unstable();
    let mut h = DefaultHasher::new();
    (lo, hi, labels, img.blob_addr).hash(&mut h);
    for x in img.packed.sections(None) {
        (&x.label, x.off).hash(&mut h);
        if matches!(x.label.as_str(), "seq_lo" | "seq_hi") {
            x.bytes.hash(&mut h);
        }
    }
    Ok(h.finish())
}

/// The entry points the host calls. Resolved by name on every image, and by failing rather than
/// defaulting where the player must have them: a `get(...).unwrap_or(0)` on a routine that has
/// left the player reads as address 0 and calls into the zero page.
struct Entries {
    init: u16,
    /// what a fresh copy of the image is called at first (`Image3::first_init`): `init`, or the
    /// generator of a table the image ships as zeros
    first: u16,
    play: u16,
    /// the live note: `chan_tick.plain` with the note in A and the voice in X
    plain: Option<u16>,
    /// the live tie: `chan_tick.tie`, entered the same way -- present only on an image that
    /// assembled `TIE` (`Opts::live_tie` forces it)
    tie: Option<u16>,
    /// the seek's globals replay: Y = command row, X = voice
    apply_cmd: Option<u16>,
    /// the event decoder, X = voice (the seek's priming)
    fetch: u16,
}

impl Entries {
    fn from(img: &Image3) -> Result<Self, String> {
        let sym = &img.sym;
        let need = |n: &str| sym.get(n).copied().ok_or_else(|| format!("the player has no `{n}`"));
        Ok(Entries {
            init: need("init")?,
            first: img.first_init()?,
            play: need("play")?,
            plain: sym.get("chan_tick.plain").copied(),
            tie: sym.get("chan_tick.tie").copied(),
            apply_cmd: sym.get("apply_cmd").copied(),
            fetch: need("fetch")?,
        })
    }
}

/// The preview machine: one 6502, one image, and the register file rebuilt from the writes.
pub struct Preview {
    pub bus: Bus,
    pub cpu: Cpu,
    pub img: Image3,
    ent: Entries,
    /// No `init` has run on `bus` since it was loaded with the image, so the next one is the
    /// image's first call (`Entries::first`). After it the generator's bytes are not the
    /// machine's to call again: a swap leaves them behind, and a layout may put them in the state.
    fresh: bool,
    /// The transport has made no call of `play` since `init`, and no jump: it stands at the song's start.
    unplayed: bool,
    /// The addresses the readback reads, resolved once per image.
    reads: Reads,
    /// The host index of this image, for the transport. Built with the image, because a seek must
    /// be answerable the instant an edit lands.
    idx: HostIndex,
    /// Ticks played since the last seat.
    tick: u32,
    /// The synced loop, as absolute ticks.
    loop_range: Option<(u32, u32)>,
    /// The loop's end stops the transport rather than wrapping it (the transport's Loop off): the
    /// loop's last step begun (`stop_due`), and the tick frame after it held (`ended`).
    loop_stop: bool,
    stop_due: bool,
    ended: bool,
    /// voices the last seat primed with a fetch of their own
    primed: u32,
    /// which voices are audible (bit v); mute and solo are host-side on the write stream
    mask: u8,
    /// The state as it stood before the last call: the coordinate the frame sounded under, which
    /// is what an overlay wants and what no player-side copy can offer.
    pre: Snap,
    /// Under Buffered writes' Full form a call's writes reach the chip at the next call's copy, so the
    /// frame sounded under the `pre` of the play call before: `heard` is that, `pre_play` the last
    /// play call's own. Rotated at play calls alone -- a live note's call snaps `pre` too.
    heard: Snap,
    pre_play: Snap,
    /// Per voice, the play calls in a row whose readback found the wave walker parked: how far the
    /// lanes' own walk has gone on past the table's stop (`WaveProg::walk_past_stop`). Held at 0
    /// under the Instruments multispeed, where a lane need not step every call.
    parked: [u16; 3],
    /// The register file, rebuilt from the writes -- the SID is write-only, so there is nothing
    /// to read back, and a register the player never wrote has no value to report. Seeded by
    /// `init`, which clears $00-$18.
    regs: [u8; 0x19],
    /// The cycle offset of the last call's start, so a caller can place this frame's writes on the
    /// chip at their true offsets instead of packing them.
    base: u64,
    /// What the last `play_frame` spent: the sum of its calls alone, so a loop's seek -- which
    /// replays the command lane and costs orders of magnitude more than a frame -- does not read
    /// as a rasterline spike.
    frame_cycles: u32,
    /// The steps the last `play_frame` began, each with the call of the frame that began it, and
    /// how many there are (the first 16 calls').
    begun: [(u8, u32); 16],
    nbegun: u8,
    /// The calls the last `play_frame` made: fewer than `MULTI` where the loop's end held it.
    ncalls: u8,
    /// The record each voice's writes in the last call carry (`writes_instr`).
    wrote: [u8; 3],
    /// The cycles a frame lasts, which `grid_stamp` spreads a multispeed frame's calls over: a PAL
    /// raster frame unless a render paces the song to a BPM of its own (`set_frame_period`).
    period: u32,
    /// Each `play_frame` makes one call, whatever the song's multispeed (`set_one_call`).
    one_call: bool,
    /// The live arpeggio each voice was last struck with (`live_arp_cells`): its cells and speed,
    /// which an image swap writes into the new image's region again.
    live_arp: [Option<(Vec<i8>, u8)>; 3],
    /// the image's `shape`
    shape: u64,
    /// What the song leaves the player at the tick a seek put it on, until that tick's call takes it
    /// (`take_over`), and the registers that go out ahead of that call.
    there: Option<There>,
    owed: Option<[u8; 0x19]>,
    /// The voices (bit v) a note was struck on since the seek, or the keys play on: they keep their own.
    struck: u8,
    /// The voices whose note the seek let go, silent until their gate opens again.
    quiet: u8,
    /// After the loop's wrap, each voice's next note as the tick it begins on and the instrument the song
    /// has in force for it (`wrap_to`).
    coming: [Option<(u32, u8)>; 3],
    /// `seek`'s own run of the song to its tick, kept for the next one.
    run: Option<Box<RunUp>>,
}

impl Preview {
    pub fn new(img: Image3) -> Result<Self, String> {
        let ent = Entries::from(&img)?;
        let reads = Reads::of(&img)?;
        let shape = shape(&img)?;
        let mut bus = Bus::new();
        bus.ram.copy_from_slice(&img.ram);
        let idx = hostidx::build(&img.packed)?;
        Ok(Preview { bus, cpu: Cpu::default(), img, ent, fresh: true, unplayed: true, reads, idx, tick: 0, loop_range: None,
                     loop_stop: false, stop_due: false, ended: false, primed: 0, mask: 7, pre: Snap::default(), heard: Snap::default(),
                     pre_play: Snap::default(), parked: [0; 3], regs: [0; 0x19], base: 0,
                     frame_cycles: 0, begun: [(0, 0); 16], nbegun: 0, ncalls: 0, wrote: [0; 3],
                     period: crate::PAL_FRAME as u32, one_call: false, live_arp: [None, None, None],
                     shape, there: None, owed: None, struck: 0, quiet: 0, coming: [None; 3], run: None })
    }

    /// The machine the editor previews `song` in: lowered, assembled at the preview address, and
    /// inited. The packer's retry ladder is climbed inside `image::build`, so a song the export
    /// accepts is a song the preview accepts, and the two cannot disagree about what a song may
    /// hold.
    pub fn for_song(song: &Song, o: &Opts) -> Result<Self, String> {
        let mut m = Preview::new(image::build(song, o, PREVIEW_PLAYER_ADDR)?)?;
        m.init();
        Ok(m)
    }

    /// The machine of the song's own .sid: its image laid out as the song's export settings lay it
    /// (`pack3::export::Layout::from`), inited. The same registers as the preview's, on the cycles
    /// that layout gives them.
    pub fn for_export(song: &Song) -> Result<Self, String> {
        let l = crate::pack3::export::link_in(song, &crate::pack3::export::Layout::from(&song.export))?;
        let mut m = Preview::new(l.image)?;
        m.init();
        Ok(m)
    }

    /// How many of `LIVE_SMC` this image actually has. A song's code paths decide it, so a caller
    /// checks the count rather than assuming the list applies whole.
    pub fn smc_len(&self) -> usize {
        LIVE_SMC.iter().filter(|(n, _)| self.img.sym.contains_key(*n)).count()
    }

    fn smc_addrs(sym: &HashMap<String, u16>) -> Vec<(&'static str, u16)> {
        LIVE_SMC.iter().filter_map(|(n, off)| sym.get(*n).map(|a| (*n, a + off))).collect()
    }

    /// `NDL`'s two patches to the body, from the late notes the state holds, wherever the body is
    /// put back (`reload`, `globals_reset`): the reload's hook is a `jsr` from a late note's tick to
    /// the reload after it, and play's plain-frame branch goes through the count (`.ndlp`) from
    /// there to the init. Derived rather than carried, because the branch is an offset, which a
    /// swap that moves a label makes wrong.
    fn ndl_patches(&mut self) {
        let s = |n: &str| self.img.sym(n);
        let (Some(a), Some(nrl), Some(bplop), Some(ndlp), Some(plain)) =
            (self.reads.ndl, s("play.nrl"), s("play.bplop"), s("play.ndlp"), s("play.plain")) else { return };
        let past = (0..3).any(|v| self.bus.ram[a as usize + v * VSTRIDE] & 0x40 != 0);
        let tick = self.bus.ram[self.reads.speed_counter as usize] == 0;
        self.bus.ram[nrl as usize] = if past && tick { 0x20 } else { 0xad };
        let to = if past && !tick { ndlp } else { plain };
        self.bus.ram[bplop as usize + 1] = to.wrapping_sub(bplop + 2) as u8;
    }

    /// Swap in a rebuilt image without disturbing playback. The player body and the blob are
    /// replaced; the state region (`state_begin`..`state_end`) sits below the player and is never
    /// copied, so cursors, the sounding note and the hard-restart window
    /// all survive. That is what makes a live edit inaudible.
    ///
    /// Three things happen that a memcpy does not do, and each is a class from this module's
    /// header. `init` runs on a scratch copy of the new image first, so the body that lands
    /// carries the operands `init` seeds for the new song -- stated by the player, not
    /// restated here. The live operands are lifted by name from the old image before the copy and
    /// put back by name after it, because a player-option edit can move every label. And the
    /// entries are re-resolved, for the same reason.
    ///
    /// What this does not re-derive is the state that holds an address -- `v_ollo/v_olhi` (each
    /// voice's orderlist base) and `v_seqlo/v_seqhi` (the sequence being played). An edit that
    /// moves a section leaves those pointing into the old layout; re-seating them is the host-side
    /// re-seat's job (`reseat_edit`), so the swap alone is transparent only where the layout held.
    ///
    /// Returns whether the caller re-seats the voices (`reseat_edit`): where the layout moved -- the
    /// blob's base or its sections, or the state region's -- which a value edit can do (the song's
    /// first Vibrato adds a record column and a state block), since their sequence and orderlist
    /// pointers still address the old blob; where a Note start command behind the transport changed,
    /// for a note the player has fetched already; where one it has fetched has a command or a glide, which
    /// it keeps as a row of the old image's table; where the song stands at its start and starts another
    /// number of frames ahead of its first step; and where the song has yet to reach the tick a seek put it
    /// on. What it takes over there goes through the swap as the machine's own state, so that a cursor,
    /// an operand or a label the new image has elsewhere is carried by one rule, and is read back off it
    /// for the tick, less where the voices read next, which the re-seat finds in the new image.
    pub fn reload(&mut self, img: Image3) -> Result<bool, String> {
        let due = self.there.take().map(|t| {
            let (held, clock) = (t.held, self.reads.clock.iter().map(|&a| (a, self.bus.ram[a as usize])).collect::<Vec<_>>());
            self.put(t);
            for (a, x) in clock {
                self.bus.ram[a as usize] = x;
            }
            (held, self.owed.take())
        });
        self.run = None;
        let saved: Vec<(&str, u8)> = Self::smc_addrs(&self.img.sym)
            .into_iter()
            .map(|(n, a)| (n, self.bus.ram[a as usize]))
            .collect();
        let page = self.filter_page();
        let switches = self.switches();
        let rows = self.fetched_rows();

        // the player seeds its own operands, on a copy, so nothing here restates the rule
        let mut scratch = Bus::new();
        scratch.ram.copy_from_slice(&img.ram);
        let mut cpu = Cpu::default();
        cpu.run_call(&mut scratch, img.first_init()?);

        // A generated table comes across with the blob; the generator does not, and `fresh`
        // goes off, since the machine's next init is one after a first call
        let lo = img.player_addr as usize;
        let hi = img.blob_addr as usize + img.blob.len();
        self.bus.ram[lo..hi].copy_from_slice(&scratch.ram[lo..hi]);
        self.fresh = false;
        let remapped = self.remap_state(&img, &scratch)?;
        let was = std::mem::replace(&mut self.shape, shape(&img)?);
        let moved = remapped || self.shape != was;
        if remapped {
            // snapshots of the old layout name other bytes in the new one
            self.heard = Snap::default();
            self.pre_play = Snap::default();
        }

        let ent = Entries::from(&img)?;
        let addrs = Self::smc_addrs(&img.sym);
        let old_addrs = Self::smc_addrs(&self.img.sym);
        for (n, v) in saved {
            if let Some((_, a)) = addrs.iter().find(|(m, _)| *m == n) {
                // The cutoff walker's page operands (LIVE_SMC's `+2` entries) are addresses
                // derived from the image -- the cutoff pool's page, plus the program's under
                // FILT_PAGES -- so they move with the blob where a level or a cursor does not.
                // Carried verbatim they would point the walker at the old blob's page whenever
                // an edit moves the blob across one (a new code path growing the player past
                // $0fc0 does it), and on a one-page pool nothing ever re-patches them: the walker
                // reads the stale page, stops, and the filter is dead for the rest of the walk.
                // What is carried is the seize's offset over the assembled byte, re-added over the
                // new image's own assembled byte.
                let paged = LIVE_SMC.iter().any(|(m, off)| *m == n && *off == 2);
                let v = match (paged, old_addrs.iter().find(|(m, _)| *m == n)) {
                    (true, Some((_, oa))) => v.wrapping_sub(self.img.ram[*oa as usize]).wrapping_add(img.ram[*a as usize]),
                    _ => v,
                };
                self.bus.ram[*a as usize] = v;
            }
        }
        self.remap_bend_fx(&img);
        self.vib_knob_refresh(&img);
        // After the refresh, which matches a record by its number in both images.
        let recs_before = img.sym.get("v_snd").map(|&a| [0, 1, 2].map(|v| self.bus.ram[a as usize + v * VSTRIDE]));
        self.remap_records(&img);
        if let Some(before) = recs_before {
            self.carry_arp_cursor(&img, before);
            self.carry_cursors(&img, before, page)?;
        }
        self.carry_gates(&img, &scratch)?;
        // after the records, whose carried numbers it reads
        self.relatch_rates(&img)?;
        // The Vibrato's recompute, under every origin: fx 4 adds a step fx_7 cached from the
        // voice's own rate and depth, so every voice running it goes back through fx_7 (4 -> 7,
        // and the FX_LATE wait 12 -> 15) and the next frame recomputes it from the bytes
        // `vib_knob_refresh` left. Not a bend line's number, which can be 12 under CMD_VSKIP.
        if img.sym.contains_key("v_vstlo") {
            let fx = *img.sym.get("v_fx").ok_or("the player has no `v_fx`")? as usize;
            let bend0 = bend_fx0(&img);
            for v in [0usize, 7, 14] {
                if self.bus.ram[fx + v] & 7 == 4 && self.bus.ram[fx + v] < bend0 {
                    self.bus.ram[fx + v] |= 3;
                }
            }
        }
        let reads = Reads::of(&img)?;
        let idx = hostidx::build(&img.packed)?;
        // A voice's Note start switches go by what they say, where each has its bit being the image's own. An
        // edit to one the song has played by now holds from its next note; any other leaves the voice what
        // it has, which after the loop's wrap is the end of the loop's.
        let edited = [0, 1, 2].map(|v| self.idx.switched(v, self.tick + 1) != idx.switched(v, self.tick + 1));
        let switches = [0, 1, 2].map(|v| if edited[v] { idx.switched(v, self.tick) } else { switches[v] });
        let old_arp = self.img.packed.live_arp;
        let start = self.unplayed && self.img.packed.start_lead != img.packed.start_lead;
        self.img = img;
        self.ent = ent;
        self.idx = idx;
        // Buffered writes switched on under a running machine: init's buffer is cleared, and the
        // first copy would write it over everything the chip holds -- a held note's AD, SR and
        // pulse among them, which nothing rewrites before its next note -- so it starts as the chip.
        if let (Some(b), None) = (reads.regbuf, self.reads.regbuf) {
            self.bus.ram[b as usize..b as usize + 25].copy_from_slice(&self.regs);
        }
        // the readback's addresses move with the labels for the same reason the entries do, and a
        // stale one reads a plausible wrong byte rather than failing
        self.reads = reads;
        self.set_switches(switches);
        self.ndl_patches();
        self.live_arp_restore(old_arp);
        let seat = moved || due.is_some() || edited.contains(&true) || rows || start;
        if let Some((held, Some(regs))) = due {
            self.there = Some(There { held, regs, swapped: true, ..self.here() });
        }
        Ok(seat)
    }

    /// A voice has fetched its next event ahead of the event's tick, with a command or a glide on it: a row of the
    /// image's table for either.
    fn fetched_rows(&self) -> bool {
        let at = |n: &str, v: usize| self.img.sym(n).map_or(0, |a| self.bus.ram[a as usize + v * VSTRIDE]);
        (0..3).any(|v| at("v_newcmd", v) | at("v_newflags", v) & 0x10 != 0)
    }

    /// The voices' Note start switches (`pack3::nst`), whichever bits this image has them in.
    fn switches(&self) -> [u8; 3] {
        let at = self.reads.nst.map(|a| a as usize);
        [0, 1, 2].map(|v| at.map_or(0, |a| self.img.packed.nst.state(self.bus.ram[a + v * VSTRIDE])))
    }

    /// ...and set, those this image has no bit for left out.
    fn set_switches(&mut self, to: [u8; 3]) {
        if let Some(a) = self.reads.nst {
            for (v, state) in to.into_iter().enumerate() {
                self.bus.ram[a as usize + v * VSTRIDE] = self.img.packed.nst.raw(state);
            }
        }
    }

    /// The state region kept across a swap, moved to the new image's layout. A code path's per-voice
    /// block is assembled only when a song binds it (FX_VIB's block I, INS_ROUTE's, ARP_TAB's), and
    /// the song-wide bytes after the blocks -- `speed_counter` among them -- move with it, so
    /// without this an edit that adds or drops a block leaves every one of them read from its old
    /// address: the tick counter from another byte, and the song derails on the next note (a new
    /// instrument's first Vibrato binding FX_VIB mid-play does it). A voice's bytes go each with its own
    /// label, at the voice's place in both, since a code path can have a label at the end of another's
    /// block (NST's in block I); a song-wide one's go with the label before them. Bytes of a block the new
    /// image adds keep the values `init` gave them on the scratch run, and a dropped block's are left behind.
    fn remap_state(&mut self, img: &Image3, scratch: &Bus) -> Result<bool, String> {
        let span = |sym: &HashMap<String, u16>| -> Result<(usize, usize), String> {
            let g = |n: &str| sym.get(n).map(|&a| a as usize).ok_or(format!("the player has no `{n}`"));
            Ok((g("state_begin")?, g("state_end")?))
        };
        let ((os, oe), (ns, ne)) = (span(&self.img.sym)?, span(&img.sym)?);
        let labels = |sym: &HashMap<String, u16>, s: usize, e: usize| -> Vec<(usize, String)> {
            let mut v: Vec<(usize, String)> = sym.iter()
                .filter(|(n, &a)| (a as usize) >= s && (a as usize) < e && !n.starts_with("state_"))
                .map(|(n, &a)| (a as usize, n.clone())).collect();
            v.sort();
            v
        };
        let old = labels(&self.img.sym, os, oe);
        if (os, oe) == (ns, ne) && old == labels(&img.sym, ns, ne) {
            return Ok(false);
        }
        let mut st = scratch.ram[ns..ne].to_vec();
        for (k, (a, n)) in old.iter().enumerate() {
            let Some(&b) = img.sym.get(n) else { continue };
            let end = old.get(k + 1).map_or(oe, |x| x.0);
            let bytes: Vec<usize> = if n.starts_with("v_") { (0..3).map(|v| v * VSTRIDE).collect() } else { (0..end - a).collect() };
            for x in bytes {
                let y = b as usize + x;
                if (ns..ne).contains(&y) {
                    st[y - ns] = self.bus.ram[a + x];
                }
            }
        }
        self.bus.ram[ns..ne].copy_from_slice(&st);
        Ok(true)
    }

    /// A voice's record numbers -- `v_snd`, the record sounding, and `v_instr`, the one fetched --
    /// index the image's records, which the packer sorts by class: an edit that flips an
    /// instrument's hard restart or re-attack, or an audition that cuts an unplaced one in, moves
    /// every record after it. Carried as numbers, a voice then plays and reports another instrument
    /// (an HR play-along's dot and walker heads land on the wrong row). So each is carried by what
    /// it names: the instrument, and of that instrument's records the one with the same command folded
    /// into it, else the one it was counted in order -- one instrument's records share a class, so the
    /// sort keeps their order -- else the first. A record whose instrument left the image keeps its number.
    fn remap_records(&mut self, img: &Image3) {
        let (old, new) = (&self.img.packed.places.recs, &img.packed.places.recs);
        if old.len() == new.len() && old.iter().zip(new).all(|(a, b)| (a.instr, &a.ovr) == (b.instr, &b.ovr)) {
            return;
        }
        let (Some(&snd), Some(&ins)) = (img.sym.get("v_snd"), img.sym.get("v_instr")) else { return };
        let carry = |r: u8| -> u8 {
            let Some(o) = old.get(r as usize) else { return r };
            let nth = old[..r as usize].iter().filter(|x| x.instr == o.instr).count();
            let same = || new.iter().enumerate().filter(|(_, x)| x.instr == o.instr).map(|(k, x)| (k as u8, x));
            same().find(|(_, x)| x.ovr == o.ovr).or_else(|| same().nth(nth)).or_else(|| same().next()).map_or(r, |x| x.0)
        };
        for v in [0usize, 7, 14] {
            for a in [snd as usize + v, ins as usize + v] {
                self.bus.ram[a] = carry(self.bus.ram[a]);
            }
        }
        for (_, rec) in self.coming.iter_mut().flatten() {
            *rec = carry(*rec);
        }
    }

    /// The cutoff pool's page the walker reads, which it carries in the high byte of its own reads.
    fn filter_page(&self) -> u8 {
        match (self.reads.r2hi, self.reads.ftab_hi) {
            (Some(a), Some(h)) => u8::from(self.bus.ram[a as usize] != h),
            _ => 0,
        }
    }

    /// How far ahead of its step a voice's next event is read is its sounding instrument's gatetimer, or the voice's
    /// default, and both keep to the song's shortest tick: carried past an edit that makes that shorter, the read falls
    /// on no frame of a tick, and the voice has read its last note. So the default is the edited song's, and a voice with
    /// a lead that song has no room for has the default until its next note. `scratch` is the edited image as `init`
    /// leaves it.
    fn carry_gates(&mut self, img: &Image3, scratch: &Bus) -> Result<(), String> {
        let need = |n: &str| img.sym.get(n).map(|&a| a as usize).ok_or_else(|| format!("the player has no `{n}`"));
        let (gt, gdef) = (need("v_gt")?, need("v_gdef")?);
        for b in [0, VSTRIDE, 2 * VSTRIDE] {
            self.bus.ram[gdef + b] = scratch.ram[gdef + b];
            if self.bus.ram[gt + b] as u32 >= img.packed.shortest_tick {
                self.bus.ram[gt + b] = scratch.ram[gdef + b];
            }
        }
        Ok(())
    }

    /// The other walkers' cursors are rows of pools every program shares, so an edit that gives one
    /// program a row more or less moves all those packed after it. Carried as numbers, every other note
    /// sounding would walk the rows now under its cursor until its next note. So each is carried by what
    /// it names, the program and the place in it, and a program that left the image leaves its cursor as
    /// it was. A slide's and a bend's rate is an entry of the speed table, or a pitch line's of its
    /// records, and goes by what the entry holds. `before` holds the voices' records as the old image
    /// numbers them, and `page` the cutoff pool's page the walker was on.
    fn carry_cursors(&mut self, img: &Image3, before: [u8; 3], page: u8) -> Result<(), String> {
        let (old, new) = (&self.img.packed.places, &img.packed.places);
        let g = |n: &str| img.sym.get(n).map(|&a| a as usize).ok_or_else(|| format!("the player has no `{n}`"));
        let (snd, wave, pulse, fx, param) = (g("v_snd")?, g("v_waveptr")?, g("v_pulseptr")?, g("v_fx")?, g("v_param")?);
        let held = img.sym.get("v_pulsekp").map(|&a| a as usize);
        let (bend0, bend) = (bend_fx0(img), fx_number(img, "fxtbl_bend"));
        let ram = &mut self.bus.ram;
        for (v, &rec) in before.iter().enumerate() {
            let b = v * VSTRIDE;
            let now = ram[snd + b] as usize;
            let recs = (rec as usize, now);
            if let Some((w, to)) = old.wave_both(new, recs, ram[wave + b]) {
                ram[wave + b] = w.carry(to, ram[wave + b]);
            }
            // a vibrato curve's cursor stands where another effect keeps a speed-table index, and a pulse
            // program waiting for its note keeps its place beside its cursor
            let curves = [(Kind::Pulse, pulse + b)].into_iter().chain(held.map(|a| (Kind::Pulse, a + b)))
                .chain((ram[fx + b] == 5).then_some((Kind::Vib, param + b)));
            for (kind, a) in curves {
                if let Some((p, to)) = old.both(new, kind, recs, ram[a], 0) {
                    ram[a] = p.carry(to, ram[a]);
                }
            }
            let (f, k) = (ram[fx + b], ram[param + b]);
            let to = if f < bend0 && matches!(f & 7, 2 | 3 | 6) || Some(f) == bend {
                speed(&self.img.packed, k).and_then(|is| (1..=255).find(|&n| speed(&img.packed, n) == Some(is)))
            } else if f >= bend0 {
                pitch_line(&self.img.packed, k).and_then(|is| (1..=255).find(|&n| pitch_line(&img.packed, n) == Some(is)))
            } else {
                None
            };
            ram[param + b] = to.unwrap_or(k);
        }
        if let Some(&step) = img.sym.get("play.fstep") {
            let a = step as usize + 1;
            if let Some((p, to)) = old.both(new, Kind::Filt, (before[0] as usize, ram[snd] as usize), ram[a], page) {
                ram[a] = p.carry(to, ram[a]);
                for (n, off) in LIVE_SMC.iter().filter(|x| x.1 == 2) {
                    if let Some(&op) = img.sym.get(*n) {
                        let at = (op + off) as usize;
                        ram[at] = img.ram[at].wrapping_add(to.page);
                    }
                }
            }
        }
        Ok(())
    }

    /// A voice's arpeggio cursor is a row of the image's table and its speed was latched from its
    /// record, and the record's program can stand elsewhere in the new image, or be another length
    /// or speed. Carried as they were, a held note walks whatever bytes now stand there. So a cursor
    /// in the record's program goes to the same step of the new one, or to its first where the new
    /// one has no such step. One in another program is an ARP command's, as Sticky ARP's selection is,
    /// and is carried as the other walkers' are; a live chord's is neither, and the host writes its region
    /// again. `before` holds the voices' records as the old image numbers them.
    fn carry_arp_cursor(&mut self, img: &Image3, before: [u8; 3]) {
        let g = |n: &str| img.sym.get(n).map(|&a| a as usize);
        let (Some(ptr), Some(spd), Some(off), Some(snd)) = (g("v_arpptr"), g("v_arpspd"), g("v_arpoff"), g("v_snd")) else { return };
        let (Ok(old_tab), Ok(old_col), Ok(tab), Ok(col), Ok(speeds)) =
            (section(&self.img, "atab"), section(&self.img, "ins_arp"), section(img, "atab"), section(img, "ins_arp"), section(img, "ins_arpspd")) else { return };
        // A program entered at row `first`, 1-based: its lowest row, which its jump may go back
        // before `first`, and the row of the jump's marker.
        let span = |ram: &[u8], tab: u16, first: u8| -> Option<(usize, usize)> {
            let (tab, first) = (tab as usize, first as usize);
            let marker = (first..=255).find(|&r| ram[tab + r - 1] == 0x7f)?;
            Some((first.min(ram[tab + marker] as usize), marker))
        };
        let (old, new) = (&self.img.packed.places, &img.packed.places);
        let carried = |rec: u8, now: u8, cur: u8| old.both(new, Kind::Arp, (rec as usize, now as usize), cur, 0).map_or(cur, |(p, to)| p.carry(to, cur));
        for (v, &old_rec) in before.iter().enumerate() {
            let b = v * VSTRIDE;
            let now = self.bus.ram[snd + b];
            if let Some(sel) = g("v_arpsel") {
                self.bus.ram[sel + b] = carried(old_rec, now, self.bus.ram[sel + b]);
            }
            let (entered, cur) = (self.img.ram[old_col as usize + old_rec as usize], self.bus.ram[ptr + b] as usize);
            if entered == 0 || !span(&self.img.ram, old_tab, entered).is_some_and(|(lo, marker)| (lo..marker).contains(&cur)) {
                self.bus.ram[ptr + b] = carried(old_rec, now, cur as u8);
                continue;
            }
            let (lo, _) = span(&self.img.ram, old_tab, entered).unwrap_or((cur, 0));
            let rec = self.bus.ram[snd + b] as usize;
            let first = img.ram[col as usize + rec];
            if first == 0 {
                self.bus.ram[ptr + b] = 0;
                self.bus.ram[off + b] = 0;
            } else if let Some((new_lo, new_marker)) = span(&img.ram, tab, first) {
                let to = new_lo + (cur - lo);
                self.bus.ram[ptr + b] = if to < new_marker { to as u8 } else { first };
                self.bus.ram[spd + b] = img.ram[speeds as usize + rec];
            }
        }
    }

    /// A voice's rate classes (MS_CLASS) are latched by its note init from its record, in the
    /// bits the image gives each rate -- which an edit to a rate gives out again.
    /// Carried as they were, a sounding note steps its walkers at another rate until its next note, or
    /// at the old one while the composer changes it; so each is worked out again here from the record
    /// the voice is sounding, as the note init works it out, and the cutoff program's from the voice
    /// that seized it. One whose voice has gone on to a note with another class keeps its rate, in the
    /// new image's bits: the record it was seized by is not kept. Run on the new image's bytes, after
    /// the body copy and the records' remap.
    fn relatch_rates(&mut self, img: &Image3) -> Result<(), String> {
        let g = |n: &str| img.sym.get(n).map(|&a| a as usize);
        let (Some(rc), Some(snd)) = (g("v_rc"), g("v_snd")) else { return Ok(()) };
        let vc = g("ms_vc").ok_or("MS_CLASS's voice classes (`ms_vc`) are not in the player")?;
        // the record's columns are sections of the blob, not player labels (`section`)
        let sec = |n: &str| section(img, n).map(|a| a as usize);
        // MS_LANES: each walker field the player has, from its profile column (ARP_TAB's arpeggio
        // only where both are), and whether it is part of the voice's own test
        let walkers = [("v_rw", "ms_pw", true), ("v_rp", "ms_pp", true), ("v_rv", "ms_pv", true),
                       ("v_ra", "ms_pa", true), ("v_rf", "ms_pf", false)]
            .iter()
            .filter_map(|&(f, s, part)| g(f).map(|fa| sec(s).map(|sa| (fa, sa, part))))
            .collect::<Result<Vec<_>, _>>()?;
        let col = sec(if walkers.is_empty() { "ins_rc" } else { "ins_rprof" })?;
        // a class's rate: the frame's own call and the passes its bit steps on
        let rate = |cls: &[u8], c: u8| 1 + cls.iter().filter(|&&p| p & c != 0).count();
        let bit = |r: usize| if r == 1 { Some(0) } else { (0..7).map(|k| 1u8 << k).find(|&c| rate(&img.packed.ms_cls, c) == r) };
        let was = if self.img.sym("v_rf").is_some() { "v_rf" } else { "v_rc" };
        let ram = &mut self.bus.ram;
        let seized = match (self.img.sym("ms_fc"), g("ms_fc"), g("ms_fv"), g(was)) {
            (Some(_), Some(fc), Some(fv), Some(w)) if ram[fv] != 0 && ram[fc] != ram[w + ram[fv].trailing_zeros() as usize * VSTRIDE] =>
                bit(rate(&self.img.packed.ms_cls, ram[fc])),
            _ => None,
        };
        for v in 0..3 {
            let byte = ram[col + ram[snd + v * VSTRIDE] as usize];
            let class = |b: u8| if b & 0x80 != 0 { ram[vc + v * VSTRIDE] } else { b };
            let mut put: Vec<(usize, u8)> = Vec::new();
            if walkers.is_empty() {
                put.push((rc, class(byte)));
            } else {
                let mut any = 0u8;
                for &(f, s, part) in &walkers {
                    let c = class(ram[s + byte as usize]);
                    put.push((f, c));
                    any |= if part { c } else { 0 };
                }
                put.push((rc, any));
            }
            for (a, c) in put {
                ram[a + v * VSTRIDE] = c;
            }
        }
        if let (Some(fc), Some(fv)) = (g("ms_fc"), g("ms_fv")) {
            if ram[fv] != 0 {
                let v = ram[fv].trailing_zeros() as usize;
                ram[fc] = seized.unwrap_or(ram[g("v_rf").unwrap_or(rc) + v * VSTRIDE]);
            }
        }
        Ok(())
    }

    /// A bend line's effect number is the dispatch table's last entries' -- `fxtbl_bend`'s, then
    /// `fxtbl_bendp`'s two -- so it moves when an edit adds or drops the other code path, and where
    /// the new image has no such entry at all it would dispatch past the table. Carried by name, as
    /// the operands are; a line whose code path left the image stops where it stands.
    fn remap_bend_fx(&mut self, img: &Image3) {
        const AT: [(&str, u8); 3] = [("fxtbl_bend", 0), ("fxtbl_bendp", 0), ("fxtbl_bendp", 1)];
        let at = |i: &Image3| AT.map(|(n, d)| fx_number(i, n).map(|x| x + d));
        let (old, new) = (at(&self.img), at(img));
        let Some(&fx) = img.sym.get("v_fx") else { return };
        if old == new {
            return;
        }
        for v in [0usize, 7, 14] {
            let f = &mut self.bus.ram[fx as usize + v];
            if let Some(k) = old.iter().position(|&o| o == Some(*f)) {
                *f = new[k].unwrap_or(0);
            }
        }
    }

    /// A live knob on the instrument's Vibrato: a voice running its record's own Vibrato takes the
    /// new image's rate, depth and follows flag, so the turn is heard on the sounding note, with
    /// the phase and any pending delay kept. "Its record's own" is read off the voice: its three
    /// bytes are what the old image's record said, and the record was cut from the same
    /// instrument in both images. A voice holding a Vibrato command's
    /// values differs from its record and keeps them -- the command lasts until its note ends.
    /// The sounding record (`v_snd`) is tried before the fetched one (`v_instr`), which is the
    /// record `c_fxreset` restores from and parts company with it on a tie.
    ///
    /// Depth 0 is no vibrato (`song::VIB_OFF`), so a knob can also start one on a voice with no
    /// effect running (fx 0, phase as it stands, through fx 7 as a GoatTracker command would) and
    /// stop one (fx 0) -- where the note stays at whatever deflection it had, the accumulator's
    /// off-centre drift.
    fn vib_knob_refresh(&mut self, img: &Image3) {
        let (old, new) = (&self.img.packed, &img.packed);
        let Some(nd) = new.cols.vdepth.as_ref() else { return };
        let sym = |n: &str| img.sym.get(n).map(|&a| a as usize);
        let (Some(fx), Some(param), Some(depth), Some(delay), Some(snd), Some(ins)) =
            (sym("v_fx"), sym("v_param"), sym("v_vdepth"), sym("v_vibdelay"), sym("v_snd"), sym("v_instr"))
        else { return };
        let rec = |p: &crate::pack3::Packed, r: usize| p.places.recs.get(r).map(|x| x.instr);
        let fx_of = |p: &crate::pack3::Packed, r: usize| p.cols.fx.get(r).copied();
        let bend0 = bend_fx0(img);
        for v in [0usize, 7, 14] {
            let f = self.bus.ram[fx + v];
            // a bend line's v_param names its rate or record, never a vibrato's (and 9 & 7 is 1)
            if f >= bend0 {
                continue;
            }
            let held = (self.bus.ram[param + v], self.bus.ram[depth + v], self.bus.ram[delay + v] & 0x80);
            let mut cands = [self.bus.ram[snd + v], self.bus.ram[ins + v]].into_iter().map(|r| r as usize)
                .filter(|&r| rec(old, r).is_some() && rec(old, r) == rec(new, r));
            let running = matches!(f & 7, 1 | 4 | 7);
            let r = cands.find(|&r| if running {
                fx_of(old, r) == Some(1) && matches!(fx_of(new, r), Some(0 | 1))
                    && old.cols.vdepth.as_ref().is_some_and(|od| held == (old.cols.vparam[r], od[r], old.cols.vdelay[r] & 0x80))
            } else {
                f == 0 && fx_of(old, r) == Some(0) && fx_of(new, r) == Some(1)
            });
            let Some(r) = r else { continue };
            if fx_of(new, r) == Some(0) {
                self.bus.ram[fx + v] = 0;
                continue;
            }
            self.bus.ram[param + v] = new.cols.vparam[r];
            self.bus.ram[depth + v] = nd[r];
            self.bus.ram[delay + v] = self.bus.ram[delay + v] & 0x7f | new.cols.vdelay[r] & 0x80;
            if !running {
                self.bus.ram[fx + v] = 7;
            }
        }
    }

    fn call(&mut self, entry: u16) {
        self.snap();
        if entry == self.ent.play && self.reads.buf_full {
            self.heard = std::mem::replace(&mut self.pre_play, self.pre.clone());
        }
        // counted off the snapshot `read` names, and at play calls alone, as the walker steps
        if entry == self.ent.play {
            let s = if self.reads.buf_full && !self.heard.state.is_empty() { &self.heard } else { &self.pre };
            let lo = self.reads.state.0;
            for v in 0..3 {
                let ptr = (self.reads.waveptr + (v * VSTRIDE) as u16).checked_sub(lo)
                    .and_then(|o| s.state.get(o as usize)).copied().unwrap_or(1);
                self.parked[v] = if ptr == 0 && self.reads.ms_i.is_none() { self.parked[v].saturating_add(1) } else { 0 };
            }
        }
        self.base = self.cpu.cycles;
        self.cpu.run_call(&mut self.bus, entry);
        // What a solo or a mute by instrument judges this call's writes by: the records the call
        // left, which on a note's first call already name the note it starts -- except under
        // Buffered writes' Full form, where a play call writes the work of the call before it,
        // whose records are the state this one was entered with.
        let full = entry == self.ent.play && self.reads.buf_full;
        for v in 0..3 {
            let a = self.reads.snd + (v * VSTRIDE) as u16;
            self.wrote[v] = if full { self.pre_state(a) } else { self.bus.ram[a as usize] };
        }
        // A call whose `speed_counter` was 1 on the way in ran the tick frame (`dec speed_counter
        // / beq .tick`), which is how the host counts ticks: nothing in the player counts them,
        // and the host is what needs the number -- for the loop, for the re-seat, and for the
        // position a composer reads. Under the Instruments multispeed only a frame call runs the
        // frame -- the one `ms_i` sends on, at 0 -- and a pass carries the counter through untouched,
        // 1 included.
        if entry == self.ent.play
            && self.pre_state(self.reads.speed_counter) == 1
            && self.reads.ms_i.map_or(true, |a| self.pre_state(a) == 0)
        {
            self.tick += 1;
            for v in 0..3 {
                if let Some((_, rec)) = self.coming[v].take_if(|c| c.0 == self.tick) {
                    self.bus.ram[self.reads.instr as usize + v * VSTRIDE] = rec;
                }
            }
        }
        for &(_, r, v) in self.bus.writes.iter() {
            if (r as usize) < self.regs.len() {
                self.regs[r as usize] = v;
            }
        }
        self.apply_mask();
    }

    /// The "before" coordinate, taken at every call rather than every frame: a multispeed song
    /// moves its cursors N times between rasters, and a readback that snapshotted the frame would
    /// name a row N-1 calls stale. Two regions, because neither covers the other -- the per-voice
    /// cursors are in the state region and the cutoff walker's cursor is an SMC immediate in the
    /// code.
    /// A byte of the pre-call snapshot, where it is inside the state region.
    fn pre_state(&self, a: u16) -> u8 {
        let (lo, hi) = self.reads.state;
        if a >= lo && a < hi { self.pre.state[(a - lo) as usize] } else { self.bus.ram[a as usize] }
    }

    fn snap(&mut self) {
        let (lo, hi) = self.reads.state;
        self.pre.state.clear();
        self.pre.state.extend_from_slice(&self.bus.ram[lo as usize..hi as usize]);
        self.pre.smc.clear();
        let r = &self.reads;
        for a in [r.fstep, r.ftime, r.r2hi, r.fcut, r.fctl, r.ftype, r.fvol, r.swld, r.swlen]
            .into_iter()
            .flatten()
        {
            self.pre.smc.push((a, self.bus.ram[a as usize]));
        }
    }

    pub fn init(&mut self) {
        self.bus.writes.clear();
        self.regs = [0; 0x19];
        // init puts the machine at tick 0, so the host's count goes there with it. Left where it
        // was, a Stop restarts the machine from the top while `tick` still names where the Stop
        // happened, and the next re-seat seats every voice for that tick -- which leaves a voice
        // with no waveform for the rest of play.
        self.tick = 0;
        (self.stop_due, self.ended) = (false, false);
        // init clears the buffer, so the first copy sounds nothing a play call before it computed
        self.heard = Snap::default();
        self.pre_play = Snap::default();
        self.parked = [0; 3];
        self.let_go();
        let e = if self.fresh { self.ent.first } else { self.ent.init };
        self.fresh = false;
        self.call(e);
        self.unplayed = true;
    }

    /// The transport stands at the song's start with nothing played: an edit's re-seat there is `init`.
    pub fn unplayed(&self) -> bool {
        self.unplayed
    }

    /// One call of `play`. A multispeed song has `MULTI` of them a frame -- see `play_frame`.
    pub fn play_call(&mut self) {
        self.bus.writes.clear();
        self.unplayed = false;
        self.arrive();
        let e = self.ent.play;
        self.call(e);
        self.loop_check();
    }

    /// The synced loop, applied where the audio callback reaches it: at the end tick the transport
    /// seeks to the loop's start. It is checked after the call rather than before, because the
    /// tick the call ran is the tick that has to be heard -- seeking before it would drop it.
    ///
    /// A late note on the loop's last tick (`NDL`) has passed its tick there and not yet run its
    /// init, which the song played on runs, and a wrap would clear. So the wrap waits for it, and
    /// nothing else moves meanwhile: the packer's room for a delay puts every such init before any
    /// voice's fetch on that tick (`pack3`'s `ndl_room`).
    ///
    /// With the loop stopping instead (`set_loop_stop`), the call that begins the loop's last step
    /// marks the end due, and `play_frame_each` holds the tick frame after it: the transport stands
    /// at the end with nothing past it begun. One put past the end plays on.
    fn loop_check(&mut self) {
        if let Some((start, end)) = self.loop_range {
            let late = self.reads.ndl.is_some_and(|a| (0..3).any(|v| self.bus.ram[a as usize + v * VSTRIDE] & 0x40 != 0));
            if self.loop_stop {
                self.stop_due |= self.tick == end;
            } else if self.tick >= end && !late {
                self.wrap_to(start);
            }
        }
    }

    /// The next call runs a tick frame, by the test `call` counts ticks with.
    pub fn ticks_next(&self) -> bool {
        self.bus.ram[self.reads.speed_counter as usize] == 1 && self.reads.ms_i.map_or(true, |a| self.bus.ram[a as usize] == 0)
    }

    /// Play up to the next tick's call: the frames a song has ahead of its first step (`START_LEAD`), whole ones, or a
    /// seek's lead-in.
    pub fn to_tick(&mut self) {
        while !self.ticks_next() {
            self.play_call();
        }
    }

    /// The loop's end stops the transport rather than wrapping it.
    pub fn set_loop_stop(&mut self, on: bool) {
        self.loop_stop = on;
        if !on {
            (self.stop_due, self.ended) = (false, false);
        }
    }

    /// The transport stands at the loop's end, held there (`set_loop_stop`).
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// One emulated frame: `MULTI` calls of `play`, with the writes of all of them kept, since a
    /// multispeed song calls the player N times between rasters.
    pub fn play_frame(&mut self) {
        self.play_frame_each(|_| {});
    }

    /// `play_frame`, with `each` run after every call but the frame's last, on the machine as that
    /// call left it -- so a readback taken there names the coordinate the call played. The one
    /// readback a caller takes after the frame speaks for its last call alone: a walker at a lane
    /// rate of 4x that runs out between two calls parks with the rows it walked in that frame never
    /// shown, and its head held three steps short of the lane's end.
    pub fn play_frame_each(&mut self, mut each: impl FnMut(&Self)) {
        self.bus.writes.clear();
        let (e, n) = (self.ent.play, if self.one_call { 1 } else { self.img.packed.multi.max(1) });
        let start = self.cpu.cycles;
        let mut spent = 0u64;
        let mut endc = start;
        self.nbegun = 0;
        self.ncalls = 0;
        for i in 0..n {
            self.ended |= self.stop_due && self.ticks_next();
            if self.ended {
                break;
            }
            let c0 = self.cpu.cycles;
            let first = self.bus.writes.len();
            let was = self.tick;
            self.unplayed = false;
            self.arrive();
            self.call(e);
            self.ncalls += 1;
            // read before `loop_check`, whose wrap moves the count off the step this call began
            if self.tick != was && (self.nbegun as usize) < self.begun.len() {
                self.begun[self.nbegun as usize] = (i, self.tick - 1);
                self.nbegun += 1;
            }
            spent += self.cpu.cycles - c0;
            endc = self.grid_stamp(n, i, first, c0, start, endc);
            // before a loop's wrap re-seats the machine, which is not what this call played
            if i + 1 < n {
                each(self);
            }
            self.loop_check();
        }
        self.base = start;
        self.frame_cycles = spent as u32;
    }

    /// Re-stamp the call that just ran onto the CIA grid, and return where it ends on that grid.
    ///
    /// The N calls of a frame run back to back in emulated time; on the machine they are N
    /// interrupts 19656/N apart, which is exactly what the export's own stub latches into CIA 1
    /// timer A. reSIDfp is clocked between writes at their true cycles, so left alone the preview
    /// crams a whole frame's work into the first 1/N of the frame, where the export spreads the
    /// calls across all of it. On the grid the preview's write cycles are equal to the export's,
    /// write for write.
    ///
    /// The `max` is the CIA's own behaviour, not a guard: an interrupt cannot preempt the call in
    /// progress, so a call that overruns its period pushes the next one late. The period is 2457
    /// cycles at 8x, and the settings page offers MULTI up to 16, where it is 1228.
    fn grid_stamp(&mut self, n: u8, i: u8, first: usize, c0: u64, start: u64, endc: u64) -> u64 {
        if n < 2 {
            return endc;
        }
        let period = self.period as u64 / n as u64;
        let at = (start + i as u64 * period).max(endc);
        for w in self.bus.writes[first..].iter_mut() {
            w.0 = at + (w.0 - c0);
        }
        at + (self.cpu.cycles - c0)
    }

    /// The cycles the last `play_frame`'s calls took -- all `MULTI` of them, since that is what
    /// one raster frame owes the player.
    pub fn frame_cycles(&self) -> u32 {
        self.frame_cycles
    }

    /// The calls the last `play_frame` made: `MULTI` but where the loop's end held the frame, whose
    /// calls stop where the next tick's would have run.
    pub fn frame_calls(&self) -> u8 {
        self.ncalls
    }

    /// The cycles the next frames last, which a multispeed frame's calls are spread over: a render
    /// that paces the song to a BPM of its own calls the player sooner or later than a raster does.
    pub fn set_frame_period(&mut self, cycles: u32) {
        self.period = cycles;
    }

    /// One call a `play_frame`, for a render that times each call itself: a Whole player song paced
    /// to a BPM of its own, whose ticks can begin on any call of a frame.
    pub fn set_one_call(&mut self, on: bool) {
        self.one_call = on;
    }

    pub fn regs(&self) -> [u8; 0x19] {
        self.regs
    }

    pub fn frame_base(&self) -> u64 {
        self.base
    }

    /// `chan_tick.plain` and `apply_cmd`, the live note's and the seek's entries. They are here so
    /// the entry table has one home.
    pub fn plain(&self) -> Option<u16> {
        self.ent.plain
    }

    pub fn apply_cmd(&self) -> Option<u16> {
        self.ent.apply_cmd
    }

    /// A named per-voice byte (`X is the voice`, the block 7 apart). `None` where the song's code
    /// paths have no such symbol, which is a fact about the song.
    pub fn peek_at(&self, name: &str, off: u16) -> Option<u8> {
        self.img.sym.get(name).map(|a| self.bus.ram[(a + off) as usize])
    }

    /// The regions the player owns: its state, its body and its blob. What a comparison across a
    /// re-seat or a swap must be scoped to -- the stack and the emulated `$d400-$d41f` are also
    /// RAM in this machine and both move for reasons that say nothing about the player's state
    /// (a `jsr` depth, a priming fetch's writes).
    pub fn regions(&self) -> [(usize, usize); 3] {
        [(self.reads.state.0 as usize, self.reads.state.1 as usize),
         (self.img.player_addr as usize, self.img.code_end as usize),
         (self.img.blob_addr as usize, self.img.blob_addr as usize + self.img.blob.len())]
    }

    /// A named byte of the player's state, which is what a readback is.
    pub fn peek(&self, name: &str) -> Option<u8> {
        self.img.sym.get(name).map(|a| self.bus.ram[*a as usize])
    }
}

// ---- The readback path -------------------------------------------------------------------
//
// The host owns the 6502 and its 64 K, so a readback is a RAM read at a name the player already
// declares -- and the coordinate the overlay wants is the one the frame sounded under, which is
// the state as it stood before the call. `player3.s` therefore copies nothing for the host: the
// host stops the machine between calls and keeps the "before" itself, where a player copying
// its state out every frame would spend cycles on it.
//
// What resolves a cursor into a coordinate is `pack3::place`'s map, and there is one kind of
// answer: a curve or lane, and a row of it. An instrument's 1.7 vibrato and its 1.7 pulse /
// cutoff sweeps are a curve generator -- the packer runs the generator and the map names the
// curve it produced -- so nothing here has a second path for them. Which instrument owns a
// cursor, which lane row a flat row is, and which pitch and wave rows a merged row stands for
// are all one lookup.

use crate::pack3::place::{Kind, Owner, PlaceMap, Prog, Src, WaveProg};

/// Where one walker's playhead is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playhead {
    /// the curve or lane the row belongs to: one the composer drew, or one the instrument's 1.7
    /// controls generated
    pub src: Src,
    /// the row being heard, in that source's own coordinates. `None` where the packer made the
    /// bytes and no row stands behind them (a prepended pulse seed, a cutoff program's head row)
    pub row: Option<u16>,
    /// the cursor as the player holds it: the shared flat table's own coordinate, which is what
    /// the Retro table view draws and what a jump names
    pub raw: u8,
    /// the same cursor as a byte offset from this program's first byte -- `raw - Prog::base`, the
    /// unit `song::curve_frame_at` takes and the one the curve view places its playhead with.
    ///
    /// It is here rather than left to the caller because the base is a fact about the placement,
    /// not about the pool: `CURVE_LANE_BASE` is only the base of the first program in a pool, so
    /// subtracting it works for that one curve and silently mis-places every other. The filter
    /// says why it belongs on this side of the line: its head is global and its owner is one
    /// voice's record, so a caller looping over three voices resolves the base right once and
    /// wrong twice.
    pub local: u8,
    /// frames left on this row, where the walker counts them (0 where it does not)
    pub left: u8,
    /// how many frames into `row` the walker is, counted over the rows the packer emitted for it
    /// (`Prog::frames_into`) -- so `curve_row_spans(rows)[row].1 + into_row` is the frame. The
    /// cutoff and vibrato views place their head with it: `local` is a byte offset in the pulse
    /// layout, and a cutoff program's seed head, SETF prefixes and split rows put that a frame, a
    /// chunk or a row away. `None` wherever `row` is.
    pub into_row: Option<u16>,
    /// the cutoff pool's page, which the walker carries in the high byte of its own reads: a
    /// cutoff cursor names two different bytes without it. 0 for every other kind.
    pub page: u8,
    /// whose program it is. A voice legitimately walks another record's -- a record with no pulse
    /// program does not stop the walker (GoatTracker's rule) and the effect slot is re-seeded from
    /// `v_instr`, which parts company with `v_snd` on a tie
    pub owner: Owner,
}

/// A cursor as a byte offset from its program's first byte. The map only hands back a `Prog` that
/// holds the cursor, so the floor is a floor and not a case: `saturating_sub` states that rather
/// than inviting a wrap nobody would see until a playhead landed 250 rows into a 5-row curve.
fn local(cur: u8, p: &Prog) -> u8 {
    (cur as u16).saturating_sub(p.base) as u8
}

/// The merged wave table's playhead: one cursor, two lanes. A merged row stands for a run of
/// authored rows in each, and which row of each it is on is a question about `v_wavetime`, not
/// about the cursor alone (`place::WaveProg`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveHead {
    pub pitch_lane: u16,
    pub wave_lane: u16,
    pub pitch_row: Option<u16>,
    pub wave_row: Option<u16>,
    pub raw: u8,
    pub time: u8,
    pub owner: Owner,
}

/// One voice's readback.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct VoiceRead {
    /// `v_snd`: the record sounding, which is where ownership is looked for
    pub rec: u8,
    /// `v_instr`: the record the fetch made sticky. It parts company with `v_snd` on a tie, and
    /// the effect slot is re-seeded from this one
    pub instr: u8,
    /// the song instrument the record was cut from -- what the instrument dots and solo name
    pub song_instr: u8,
    pub note: u8,
    /// The note the pitch is on: `note`, or where an arpeggio owns the pitch, `note` plus its row's
    /// offset, as `.wavefreq` adds them. Every note with no arpeggio has offset 0.
    pub sounding: u8,
    /// `v_gate`, which is ANDed into `$d404`: `$ff` sounding, `$fe` released
    pub gate: u8,
    pub wave: Option<WaveHead>,
    /// Where `wave` is None because the walker parked at its table's stop: the authored (pitch
    /// row, wave row) the lanes' own walk stands on this frame, past the last row the table holds
    /// (`WaveProg::walk_past_stop`). What the lane view draws, never what the chip is told: the
    /// table stopped because nothing after it changes.
    pub walk_past: Option<(Option<u16>, Option<u16>)>,
    pub pulse: Option<Playhead>,
    /// the vibrato curve, `v_fx == 5` only: every other effect puts a speed-table index in
    /// `v_param` and there is no program to put a head on
    pub vib: Option<Playhead>,
    /// `ARP_SLOT`'s second pitch program (`ARP_TAB` only). A stepped table, not a curve, so it is
    /// published like pitch and wave rather than as the (row, frames-into-row) pair the cutoff
    /// and vibrato curves take.
    pub arp: Option<Playhead>,
}

/// The song-wide state a seat or a header reads.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Globals {
    pub speed_counter: u8,
    pub swing_idx: u8,
    /// `$d416`, `$d417` and `$d418`'s low nibble as the player last published them -- SMC
    /// immediates, not RAM, which is why they are read by name
    pub cutoff: u8,
    pub fctl: u8,
    pub ftype: u8,
    pub volume: u8,
    /// the swing table's low byte and its length (under `TEMPO_IMM`, the tick length)
    pub swing_lo: u8,
    pub swing_len: u8,
    pub routing: u8,
}

/// One frame's readback: what the editor draws.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Read {
    pub voices: [VoiceRead; 3],
    /// the cutoff walker, which is one program whichever voice seized it
    pub filt: Option<Playhead>,
    pub globals: Globals,
}

/// X is the voice and the per-voice state block is column-major, 7 apart.
pub(crate) const VSTRIDE: usize = 7;

/// The addresses a readback reads, resolved once per image. Every name the player must have is
/// resolved by failing rather than defaulting: a routine or a variable that has left the player
/// reads as address 0 and a readback from the zero page is a plausible-looking wrong answer.
/// The ones that are `Option` are absent because of a song's code paths, which are a fact about
/// the song and not a missing symbol.
#[derive(Clone, Debug)]
struct Reads {
    snd: u16,
    instr: u16,
    note: u16,
    gate: u16,
    wave: u16,
    /// the sounding instrument's gatetimer, which decides the fetch frame
    gt: u16,
    /// each voice's orderlist base, written by `init` from the image's own section addresses --
    /// it lives in the state region rather than in the code, and so is missed by a body copy
    ollo: u16,
    olhi: u16,
    waveptr: u16,
    wavetime: u16,
    pulseptr: u16,
    plleft: u16,
    fx: u16,
    param: u16,
    vibtime: u16,
    state: (u16, u16),
    speed_counter: u16,
    swing_idx: u16,
    /// What a fetch decodes and only its event's tick consumes -- `v_newcmd`, `v_newcmd2`,
    /// `v_newflags`, `v_newacc`, and `v_newgate` under GATE_TICK. A seat clears them (`seat_at`).
    decoded: Vec<u16>,
    /// `GOFF_LATE`: the gate-off a note read still waits for, its fetch test aimed a frame on meanwhile, and the
    /// lead each voice reads its events by
    goff: Option<(u16, u16)>,
    // the decoder's own seats: what a seek writes
    olpos: u16,
    seqlo: u16,
    seqhi: u16,
    pattptr: u16,
    dur: u16,
    newdur: u16,
    /// absent where the song has no `TRANSPOSE` code path, which is a fact about the song
    trans: Option<u16>,
    /// The player's own sequence address tables, read rather than recomputed so a seat survives an
    /// image swap that moved the streams. They are sections of the blob and not player labels, so
    /// they are resolved out of the packer's section offsets -- `img.sym("seq_lo")` is `None` and
    /// a base derived from it would be 0, the same trap as `ftab`'s below.
    seq_lo: u16,
    seq_hi: u16,
    /// the swing table, where the song has one; `None` is `TEMPO_IMM`, one tick length in the
    /// `play.swld+1` immediate
    swing_tabs: Option<u16>,
    routing: Option<u16>,
    /// `INS_ROUTE`: the last SETF row's own byte the routing is published with, the record
    /// column a select takes its bit from, and the player's pending-select marker. Absent where
    /// the song's code paths leave it out.
    flt_last: Option<u16>,
    ins_gt: Option<u16>,
    newins: Option<u16>,
    /// `BUF_WRITES`: the 25-byte buffer the next `play` copies to the chip. Absent unless the song
    /// chose Buffered writes.
    regbuf: Option<u16>,
    /// Buffered writes' Full form, the one with a call's latency: a buffer and no per-voice block
    /// (`BUF_VOICE`'s `vflush` copies each voice out within the call that wrote it)
    buf_full: bool,
    /// `ARP_TAB`: the second pitch program's cursor and its dwell. Absent where the song's
    /// code paths leave it out, like the filter's below -- the arp walker exists only under
    /// `#ifdef ARP_TAB`, so `need()` would refuse every song that binds no arpeggio.
    arpptr: Option<u16>,
    arptime: Option<u16>,
    /// `ARP_TAB`: the offset its row adds to the note, and whether the arp owns the pitch ($80)
    arpoff: Option<u16>,
    arpown: Option<u16>,
    /// `ARP_STICKY`: the arpeggio an ARP selected for each voice's notes, and its frames-1 a row
    arpsel: Option<u16>,
    arpsspd: Option<u16>,
    /// `NST`: the voices' Note start switches
    nst: Option<u16>,
    /// the cutoff walker's cursor, its timer and the page its reads are on -- SMC immediates, and
    /// absent in a song with no filter code path
    fstep: Option<u16>,
    ftime: Option<u16>,
    r2hi: Option<u16>,
    ftab_hi: Option<u8>,
    fcut: Option<u16>,
    fctl: Option<u16>,
    ftype: Option<u16>,
    fvol: Option<u16>,
    swld: Option<u16>,
    swlen: Option<u16>,
    /// `NDL`: each voice's late-note state and the gatetimer it was due by, absent where the song
    /// has no late note
    ndl: Option<u16>,
    ndlg: Option<u16>,
    /// `MULSPEED`: the passes left in the frame, 0 when the next call is a frame -- absent outside
    /// the Instruments multispeed
    ms_i: Option<u16>,
    /// voice 1's bytes, every per-voice label of the state region; and those of them that are where the
    /// voice reads next and what a fetch has decoded there, the rest being the sounding note's
    voice: Vec<u16>,
    decoder: Vec<u16>,
    /// the cutoff program's bytes and operands, and the operands a replay of the commands sets
    filter: Vec<u16>,
    replayed: Vec<u16>,
    /// every operand of `LIVE_SMC` the image has, and those that are a page
    smc: Vec<u16>,
    paged: Vec<u16>,
    /// where the machine is in a tick and in a frame
    clock: Vec<u16>,
}

/// The address of a blob section, from the packer's own offsets. Refuses rather than defaulting:
/// a section that has left the blob is a fact worth failing on, not a zero to read from.
fn section(img: &Image3, label: &str) -> Result<u16, String> {
    let secs = img.packed.sections(None);
    let s = secs.iter().find(|s| s.label == label)
        .ok_or_else(|| format!("no `{label}` section in the blob"))?;
    Ok(img.blob_addr.wrapping_add(s.off as u16))
}

impl Reads {
    fn of(img: &Image3) -> Result<Self, String> {
        let need = |n: &str| img.sym(n).ok_or_else(|| format!("the player has no `{n}`"));
        let smc = |n: &str, off: u16| img.sym(n).map(|a| a + off);
        // `ftab` is a section of the blob and not a player label, so it is resolved where it is
        // defined -- the packer's section offsets. Derived from the symbol table it would be
        // silently 0, and a page-1 program would read as page 0's.
        let ftab_hi = match img.sym("play.r2") {
            None => None,
            Some(_) => {
                let secs = img.packed.sections(None);
                let s = secs.iter().find(|s| s.label == "ftab")
                    .ok_or("no `ftab` section in the blob, but the player has a cutoff walker")?;
                Some(((img.blob_addr as usize + s.off) >> 8) as u8)
            }
        };
        Ok(Reads {
            snd: need("v_snd")?,
            instr: need("v_instr")?,
            note: need("v_note")?,
            gate: need("v_gate")?,
            wave: need("v_wave")?,
            gt: need("v_gt")?,
            ollo: need("v_ollo")?,
            olhi: need("v_olhi")?,
            waveptr: need("v_waveptr")?,
            wavetime: need("v_wavetime")?,
            pulseptr: need("v_pulseptr")?,
            plleft: need("v_plleft")?,
            fx: need("v_fx")?,
            param: need("v_param")?,
            vibtime: need("v_vibtime")?,
            state: (need("state_begin")?, need("state_end")?),
            speed_counter: need("speed_counter")?,
            swing_idx: need("swing_idx")?,
            olpos: need("v_olpos")?,
            seqlo: need("v_seqlo")?,
            seqhi: need("v_seqhi")?,
            pattptr: need("v_pattptr")?,
            dur: need("v_dur")?,
            newdur: need("v_newdur")?,
            decoded: {
                let mut d = vec![need("v_newcmd")?, need("v_newcmd2")?, need("v_newflags")?, need("v_newacc")?];
                d.extend(img.sym("v_newgate"));
                d.extend(img.sym("v_goff"));
                d.extend(img.sym("v_ndl"));   // NDL: a seek drops a late note in flight; a re-seat keeps it (`seat_at`)
                d
            },
            goff: img.sym("v_goff").zip(img.sym("v_gdef")),
            trans: img.sym("v_trans"),
            arpptr: img.sym("v_arpptr"),
            arptime: img.sym("v_arptime"),
            arpoff: img.sym("v_arpoff"),
            arpown: img.sym("v_arpown"),
            arpsel: img.sym("v_arpsel"),
            arpsspd: img.sym("v_arpsspd"),
            nst: img.sym("v_nst"),
            seq_lo: section(img, "seq_lo")?,
            seq_hi: section(img, "seq_hi")?,
            // a blob section too, with the same trap: `img.sym("swing_tabs")` is always `None`, and
            // read from it every swung song would take the TEMPO_IMM reading, its tick length the
            // table address's low byte -- a seat's priming test and a seek's first tick both.
            // Bound where the player reads a table: `.swlen` exists only under SWING.
            swing_tabs: match img.sym("play.swlen") {
                Some(_) => Some(section(img, "swing_tabs")?),
                None => None,
            },
            routing: img.sym("flt_rout"),
            flt_last: img.sym("flt_last"),
            // a blob section, like `seq_lo`, and required wherever the code path that reads it is bound
            ins_gt: match img.sym("v_newins") {
                Some(_) => Some(section(img, "ins_gt")?),
                None => None,
            },
            newins: img.sym("v_newins"),
            regbuf: img.sym("regbuf"),
            buf_full: img.sym("regbuf").is_some() && img.sym("vflush").is_none(),
            fstep: smc("play.fstep", 1),
            ftime: smc("play.ftime", 1),
            r2hi: smc("play.r2", 2),
            ftab_hi,
            fcut: smc("play.fcut", 1),
            fctl: smc("play.fctl", 1),
            ftype: smc("play.ftype", 1),
            fvol: smc("play.fvol", 1),
            swld: smc("play.swld", 1),
            swlen: smc("play.swlen", 1),
            ndl: img.sym("v_ndl"),
            ndlg: img.sym("v_ndlg"),
            ms_i: img.sym("ms_i"),
            voice: {
                let (lo, hi) = (need("state_begin")?, need("state_end")?);
                let mut v: Vec<u16> = img.sym.iter().filter(|(n, &a)| n.starts_with("v_") && a >= lo && a < hi).map(|(_, &a)| a).collect();
                // the table's order is another every run, and an export's start bytes go in this one
                v.sort_unstable();
                v
            },
            decoder: DECODER.iter().filter_map(|n| img.sym(n)).collect(),
            filter: FILTER_STATE.iter().filter_map(|n| img.sym(n))
                .chain(LIVE_SMC.iter().filter(|x| !REPLAYED_SMC.contains(&x.0)).filter_map(|&(n, off)| smc(n, off))).collect(),
            replayed: LIVE_SMC.iter().filter(|x| REPLAYED_SMC.contains(&x.0)).filter_map(|&(n, off)| smc(n, off)).collect(),
            smc: LIVE_SMC.iter().filter_map(|&(n, off)| smc(n, off)).collect(),
            paged: LIVE_SMC.iter().filter(|x| x.1 == 2).filter_map(|&(n, off)| smc(n, off)).collect(),
            clock: ["speed_counter", "swing_idx", "ms_i"].iter().filter_map(|n| img.sym(n)).collect(),
        })
    }
}

/// The state as it stood before a call: the state region, plus the SMC immediates that hold live
/// state and live in the code. Both are needed and neither covers the other -- the cutoff
/// walker's cursor is an operand, and every per-voice cursor is in the region.
#[derive(Clone, Debug, Default)]
struct Snap {
    state: Vec<u8>,
    smc: Vec<(u16, u8)>,
}

impl Preview {
    /// The coordinates **the last call sounded under**, resolved through the packer's placement
    /// map. Call it after `play_call` / `play_frame`, never before: it reads the snapshot taken on
    /// the way into that call, because a walker's cursor names the row it will read next and the
    /// row that was heard is the one it held on the way in. Before any call it describes the state
    /// `init` was entered with, which is the cleared region and names nothing.
    ///
    /// For a multispeed song `play_frame` leaves the last call's coordinates, which is the row
    /// sounding when the frame ends (every host-side frame count is a call count). A caller that
    /// wants each call's own drives `play_call` and reads between.
    /// Under Buffered writes' Full form it is the play call before the last one's, whose work the
    /// last one copied; the Per voice form copies within the call and has no such lag.
    pub fn read(&self) -> Read {
        let (r, map) = (&self.reads, &self.img.packed.places);
        let pre = if r.buf_full && !self.heard.state.is_empty() { &self.heard } else { &self.pre };
        let at = |a: u16| -> u8 {
            let (lo, hi) = r.state;
            let kept = if a >= lo && a < hi { pre.state.get((a - lo) as usize) } else { None };
            kept.copied().unwrap_or(self.bus.ram[a as usize])
        };
        let smc = |a: Option<u16>| -> u8 {
            a.map_or(0, |a| pre.smc.iter().find(|(x, _)| *x == a).map_or(self.bus.ram[a as usize], |(_, v)| *v))
        };
        let mut out = Read::default();
        for v in 0..3 {
            let b = (v * VSTRIDE) as u16;
            let rec = at(r.snd + b);
            let vr = &mut out.voices[v];
            vr.rec = rec;
            vr.instr = at(r.instr + b);
            vr.song_instr = map.recs.get(rec as usize).map_or(0, |p| p.instr);
            vr.note = at(r.note + b);
            vr.sounding = match (r.arpoff, r.arpown) {
                (Some(off), Some(own)) if vr.note != 0 && at(own + b) == 0x80 => vr.note.wrapping_add(at(off + b)) & 0x7f,
                _ => vr.note,
            };
            vr.gate = at(r.gate + b);
            let (wraw, wtime) = (at(r.waveptr + b), at(r.wavetime + b));
            vr.wave = map.wave_owner(rec as usize, wraw).map(|(owner, w)| {
                let (p, wv) = w.rows(wraw, wtime).unwrap_or((None, None));
                WaveHead { pitch_lane: w.pitch_lane, wave_lane: w.wave_lane, pitch_row: p,
                           wave_row: wv, raw: wraw, time: wtime, owner }
            });
            if vr.wave.is_none() && wraw == 0 && self.parked[v] > 0 {
                vr.walk_past = map.recs.get(rec as usize).and_then(|p| p.wave.walk_past_stop(self.parked[v] as usize - 1));
            }
            let praw = at(r.pulseptr + b);
            vr.pulse = map.owner(Kind::Pulse, rec as usize, praw, 0).map(|(owner, p)| Playhead {
                src: p.src, row: p.row(praw, 0), raw: praw, local: local(praw, p), left: at(r.plleft + b),
                into_row: p.frames_into(praw, at(r.plleft + b)), page: 0, owner,
            });
            // fx 5 is the only effect that walks a curve; 1-4 and 6 put a speed-table index in
            // `v_param`, which is not a cursor and has no row
            if at(r.fx + b) == 5 {
                let vraw = at(r.param + b);
                vr.vib = map.owner(Kind::Vib, rec as usize, vraw, 0).map(|(owner, p)| Playhead {
                    src: p.src, row: p.row(vraw, 0), raw: vraw, local: local(vraw, p), left: at(r.vibtime + b),
                    into_row: p.frames_into(vraw, at(r.vibtime + b)), page: 0, owner,
                });
            }
            // The arp cursor is 1-based into `atab`, as every pool's is, so it needs no
            // translation the others do not -- `owner` already refuses a 0 (the record has no arp
            // program). Read where the player keeps it rather than aliased off another slot's raw,
            // which would name another program's row.
            if let (Some(ap), Some(at_)) = (r.arpptr, r.arptime) {
                let araw = at(ap + b);
                let aleft = at(at_ + b);
                vr.arp = map.owner(Kind::Arp, rec as usize, araw, 0).map(|(owner, p)| Playhead {
                    src: p.src, row: p.row(araw, 0), raw: araw, local: local(araw, p), left: aleft,
                    into_row: p.frames_into(araw, aleft), page: 0, owner,
                });
            }
        }
        let fraw = smc(r.fstep);
        if fraw != 0 {
            // the cutoff pool has two pages under FILT_PAGES and the walker carries which one in
            // the high byte of its own reads: a cursor without its page names two different bytes
            let page = match (r.r2hi, r.ftab_hi) {
                (Some(a), Some(h)) => u8::from(smc(Some(a)) != h),
                _ => 0,
            };
            // the record is the one the filter's owner voice is sounding, which decides only
            // whether the head is drawn as that voice's own or as a borrowed one -- the windows
            // decide which program it is
            let rec = out.voices[0].rec as usize;
            out.filt = map.owner(Kind::Filt, rec, fraw, page).map(|(owner, p)| {
                let (row, into_row) = p.row_into(fraw, smc(r.ftime));
                Playhead { src: p.src, row, raw: fraw, local: local(fraw, p), left: smc(r.ftime), into_row, page, owner }
            });
        }
        out.globals = Globals {
            speed_counter: at(r.speed_counter),
            swing_idx: at(r.swing_idx),
            cutoff: smc(r.fcut),
            fctl: smc(r.fctl),
            ftype: smc(r.ftype),
            volume: smc(r.fvol),
            swing_lo: smc(r.swld),
            swing_len: smc(r.swlen),
            routing: r.routing.map_or(0, at),
        };
        out
    }

    pub fn map(&self) -> &PlaceMap {
        &self.img.packed.places
    }
}

// ---- Seek, the re-seat, and the synced loop ------------------------------------------------
//
// The transport, host-side. The host owns the machine, so a seek is three things it can do
// itself: put the globals back to the song's own and replay the sticky ones up to the target
// tick, seat each voice's decoder out of the host index, and let the player fetch the next event
// on time.
//
// What a seek does not do is a decision rather than a gap: a note sounding across the target
// tick is not resurrected. The voices are gated off and the next event triggers on its own tick,
// which is what a composer means by jumping, so a held note does not hang across the jump.
//
// Three rules are read from the player rather than restated here, by the same argument as
// `reload`'s for running `init` on a scratch copy instead of re-deriving the song's constants
// host-side:
//
//   * the sequence address comes from the player's own `seq_lo`/`seq_hi` tables, so a seat is
//     right across an image swap that moved the streams -- which is what makes the re-seat below
//     three lines instead of a second layout model;
//   * the first tick period comes from the swing table the player is running (`play.swld+1` with
//     `swing_idx`, or the `TEMPO_IMM` immediate), so a replayed TEMPO or SWING is already in it;
//   * the song's default globals come from running the player's own `init` on a scratch copy and
//     taking the body back. Every global a seek must reset is an SMC immediate in that body --
//     the tick length and the swing pointer, the volume, the two filter bytes, the cutoff cursor
//     and its page -- and all of them are `init`'s work from the song's constants, so copying
//     the body is the reset and cannot drift from what the player means by them.

use crate::pack3::hostidx::{self, HostIndex};

impl Preview {
    /// The tick that plays next -- the playhead's own coordinate, and the one convention the
    /// transport uses throughout. After the k-th tick frame it reads k+1, and the machine's state
    /// is index tick k; `seek(t)` puts the machine where it stood once tick t-1 had played, so
    /// tick t plays next; `reseat` is `seek(self.tick)` and is a no-op on the arrangement because
    /// of it. With `seek` seating tick t while playing counted t+1, the two conventions would meet
    /// only in `reseat`, which would re-seat one tick ahead of where the machine was.
    pub fn tick(&self) -> u32 {
        self.tick
    }

    /// The steps the last `play_frame` began, each as (the call of the frame that began it, the
    /// step) -- where the metronome's beats fall, a multispeed song's on their own call's slot.
    pub fn begun(&self) -> &[(u8, u32)] {
        &self.begun[..self.nbegun as usize]
    }

    /// The host index this preview's transport reads.
    pub fn index(&self) -> &HostIndex {
        &self.idx
    }

    /// The synced loop, as absolute ticks: when the transport reaches `end`, seek to `start`.
    /// Applied inside `play_call`, which is where the audio callback reaches it.
    pub fn set_loop(&mut self, r: Option<(u32, u32)>) {
        self.loop_range = r;
    }

    /// Put the transport at `tick`.
    ///
    /// The order matters and each step undoes what the one before cannot: the globals go back to
    /// the song's own (a seek to tick 0 must not inherit the tempo the transport was carrying),
    /// then the sticky command rows up to the target are replayed in tick order so tempo, swing,
    /// volume, filter and cutoff are what playback would have reached, then the voices are seated.
    /// Seating first would leave the replay walking from wherever the stray position happened to
    /// be.
    ///
    /// The target tick is put on the grid -- on the call of its frame that continuous play runs it
    /// on (`set_tick_period`): a seek happens between frames, and a restart from a location has to
    /// land where playing to it did. The synced loop does not come through here (`wrap_to`).
    ///
    /// What the notes before `tick` leave on the player cannot be replayed row by row, so the song is
    /// played there on a machine of its own (`RunUp`) and the state taken over (`take_over`).
    pub fn seek(&mut self, tick: u32) -> Result<(), String> {
        self.jump(tick)?;
        if tick > 0 {
            if self.run.is_none() {
                self.run = Some(Box::new(RunUp::new(self.img.clone())?));
            }
            if let Some(t) = self.run.as_mut().and_then(|r| r.at(tick)) {
                self.take_over(t);
            }
        }
        Ok(())
    }

    /// A rewind that stands on `tick`, a Pause's or the loop end's: `init`, seated there as a jump is,
    /// so that nothing walks, with the registers the song left. A voice the keys hold takes nothing
    /// over at the Play after it (`take_over`), so a key there with no pulse program goes on from the
    /// width the song left.
    pub fn rewind_to(&mut self, tick: u32) -> Result<(), String> {
        let regs = self.regs;
        self.init();
        self.jump(tick)?;
        self.regs = regs;
        Ok(())
    }

    /// `seek` short of what the notes before `tick` leave, which the caller has to bring: the run of
    /// the song to it takes longer than the audio callback has.
    pub fn jump(&mut self, tick: u32) -> Result<(), String> {
        self.let_go();
        if tick == 0 {
            // The start of the song is the player's own `init`: it clears the state region and
            // seats every voice, which is exactly "nothing has played yet" and is one statement of
            // it rather than a second seat that has to agree with init's.
            self.init();
        } else {
            self.globals_reset();
            let (pend, calls) = self.replay_globals(tick);
            // A select still waiting for an untied note is the player's own `v_newins`, and a
            // seek starts its tick from the top, so it is put back here. Not by `reseat_edit`,
            // which carries the in-flight tick on purpose: there `v_newins` is live decoded state.
            if let Some(n) = self.reads.newins {
                for (v, p) in pend.iter().enumerate() {
                    self.bus.ram[(n + (v * VSTRIDE) as u16) as usize] = *p as u8;
                }
            }
            // ...and how the voices' notes start there, which the fetch of the tick's own already goes by
            self.set_switches([0, 1, 2].map(|v| self.idx.switched(v, tick)));
            self.seat(tick - 1, Some(calls));
            // ...on a frame's first call: the Instruments multispeed's tick is always one, and the
            // pass counter is state the body copy above does not reach
            if let Some(a) = self.reads.ms_i {
                self.bus.ram[a as usize] = 0;
            }
            self.unplayed = false;
        }
        // A seek happens between frames and its priming fetches write the chip; the register file
        // has them, the write log must not, or the audio callback would place a seek's worth of
        // writes at whatever cycle the jump happened on.
        self.bus.writes.clear();
        self.tick = tick;
        (self.stop_due, self.ended) = (false, false);
        Ok(())
    }

    /// Nothing more to take over from before a seek, and no voice left out of it or silenced for it.
    fn let_go(&mut self) {
        (self.there, self.owed, self.struck, self.quiet) = (None, None, 0, 0);
    }

    /// The machine as its next call finds it.
    fn here(&self) -> There {
        let (lo, hi) = self.reads.state;
        There {
            tick: self.tick,
            held: 0,
            shape: self.shape,
            lo,
            state: self.bus.ram[lo as usize..hi as usize].to_vec(),
            smc: self.reads.smc.iter().map(|&a| (a, self.bus.ram[a as usize])).collect(),
            regs: self.regs,
            parked: self.parked,
            swapped: false,
        }
    }

    /// Go on from the tick the machine was just put on as the song played there does, `t` its state
    /// there: a later note can run on with the pulse of one before the tick, glide from its pitch or be
    /// opened again by a gate on, and the filter is the song's whatever sounds. No list of what a note
    /// can take over: the whole state goes in, right before the tick's call (`arrive`), so the calls
    /// until then -- a seat's lead-in, which can be longer than the tick it stands in for, or the bars of
    /// a count-in -- do not walk a program ahead of the song.
    ///
    /// Until then the notes let go ring out as they were. What those calls do need goes in now: the
    /// gatetimer each voice's next fetch is aimed by, with the seat's own test of whether the machine
    /// makes that fetch, and the filter, which a note struck meanwhile sounds through. A voice struck since
    /// the seek with its gate up is a key held as the song starts: it keeps its note, and the filter where it
    /// runs one.
    pub fn take_over(&mut self, mut t: There) {
        if t.tick != self.tick || t.shape != self.shape || !t.smc.iter().map(|x| x.0).eq(self.reads.smc.iter().copied()) {
            return;
        }
        self.struck = (0..3).filter(|&v| self.struck & 1 << v != 0 && self.bus.ram[self.reads.gate as usize + v * VSTRIDE] == 0xff).fold(t.held, |m, v| m | 1 << v);
        if !self.filter_held() {
            for &a in &self.reads.filter {
                if let Some(x) = t.byte(a) {
                    self.bus.ram[a as usize] = *x;
                }
            }
        }
        let (period, sent) = (self.bus.ram[self.reads.speed_counter as usize], self.bus.writes.len());
        for v in 0..3 {
            let a = self.reads.gt + (v * VSTRIDE) as u16;
            let Some(&mut gt) = t.byte(a).filter(|_| self.struck & 1 << v == 0) else { continue };
            if std::mem::replace(&mut self.bus.ram[a as usize], gt) != gt {
                if let Some(0) = self.seat_voice(v, self.tick - 1) {
                    self.prime(v, period, None);
                }
            }
        }
        self.bus.writes.truncate(sent); // a priming fetch's, as at a seek
        self.there = Some(t);
    }

    /// Ahead of a play call: the state of the tick a seek put the machine on, where this call begins it,
    /// and the voices' registers that state was left with, which no walker may send for a while: the
    /// player writes a pulse only as it moves, and an envelope as a note starts. The filter's go out on
    /// every call.
    fn arrive(&mut self) {
        let begins = self.ticks_next();
        if let Some(t) = self.there.take_if(|_| begins) {
            self.put(t);
        }
        if let Some(regs) = self.owed.take() {
            let at = self.cpu.cycles;
            self.bus.writes.extend(regs[..0x15].iter().enumerate().map(|(r, &x)| (at, r as u8, x)));
        }
    }

    /// The machine's state from `t`, with every note let go: its gate down, and silent until it opens
    /// again, since the envelope still rings from before the seek. All but what is the machine's own: a
    /// voice struck meanwhile, and the filter where a note held down runs it; a gate on of the tick's own,
    /// which its fetch has opened by now; and after an image swap where the voices read next, the clock, and
    /// what the replay of the commands set.
    fn put(&mut self, mut t: There) {
        let r = &self.reads;
        let mut own: Vec<u16> = Vec::new();
        if t.swapped {
            own.extend(r.clock.iter().chain(&r.replayed));
        }
        for v in 0..3u16 {
            let (b, regs) = (v * VSTRIDE as u16, v as usize * VSTRIDE..(v as usize + 1) * VSTRIDE);
            if self.struck & 1 << v != 0 {
                own.extend(r.voice.iter().map(|a| a + b));
                own.extend(r.regbuf.iter().flat_map(|a| a + b..a + b + VSTRIDE as u16));
                t.regs[regs.clone()].copy_from_slice(&self.regs[regs]);
                t.parked[v as usize] = self.parked[v as usize];
                continue;
            }
            if t.swapped {
                own.extend(r.decoder.iter().map(|a| a + b));
            }
            if self.bus.ram[(r.gate + b) as usize] == 0xff {
                if let Some(x) = t.byte(r.gate + b) {
                    *x = 0xff;
                }
                continue;
            }
            if let Some(x) = t.byte(r.gate + b) {
                *x = 0xfe;
            }
            if let Some(x) = r.regbuf.and_then(|a| t.byte(a + b + 4)) {
                *x &= 0xfe;
            }
            t.regs[regs.start + 4] &= 0xfe;
            self.quiet |= 1 << v;
        }
        if self.filter_held() {
            own.extend(&r.filter);
            own.extend(r.regbuf.iter().flat_map(|a| a + 0x15..a + 0x19));
        }
        for a in own {
            if let Some(x) = t.byte(a) {
                *x = self.bus.ram[a as usize];
            }
        }
        self.bus.ram[t.lo as usize..t.lo as usize + t.state.len()].copy_from_slice(&t.state);
        for (a, x) in t.smc {
            self.bus.ram[a as usize] = x;
        }
        (self.parked, self.owed) = (t.parked, Some(t.regs));
    }

    /// What the machine of `cut`, an export that starts where `t` is taken, lacks once its `init` has run, to
    /// go on as the song -- `full`'s -- does there: the song's state, every note let go as a seek lets
    /// them, carried into the other image as a live edit carries a sounding machine. Less what is the
    /// export's own: where its voices read and the events its `init` has fetched, and what the commands
    /// in force that it has run set.
    pub(crate) fn started(full: Image3, t: There, cut: &Image3) -> Result<Started, String> {
        let mut own = Preview::new(cut.clone())?;
        own.init();
        let mut m = Preview::new(full)?;
        m.init();
        for v in 0..3 {
            m.bus.ram[m.reads.gate as usize + v * VSTRIDE] = 0xfe;
        }
        m.put(t);
        let mut absent = m.absent_from(cut);
        let regs = m.owed.take().unwrap_or(m.regs);
        // (kept past the swap, which takes the cut's for an edit of the song, tick for tick)
        let switches = m.switches();
        m.reload(cut.clone())?;
        m.set_switches(switches);
        // a program `cut` has not is on no page of it yet
        if absent[3].is_empty() && m.filter_page() != own.filter_page() {
            absent[3].push(StartNeed::Page(m.filter_page()));
        }

        // (a gate the tick before left pending lands on the frame after it, on a note the start lets go)
        const OWN: [&str; 5] = ["v_mark", "v_gdef", "v_arpsel", "v_arpsspd", "v_gatepend"];
        const STICKY: [&str; 4] = ["v_gt", "v_instr", "v_newins", "v_nst"]; // set by the notes before, as well as by a fetch
        let r = &own.reads;
        let skip: Vec<u16> = DECODER.iter().filter(|n| !STICKY.contains(n)).chain(&OWN).filter_map(|n| cut.sym(n)).collect();
        let play = own.ent.play;
        let mut bytes = Vec::new();
        let mut want = |a: u16, of: usize| {
            let (was, to) = (own.bus.ram[a as usize], m.bus.ram[a as usize]);
            // an offset is a byte
            let at = if (r.state.0..r.state.1).contains(&a) { u8::try_from(a - r.state.0).map(StartAt::State) } else { u8::try_from(a - play).map(StartAt::Play) };
            if let (Ok(at), true) = (at, was != to) {
                bytes.push(StartByte { at, to, of });
            }
        };
        for v in 0..3usize {
            let b = (v * VSTRIDE) as u16;
            for &a in r.voice.iter().filter(|a| !skip.contains(a)) {
                want(a + b, v);
            }
            for a in r.regbuf.iter().flat_map(|a| a + b..a + b + VSTRIDE as u16) {
                want(a, v);
            }
        }
        for &a in r.filter.iter().chain(&r.routing).filter(|a| !r.paged.contains(a)) {
            want(a, 3);
        }
        for a in r.regbuf.iter().flat_map(|a| a + 0x15..a + 0x19) {
            want(a, 3);
        }
        if r.regbuf.is_none() {
            bytes.extend((0..0x15).filter(|&k| own.regs[k] != regs[k])
                .map(|k| StartByte { at: StartAt::Chip(k as u8), to: regs[k], of: k / VSTRIDE }));
        }
        Ok(Started { own, bytes, absent })
    }

    /// What the voices, and the cutoff program last, are in the middle of that `img` has nothing of: each
    /// walker's program, by the instrument or the command it is there for, and the effect; where none of
    /// those is missing, the instrument sounding, whose record a command may read. The filter keeps a
    /// routing only where the song has a command or an instrument that sets one, and a move of the jumps
    /// only where it has a cutoff command on a note's step.
    fn absent_from(&self, img: &Image3) -> [Vec<StartNeed>; 4] {
        use crate::cmds;
        let (map, new, r) = (&self.img.packed.places, &img.packed.places, &self.reads);
        let at = |a: u16, v: usize| self.bus.ram[a as usize + v * VSTRIDE];
        let instr = |rec: usize| map.recs.get(rec).map(|p| p.instr).filter(|&i| new.recs.iter().all(|p| p.instr != i)).map(StartNeed::Instr);
        let whose = |rec: usize, o: Owner, cmd: [u8; 3]| match o {
            Owner::Sounding => instr(rec),
            Owner::Record(k) => instr(k),
            Owner::Command(_) => Some(StartNeed::Cmd(cmd)),
        };
        let program = |kind: Kind, rec: usize, cur: u8, page: u8| {
            let (o, p) = map.owner(kind, rec, cur, page).filter(|_| map.both(new, kind, (rec, 0), cur, page).is_none())?;
            let l = p.lane().unwrap_or(0) as u8;
            whose(rec, o, match kind {
                Kind::Pulse => [cmds::RPT, 2, l],
                Kind::Filt => [cmds::RPT, 3, l],
                Kind::Vib => [cmds::VIBRATO, l, 0],
                Kind::Arp => [cmds::ARP, l, 0],
            })
        };
        std::array::from_fn(|w| {
            let v = w % 3;
            let rec = at(r.snd, v) as usize;
            if w == 3 {
                let step = r.fstep.map_or(0, |a| self.bus.ram[a as usize]);
                let gone = |n: &str| self.img.sym(n).is_some() && img.sym(n).is_none();
                let sets = if self.img.packed.axes.cmd_ops.contains(&3) { cmds::FILTER } else { cmds::FROUTE };
                return [program(Kind::Filt, rec, step, self.filter_page()), gone("flt_rout").then_some(StartNeed::Cmd([sets, 0, 0])),
                        gone("foff").then_some(StartNeed::CutStart)].into_iter().flatten().collect();
            }
            let wave = map.wave_owner(rec, at(r.waveptr, v)).filter(|_| map.wave_both(new, (rec, 0), at(r.waveptr, v)).is_none());
            let curve = if at(r.fx, v) == 5 { at(r.param, v) } else { 0 };
            // (a pulse program that waits for its note: `v_pulsekp`)
            let pulse = at(r.pulseptr, v).max(self.img.sym("v_pulsekp").map_or(0, |a| at(a, v)));
            let on = [wave.and_then(|(o, w)| whose(rec, o, [cmds::RPT, 1, w.wave_lane as u8])), program(Kind::Pulse, rec, pulse, 0),
                      program(Kind::Arp, rec, r.arpptr.map_or(0, |a| at(a, v)), 0), program(Kind::Vib, rec, curve, 0),
                      self.effect_absent(img, v)];
            if on.iter().all(|n| n.is_none()) { instr(rec).into_iter().collect() } else { on.into_iter().flatten().collect() }
        })
    }

    /// The slide, the bend or the Vibrato voice `v` runs, where `img` has not the code or the entry for it.
    fn effect_absent(&self, img: &Image3, v: usize) -> Option<StartNeed> {
        use crate::pack3::bend::Line;
        let at = |n: &str| self.img.sym(n).map_or(0, |a| self.bus.ram[a as usize + v * VSTRIDE]);
        let (was, now) = (&self.img.packed, &img.packed);
        let (f, param) = (at("v_fx"), at("v_param"));
        let rate = |coded: bool| speed(was, param).filter(|is| !coded || (1..=255).all(|k| speed(now, k) != Some(*is)));
        let is = |n: &str, up: u8| fx_number(&self.img, n).is_some_and(|x| x + up == f);
        if at("v_blmode") != 0 && img.sym("v_blmode").is_none() {
            return Some(StartNeed::Line(Line::Layered { rate: 1, off: 1, calls: 1 }));
        }
        if is("fxtbl_bend", 0) {
            let freq = u16::from_le_bytes([at("v_btlo"), at("v_bthi")]);
            return rate(img.sym("fxtbl_bend").is_some()).map(|(h, l)| StartNeed::Line(Line::Bend { rate: u16::from_be_bytes([h, l]), freq }));
        }
        if is("fxtbl_bendp", 0) || is("fxtbl_bendp", 1) {
            return pitch_line(was, param).filter(|l| !now.bnp.contains(l))
                .map(|[step, k, freq]| StartNeed::Line(Line::Pitch { up: is("fxtbl_bendp", 0), step, k, freq, calls: 1 }));
        }
        match f & 7 {
            2 | 6 => rate(now.axes.fx_porta).map(|e| StartNeed::Slide(f & 7, e)),
            3 => rate(now.axes.glide).map(|e| StartNeed::Slide(3, e)),
            1 | 4 | 7 if !now.axes.fx_vib => {
                let rec = at("v_instr") as usize; // a tie's instrument gives the voice its Vibrato and not its note
                Some(match was.places.recs.get(rec) {
                    Some(p) if was.cols.fx.get(rec).is_some_and(|&f| f & 7 == 1) => StartNeed::Instr(p.instr),
                    _ => StartNeed::Cmd([crate::cmds::VIBSET, param.wrapping_add(2), at("v_vdepth")]),
                })
            }
            _ => None,
        }
    }

    /// A note struck since the seek, or held through it, is still down and runs the filter: its
    /// instrument has a cutoff program and its voice starts them.
    fn filter_held(&self) -> bool {
        let p = &self.img.packed;
        (0..3).any(|v| {
            let b = v * VSTRIDE;
            self.struck & 1 << v != 0 && self.bus.ram[self.reads.gate as usize + b] == 0xff && self.seizes(v)
                && p.cols.filt.get(self.bus.ram[self.reads.snd as usize + b] as usize).is_some_and(|&f| f != 0)
        })
    }

    /// Voice `v`'s notes start their instruments' cutoff programs, the filter being one for the song.
    fn seizes(&self, v: usize) -> bool {
        self.img.packed.axes.filter_any || self.img.packed.owner as usize == v * VSTRIDE
    }

    /// Re-seat the transport onto a swapped image whose layout moved.
    /// `v_ollo/v_olhi` and `v_seqlo/v_seqhi` hold addresses, so an edit that moves a section
    /// leaves them pointing into the old one; `init` re-derives the orderlist bases from the new
    /// image, and the seat re-reads the sequence address from the new `seq_lo`/`seq_hi`.
    ///
    /// It is a seek to the tick the transport is on, and that is not a shortcut: the sticky
    /// globals have to be replayed anyway, because the edit may have changed them.
    pub fn reseat(&mut self) -> Result<(), String> {
        let t = self.tick;
        self.seek(t)
    }

    /// The edit re-seat: the same repositioning, with the sounding note left alone.
    ///
    /// A transport seek and a re-push are two gestures. A seek deliberately releases -- a
    /// composer jumping does not want the old note dragged along -- but a re-push happens because
    /// the composer typed something, and a value edit that gates the note off is the click this
    /// whole swap path exists to avoid. The two differences from a seek are exactly:
    ///
    ///   * `v_gate` is not touched, so the note keeps sounding through its own envelope, and
    ///   * `speed_counter` is carried across, because it is the in-flight tick's countdown and a
    ///     replayed TEMPO row would otherwise retime the grid under the composer's hands.
    ///
    /// A transport that stands at the song's start is the one exception: there is nothing seated to
    /// preserve, and it takes `init`, as a seek there does. One on the frames ahead of the first tick, or
    /// in the last tick of a loop back to the start, is in flight like any other.
    pub fn reseat_edit(&mut self) -> Result<(), String> {
        let t = self.tick;
        if self.unplayed {
            self.init();
        } else {
            // The in-flight tick is carried whole: its countdown and its swing phase. Both
            // belong to the tick the machine is inside, and an edit must not move either -- a
            // seek is the other gesture and starts its target tick from the top, deriving both
            // from the tempo it replayed. Carrying only the counter mixes the two, and a swung
            // song comes back one swing step out.
            let sc = self.bus.ram[self.reads.speed_counter as usize];
            let sw = self.bus.ram[self.reads.swing_idx as usize];
            // ...and the filter's live SMC state -- the cutoff walker's cursor and timer, the
            // three bytes it publishes, and the seven `FILT_PAGES` page operands. `globals_reset`
            // puts the whole body back to what `init` writes so the replay can rebuild the song's
            // globals on top, and all of those live in that body. A seek wants them reset: it is
            // going somewhere else and the next trigger re-seizes the filter. A re-push is not
            // going anywhere, so resetting them shuts the filter on a note that is still
            // sounding.
            //
            // Not the tempo's: `play.swld` and `play.swlen` are the swing table's pointer and
            // length, derived from the header by `init` -- so an edit that changes the groove
            // changes them, and carrying them would put the song back on its old swing while a
            // fresh machine played the new one, and a tempo typed into a playing machine would do
            // nothing.
            let keep: Vec<(&str, u8)> = Self::smc_addrs(&self.img.sym).into_iter()
                .filter(|(n, _)| !matches!(*n, "play.swld" | "play.swlen"))
                .map(|(n, a)| (n, self.bus.ram[a as usize])).collect();
            self.globals_reset();
            let addrs = Self::smc_addrs(&self.img.sym);
            for (n, v) in &keep {
                if let Some((_, a)) = addrs.iter().find(|(m, _)| m == n) {
                    self.bus.ram[*a as usize] = *v;
                }
            }
            // CUT_START's move is state the replay rewrites: a replayed c_cutstart measures its value
            // against the replay's cutoff, not the Start the note's restart wrote
            let foff = self.img.sym("foff").map(|a| (a, self.bus.ram[a as usize]));
            self.replay_globals(t);
            // The cutoff walker's position goes back on top of the replay. A replayed CUTOFF row
            // re-points the walker at its program's start, which continuous play passed long ago.
            // Levels stay the replay's -- a VOLUME authored into a playing song has to reach it.
            for (n, v) in &keep {
                if WALKER_SMC.contains(n) {
                    if let Some((_, a)) = addrs.iter().find(|(m, _)| m == n) {
                        self.bus.ram[*a as usize] = *v;
                    }
                }
            }
            if let Some((a, v)) = foff {
                self.bus.ram[a as usize] = v;
            }
            if t == 0 {
                self.wrap_to(0);
            } else {
                self.seat_keep_gate(t - 1, sc);
            }
            self.bus.ram[self.reads.speed_counter as usize] = sc;
            self.bus.ram[self.reads.swing_idx as usize] = sw;
            self.ndl_patches();
        }
        self.bus.writes.clear();
        Ok(())
    }

    /// The synced loop's wrap: the song reads on at `start` as though it had simply continued
    /// there, with no instrument, walker or other reset beyond what the song data itself says.
    /// So only the read position moves: each voice's orderlist position,
    /// sequence, pattern pointer, event duration, transpose and sticky instrument become what the
    /// song data has in force before `start`, and the decoded-event bytes are cleared as any seat
    /// clears them. Nothing else is touched. No globals reset and no replay: a TEMPO, SWING or
    /// VOLUME row inside the loop stays in force across the wrap, as it would played on. No gate,
    /// no sounding note, program, effect or filter walker, and so not the instrument before the voice's
    /// next note has it: a command standing first, an effect's reset say, goes by the instrument
    /// sounding, as it does where the exported song loops. Not the countdown, so the tick that just
    /// ran keeps its own length and each voice fetches `start`'s event on its own gatetimer call,
    /// with the lead-in any next note gets. And not the register writes this frame has made.
    ///
    /// It is not a seek, which would release every voice through the loop's last tick, leave that
    /// tick one call short (or on the loop-back tick's swing step), replay the globals from tick 0
    /// and drop the frame's writes.
    fn wrap_to(&mut self, start: u32) {
        self.there = None; // a transport put past the loop's end wraps before it has begun its tick
        let (sc, sw) = (self.bus.ram[self.reads.speed_counter as usize], self.bus.ram[self.reads.swing_idx as usize]);
        let instr = |v: usize| self.reads.instr as usize + v * VSTRIDE;
        let (at, sounding) = ([0, 1, 2].map(instr), [0, 1, 2].map(|v| self.bus.ram[instr(v)]));
        if start == 0 {
            self.seat_song_start(sc);
        } else {
            self.seat_keep_gate(start - 1, sc);
        }
        for v in 0..3 {
            let next = self.next_note(v, start);
            if next.is_some_and(|t| t > start) {
                self.coming[v] = next.map(|t| (t, self.bus.ram[at[v]]));
                self.bus.ram[at[v]] = sounding[v];
            }
        }
        self.bus.ram[self.reads.speed_counter as usize] = sc;
        self.bus.ram[self.reads.swing_idx as usize] = sw;
        self.tick = start;
    }

    /// The tick voice `v`'s first note from `from` on begins at, before the loop's end.
    fn next_note(&self, v: usize, from: u32) -> Option<u32> {
        let (mut t, end) = (from, self.loop_range?.1);
        while t < end {
            let (_, row) = self.idx.at(v, t)?;
            if row.dur_left + 1 == row.dur && row.term < 0x7e {
                return Some(t);
            }
            t += row.dur_left as u32 + 1;
        }
        None
    }

    /// The read position before tick 0, for a loop back to the song's start, which has no tick
    /// before it to seat at: what `init` leaves each voice at, its first event still to be fetched.
    /// Taken from the player on a scratch copy rather than restated -- the orderlist position,
    /// sequence and transpose `seqnext` set there -- with the pattern pointer, duration, sticky
    /// duration, instrument and decoded bytes at the 0 init clears them to. Then the priming test any
    /// seat makes, with the countdown the machine carries.
    fn seat_song_start(&mut self, at: u8) {
        let scratch = self.inited();
        let period = self.set_tick_period(None);
        let mut primed = 0u32;
        for v in 0..3 {
            self.seat_voice_start(v, &scratch);
            if self.prime(v, period, Some(at)) {
                primed += 1;
            }
        }
        self.primed = primed;
    }

    /// The image as `init` leaves it, on a scratch copy: a fresh one, so its first call.
    fn inited(&self) -> Bus {
        let mut scratch = Bus::new();
        scratch.ram.copy_from_slice(&self.img.ram);
        let mut cpu = Cpu::default();
        cpu.run_call(&mut scratch, self.ent.first);
        scratch
    }

    /// One voice's read position before tick 0 (`seat_song_start`), `scratch` from `inited`.
    fn seat_voice_start(&mut self, v: usize, scratch: &Bus) {
        let r = self.reads.clone();
        let b = (v * VSTRIDE) as u16;
        for a in [r.olpos, r.seqlo, r.seqhi].into_iter().chain(r.trans) {
            self.bus.ram[(a + b) as usize] = scratch.ram[(a + b) as usize];
        }
        for a in [r.pattptr, r.dur, r.newdur, r.instr].into_iter().chain(r.decoded.iter().copied()) {
            self.bus.ram[(a + b) as usize] = 0;
        }
        if let Some((_, gdef)) = r.goff {
            self.bus.ram[(r.gt + b) as usize] = self.bus.ram[(gdef + b) as usize];
        }
        self.coming[v] = None;
    }

    /// `seat`, with each voice's gate mask put back afterwards. One statement of the difference
    /// rather than a second seat: everything else a seat does -- the decoder bytes, the sequence
    /// pair at a final event, the priming test -- is identical, and a copy of it would be a second
    /// thing to keep in step.
    fn seat_keep_gate(&mut self, tick: u32, at: u8) {
        let gates: [u8; 3] =
            std::array::from_fn(|v| self.bus.ram[(self.reads.gate + (v * VSTRIDE) as u16) as usize]);
        self.seat_at(tick, Some(at), None);
        for (v, g) in gates.iter().enumerate() {
            self.bus.ram[(self.reads.gate + (v * VSTRIDE) as u16) as usize] = *g;
        }
    }

    /// The control byte a voice would publish right now: `v_wave & v_gate`, the player's own
    /// composition in `loadregs`. A host that has just changed which voices it lets through writes
    /// this to `$d404 + 7v` so an unmuted voice resumes with the waveform it was on instead of
    /// waiting for its next wave row.
    ///
    /// It returns the byte rather than writing it: the write belongs to whoever owns the chip's
    /// write log at that moment (the audio callback places it at a cycle), and a silent voice is
    /// `ctl & $0e` and never `ctl = 0` -- a suppressed voice keeps SYNC, RING and TEST, which
    /// steer the only things a neighbour's hard sync and ring modulation read.
    pub fn control_of(&self, v: usize) -> u8 {
        let b = (v * VSTRIDE) as u16;
        self.bus.ram[(self.reads.wave + b) as usize] & self.bus.ram[(self.reads.gate + b) as usize]
    }

    fn globals_reset(&mut self) {
        let mut scratch = Bus::new();
        scratch.ram.copy_from_slice(&self.img.ram);
        let mut cpu = Cpu::default();
        cpu.run_call(&mut scratch, self.ent.first);
        let (lo, hi) = (self.img.player_addr as usize, self.img.code_end as usize);
        self.bus.ram[lo..hi].copy_from_slice(&scratch.ram[lo..hi]);
        // ...and what `init` derives that does not live in the body: each voice's orderlist base.
        // `init` writes `v_ollo`/`v_olhi` from the image's section addresses into the state
        // region, which a body copy does not reach -- so after an image swap that moved the
        // streams they still point into the old layout, and the voices play correctly right up to
        // the next clip boundary and then read their orderlist out of nowhere. Taken from the
        // scratch machine the player itself inited, for the same reason the body is.
        for v in 0..3 {
            let b = (v * VSTRIDE) as u16;
            for a in [self.reads.ollo + b, self.reads.olhi + b] {
                self.bus.ram[a as usize] = scratch.ram[a as usize];
            }
        }
        // ...and the sticky routing nibble, which `init` seeds from `SONG_FILTER` into the state
        // region as well. The replay rebuilds it from there -- `CMD_FILTER` rows and, under
        // `INS_ROUTE`, the instrument selects -- so the value the machine had must not survive.
        if let Some(a) = self.reads.routing {
            self.bus.ram[a as usize] = scratch.ram[a as usize];
        }
        // ...and Sticky ARP's selections, per voice, which the replay rebuilds from the ARP rows
        for a in [self.reads.arpsel, self.reads.arpsspd].into_iter().flatten() {
            for v in 0..3 {
                let at = a as usize + v * VSTRIDE;
                self.bus.ram[at] = scratch.ram[at];
            }
        }
        self.bus.ram[self.reads.swing_idx as usize] = 0;
    }

    /// Walk every tick from 0 to `target` and run the sticky command rows through the player's own
    /// `apply_cmd`, in the order a tick runs them: voice 0, then 1, then 2.
    ///
    /// A command fires on the tick its event begins (`dur_left + 1 == dur`). The index repeats an
    /// event's rows across every tick it covers, so firing on all of them would apply a TEMPO four
    /// times -- harmless, it is idempotent -- and a CUTOFF four times, which is not: that one
    /// re-points a walker.
    /// Returns, per voice, whether a select is still waiting for an untied note at `target`; and
    /// how many calls continuous play makes before `target`, modulo the song's multispeed (0 at 1x).
    fn replay_globals(&mut self, target: u32) -> ([bool; 3], u32) {
        self.replay_walk(target, None)
    }

    /// How many calls continuous play makes before each tick 0..=`end`, cumulative from the song's
    /// start: the transport's tick -> time map, read off the same walk a seek replays, so a TEMPO
    /// or SWING row anywhere in the song times it as the player does. Walks the machine's state
    /// like a seek, so it is for a scratch machine, not the one playing.
    pub fn tick_calls(&mut self, end: u32) -> Vec<u32> {
        let mut map = vec![0];
        self.globals_reset();
        self.replay_walk(end, Some(&mut map));
        map
    }

    fn replay_walk(&mut self, target: u32, mut map: Option<&mut Vec<u32>>) -> ([bool; 3], u32) {
        let apply = self.ent.apply_cmd;
        // `INS_ROUTE`: an instrument select writes the voice's bit of the sticky routing nibble
        // at the next note init that is not tied, and republishes $d417 as the last SETF row's
        // byte | the nibble (`player3.s` `.note`). No command row carries it, so the replay walks
        // the selects too, in the player's order: an event's select before its commands (`.note`
        // runs before `.plain` executes them). Without this a seek or a live-edit re-seat brings a
        // SidFactory2 song's routing back as the song's initial one.
        let route = match (self.reads.newins, self.reads.ins_gt, self.reads.routing) {
            (Some(n), Some(g), Some(r)) => Some((n, g, r)),
            _ => None,
        };
        // (tick, voice, a command row -- or None for the event itself: its instrument, select,
        // tie and whether it ends in a note)
        let mut fire: Vec<(u32, usize, Option<u8>, (u8, bool, bool, bool))> = Vec::new();
        // ticks 0..target-1 have played; tick `target` has not, so its own rows must not fire
        let order = if self.img.packed.axes.voices_down { [2, 1, 0] } else { [0, 1, 2] };
        for t in 0..target {
            for v in order {
                let Some((step, row, looped)) = self.idx.at_pass(v, t) else { continue };
                if row.dur_left + 1 != row.dur {
                    continue;
                }
                if route.is_some() {
                    let ins = self.idx.instr(&step, &row, looped);
                    fire.push((t, v, None, (ins, row.sel, row.tie, (0x01..=0x7d).contains(&row.term))));
                }
                for r in [row.cmd.0, row.cmd.1] {
                    if r != 0 {
                        fire.push((t, v, Some(r), (0, false, false, false)));
                    }
                }
            }
        }
        // The swing phase free-runs one step a tick as `play` advances it, and a SWING row resets
        // it (`c_swing` writes `swing_idx = 0`), so the phase is carried through the same walk
        // rather than computed as `target % len` afterwards -- which would be wrong for every song
        // that places one.
        let mut phase = 0u32;
        let mut at = 0u32;
        let mut pend = [(false, false); 3];    // per voice: a select waiting, a `$9x` tie waiting
        // The grid, in calls: how many calls continuous play makes before `target`, which
        // `set_tick_period` needs to put the tick on the call of its frame continuous play puts
        // it on. Walked tick by tick beside the rows (`grid_advance`), so a tick's length
        // is read under the tempo in force after that tick's own rows, as `play`'s reload does.
        // Under the Instruments multispeed the tempo counts frames and a tick is always a frame's
        // first call, so the grid is the frame's (`tempo_calls`).
        let multi = self.img.packed.tempo_calls() as u32;
        let (mut clock, mut grid_idx, mut calls) = (0u32, 0u8, 0u32);
        for (t, v, row, (ins, sel, tie, note)) in fire {
            if t > clock {
                self.grid_advance(t - clock, &mut grid_idx, &mut calls, multi, map.as_deref_mut());
                clock = t;
            }
            let Some(row) = row else {
                let Some((_, g, r)) = route else { continue };
                let p = &mut pend[v];
                p.0 |= sel;
                p.1 |= tie;
                if note {
                    if p.0 && !p.1 {
                        let bit = 1u8 << v;
                        let rout = if self.bus.ram[(g + ins as u16) as usize] & 0x80 != 0 {
                            self.bus.ram[r as usize] | bit
                        } else {
                            self.bus.ram[r as usize] & !bit
                        };
                        self.bus.ram[r as usize] = rout;
                        if let (Some(fl), Some(fc)) = (self.reads.flt_last, self.reads.fctl) {
                            self.bus.ram[fc as usize] = rout | self.bus.ram[fl as usize];
                        }
                        p.0 = false;
                    }
                    p.1 = false;             // a note consumes the tie, applied or not
                }
                continue;
            };
            let Some(apply) = apply else { continue };
            let Some(op) = self.op_of(row) else { continue };
            // Sticky ARP's selection, written here rather than replayed: its handlers also seed the
            // sounding note's walker, which a seek must not touch (c_arp / c_arpm, `player3.s`)
            if let (Some(sel), Some(spd), true) = (self.reads.arpsel, self.reads.arpsspd, (28..=31).contains(&op)) {
                let r = self.img.packed.cmd_rows[row as usize - 1];
                let (s, d) = match op {
                    28 => (r.p1 as u8, r.p2 as u8),
                    29 => ((r.p1 as u8).wrapping_add(1), r.p2 as u8),
                    _ => (0, 0),
                };
                self.bus.ram[sel as usize + v * VSTRIDE] = s;
                self.bus.ram[spd as usize + v * VSTRIDE] = d;
                continue;
            }
            if !crate::pack3::cmd_sticky(op) {
                continue;
            }
            phase += t - at;
            at = t;
            if op == OP_SWING {
                phase = 0;
                grid_idx = 0;
            }
            self.cpu.x = (v * VSTRIDE) as u8;
            self.cpu.y = row;
            self.cpu.run_call(&mut self.bus, apply);
        }
        self.grid_advance(target - clock, &mut grid_idx, &mut calls, multi, map);
        self.set_swing_phase(phase + (target - at));
        ([pend[0].0, pend[1].0, pend[2].0], calls)
    }

    /// `ticks` ticks of continuous play's call count, modulo `multi`, from swing index `idx`: each
    /// tick is its table entry + 1 calls under the tables in RAM now, and the index steps and wraps
    /// as `play`'s reload does (`iny / cpy swlen / bcc / ldy #0`). Nothing to count at 1x unless
    /// `map` wants every tick's running total (`tick_calls`).
    fn grid_advance(&self, ticks: u32, idx: &mut u8, calls: &mut u32, multi: u32, mut map: Option<&mut Vec<u32>>) {
        if multi < 2 && map.is_none() {
            return;
        }
        let len = self.swing_len().max(1);
        for _ in 0..ticks {
            let n = self.tick_entry(*idx) as u32 + 1;
            if let Some(m) = map.as_deref_mut() {
                let last = m.last().copied().unwrap_or(0);
                m.push(last + n);
            }
            *calls = (*calls + n) % multi;
            *idx = if (*idx as u32) + 1 < len { *idx + 1 } else { 0 };
        }
    }

    /// The swing table's length, `play.swlen`'s operand; 0 where the song has no table.
    fn swing_len(&self) -> u32 {
        match self.img.sym("play.swlen") {
            Some(a) => self.bus.ram[a as usize + 1] as u32,
            None => 0,
        }
    }

    /// The packed opcode of a command row -- the packer's internal numbering, which is what the
    /// handler table dispatches on. Rows are 1-based in the stream.
    fn op_of(&self, row: u8) -> Option<u8> {
        self.img.packed.cmd_rows.get(row as usize - 1).map(|r| r.op)
    }

    fn set_swing_phase(&mut self, ticks: u32) {
        let len = self.swing_len();
        let idx = if len > 0 { (ticks % len) as u8 } else { 0 };
        self.bus.ram[self.reads.swing_idx as usize] = idx;
    }

    /// Seat each voice's decoder as it stood once `tick` had played, gated off.
    /// `calls` puts the next tick on the grid (`set_tick_period`); `None` keeps the plain pre-roll.
    fn seat(&mut self, tick: u32, calls: Option<u32>) {
        self.seat_at(tick, None, calls)
    }

    /// `seat`, told where in the tick the machine is.
    ///
    /// `at` is the `speed_counter` the machine will carry: `None` for a seek, which starts the
    /// target tick from the top, and `Some(n)` for an edit re-seat, which happens mid-tick and
    /// keeps the countdown. It changes exactly one thing and it is the priming test.
    ///
    /// The fetch is not chosen by the tick. It runs on the frame whose post-`dec` counter equals
    /// the voice's gatetimer (`lda speed_counter / cmp v_gt,x`). So a voice seated at a tick
    /// boundary has its fetch still ahead of it, while one seated mid-tick, past its own
    /// gatetimer frame, has already fetched and must be primed here or it decodes the event a
    /// whole tick late. Without this, a re-seat that should be a perfect no-op leaves
    /// `v_pattptr` one event out on any voice whose gatetimer falls inside the tick, when the
    /// re-seat lands after it.
    fn seat_at(&mut self, tick: u32, at: Option<u8>, calls: Option<u32>) {
        let r = self.reads.clone();
        // The first tick period is set before the voices, because whether a voice needs priming is
        // a question about it: the fetch frame is the frame whose post-`dec` `speed_counter`
        // equals that voice's gatetimer, so it exists only while `1 <= v_gt < period`.
        let period = self.set_tick_period(calls);
        let mut primed = 0u32;
        for v in 0..3 {
            let b = (v * VSTRIDE) as u16;
            // NDL: a late note in flight -- armed by its fetch, fetched late, or past its tick and
            // waiting for its init. A seek drops it, as it drops any sounding note; a mid-tick
            // re-seat keeps it, so that one changing nothing changes nothing.
            let late = match (at, r.ndl) {
                (Some(_), Some(a)) => self.bus.ram[(a + b) as usize],
                _ => 0,
            };
            if late != 0 {
                self.seat_late(v, tick, late, period, at);
                primed += 1;
                continue;
            }
            if let Some(0) = self.seat_voice(v, tick) {
                // The next tick begins a new event exactly when `dur_left == 0`.
                if self.prime(v, period, at) {
                    primed += 1;
                }
            }
        }
        self.primed = primed;
    }

    /// Seat one voice's decoder as it stood once `tick` had played, and return what is left of
    /// the event under it (`None` where the voice has no content there).
    fn seat_voice(&mut self, v: usize, tick: u32) -> Option<u8> {
        let r = self.reads.clone();
        let b = (v * VSTRIDE) as u16;
        let (step, row, looped) = self.idx.at_pass(v, tick)?;
        // During a step's final event the orderlist has already advanced, and `seqnext`
        // re-points the sequence pair in the same breath as the cursor (`OlStep::seq_tail`):
        // seating the step's own sequence there plays correctly to the clip boundary and then
        // reads the next event out of the wrong stream.
        let seq = if row.next_off == 0 { step.seq_tail as u16 } else { step.seq as u16 };
        let (slo, shi) = (self.bus.ram[(r.seq_lo + seq) as usize],
                          self.bus.ram[(r.seq_hi + seq) as usize]);
        self.bus.ram[(r.olpos + b) as usize] = self.idx.olpos(&step, &row);
        self.bus.ram[(r.seqlo + b) as usize] = slo;
        self.bus.ram[(r.seqhi + b) as usize] = shi;
        self.bus.ram[(r.pattptr + b) as usize] = row.next_off;
        self.bus.ram[(r.dur + b) as usize] = row.dur_left;
        self.bus.ram[(r.newdur + b) as usize] = row.dur.wrapping_sub(1);
        if let Some(a) = r.trans {
            self.bus.ram[(a + b) as usize] =
                if row.next_off == 0 { step.trans_tail } else { step.transpose };
        }
        self.bus.ram[(r.instr + b) as usize] = self.idx.instr(&step, &row, looped);
        self.coming[v] = None;
        self.bus.ram[(r.gate + b) as usize] = 0xfe;
        // What the fetch decoded for the next event. `chan_tick` zeroes each byte as the event's
        // tick applies it, so between events they are 0 and only a fetch that has already run
        // holds them -- which the prime re-creates. A machine that seeks from the frames ahead of the
        // song's first step never plays the event it has read there, so uncleared that step's command
        // stays pending and fires at the first event after the jump: a TEMPO or SWING the song had left
        // long before.
        if let Some((_, gdef)) = r.goff {
            self.bus.ram[(r.gt + b) as usize] = self.bus.ram[(gdef + b) as usize];
        }
        for &a in &r.decoded {
            self.bus.ram[(a + b) as usize] = 0;
        }
        Some(row.dur_left)
    }

    /// A mid-tick re-seat of a voice whose note is late (`NDL`, `late` its `v_ndl`), which a fetch
    /// re-creates exactly as the machine made it. Before its tick the voice is seated as at
    /// `tick`, after it as at the tick before -- its event not yet read, as the player has not
    /// read it for the init either. A fetched note is decoded again through its late fetch's path,
    /// which keeps `v_ndl`; an unfetched one is armed again from the gatetimer it was due by. An
    /// edit that took the delay off the note leaves it as the fetch leaves it: on time, or -- past
    /// its tick -- dropped.
    fn seat_late(&mut self, v: usize, tick: u32, late: u8, period: u8, at: Option<u8>) {
        let r = self.reads.clone();
        let b = (v * VSTRIDE) as u16;
        let (Some(nd), Some(ng)) = (r.ndl, r.ndlg) else { return };
        let past = late & 0x40 != 0;
        let keep_g = self.bus.ram[(r.gt + b) as usize];
        if !past {
            self.seat_voice(v, tick);
        } else if tick > 0 {
            self.seat_voice(v, tick - 1);
        } else {
            let scratch = self.inited();
            self.seat_voice_start(v, &scratch);
        }
        if late & 0x80 != 0 {
            self.bus.ram[(nd + b) as usize] = late;
        } else {
            self.bus.ram[(nd + b) as usize] = 0;
            self.bus.ram[(r.gt + b) as usize] = self.bus.ram[(ng + b) as usize];
        }
        self.fetch_now(v, at);
        let armed = self.bus.ram[(nd + b) as usize];
        if past && armed == 0 {
            self.bus.ram[(r.gt + b) as usize] = keep_g;
            if let Some(0) = self.seat_voice(v, tick) {
                self.prime(v, period, at);
            }
        } else if armed != 0 {
            if late & 0x80 != 0 {
                // a fetched note's gatetimer stays where its arming put it until its init
                self.bus.ram[(r.gt + b) as usize] = keep_g;
            }
            self.bus.ram[(nd + b) as usize] = if past { late } else { armed };
            if past {
                self.bus.ram[(r.dur + b) as usize] = 0;
            }
        }
    }

    /// Prime a voice whose next tick begins a new event, and only where the machine cannot do it
    /// itself. That event's fetch runs at this period's gatetimer frame -- so on most songs it
    /// happens on its own and priming here would decode the event twice, leaving `v_pattptr` a
    /// whole event past the continuous run. Returns whether it primed.
    ///
    /// It cannot happen when the voice's gatetimer is not inside the period: the fetch frame is the
    /// one whose post-`dec` counter equals `v_gt`, and the counter only takes `period-1 .. 1` before
    /// the tick. A speed-2 song with `g = 2` is the case. So the test is the player's own
    /// comparison, asked of the numbers the machine holds, and one gated-off fetch per voice is
    /// what runs when it says no.
    fn prime(&mut self, v: usize, period: u8, at: Option<u8>) -> bool {
        let g = self.bus.ram[(self.reads.gt + (v * VSTRIDE) as u16) as usize];
        // The frames of this tick still to come carry counter values `at-1 .. 1`; on a fresh
        // seat that is the whole tick, `period-1 .. 1`. The machine fetches on its own only
        // if its gatetimer is still among them. `at == 0` is the frame after the tick frame:
        // the next `dec` goes negative and reloads, so what is still to come is the reload
        // value down to 1 -- not nothing, which would prime a fetch the machine is about to make
        // itself and decode one event too far.
        let ahead = match at {
            Some(0) => 1..period.saturating_add(1),
            Some(n) => 1..n,
            None => 1..period,
        };
        if ahead.contains(&g) {
            return false;
        }
        self.fetch_now(v, at);
        // a gate-off that waits for the frame before its note, with that frame gone by
        if at == Some(1) && self.reads.goff.is_some_and(|(a, _)| self.bus.ram[a as usize + v * VSTRIDE] != 0) {
            self.fetch_now(v, at);
        }
        true
    }

    /// The voice's fetch, run now.
    fn fetch_now(&mut self, v: usize, at: Option<u8>) {
        self.cpu.x = (v * VSTRIDE) as u8;
        if at.is_some() {
            // An edit re-seat or a loop's wrap primes mid-tick, where the machine's frame has
            // already run: a fetch's tail -- the pulse step (PULSE_ON_FETCH) or the effect
            // (RT_SKIP 0) it hands on to -- must not run a second time. PULSE_ON_FETCH's fetch
            // enters the walker at `pulse.pgo`, past `pulse`.
            let sym = |n: &str| self.img.sym(n);
            let mut stops = vec![sym("pulse").expect("the player has no `pulse`"),
                                 sym("loadregs").expect("the player has no `loadregs`")];
            stops.extend(sym("chan.fx"));
            stops.extend(sym("pulse.pgo"));
            self.cpu.run_until(&mut self.bus, self.ent.fetch, &stops);
        } else {
            self.cpu.run_call(&mut self.bus, self.ent.fetch);
        }
    }

    /// The first tick period after a seat, from the tempo actually in force: the swing table entry
    /// `swing_idx` names, or the `TEMPO_IMM` immediate where the song has no swing table.
    ///
    /// `calls` -- how many calls continuous play makes before the tick being seated, modulo the
    /// song's multispeed N -- puts that tick on the grid. The tick runs on the counter's k-th call,
    /// call (k-1) % N of its frame, so the pre-roll is lengthened by 0..N-1 calls until that is the
    /// call continuous play runs it on; never shortened, so a voice's own fetch stays ahead of it.
    /// Without it a restart from a location puts a multispeed song's grid up to N-1 calls from
    /// where the composer heard it. The counter meets `bpl` after its `dec`, so it may not pass
    /// 128.
    fn set_tick_period(&mut self, calls: Option<u32>) -> u8 {
        let base = self.tick_entry(self.bus.ram[self.reads.swing_idx as usize]).max(1) as u32;
        let multi = self.img.packed.tempo_calls() as u32;
        let k = match calls {
            Some(c) if multi > 1 => {
                let k = base + (c + multi - (base - 1) % multi) % multi;
                if k > 128 { k - multi } else { k }
            }
            _ => base,
        };
        self.bus.ram[self.reads.speed_counter as usize] = k as u8;
        k as u8
    }

    /// The swing table entry `idx` names under the tables in RAM now -- a tick's length in calls,
    /// less one -- or the `TEMPO_IMM` immediate where the song has no swing table.
    fn tick_entry(&self, idx: u8) -> u8 {
        match (self.img.sym("play.swld"), self.reads.swing_tabs) {
            (Some(swld), Some(tabs)) => {
                let lo = self.bus.ram[swld as usize + 1];
                self.bus.ram[((tabs & 0xff00) | lo as u16).wrapping_add(idx as u16) as usize]
            }
            (Some(swld), None) => self.bus.ram[swld as usize + 1],
            _ => 1,
        }
    }

    /// How many voices the last seat had to prime, so the count can be checked: a population that
    /// went to zero would take the priming path out of the run without any sign of it.
    pub fn primed(&self) -> u32 {
        self.primed
    }
}

/// `c_swing`'s opcode in the packer's internal numbering: the one command whose replay is not
/// last-write-wins, because it resets the phase the walk is carrying.
const OP_SWING: u8 = 6;

// ---- The live note, the monitor, mute and solo ---------------------------------------------
//
// The four things a composer does that no song can reach, so nothing a song plays exercises
// them. All four are host moves on a machine the host owns, and none of them is a second
// renderer:
//
//   * the live note is `chan_tick.plain` -- the player's own note init, entered where the tick
//     enters it, so a played note is the same note the song plays;
//   * the live off is `v_gate = $fe`, the mask the player ANDs into `$d404`, so the release tail
//     rings out through the instrument's own envelope;
//   * the monitor is `play` with the sequencer disarmed, not a second path through the synth: the
//     tick frame is chosen by `speed_counter` reaching 0, so a host that re-pins it every frame
//     gets every walker, every effect and the filter publication with no fetch and no event;
//   * mute and solo are host-side on the write stream, and a silenced voice is `ctl & $0e`, never
//     `ctl = 0` -- a suppressed voice keeps SYNC, RING and TEST, which steer its accumulator and
//     are the only thing a neighbour's hard sync and ring modulation read. The player's own
//     state is untouched, so unmuting resumes on the waveform the voice was already on.

impl Preview {
    /// Play a note now, on `v`, with `instr`: the player's own note init, entered at
    /// `chan_tick.plain` exactly where a tick enters it.
    ///
    /// The three bytes cleared first are the fetch's leftovers, and clearing them is what makes a
    /// played note plain: `.plain` reads `v_newacc` (an accent replaces the sustain nibble) and
    /// `v_newcmd` (a command runs before the gate), and both hold whatever the transport last
    /// decoded on that voice.
    pub fn live_note(&mut self, v: usize, note: u8, instr: u8) {
        self.live_note_cmd(v, note, instr, 0);
    }

    /// ...with command row `cmd` (0 for none) run by the note init, as a note step's command runs:
    /// the vibrato stick held while a key goes down (`Packed::live_rows`).
    pub fn live_note_cmd(&mut self, v: usize, note: u8, instr: u8, cmd: u8) {
        let b = (v * VSTRIDE) as u16;
        self.bus.ram[(self.reads.instr + b) as usize] = instr;
        for n in ["v_newacc", "v_newcmd", "v_newcmd2"] {
            if let Some(a) = self.img.sym(n) {
                self.bus.ram[(a + b) as usize] = 0;
            }
        }
        if let Some(a) = self.img.sym("v_newcmd").filter(|_| cmd != 0) {
            self.bus.ram[(a + b) as usize] = cmd;
        }
        let Some(plain) = self.ent.plain else { return };
        self.struck |= 1 << v;
        // The envelope restarts only on a gate 0 -> 1 edge, and a live note has no hard-restart
        // window to make one: on a voice the chip still holds gated (legato, or a live off posted
        // in the same buffer, which moves only the mask) the note would ride the old envelope.
        // So the gate drops here, just ahead of the note init's own gate write.
        let ctl = (v as u16) * 7 + 4;
        if self.regs[ctl as usize] & 1 != 0 {
            self.poke_sid(ctl, self.regs[ctl as usize] & 0xfe);
        }
        // The Note start switches are the song's, for the song's notes: a key plays the instrument as it is.
        let switches = self.reads.nst.map(|a| (a + b) as usize);
        let kept = switches.map(|a| std::mem::take(&mut self.bus.ram[a]));
        self.cpu.a = note;
        self.cpu.x = (v * VSTRIDE) as u8;
        self.call(plain);
        if let (Some(a), Some(x)) = (switches, kept) {
            self.bus.ram[a] = x;
        }
    }

    /// Strike the note held across the tick the machine stands at on `v` again, there, from the
    /// start of its instrument: a note struck before that tick with nothing since but holds and
    /// ties, at the pitch the last tie took it to, with the commands its own step carries but those
    /// a seek replays. It is struck as a live note is (`live_note_cmd`), and the seat stays as the
    /// seek left it: the gatetimer the note init writes, which the seat's fetch test has already
    /// read, the sticky instrument and what a fetch of the seat's own decoded are put back. False
    /// where nothing is held there -- a note struck on that very tick sounds on its own.
    pub fn chase(&mut self, v: usize) -> bool {
        let is_note = |t: u8| (1..=0x7d).contains(&t);
        let Some((_, row, looped)) = self.idx.at_pass(v, self.tick) else { return false };
        if is_note(row.term) && !row.tie && row.dur_left as u32 + 1 == row.dur as u32 {
            return false;
        }
        // Back from the tick, event by event; not past the loop's start on a pass after it, where
        // what came before is the song's end.
        let floor = if looped { self.idx.loop_tick[v] } else { 0 };
        let Some(mut u) = self.idx.wrap(v, self.tick) else { return false };
        let mut tied: Option<u8> = None;
        let (note, rec, cmd) = loop {
            let Some((step, row, _)) = self.idx.at_pass(v, u) else { return false };
            let pitch = |t: u8| if self.reads.trans.is_some() { t.wrapping_add(step.transpose) } else { t };
            match row.term {
                0x7f => return false,
                t if is_note(t) && row.tie => {
                    tied.get_or_insert(pitch(t));
                }
                t if is_note(t) => {
                    let cmd = [row.cmd.0, row.cmd.1].into_iter()
                        .find(|&r| r != 0 && self.op_of(r).is_some_and(|op| !crate::pack3::cmd_sticky(op)))
                        .unwrap_or(0);
                    break (tied.unwrap_or(pitch(t)), self.idx.instr(&step, &row, looped), cmd);
                }
                _ => {}
            }
            let first = u.saturating_sub((row.dur as u32).saturating_sub(1).saturating_sub(row.dur_left as u32));
            if first <= floor {
                return false;
            }
            u = first - 1;
        };
        let b = (v * VSTRIDE) as u16;
        // Over what the song left on the voice, which the instrument runs on with where it has no
        // program of its own -- a pulse, most of all -- rather than what the seek came from.
        if let Some(mut t) = self.there.clone().filter(|_| self.struck & 1 << v == 0) {
            for a in self.reads.voice.iter().filter(|&a| !self.reads.decoder.contains(a)).map(|a| a + b) {
                if let Some(x) = t.byte(a) {
                    self.bus.ram[a as usize] = *x;
                }
            }
            for r in b..b + 4 {
                self.poke_sid(r, t.regs[r as usize]);
            }
        }
        let keep: Vec<(u16, u8)> = [self.reads.gt, self.reads.instr].iter().chain(&self.reads.decoded)
            .map(|a| (a + b, self.bus.ram[(a + b) as usize])).collect();
        self.live_note_cmd(v, note, rec, cmd);
        for (a, x) in keep {
            self.bus.ram[a as usize] = x;
        }
        true
    }

    /// Tie the note sounding on `v` over to `note`: the player's own `chan_tick.tie`, entered
    /// where a tied row enters it, so the new pitch takes over under the song's tie rule with no
    /// gate edge and every program walking on -- no gate drop here, unlike `live_note`. The
    /// instrument stays the one sounding. False, having done nothing, when the image has no tie
    /// (a song with none, `Opts::live_tie` unset) or the voice is released: a tie onto a note
    /// that has let go of its gate would ride a release, so the caller plays the note plainly.
    pub fn live_tie(&mut self, v: usize, note: u8) -> bool {
        let b = (v * VSTRIDE) as u16;
        let Some(tie) = self.ent.tie.filter(|_| self.bus.ram[(self.reads.gate + b) as usize] == 0xff) else { return false };
        for n in ["v_newacc", "v_newcmd", "v_newcmd2"] {
            if let Some(a) = self.img.sym(n) {
                self.bus.ram[(a + b) as usize] = 0;
            }
        }
        self.cpu.a = note;
        self.cpu.x = (v * VSTRIDE) as u8;
        self.call(tie);
        true
    }

    /// A live arpeggio on `v` (`Packed::live_arp`): the cells, semitones from the struck note, written
    /// into the voice's own region of the arp pool with the loop back to its first cell after them,
    /// and the speed, frames-1 a step, into the row that enters it. A walker already in the region
    /// goes on where it stands, or from the last cell where the chord has shrunk past it -- its next
    /// step is the chord's first -- at the new speed. The row a strike runs, or None where the image
    /// has no region.
    pub fn live_arp_cells(&mut self, v: usize, cells: &[i8], speed: u8) -> Option<u8> {
        let (row, base, n) = self.live_arp_write(v, cells, speed)?;
        let b = v * VSTRIDE;
        if let Some(ptr) = self.reads.arpptr.map(|a| a as usize + b) {
            let cur = self.bus.ram[ptr];
            if cur >= base && cur as usize <= base as usize + crate::pack3::LIVE_ARP_CELLS + 1 {
                self.bus.ram[ptr] = cur.min(base + n as u8 - 1);
                if let Some(spd) = self.img.sym("v_arpspd") {
                    self.bus.ram[spd as usize + b] = speed;
                }
            }
        }
        self.live_arp[v] = Some((cells[..n.min(cells.len())].to_vec(), speed));
        Some(row)
    }

    // The bytes alone: the cells, the loop and the row's speed. The row, the region's first cell and
    // how many cells went in.
    fn live_arp_write(&mut self, v: usize, cells: &[i8], speed: u8) -> Option<(u8, u8, usize)> {
        let (row, base) = self.img.packed.live_arp?[v];
        let (atab, p2) = (section(&self.img, "atab").ok()?, section(&self.img, "cmd_p2").ok()?);
        let n = cells.len().clamp(1, crate::pack3::LIVE_ARP_CELLS);
        let at = atab as usize + base as usize - 1;
        for k in 0..n {
            self.bus.ram[at + k] = *cells.get(k).unwrap_or(&0) as u8;
        }
        self.bus.ram[at + n] = 0x7f;
        self.bus.ram[at + n + 1] = base;
        self.bus.ram[p2 as usize + row as usize] = speed;
        Some((row, base, n))
    }

    /// The voice struck plainly: no live arpeggio for an image swap to write again.
    pub fn live_arp_end(&mut self, v: usize) {
        self.live_arp[v] = None;
    }

    // An image swap copies the new image's pool over the old, its live regions back to their
    // packed zeros and moved where the song's own programs grew or shrank: each voice's chord goes
    // back in, and a walker in its old region over to the same cell of the new one.
    fn live_arp_restore(&mut self, old: Option<[(u8, u8); 3]>) {
        for v in 0..3 {
            let Some((cells, speed)) = self.live_arp[v].clone() else { continue };
            let Some((_, base, n)) = self.live_arp_write(v, &cells, speed) else {
                self.live_arp[v] = None;
                continue;
            };
            let ptr = self.reads.arpptr.map(|a| a as usize + v * VSTRIDE);
            if let (Some(p), Some(old)) = (ptr, old) {
                let (cur, ob) = (self.bus.ram[p], old[v].1);
                if cur >= ob && (cur as usize) < ob as usize + n {
                    self.bus.ram[p] = base + (cur - ob);
                }
            }
        }
    }

    /// Run command row `row` on voice `v` now, as a hold step's command runs at its tick: the
    /// handler the row names, entered with Y = the row and X = the voice (`chan_tick`'s `.cmd2`).
    /// The vibrato stick moving under a held key (`Packed::live_rows`).
    pub fn live_cmd(&mut self, v: usize, row: u8) {
        let (Ok(lo), Ok(hi)) = (section(&self.img, "cmd_lo"), section(&self.img, "cmd_hi")) else { return };
        let at = |t: u16| self.bus.ram[t.wrapping_add(row as u16) as usize] as u16;
        let entry = at(hi) << 8 | at(lo);
        self.cpu.y = row;
        self.cpu.x = (v * VSTRIDE) as u8;
        self.call(entry);
    }

    /// Put the filter back the way `init` leaves it -- no program walking, the song's own `$d417`
    /// byte, passband and routing -- where a note of record `rec` on voice `v` would seize the
    /// filter, has no cutoff program to seize it with, and would sound through it (the voice's
    /// routing bit is set). The player's own trigger leaves the running program alone there (the
    /// filter is one state, GoatTracker's and SidFactory2's rule), which is right for a song and
    /// wrong for a key pressed on a stopped transport: the program left running is wherever the
    /// last note that owned it happened to stop, which no composer chose. A voice the filter
    /// does not route cannot hear it, so a key there leaves it alone -- under FILTER_ANY every
    /// voice seizes, and a lead played beside a held wah bass must not stop the wah. The caller
    /// decides when; this only says what "clean" is. RAM only -- the next frame publishes it.
    pub fn live_clean_filter(&mut self, v: usize, rec: u8) {
        let p = &self.img.packed;
        let routed = self.reads.fctl.is_some_and(|a| self.bus.ram[a as usize] & (1 << v) != 0);
        if !self.seizes(v) || !routed || p.cols.filt.get(rec as usize).is_none_or(|&f| f != 0) {
            return;
        }
        let (filter, ftype) = (p.filter, p.ftype);
        for (at, val) in [
            (self.reads.fstep, 0),
            (self.reads.ftime, 0),
            (self.reads.fcut, 0),
            (self.reads.fctl, filter),
            (self.reads.ftype, ftype),
            (self.reads.routing, filter & 0x0f),
            (self.img.sym("filt_lo"), 0),
        ] {
            if let Some(a) = at {
                self.bus.ram[a as usize] = val;
            }
        }
    }

    /// The packed record a live note on the song's instrument `instr` plays, or `None` when no
    /// record was cut from it. Records are not the song's numbering: the lowering cuts one only
    /// for an instrument a note plays, and sorts hard-restart records ahead of the rest (GT's
    /// FIRSTNOHR), so switching one instrument's hard restart off moves every record after it.
    /// An instrument's plain record is its first: folded variants sort after it.
    pub fn record_of(&self, instr: u8) -> Option<u8> {
        self.img.packed.places.recs.iter().position(|p| p.instr == instr).map(|r| r as u8)
    }

    /// What voice `v` sounds now, as (note, song instrument, gate), off the machine's own RAM: `read`
    /// is the state a frame sounded under, which right after an image swap can still name a record of
    /// the image before it.
    pub fn sounding(&self, v: usize) -> (u8, u8, u8) {
        let (r, b) = (&self.reads, (v * VSTRIDE) as u16);
        let ram = |a: u16| self.bus.ram[a as usize];
        let instr = self.img.packed.places.recs.get(ram(r.snd + b) as usize).map_or(0, |p| p.instr);
        (ram(r.note + b), instr, ram(r.gate + b))
    }

    /// The song instrument whose work the last call's writes to each voice carry: what a solo or a
    /// mute by instrument judges them by. `read` is the state the call sounded under, which on a
    /// note's first call still names the note before it, where its writes already start the new one.
    pub fn writes_instr(&self) -> [u8; 3] {
        let recs = &self.img.packed.places.recs;
        self.wrote.map(|r| recs.get(r as usize).map_or(0, |p| p.instr))
    }

    /// Release the live note on `v`. The gate mask, not a silence: the envelope's release runs and
    /// the instrument's programs keep walking, which is what a key-up sounds like.
    pub fn live_off(&mut self, v: usize) {
        let b = (v * VSTRIDE) as u16;
        self.bus.ram[(self.reads.gate + b) as usize] = 0xfe;
    }

    /// Silence everything now -- for stop and pause, where a note left gated on would ring
    /// indefinitely. The gate mask goes down so nothing re-gates it, the release is taken to zero
    /// so the envelope falls in ~7 ms, and the control byte keeps its steering bits.
    pub fn hush(&mut self) {
        self.hush_voices(7);
    }

    /// `hush` for the voices in `mask` alone (bit v = voice v): the notes a take's held voices were
    /// sounding when it began, which a hold never gates off.
    pub fn hush_voices(&mut self, mask: u8) {
        for v in (0..3).filter(|v| mask & (1 << v) != 0) {
            let b = (v * VSTRIDE) as u16;
            self.bus.ram[(self.reads.gate + b) as usize] = 0xfe;
            // The register index is 0..$18, not the address: `0x0400 + v * 7` would truncate to
            // the right byte for voice 0 and to nothing at all for voices 1 and 2, so a hush would
            // leave two of three voices sounding.
            let ctl = self.control_of(v) & 0x0e;
            let reg = (v as u16) * 7;
            self.poke_sid(reg + 4, ctl);
            self.poke_sid(reg + 6, 0);
        }
    }

    /// Which voices are audible: bit `v` set = voice `v` sounds. Applied to the write stream as
    /// each call produces it, so the player's state is untouched and unmuting is immediate.
    pub fn set_voice_mask(&mut self, mask: u8) {
        self.mask = mask & 7;
    }

    pub fn voice_mask(&self) -> u8 {
        self.mask
    }

    /// One monitor frame: `play` with the sequencer disarmed, for a stopped transport.
    ///
    /// `speed_counter` is re-pinned above 1 before the call, so `dec speed_counter / beq .tick`
    /// never takes the tick -- no fetch, no event, no orderlist movement -- while every plain-frame
    /// walker, the effects and the filter publication all run exactly as they do under the
    /// transport. The filter half is not a detail: a monitor that wrote `$d416` by hand and dropped
    /// `$d417`/`$d418` would audition an instrument whose cutoff lane carries a control byte with
    /// no passband selected. Here there is nothing to hand-roll: it is `play`.
    ///
    /// Returns the mask of voices that actually sounded (a live note still gated on).
    pub fn monitor_frame(&mut self, armed: u8) -> u8 {
        self.monitor_frame_each(armed, |_, _| {})
    }

    /// `monitor_frame`, with `each` run after every call but the frame's last and handed the voices
    /// gated on by then -- the readback per call that `play_frame_each` gives the transport.
    pub fn monitor_frame_each(&mut self, armed: u8, mut each: impl FnMut(&Self, u8)) -> u8 {
        // Disarming is two tests, not one. The tick frame is `speed_counter` reaching 0, but the
        // fetch is a different test on the same byte -- `lda speed_counter / cmp v_gt,x` -- so a
        // counter pinned at 2 (post-`dec` 1) still fetches on every voice whose gatetimer is 1,
        // and the fetch's RUN-style hard restart then masks the gate of the note the composer is
        // holding. That is what "play with the sequencer disarmed" has to mean, and pinning it
        // above every voice's `v_gt` is what makes both tests miss.
        let g = (0..3).map(|v| self.bus.ram[(self.reads.gt + (v * VSTRIDE) as u16) as usize])
            .max().unwrap_or(0);
        // ...and put it back afterwards, which is what a pause turns on. The transport does not
        // stop calling the player when it pauses -- it calls this instead -- so without the
        // restore every frame held at the pause overwrites the song's own tick countdown with the
        // pin above, and the resume carries the pin. The decoder's position bytes stay correct
        // but the grid under them does not, and because a voice's fetch test is
        // `speed_counter == v_gt[voice]`, one shifted counter lands each voice's next fetch a
        // different distance from where it belongs: the song resumes with each voice at a
        // different offset.
        let sc = self.bus.ram[self.reads.speed_counter as usize];
        let keep = self.mask;
        self.mask = armed & keep;
        // `MULTI` calls here too, on the same grid as `play_frame`. A live note's wave, pulse and
        // vibrato programs step per call, so a monitor that called `play` once a frame would
        // audition every instrument of an 8x song eight times too slowly -- the same instrument
        // would sound one way held and another way played, which is the one thing an audition may
        // not do. The pin is re-applied per call because `play` decrements the byte it pins. Under the
        // Instruments multispeed a pass parks and restores the byte itself, and steps the lanes alone.
        let n = self.img.packed.multi.max(1);
        let start = self.cpu.cycles;
        let mut endc = start;
        self.bus.writes.clear();
        for i in 0..n {
            let c0 = self.cpu.cycles;
            let first = self.bus.writes.len();
            self.bus.ram[self.reads.speed_counter as usize] = g.saturating_add(2).max(2);
            self.call(self.ent.play);
            endc = self.grid_stamp(n, i, first, c0, start, endc);
            if i + 1 < n {
                each(self, self.gated());
            }
        }
        self.base = start;
        self.mask = keep;
        self.bus.ram[self.reads.speed_counter as usize] = sc;
        self.gated()
    }

    /// The voices whose gate is on.
    fn gated(&self) -> u8 {
        (0..3).fold(0u8, |m, v| {
            let b = (v * VSTRIDE) as u16;
            let on = self.bus.ram[(self.reads.gate + b) as usize] == 0xff;
            m | u8::from(on) << v
        })
    }

    /// Write a byte to the chip from the host -- into the register file and the write log both, so
    /// a caller placing this frame's writes on the emulated SID sees it where it happened.
    fn poke_sid(&mut self, reg: u16, v: u8) {
        if (reg as usize) < self.regs.len() {
            self.regs[reg as usize] = v;
        }
        // Under BUF_WRITES the buffer is copied over the chip -- whole at the next call's top, or a
        // voice at a time once its work is done -- so a byte poked at the chip alone would be undone
        // within a frame: hush's gate would come back.
        if let Some(b) = self.reads.regbuf {
            self.bus.ram[(b + reg) as usize] = v;
        }
        let cyc = self.cpu.cycles;
        self.bus.writes.push((cyc, reg as u8, v));
    }

    /// Apply the voice mask to the writes the last call produced. A masked voice's control byte
    /// becomes `ctl & $0e` -- gate and waveform bits gone, SYNC/RING/TEST kept -- and every other
    /// register of it is left exactly as the player wrote it, because dropping a voice's writes
    /// outright leaves a modulator with no frequency at all, and zeroing the control byte moves the
    /// voices it modulates. A voice a seek let go (`quiet`) is masked the same way, up to the write that
    /// opens its gate.
    fn apply_mask(&mut self) {
        if self.mask == 7 && self.quiet == 0 {
            return;
        }
        // One statement of the rule, used by both the write log and the register file: two
        // statements of a rule are two things to get wrong.
        let silence = |c: u8| c & 0x0e;
        for v in 0..3u8 {
            let (bit, ctl) = (1 << v, 4 + v * 7);
            for w in self.bus.writes.iter_mut().filter(|w| w.1 == ctl) {
                if w.2 & 1 != 0 {
                    self.quiet &= !bit;
                }
                if self.mask & !self.quiet & bit == 0 {
                    w.2 = silence(w.2);
                }
            }
            if self.mask & !self.quiet & bit == 0 {
                self.regs[ctl as usize] = silence(self.regs[ctl as usize]);
            }
        }
    }
}

/// The effect number of the dispatch table's entry at `name` (`v_fx`'s value for it).
fn fx_number(img: &Image3, name: &str) -> Option<u8> {
    Some(img.sym.get(name)?.wrapping_sub(*img.sym.get("fxtbl")?) as u8)
}

/// A speed-table entry, and a pitch line's record, by the number the player holds: from 1.
fn speed(p: &crate::pack3::Packed, k: u8) -> Option<(u8, u8)> {
    let k = (k as usize).checked_sub(1)?;
    Some((*p.spd_l.get(k)?, *p.spd_r.get(k)?))
}

fn pitch_line(p: &crate::pack3::Packed, k: u8) -> Option<[u16; 3]> {
    p.bnp.get((k as usize).checked_sub(1)?).copied()
}

/// The first effect number a bend line runs under: every one from it on is a bend line's, the
/// table's last entries. 255 where the image has none.
fn bend_fx0(img: &Image3) -> u8 {
    fx_number(img, "fxtbl_bend").or_else(|| fx_number(img, "fxtbl_bendp")).unwrap_or(u8::MAX)
}

// ---- The flat tables the Retro view draws --------------------------------------------------
//
// The Retro table view draws the pools themselves -- the bytes the emulated 6502 is walking, at
// the absolute row a jump names -- which is a different coordinate from everything else in the
// instrument editor. It needs the tables, each instrument's windows into them, and where the
// jumps are, and `pack3` states all three:
//
//   * the tables are blob sections, so they are read at the offsets the packer already states
//     rather than at a layout the host restates -- and the pitch and wave tables are one merged
//     table (`wtab_l` the waveform+delay column, `wtab_r` the note column, one cursor for both),
//     which is why the view's Wave and Arp columns are two columns of one table;
//   * the windows are `PlaceMap`'s, per record -- and a record is an instrument or a folded
//     variant of one, so an instrument can own several. The union is what "where does this
//     instrument's data live" means, and the records are carried beside it so a view that wants
//     the sounding one can have it;
//   * a jump is a jump because the placement marks it (`Prog.term`), never because the byte reads
//     `$7f`: a curve's data holds `$7f` freely -- a Set's low byte, a Ramp's delta -- and scanning
//     for the value swallows the byte after every one of them.
//
// Built where the image is, not per frame: the tables can only change when the image is rebuilt,
// and re-lowering to paint a read-only view would put the packer on the paint path.

/// Which blob section each of `Tables::tabs` holds. The Retro view indexes by this.
// Appended, never reordered: the Retro view indexes by position, so `atab` goes on the end
// rather than beside the pools it belongs with.
pub const TAB_NAMES: [&str; 8] =
    ["wtab_l", "wtab_r", "ptab", "ftab", "vtab", "spd_l", "spd_r", "atab"];

/// A program's window in one of the pools, as the view frames it: the 1-based first row the
/// cursor takes, and how many rows/bytes it covers. `rows == 0` is "this record has no program of
/// this kind", which is a fact and not an absence -- the walker parks on the shared dead row.
pub type Window = (u16, u16);

/// The pools, and where every program sits in them.
pub struct Tables {
    /// The blob's own table sections, in `TAB_NAMES` order. Empty where the song has no such
    /// table, which a song's code paths decide.
    pub tabs: Vec<Vec<u8>>,
    /// Per record, its window in each lane slot (`song::LANE_SLOTS`: pitch, wave, pulse, filt,
    /// vib). Pitch and wave name the same merged program, because they are one walker.
    pub rec_windows: Vec<[Window; crate::song::LANE_SLOTS]>,
    /// Per record, the song instrument it was cut from -- so a view keyed on the instrument can
    /// find its records, and one keyed on `v_snd` can go straight there.
    pub rec_instr: Vec<u8>,
    /// Every curve region a command can enter, as (its rows' source, first row, rows, is it also
    /// some record's own). A superset of the record windows: a curve an opcode names is placed whether
    /// or not any instrument uses it, so the `false` ones appear in no window and a view keyed on
    /// windows alone cannot draw them -- a song full of vibrato commands would look like it had
    /// none.
    pub cmd_curves: Vec<(Src, u16, u16, bool)>,
    /// Per lane slot, the offset of every terminator the placer wrote -- the rows that are a jump
    /// and whose following byte is an operand no frame rests on.
    pub markers: [Vec<u16>; crate::song::LANE_SLOTS],
}

/// The lane slot each `Kind` of curve program is drawn in.
fn slot_of(k: Kind) -> usize {
    match k {
        Kind::Pulse => 2,
        Kind::Filt => 3,
        Kind::Vib => crate::song::VIB_SLOT,
        Kind::Arp => crate::song::ARP_SLOT,
    }
}

/// Read the pools out of a built image. `Image3` carries the packed song, so the sections are the
/// packer's own and no offset is restated here.
pub fn tables(img: &Image3) -> Tables {
    let secs = img.packed.sections(None);
    let tabs = TAB_NAMES
        .iter()
        .map(|n| secs.iter().find(|s| s.label == *n).map(|s| s.bytes.clone()).unwrap_or_default())
        .collect();

    let map = &img.packed.places;
    let mut markers: [Vec<u16>; crate::song::LANE_SLOTS] = Default::default();
    let mark_wave = |w: &WaveProg, m: &mut [Vec<u16>; crate::song::LANE_SLOTS]| {
        if w.base != 0 && w.len != 0 {
            // the merged table's terminator is its last row; both halves of the pair carry it
            m[0].push(w.base + w.len - 1);
            m[1].push(w.base + w.len - 1);
        }
    };
    let mark_prog = |p: &Prog, slot: usize, m: &mut [Vec<u16>; crate::song::LANE_SLOTS]| {
        if p.base != 0 && p.len != 0 {
            m[slot].push(p.base + 256 * p.page as u16 + p.term);
        }
    };

    // The cutoff pool's page is part of the offset. `ftab` is one section holding both pages and
    // the walker selects between them by the high byte of its own reads (`play.r2+2`, patched at
    // the seize), so a page-1 program's cursor of 12 is byte 268 of the section. Merging the two
    // would put the page-1 cutoff runs on top of page 0's, markers and windows both -- the same
    // reason `Playhead` carries its `page`.
    let at = |base: u16, page: u8| if base == 0 { 0 } else { base + 256 * page as u16 };
    let win = |p: &Prog| -> Window { (at(p.base, p.page), if p.base == 0 { 0 } else { p.len }) };
    let wwin = |w: &WaveProg| -> Window { (w.base, if w.base == 0 { 0 } else { w.len }) };

    let mut rec_windows = Vec::with_capacity(map.recs.len());
    let mut rec_instr = Vec::with_capacity(map.recs.len());
    for r in &map.recs {
        rec_instr.push(r.instr);
        rec_windows.push([wwin(&r.wave), wwin(&r.wave), win(&r.pulse), win(&r.filt), win(&r.vib),
                          win(&r.arp)]);
        mark_wave(&r.wave, &mut markers);
        mark_prog(&r.pulse, 2, &mut markers);
        mark_prog(&r.filt, 3, &mut markers);
        mark_prog(&r.vib, crate::song::VIB_SLOT, &mut markers);
        mark_prog(&r.arp, crate::song::ARP_SLOT, &mut markers);
    }
    for w in &map.cmd_wave {
        mark_wave(w, &mut markers);
    }

    // The command-reachable curves, with the flag that says whether a record already owns the
    // region -- the view tints the ones nobody owns, because an instrument's own curve is already
    // drawn as its window and painting it twice would tint most of the pool.
    let mut cmd_curves = Vec::new();
    for (k, p) in &map.cmd_curve {
        let slot = slot_of(*k);
        mark_prog(p, slot, &mut markers);
        if p.base == 0 {
            continue;
        }
        let own = map.recs.iter().any(|r| {
            let q = match k {
                Kind::Pulse => &r.pulse,
                Kind::Filt => &r.filt,
                Kind::Vib => &r.vib,
                Kind::Arp => &r.arp,
            };
            q.base == p.base && q.page == p.page
        });
        cmd_curves.push((p.src, at(p.base, p.page), p.len, own));
    }
    for m in markers.iter_mut() {
        m.sort_unstable();
        m.dedup();
    }
    Tables { tabs, rec_windows, rec_instr, cmd_curves, markers }
}

impl Tables {
    /// The union of a song instrument's records' windows, per lane slot: "where does this
    /// instrument's data live". A record is an instrument or a folded variant of one, so an
    /// instrument with two records has two windows in a pool and a view that drew only the first
    /// would frame half of it.
    pub fn instr_window(&self, instr: u8, slot: usize) -> Window {
        let mut lo = u16::MAX;
        let mut hi = 0u16;
        for (i, w) in self.rec_windows.iter().enumerate() {
            if self.rec_instr.get(i) != Some(&instr) || w[slot].1 == 0 {
                continue;
            }
            lo = lo.min(w[slot].0);
            hi = hi.max(w[slot].0 + w[slot].1);
        }
        if hi == 0 { (0, 0) } else { (lo, hi - lo) }
    }
}
