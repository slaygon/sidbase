//! The `.sid` and raw exports on player3: the preview's own image, written out. `image::build` at
//! the preview address is what the editor plays, so a composer saves the bytes they have been
//! hearing, and the audition toggle is a no-op by construction.
//!
//! **Relocation.** A base other than the preview's moves the player and its blob together, by
//! the same amount: the gap between them and both low bytes are preserved, so every page seam the
//! code and the tables sit on is the one they sat on at `$0800`. That is why relocation here is
//! not a cost question -- it is register- and cycle-identical at every page that fits, and there
//! is no low byte to sweep for layout luck: player3's blob tables begin at the first page
//! boundary at or after its base, whatever that base is (`Packed::swing_off`), so table alignment
//! is base-independent by construction.
//!
//! The state block travels with it: `player3.s` orgs it off the code's own page (`STATE_ADDR`), so
//! the claim is one contiguous span that moves as a whole. At an absolute `$0300` it would sit on
//! top of the KERNAL vectors, `$0314/$0315` among them, which `init`'s state clear zeroes, and a
//! relocated export would leave it behind.
//!
//! **A generated frequency table** (`FREQ_GEN`) moves nothing either: the blob ships zeros where
//! the table goes, and the generator past the blob -- the image's first entry, `Image3::first_init`
//! -- fills them in and goes on to `init`. The raw image may put it in the compact layout's state,
//! which `init` then clears; a `.sid` calls its header's init every time, so there it lies past the
//! state (`Layout::for_sid`).
//!
//! What a base can get wrong is placement, and both ways are refused with the addresses in them:
//! an image whose tail runs into the I/O page, and one whose claim reaches down into `$0000-$03ff`
//! -- the zero page, the stack and the vector page, which is the range libsidplayfp will not
//! relocate into either. A `.sid` refuses a third, a claim reaching into `$a000-$bfff`
//! (`sid_span`).
use super::image::{self, Image3};
use super::Opts;
use crate::edpack3::{Preview, RunUp, StartAt, StartByte};
use crate::song::Song;

/// Where the player loads when no base is named: the preview's own address, so an export left
/// alone is the bytes the composer heard.
pub const EXPORT_PLAYER_ADDR: u16 = crate::edpack3::PREVIEW_PLAYER_ADDR;

/// The first address the player may not occupy: `$d000` is the I/O page, and the player drives the
/// SID through it, so it runs with I/O visible and the image has to end below it.
const IO_BASE: u32 = 0xd000;

/// The lowest address the claim may reach. `$0000-$03ff` is the zero page, the stack and the
/// vector/tape-buffer page -- the same range `reloc_range` below refuses to offer a relocating
/// sidplayer, for libsidplayfp's own reason, so the two ends of this file agree about it.
const LOWEST_CLAIM: u32 = 0x0400;

/// The PAL raster frame in cycles: the 1x period of CIA 1 timer A.
const PAL_FRAME: u32 = crate::PAL_FRAME as u32;

/// The PSID v2 header's speed word, big-endian; `psid_header` writes 0 (every subtune on vsync).
const PSID_SPEED: usize = 0x12;

pub struct Linked {
    /// The load word, then the player, its gap, the blob and a generated table's generator:
    /// `Image3::ram` over the image.
    pub prg: Vec<u8>,
    /// The first call's entry (`Image3::first_init`)...
    pub init: u16,
    /// ...and every call's after it: `init` itself.
    pub subsequent_init: u16,
    pub play: u16,
    /// Calls to `play` per frame, the header's MULTI byte.
    pub calls: u8,
    pub image: Image3,
}

impl Linked {
    /// One past the last byte of the loaded image.
    pub fn end(&self) -> u32 {
        self.image.player_addr as u32 + (self.prg.len() - 2) as u32
    }
}

/// How an export is laid out: the export's own choices, none of them the song's. `Default` is
/// the preview's image at the preview's address, so an export left alone is the bytes the
/// composer heard.
#[derive(Clone, Copy, Debug, Default)]
pub struct Layout {
    /// where the player loads; `None` is `EXPORT_PLAYER_ADDR`
    pub base: Option<u16>,
    /// player3's zero-page pointer; `None` is its own `$fc/$fd`
    pub zp: Option<u8>,
    /// The compact layout: no alignment inside the code, the blob straight after it with its
    /// tables unaligned, and the state region after the blob, so the claim is one block. It writes
    /// the registers the default layout writes, in the same order, but not on the same cycles --
    /// an indexed read pays a cycle where a table now crosses a page -- so it is an option and not
    /// the default.
    pub compact: bool,
    /// Under `compact`: the bytes a placement search may spend past the first pads that link.
    /// `None` takes the first. The compact layout's cycle cost is where its pads land, and a
    /// search of 16 bytes takes back most of it for a few bytes of padding.
    pub search: Option<u16>,
    /// The image goes in a `.sid`, whose header's init is the first call's entry and is called
    /// again for a restart. Under `compact` a generated table's generator then lies past the state
    /// rather than in it, since `init` clears the state.
    pub for_sid: bool,
}

/// The song's own export settings, which are a `.sid`'s: the editor writes one.
impl From<&crate::song::ExportSettings> for Layout {
    fn from(e: &crate::song::ExportSettings) -> Layout {
        Layout { base: e.base, zp: e.zp, compact: e.compact, search: (e.compact && e.search > 0).then_some(e.search),
                 for_sid: true }
    }
}

/// The CIA stub `build_sid` appends to a multispeed song's image. Its length is reserved by the
/// compact layout before the state region: `init` clears the state, and a stub lying in it would
/// be wiped by the very call it jumps to, so a second `init` through the PSID's init address
/// would run zeroes.
const CIA_STUB_LEN: u16 = 13;

/// What the player claims besides the image's own bytes: the state block, which `init` writes. The
/// raw image does not carry it (a `.sid` does, as zeros: `sid_span`), so an integrator handed only
/// the image span is handed the smaller half. The span is [lo, hi): `state_end` is the label past
/// the last state byte.
///
/// Derived from the image's own symbols and never restated: a second statement of an address is
/// how a claim drifts from what the player actually touches. `player3.s` computes it off the
/// code's page unless the layout binds it, and either way the symbols are where it went.
pub fn claim_below(im: &Image3) -> Result<Vec<(&'static str, u16, u16)>, String> {
    let sym = |n: &str| im.sym(n).ok_or_else(|| format!("player3 has no `{n}`"));
    Ok(vec![("state", sym("state_begin")?, sym("state_end")?)])
}

/// The lowest address a song's claim reaches at its base: the bottom of `claim_below`, or the code
/// itself if that is lower.
fn claim_floor(l: &Linked) -> Result<u32, String> {
    let below = claim_below(&l.image)?;
    Ok(below.iter().map(|&(_, lo, _)| lo as u32)
        .chain([l.image.player_addr as u32])
        .min()
        .expect("the chain always carries the code's own address"))
}

pub fn link(song: &Song, player_addr: u16) -> Result<Linked, String> {
    link_in(song, &Layout { base: Some(player_addr), ..Layout::default() })
}

/// Do `n` bytes at `a` stay inside one page?
fn one_page(a: usize, n: usize) -> bool {
    n == 0 || (a ^ (a + n - 1)) & !255 == 0
}

/// The blob straight after the code at `first.code_end + pad`, its tables unaligned
/// (`Packed::swing_off` under `Opts::compact`). The code's size does not depend on where the blob
/// or the state sits, so one rebuild is the whole layout -- and a moved `code_end` refuses rather
/// than overlaps. `play.swld` patches only the low byte of the swing read, so the swing tables
/// must share a page: the default layout page-aligns them, the c2 build's own check sits under
/// `#ifndef NO_BLOB`, and the in-process image never runs it -- a straddle played wrong silently.
fn blob_after_code(song: &Song, o: &mut Opts, player_addr: u16, first: &Image3, pad: u16) -> Result<Image3, String> {
    o.compact = true;
    o.blob_addr = first.code_end + pad;
    let img = image::build(song, o, player_addr)?;
    if img.code_end != first.code_end || img.blob_addr != o.blob_addr {
        return Err(format!("the compact layout moved under itself: code_end ${:04x} -> ${:04x}, blob ${:04x} -> ${:04x}",
                           first.code_end, img.code_end, o.blob_addr, img.blob_addr));
    }
    let (sw, n) = (img.blob_addr as usize + img.packed.swing_off(), img.packed.swing_tabs.len());
    if !one_page(sw, n) {
        return Err(format!("swing tables cross a page: ${sw:04x}..${:04x}", sw + n));
    }
    Ok(img)
}

/// The next `CMD_PAD` worth building after `pad` was refused with `err`: the first at which the
/// labels of the rule that refused it share a page, from where they fall at pad 0 (`at0`). Each
/// rule is named by its `.assert` message and carries exactly the labels `player3.s` tests, so no
/// pad in between can pass. Too few labels here only steps shorter than it could; a label the
/// player's rule does not test would step over a pad that fits.
fn next_pad(at0: &[(String, u16)], err: &str, pad: u16) -> u16 {
    const LAWS: [(&str, &[&str], u16); 4] = [
        ("effect entries cross a page", &["fx_none", "fx_1", "fx_2", "fx_3", "fx_4", "fx_5", "fx_6", "fx_7"], 0),
        ("fx_late crosses fx_none's page", &["fx_none", "fx_late"], 0),
        ("command handlers cross a page under CMD_LOW", &["cmd_page", "cmd_end"], 1),     // cmd_end - 1
        ("CMD_VSKIP's effect entries cross fx_none's page", &["fx_none", "fx_8", "fx_9"], 0),
    ];
    let Some((_, names, last_back)) = LAWS.iter().find(|(msg, _, _)| err.contains(msg)) else { return pad + 1 };
    let at: Vec<u32> = names.iter().enumerate().filter_map(|(k, n)| {
        let a = at0.iter().find(|(s, _)| s == n)?.1 as u32;
        Some(if k + 1 == names.len() { a - *last_back as u32 } else { a })
    }).collect();
    let (Some(&lo), Some(&hi)) = (at.iter().min(), at.iter().max()) else { return pad + 1 };
    (pad as u32 + 1..256).find(|p| (lo + p) >> 8 == (hi + p) >> 8).map_or(pad + 1, |p| p as u16)
}

/// The compact layout, searched. Two page rules the default layout keeps by alignment are kept
/// by the smallest pad instead: the effect entries share a page (`CMD_PAD`, found by asking the
/// assembler, whose `.assert`s are the rule's one statement) and the swing tables share one (the
/// blob pad, which is arithmetic). Then the state region goes after the blob -- past the room a
/// multispeed `.sid`'s CIA stub needs -- and inside one page, because an indexed read pays a
/// cycle where `base + X` crosses a page and the default layout's state never does. A generated
/// table's generator goes in the state, which `init` clears once it has run, or past it for a
/// `.sid` (`for_sid`), whose init runs it every call: either way nothing the player reads moves.
///
/// With a `budget` the pads are searched past the first that link, `choose_base`'s way: every
/// (CMD_PAD, blob pad) within that many bytes of the first fit is played `CHOOSE_PRESCREEN` frames,
/// the best `CHOOSE_KEEP` and the first fit are re-played `CHOOSE_FRAMES`, and the lowest peak wins,
/// then the mean, then the bytes -- so a search never reads worse than none. The candidates run
/// with the state where the default layout has it: its place is cycle-neutral inside one page.
fn compact(song: &Song, o: &mut Opts, player_addr: u16, budget: Option<u16>, for_sid: bool) -> Result<Image3, String> {
    o.pad_trim = true;
    let page_law = |e: &str| e.contains("assertion failed") && (e.contains("cross a page") || e.contains("fx_none's page"));
    // The smallest pad is still the assembler's to grant -- every candidate is a real build --
    // but it is not tried a byte at a time: one build per byte can be over a hundred builds, more
    // than a second of a debug editor's frame. Everything past the pad moves with it byte for
    // byte, so from where the labels fall at pad 0 the next pad at which the refused rule's own
    // labels share a page is arithmetic, and no pad before it can pass. A rule this does not
    // know, or a label it cannot find, steps one byte.
    let mut first = None;
    let mut pad = 0u16;
    let mut at0: Option<Vec<(String, u16)>> = None;
    while pad < 256 {
        o.cmd_pad = pad;
        match image::build(song, o, player_addr) {
            Ok(img) => { first = Some(img); break; }
            Err(e) if page_law(&e) => {
                if at0.is_none() {
                    let mut o0 = o.clone();
                    o0.cmd_pad = 0;
                    at0 = Some(image::labels_lenient(song, &o0, player_addr)?.0);
                }
                pad = next_pad(at0.as_deref().unwrap_or(&[]), &e, pad);
            }
            Err(e) => return Err(e),
        }
    }
    let mut first = first.ok_or("no CMD_PAD under 256 keeps the effect entries inside one page")?;
    let swing = first.packed.swing_tabs.len();
    let mut pad = (0..256usize).find(|&b| one_page(first.code_end as usize + b, swing))
        .expect("a table of at most a page fits at a page boundary") as u16;
    if let Some(budget) = budget {
        let (c0, size0) = (o.cmd_pad, first.code_end as u32 + pad as u32);
        let calls = first.packed.multi.max(1) as u32;
        let mut scored: Vec<(u32, f64, u32, u16, u16)> = Vec::new();      // peak, mean, bytes, CMD_PAD, blob pad
        for c in c0..=c0.saturating_add(budget).min(255) {
            let mut oc = o.clone();
            oc.cmd_pad = c;
            let head = match image::build(song, &oc, player_addr) {
                Ok(img) => img,
                Err(e) if page_law(&e) => continue,
                Err(e) => return Err(e),
            };
            for b in 0..=budget {
                let size = head.code_end as u32 + b as u32;
                if size > size0 + budget as u32 {
                    break;
                }
                if !one_page(head.code_end as usize + b as usize, swing) {
                    continue;
                }
                let img = blob_after_code(song, &mut oc.clone(), player_addr, &head, b)?;
                let (p, m) = score(&img, CHOOSE_PRESCREEN, calls)?;
                scored.push((p, m, size.saturating_sub(size0), c, b));
            }
        }
        let by = |a: &(u32, f64, u32, u16, u16), b: &(u32, f64, u32, u16, u16)|
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3));
        scored.sort_by(by);
        let mut finalists: Vec<(u16, u16)> = scored.iter().take(CHOOSE_KEEP).map(|x| (x.3, x.4)).collect();
        if !finalists.contains(&(c0, pad)) {
            finalists.push((c0, pad));
        }
        let mut finals = Vec::new();
        for (c, b) in finalists {
            let mut oc = o.clone();
            oc.cmd_pad = c;
            let head = image::build(song, &oc, player_addr)?;
            let img = blob_after_code(song, &mut oc, player_addr, &head, b)?;
            let (p, m) = score(&img, CHOOSE_FRAMES, calls)?;
            finals.push(((p, m, (head.code_end as u32 + b as u32).saturating_sub(size0), c, b), head));
        }
        finals.sort_by(|a, b| by(&a.0, &b.0));
        let ((_, _, _, c, b), head) = finals.swap_remove(0);
        (o.cmd_pad, first, pad) = (c, head, b);
    }
    let placed = blob_after_code(song, o, player_addr, &first, pad)?;
    let sym = |n: &str| placed.sym(n).ok_or_else(|| format!("player3 has no `{n}`"));
    let size = (sym("state_end")? - sym("state_begin")?) as usize;
    let tail = if placed.packed.multi > 1 { CIA_STUB_LEN as usize } else { 0 };
    let mut at = placed.blob_addr as usize + placed.blob.len() + tail;
    if size <= 256 && !one_page(at, size) {
        at = (at + 255) & !255;
    }
    if at + size > IO_BASE as usize {
        return Err(format!("the compact layout puts the state at ${at:04x}, past the I/O page at $d000"));
    }
    o.state_addr = Some(at as u16);
    if o.freq_gen {
        o.gen_addr = Some((if for_sid { at + size } else { at }) as u16);
    }
    blob_after_code(song, o, player_addr, &first, pad)
}

/// Last clip wins with the loop on: what the export packs is the loop's -- the song from the start
/// point to the end point, going back to the loop point, with `init` running what is in force at
/// the start (`Song::export_cut`) and putting in what playing to it leaves (`start_state`). The one
/// statement of it, read by every export (`link_in`). The preview plays the whole song, its loop
/// wrapping it.
pub fn export_view(song: &Song, o: &mut Opts) -> Result<Option<Song>, String> {
    let Some(cut) = song.export_cut() else { return Ok(None) };
    let (a, r, b) = song.export_range().expect("a cut has a range");
    o.song_loop = Some(cut.song_loop);
    o.start = cut.start;
    o.swung = cut.swung;
    o.held = cut.held;
    o.switched = cut.switched;
    // What the cut cannot say of itself is the whole song's: its shortest tick, the filter's place in a call,
    // its pitch bends and fused slides, and what it starts in the middle of.
    let full = whole(song, (r, b));
    if let Ok(full) = &full {
        o.shortest_tick = Some(full.packed.shortest_tick);
        o.filt_after = full.packed.axes.filt_last;
        // where the cut plays what the song has on a voice's tick
        let on = |(v, t): (usize, u32)| cut.stretches.iter().filter(move |&&(f, to, _)| f <= t && t < to).map(move |&(f, _, at)| (v, at + t - f));
        o.bend_lines = Some(std::sync::Arc::new(full.packed.bend_lines.iter().flat_map(|(&k, &l)| on(k).map(move |k| (k, l))).collect()));
        o.fused_slides = Some(std::sync::Arc::new(full.packed.fused_slides.iter().flat_map(|(&k, c)| on(k).map(move |k| (k, c.clone()))).collect()));
    }
    if a > 0 {
        start_state((a, r, b), full?, &cut.song, o)?;
    }
    Ok(Some(cut.song))
}

// The whole song as the editor plays it, run on to a loop ending past its last clip, with its clips cut
// at the loop point, where the export has to begin a sequence: a note held through it fetches once more
// there, a frame a Vibrato waits out.
fn whole(song: &Song, (r, b): (u32, u32)) -> Result<Image3, String> {
    let o = Opts { held: song.held_at(&[r]), ..Opts::for_song(song, "") };
    image::build(&crate::split_clips(&crate::render::run_on(song, b), &[r, b]), &o, EXPORT_PLAYER_ADDR)
}

/// The editor's machine over the song's loop (`whole`), put at its start point and playing from there,
/// which is what the export of it is held to.
pub fn loop_preview(song: &Song) -> Result<Preview, String> {
    let (a, r, b) = song.export_range().ok_or("the export takes no loop points")?;
    let mut m = Preview::new(whole(song, (r, b))?)?;
    m.init();
    if a > 0 {
        m.seek(a)?;
    }
    m.set_loop(Some((r, b)));
    Ok(m)
}

// A machine of an export's image from its first call on, the start bytes put in by hand where its `init`
// would: no readbacks, since a search plays hundreds.
struct Trial {
    bus: crate::cpu6502::Bus,
    cpu: crate::cpu6502::Cpu,
    play: u16,
    regs: [u8; 25],
    state: std::ops::Range<usize>,
    operands: Vec<usize>,
}

impl Trial {
    fn new(own: &Preview, bytes: &[StartByte]) -> Trial {
        let sym = |n: &str| own.img.sym(n).expect("every image of the player has it") as usize;
        let mut t = Trial {
            bus: crate::cpu6502::Bus::new(), cpu: crate::cpu6502::Cpu::default(), play: sym("play") as u16, regs: own.regs(),
            state: sym("state_begin")..sym("state_end"),
            operands: crate::edpack3::LIVE_SMC.iter().filter_map(|&(n, off)| own.img.sym(n).map(|a| (a + off) as usize)).collect(),
        };
        t.bus.ram.copy_from_slice(&own.bus.ram[..]);
        for b in bytes {
            match t.address(b.at) {
                Ok(a) => t.bus.ram[a] = b.to,
                Err(reg) => t.regs[reg] = b.to,
            }
        }
        t
    }

    // Where a start byte goes in the machine's memory, or the chip's register it is.
    fn address(&self, at: StartAt) -> Result<usize, usize> {
        match at {
            StartAt::State(k) => Ok(self.state.start + k as usize),
            StartAt::Play(k) => Ok(self.play as usize + k as usize),
            StartAt::Chip(k) => Err(k as usize),
        }
    }

    fn call(&mut self, see: impl FnMut(&crate::cpu6502::Cpu, &crate::cpu6502::Bus)) -> [u8; 25] {
        self.bus.writes.clear();
        self.cpu.run_call_seen(&mut self.bus, self.play, see);
        for &(_, r, x) in &self.bus.writes {
            self.regs[r as usize] = x;
        }
        self.regs
    }

    // Two machines of one image that play alike from here on, whatever comes.
    fn stands_as(&self, o: &Trial) -> bool {
        self.regs == o.regs && self.bus.ram[self.state.clone()] == o.bus.ram[o.state.clone()]
            && self.operands.iter().all(|&a| self.bus.ram[a] == o.bus.ram[a])
    }
}

// The first register two plays of one song are heard to part in on a call. A voice whose gate has not
// opened since the start (`open`) is not heard, but in the voice it modulates, whose hard sync and ring
// read its oscillator; nor is the filter before a voice goes through it. Whose `left` says is not asked:
// a voice's, or the filter's and the volume's, last.
pub(crate) fn parts(x: &[u8; 25], y: &[u8; 25], open: &mut [bool; 3], left: &[bool; 4]) -> Option<usize> {
    for v in 0..3 {
        if (x[7 * v + 4] ^ y[7 * v + 4]) & 1 != 0 && !left[v] {
            return Some(7 * v + 4);
        }
        open[v] |= x[7 * v + 4] & 1 != 0;
    }
    for v in (0..3).filter(|&v| !left[v]) {
        let (b, n) = (7 * v, (v + 1) % 3);
        if open[v] {
            if let Some(r) = (b..b + 7).find(|&r| x[r] != y[r]) {
                return Some(r);
            }
        } else if open[n] && x[7 * n + 4] & 0x06 != 0 && (x[b..b + 2] != y[b..b + 2] || (x[b + 4] ^ y[b + 4]) & 0x08 != 0) {
            return Some(b);
        }
    }
    let through = (0..3).filter(|&v| open[v]).fold(0u8, |m, v| m | 1 << v);
    let filter = (x[0x17] ^ y[0x17]) & through != 0
        || x[0x17] & through != 0 && (x[0x15..0x17] != y[0x15..0x17] || (x[0x17] ^ y[0x17]) & 0xf0 != 0);
    (!left[3] && (filter || x[0x18] != y[0x18])).then_some(0x17)
}

// The export with every start byte put in beside the song played from its start, `song`: the first
// register the two are heard to part in, and which of the bytes a call reads before one writes over
// them. The rest play no part. A call ahead of the start is none of the song's.
fn beside(own: &Preview, bytes: &[StartByte], song: &[Option<[u8; 25]>], left: &[bool; 4]) -> (Option<usize>, Vec<bool>) {
    let (mut t, mut open) = (Trial::new(own, bytes), [false; 3]);
    let mut read: Vec<Option<bool>> = vec![None; bytes.len()];
    let mut whose = vec![u16::MAX; 0x10000];
    for (k, b) in bytes.iter().enumerate() {
        match t.address(b.at) {
            Ok(a) => whose[a] = k as u16,
            Err(_) => read[k] = Some(true),
        }
    }
    let part = song.iter().find_map(|want| {
        let now = t.call(|cpu, bus| {
            let pc = cpu.pc as usize;
            let mut look = |a: usize, reads: bool| if whose[a] != u16::MAX {
                read[whose[a] as usize].get_or_insert(reads);
            };
            look(pc + 1, true); // an operand, where the player keeps some of its state
            if let Some((a, reads)) = crate::cpu6502::reaches(bus.ram[pc], u16::from_le_bytes([bus.ram[pc + 1], bus.ram[pc + 2]]), cpu.x, cpu.y) {
                look(a as usize, reads);
            }
        });
        parts(want.as_ref()?, &now, &mut open, left)
    });
    (part, read.into_iter().map(|r| r == Some(true)).collect())
}

// Whether the export plays with `some` of the bytes as with all of `put`, over `calls` calls.
fn plays_as(own: &Preview, put: &[StartByte], some: &[StartByte], calls: usize) -> bool {
    let (mut x, mut y, mut open) = (Trial::new(own, put), Trial::new(own, some), [false; 3]);
    for _ in 0..calls {
        if x.stands_as(&y) {
            break;
        }
        if parts(&x.call(|_, _| {}), &y.call(|_, _| {}), &mut open, &[false; 4]).is_some() {
            return false;
        }
    }
    true
}

/// What the song played to the export's start leaves the player that the export's own `init`, seating
/// the voices and running the commands in force, does not: the sweep the filter is in, the width and the
/// pitch a later note starts from, the note a gate on opens again. So the export starts as the
/// editor plays from there (`Preview::seek`), a note held there let go.
///
/// The song is played to the start and on from it, through the loop once, and the export beside it with
/// that whole state put in, carried into its own image. Where the two are still heard to part, the image
/// lacks what a voice or the filter is in the middle of, which goes along (`StartNeed`); what parts after that
/// is left, since the export never refuses for its start. Then every byte is taken out again that is not
/// heard to be gone, which leaves a few of a hundred.
fn start_state((a, r, b): (u32, u32, u32), full: Image3, cut: &Song, o: &mut Opts) -> Result<(), String> {
    let mut image = image::build(cut, o, EXPORT_PLAYER_ADDR)?;

    // Two exports in a row are mostly of the same song: the page asks on every change of a setting
    type Found = (super::StartState, Vec<super::StartNeed>, [bool; 3], Option<u8>);
    static LAST: std::sync::Mutex<Option<([Vec<u8>; 2], (u32, u32, u32), Found)>> = std::sync::Mutex::new(None);
    let key = ([full.ram.clone(), image.ram.clone()], (a, r, b));
    if let Some((k, at, found)) = LAST.lock().unwrap().as_ref() {
        if (k, at) == (&key.0, &key.1) {
            (o.start_state, o.start_needs, o.start_held, o.start_lead) = found.clone();
            return Ok(());
        }
    }

    let (mut run, p) = (RunUp::new(full.clone())?, &full.packed);
    let least = *p.g_voice.iter().max().unwrap();
    let lead = |gate: u8| super::start_lead(gate.max(least), p.tempo_calls(), Some(p.shortest_tick));
    let (Some((there, held, lead)), Some(at)) = (run.ahead(a, lead), run.at(a)) else { return Ok(()) };
    (o.start_held, o.start_lead) = (held, Some(lead));
    image = image::build(cut, o, EXPORT_PLAYER_ADDR)?;
    let mut ed = Preview::new(full.clone())?;
    ed.init();
    ed.jump(a)?;
    ed.take_over(at);
    ed.set_loop(Some((r, b)));
    ed.to_tick();
    let (mut heard, mut ticks) = (Vec::new(), (b - a) + (b - r));
    let mut own = Preview::new(image.clone())?;
    own.init();
    while !own.ticks_next() {
        own.play_call();
        heard.push(None);
    }
    while ticks > 0 {
        ticks -= ed.ticks_next() as u32;
        ed.play_call();
        heard.push(Some(ed.regs()));
    }

    let mut s = Preview::started(full.clone(), there.clone(), &image)?;
    let mut left = [false; 4];
    let read = loop {
        let (part, read) = beside(&s.own, &s.bytes, &heard, &left);
        let Some(w) = part.map(|reg| (reg / 7).min(3)) else { break read };
        let mut with = o.clone();
        for n in &s.absent[w] {
            if !with.start_needs.contains(n) {
                with.start_needs.push(*n);
            }
        }
        let more = with.start_needs.len() > o.start_needs.len();
        match more.then(|| image::build(cut, &with, EXPORT_PLAYER_ADDR).and_then(|i| Preview::started(full.clone(), there.clone(), &i))) {
            Some(Ok(started)) => (*o, s) = (with, started),
            _ => left[w] = true,
        }
    };

    let put: Vec<StartByte> = s.bytes.iter().zip(&read).filter(|x| *x.1).map(|x| *x.0).collect();
    let (mut keep, mut size) = (put.clone(), put.len().div_ceil(2));
    while size > 0 {
        let mut k = 0;
        while k < keep.len() {
            let mut some = keep.clone();
            some.drain(k..(k + size).min(keep.len()));
            if plays_as(&s.own, &put, &some, heard.len()) {
                keep = some;
            } else {
                k += size;
            }
        }
        size /= 2;
    }
    for x in &keep {
        match x.at {
            StartAt::State(k) => o.start_state.state.push((k, x.to)),
            StartAt::Play(k) => o.start_state.play.push((k, x.to)),
            StartAt::Chip(k) => o.start_state.chip.push((k, x.to)),
        }
    }
    *LAST.lock().unwrap() = Some((key.0, key.1, (o.start_state.clone(), o.start_needs.clone(), o.start_held, o.start_lead)));
    Ok(())
}

/// `link`, laid out as `lay` asks.
pub fn link_in(song: &Song, lay: &Layout) -> Result<Linked, String> {
    let player_addr = lay.base.unwrap_or(EXPORT_PLAYER_ADDR);
    // $00/$01 is the 6510's own port: storing the pointer there rewrites the memory map, on
    // hardware and in sidplayfp, and never in cpu6502, which is RAM throughout. $ff needs no test
    // here -- the assembler refuses a `ZP+1` of $0100.
    if let Some(z) = lay.zp.filter(|&z| z < 2) {
        return Err(format!("zero page ${z:02x}: $00/$01 is the 6510's I/O port, which the player's \
                            pointer would overwrite -- use $02-$fe"));
    }
    let mut o = Opts::for_song(song, "");
    let cut = export_view(song, &mut o)?;
    let song = cut.as_ref().unwrap_or(song);
    o.zp = lay.zp;
    // The blob travels with the player, by the same offset: the gap and both low bytes are
    // preserved, which is what makes a relocated image the previewed one moved rather than a
    // different layout. `Opts::blob_addr` stays the anchor a caller may move (`--blob-addr`).
    o.blob_addr = o.blob_addr.wrapping_add(player_addr.wrapping_sub(EXPORT_PLAYER_ADDR));
    // The `GOC_*` environment switches, mapped onto the same fields here and read nowhere
    // below. A per-song experiment chooses its own pads, so there is no search on this path: GOC_COMPACT
    // places the blob GOC_BLOB_PAD bytes after the code (PAD_TRIM and CMD_PAD reach it through
    // GOC_ARMS), and GOC_STATE places the state region.
    if let Ok(v) = std::env::var("GOC_STATE") {
        let a = u16::from_str_radix(v.trim_start_matches('$').trim_start_matches("0x"), 16)
            .map_err(|e| format!("GOC_STATE: {e}"))?;
        o.state_addr = Some(a);
    }
    // Every candidate below rates the song's bend lines by one measurement of them.
    image::measure_into(song, &mut o, player_addr)?;
    let image = if lay.compact {
        compact(song, &mut o, player_addr, lay.search, lay.for_sid)?
    } else if std::env::var_os("GOC_COMPACT").is_some() {
        let pad: u16 = std::env::var("GOC_BLOB_PAD").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let first = image::build(song, &o, player_addr)?;
        blob_after_code(song, &mut o, player_addr, &first, pad).map_err(|e| format!("GOC_COMPACT: {e}"))?
    } else {
        image::build(song, &o, player_addr)?
    };
    let sym = |n: &str| image.sym(n).ok_or_else(|| format!("player3 has no `{n}`"));
    let (first, init, play) = (image.first_init()?, sym("init")?, sym("play")?);
    let end = image.end() as usize;
    let mut prg = player_addr.to_le_bytes().to_vec();
    prg.extend_from_slice(&image.ram[player_addr as usize..end]);
    let calls = image.packed.multi.max(1);
    let l = Linked { prg, init: first, subsequent_init: init, play, calls, image };
    // The two ways a base can be wrong, each refused with the addresses in it -- a base is a
    // caller's argument, and "it assembled" is not "it plays". An image whose tail crosses $d000
    // writes over the SID it is driving; one whose claim reaches under $0400 puts the state block
    // on the zero page, the stack or the KERNAL vectors. The assembler emits both without a word.
    if l.end() > IO_BASE {
        let size = l.end() - player_addr as u32;
        return Err(format!(
            "the image at ${player_addr:04x} ends at ${:04x}, past the I/O page at $d000 \
             ({size} bytes; the highest page it fits at is ${:04x})",
            l.end(), (IO_BASE - size) & !0xff));
    }
    let floor = claim_floor(&l)?;
    if floor < LOWEST_CLAIM {
        let what = claim_below(&l.image)?.iter().find(|&&(_, lo, _)| lo as u32 == floor)
            .map(|&(w, _, _)| w).unwrap_or("code");
        return Err(format!(
            "the image at ${player_addr:04x} puts its {what} at ${floor:04x}, inside the zero \
             page, the stack and the vector page ($0000-$03ff) -- the lowest base this song \
             takes is ${:04x}", LOWEST_CLAIM + (player_addr as u32 - floor)));
    }
    Ok(l)
}

/// The lowest page an export fits at, and the highest, with the count between them. The low end is
/// the first page whose claim clears `$0000-$03ff` -- the state block travels under the code -- and
/// the high end is the last whose image still ends below `$d000`. Both are derived from a built
/// image, so a player change that moves either is reflected here without a second statement of it.
/// It is the image's range: a `.sid` also refuses the bases in it whose claim reaches into
/// `$a000-$bfff`.
pub fn base_range(song: &Song) -> Result<(u16, u16, u32), String> {
    base_range_in(song, &Layout::default())
}

/// `base_range` for a layout (its `base` is not read: the range is what a base may be). Under the
/// compact layout the state sits above the image, so the high end is set by the claim's top and
/// the low end by the code alone.
pub fn base_range_in(song: &Song, lay: &Layout) -> Result<(u16, u16, u32), String> {
    let l = link_in(song, &Layout { base: None, ..*lay })?;
    let claim_top = claim_below(&l.image)?.iter().map(|&(_, _, hi)| hi as u32).fold(l.end(), u32::max);
    let size = claim_top - EXPORT_PLAYER_ADDR as u32;
    let top = ((IO_BASE - size) & !0xff) as u16;
    // How far under the code the claim reaches at the default base, which is what it reaches at
    // any base: the regions are orged off the code's own page, so the depth is a property of the
    // set of code paths and not of the address.
    let depth = EXPORT_PLAYER_ADDR as u32 - claim_floor(&l)?;
    let lo = (LOWEST_CLAIM + depth) as u16;
    if lo > top {
        return Err(format!("no page holds this song: {size} bytes and {depth} below wants \
                            ${lo:04x}..$cfff"));
    }
    Ok((lo, top, ((top - lo) >> 8) as u32 + 1))
}

/// What `choose_base` measured, and at which base. The win is reported against the same
/// instrument that chose, so the two numbers are comparable by construction.
pub struct Chosen {
    pub base: u16,
    pub peak: u32,
    pub mean: f64,
    pub default_peak: u32,
    pub default_mean: f64,
}

/// Prescreen depth: enough ticks (~65 at speed 6) that every frame class recurs and the ranking is
/// stable; the finalists are re-measured at `CHOOSE_FRAMES`, a minute of PAL frames, so the
/// chooser optimises a whole song's worth of them.
const CHOOSE_PRESCREEN: u32 = 400;
const CHOOSE_FRAMES: u32 = 3000;
const CHOOSE_KEEP: usize = 8;

/// Cycles per frame of one image, played from its first call; `calls` play
/// calls make a frame (a multispeed song's rate, 1 otherwise).
fn score(im: &Image3, frames: u32, calls: u32) -> Result<(u32, f64), String> {
    let mut bus = crate::cpu6502::Bus::new();
    let mut cpu = crate::cpu6502::Cpu::default();
    bus.ram.copy_from_slice(&im.ram);
    let init = im.first_init()?;
    let play = im.sym("play").ok_or("player3 has no `play`")?;
    cpu.run_call(&mut bus, init);
    let (mut peak, mut total) = (0u32, 0u64);
    for _ in 0..frames {
        let c0 = cpu.cycles;
        for _ in 0..calls {
            cpu.run_call(&mut bus, play);
        }
        let c = (cpu.cycles - c0) as u32;
        peak = peak.max(c);
        total += c as u64;
    }
    Ok((peak, total as f64 / frames as f64))
}

/// The layout lever, a lever and not the default. Within one page, the code's low byte decides
/// which of its branches and indexed reads straddle a page seam, and nothing else does: the
/// blob's tables re-align to the page whatever the blob's base is (`Packed::swing_off`), and the
/// state page is orged off the code's page, so both are untouched by the offset. So the whole space
/// is the 256 offsets of `page`, swept exhaustively and scored by running each candidate -- the
/// cost surface is threshold-shaped (a routine crosses a seam or it
/// does not) and a static scorer would re-derive what `cpu6502` already models exactly.
///
/// On player3 it is worth little, a few cycles of peak and mean, because its tables do not move
/// with its base. It is an option on the export page, not something the default needs -- and
/// the default stays the preview's own base, so an export left alone is still the bytes the
/// composer heard.
///
/// Deterministic by construction (the emulation and the assembler are), ties broken toward the
/// smallest offset so an indifferent song keeps its page's own start.
pub fn choose_base(song: &Song, page: Option<u16>) -> Result<Chosen, String> {
    let page = page.unwrap_or(EXPORT_PLAYER_ADDR) & 0xff00;
    let mut scored: Vec<(u32, f64, u16)> = Vec::new();
    for k in 0u16..256 {
        // A base the placement rules refuse is skipped, not propagated: at the top of the range
        // the last offsets push the image past $d000, which is a statement about the page and not
        // about the candidate. Every other error still stops the sweep -- 256 candidates each
        // swallowing a real packer failure would report a broken song as "no base fits".
        match link(song, page + k) {
            Ok(l) => scored.push({ let (p, m) = score(&l.image, CHOOSE_PRESCREEN, 1)?; (p, m, k) }),
            Err(e) if e.contains("past the I/O page") || e.contains("$0000-$03ff") => continue,
            Err(e) => return Err(e),
        }
    }
    if scored.is_empty() {
        return Err(format!("no offset of ${page:04x} holds this song"));
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    // The baseline is the lowest offset that scored -- the page's own start wherever it is
    // available, and the next one up when the placement rules ruled it out. Naming it that way
    // rather than pinning it to 0 is what keeps the reported win honest on a song at the top.
    let base_k = scored.iter().map(|&(_, _, k)| k).min().unwrap();
    let mut finalists: Vec<u16> = scored.iter().take(CHOOSE_KEEP).map(|&(_, _, k)| k).collect();
    if !finalists.contains(&base_k) {
        finalists.push(base_k);          // the status quo is always re-measured, so the win is real
    }
    let mut finals: Vec<(u32, f64, u16)> = Vec::new();
    for k in finalists {
        let l = link(song, page + k)?;
        let (p, m) = score(&l.image, CHOOSE_FRAMES, 1)?;
        finals.push((p, m, k));
    }
    let (default_peak, default_mean) = finals.iter().find(|&&(_, _, k)| k == base_k)
        .map(|&(p, m, _)| (p, m))
        .ok_or("the baseline offset scored in the prescreen but not at full length")?;
    finals.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let (peak, mean, k) = finals[0];
    Ok(Chosen { base: page + k, peak, mean, default_peak, default_mean })
}

/// The PSID header's relocation pages for a file loading over [lo, hi): the single largest run of
/// free pages a relocating sidplayer may put its driver in, as the format asks, the lowest of
/// equal runs, and `$ff` with no pages where there is none. The pages are `$04-$9f` and `$c0-$cf`:
/// below `$0400` and from `$d000` up are the system's, and a PSID whose code is below `$a000` plays
/// with BASIC's ROM at `$a000-$bfff`. libsidplayfp checks only a range's first and last page
/// against those, so it loads a range that spans the ROM, and our own loaders ignore both bytes:
/// nothing downstream can see a wrong one.
fn reloc_range(lo: u32, hi: u32) -> (u8, u8) {
    let (first, last) = (lo >> 8, (hi - 1) >> 8);
    let mut best = (0xffu32, 0u32);
    for (a, b) in [(0x04u32, 0x9fu32), (0xc0, 0xcf)] {
        for (s, e) in [(a, b.min(first.saturating_sub(1))), (a.max(last + 1), b)] {
            if s <= e && e - s + 1 > best.1 {
                best = (s, e - s + 1);
            }
        }
    }
    (best.0 as u8, best.1 as u8)
}

// Windows-1252's characters at $80-$9f, where Latin-1 has control codes ('\0' where it has none).
const CP1252_HIGH: [char; 32] = [
    '\u{20ac}', '\0', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\0', '\u{17d}', '\0',
    '\0', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\0', '\u{17e}', '\u{178}',
];

// Latin Extended-A, $0100-$017f, by the letter without its accent, as HVSC spells such names. A '?'
// is never read: Windows-1252 has that letter, or it is IJ or ij, written with two.
const LATIN_EXT_A: &[u8; 128] = b"AaAaAaCcCcCcCcDdDdEeEeEeEeEeGgGgGgGgHhHhIiIiIiIiIi??JjKkkLlLlLlL\
                                  lLlNnNnNnnNnOoOoOo??RrRrRrSsSsSs??TtTtTtUuUuUuUuUuUuWwYy?ZzZz??s";

/// A PSID text field: Windows-1252, as the format has it, up to 31 bytes and the rest NUL. A
/// letter it lacks goes in without its accent where Latin Extended-A has it, a combining accent is
/// left out and its letter kept, and anything else is a '?'.
fn psid_text(s: &str) -> [u8; 32] {
    let mut out = Vec::with_capacity(32);
    for c in s.chars() {
        let u = c as u32;
        match c {
            _ if u < 0x100 => out.push(u as u8),
            '\u{132}' => out.extend_from_slice(b"IJ"),
            '\u{133}' => out.extend_from_slice(b"ij"),
            '\u{300}'..='\u{36f}' => {}
            _ => out.push(match CP1252_HIGH.iter().position(|&h| h == c) {
                Some(i) => 0x80 + i as u8,
                None if (0x100..0x180).contains(&u) => LATIN_EXT_A[u as usize - 0x100],
                None => b'?',
            }),
        }
    }
    let mut f = [0u8; 32];
    let n = out.len().min(31);
    f[..n].copy_from_slice(&out[..n]);
    f
}

// A 0x7C-byte PSID v2 header (all multi-byte fields big-endian). loadAddress 0 => the emulator
// takes the load address from the first two bytes of the data (our LOAD_ADDR word).
fn psid_header(init: u16, play: u16, start_page: u8, page_len: u8, title: &str, author: &str,
               released: &str, sid_model: u8) -> Vec<u8> {
    let mut h = Vec::with_capacity(0x7c);
    h.extend_from_slice(b"PSID");
    h.extend_from_slice(&2u16.to_be_bytes()); // version
    h.extend_from_slice(&0x7cu16.to_be_bytes()); // dataOffset
    h.extend_from_slice(&0u16.to_be_bytes()); // loadAddress (0 = from data)
    h.extend_from_slice(&init.to_be_bytes());
    h.extend_from_slice(&play.to_be_bytes());
    h.extend_from_slice(&1u16.to_be_bytes()); // songs
    h.extend_from_slice(&1u16.to_be_bytes()); // startSong
    h.extend_from_slice(&0u32.to_be_bytes()); // speed (0 = vsync)
    h.extend_from_slice(&psid_text(title));
    h.extend_from_slice(&psid_text(author));
    h.extend_from_slice(&psid_text(released));
    // flags: bit2 = PAL clock; bits4-5 = SID model, from the song's own setting (params.sid_model,
    // 1 = 6581 / 2 = 8580, defaulting to 8580). The preview
    // emulates the same chip, so what the editor plays and what a player picks up agree. Without
    // the model bits at all sidplayfp guesses 6581 (muddy bass).
    h.extend_from_slice(&(0x0004u16 | ((sid_model as u16 & 3) << 4)).to_be_bytes());
    h.extend_from_slice(&[start_page, page_len, 0, 0]); // relocStartPage, relocPages, 2nd/3rd SID
    debug_assert_eq!(h.len(), 0x7c);
    h
}

pub fn build_sid(song: &Song, title: &str, author: &str, base: Option<u16>, zp: Option<u8>)
    -> Result<Vec<u8>, String> {
    build_sid_in(song, title, author, &Layout { base, zp, ..Layout::default() })
}

/// `build_sid`, laid out as `lay` asks.
pub fn build_sid_in(song: &Song, title: &str, author: &str, lay: &Layout) -> Result<Vec<u8>, String> {
    build_sid_full(song, title, author, RELEASED, lay)
}

/// What the PSID's `released` field says where the song's export settings leave it empty.
pub const RELEASED: &str = "2026";

/// The song's own export (`song::ExportSettings`, saved with it): its PSID text and its layout.
/// An empty title is `file_title`, the exported file's name. An empty author stays empty: a
/// composer who writes nothing there wants nothing there.
pub fn build_sid_for(song: &Song, file_title: &str) -> Result<Vec<u8>, String> {
    let e = &song.export;
    let or = |s: &'_ str, d: &'_ str| -> String { if s.trim().is_empty() { d.to_string() } else { s.to_string() } };
    build_sid_full(song, &or(&e.title, file_title), e.author.trim(), &or(&e.released, RELEASED), &Layout::from(e))
}

/// What a `.sid` under `lay` delivers, for the export page: the block it loads over and its size,
/// from a real link (the first pads; a search moves it by its few bytes at most).
pub fn delivered(song: &Song, lay: &Layout) -> Result<String, String> {
    let (lo, hi) = sid_span(&link_in(song, &Layout { search: None, for_sid: true, ..*lay })?, lay.compact)?;
    Ok(format!("About {} bytes, one block: ${lo:04x}-${:04x}, the player's working memory included.", hi - lo, hi - 1))
}

fn build_sid_full(song: &Song, title: &str, author: &str, released: &str, lay: &Layout) -> Result<Vec<u8>, String> {
    sid_linked(song, title, author, released, lay).map(|s| s.0)
}

/// `build_sid_in`, and the address the player's code went to: the file loads below it where the
/// player's working memory is under the code.
pub fn build_sid_at(song: &Song, title: &str, author: &str, lay: &Layout) -> Result<(Vec<u8>, u16), String> {
    sid_linked(song, title, author, RELEASED, lay).map(|(sid, l, ..)| (sid, l.image.player_addr))
}

/// The song's own .sid, as `build_sid_for` makes it, and the manifest of the image inside it. One
/// link makes both: another would search the compact layout again, and the manifest has to name
/// the addresses of the bytes the .sid holds.
pub fn build_sid_manifest_for(song: &Song, file_title: &str) -> Result<(Vec<u8>, String), String> {
    let e = &song.export;
    let or = |s: &'_ str, d: &'_ str| -> String { if s.trim().is_empty() { d.to_string() } else { s.to_string() } };
    let (sid, l, stub, span) = sid_linked(song, &or(&e.title, file_title), e.author.trim(), &or(&e.released, RELEASED), &Layout::from(e))?;
    let m = manifest(song, &l, stub, Some(span))?;
    Ok((sid, serde_json::to_string_pretty(&m).unwrap()))
}

/// What File > Export writes for a .sid: the song's own .sid at `path`, and with `manifest` the
/// manifest beside it, named as the .sid with `.json` after.
pub fn write_sid(song: &Song, path: &std::path::Path, file_title: &str, manifest: bool) -> Result<(), String> {
    let (sid, m) = build_sid_manifest_for(song, file_title)?;
    std::fs::write(path, &sid).map_err(|e| e.to_string())?;
    if manifest {
        let mut p = path.as_os_str().to_owned();
        p.push(".json");
        std::fs::write(std::path::PathBuf::from(p), m).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// What a `.sid` of `l` loads over, [lo, hi): everything the player claims, as one block -- the
/// code, the blob, a generated table's generator, a multispeed song's CIA stub (`cia_stub`, whose
/// place under `compact` is the reason for that flag) and the player's working memory, which `init`
/// clears on every call and so goes in as zeros. A tool that keeps a tune's load range clear, to
/// place its own code or a relocating driver, then keeps the player's memory clear too.
///
/// The block keeps clear of `$a000-$bfff`: a PSID whose code is below `$a000` plays with BASIC's
/// ROM there, and every loader here is RAM throughout, so nothing else would see a claim reaching
/// in. The raw image is not held to it, for a demo that switches the ROM out.
fn sid_span(l: &Linked, compact: bool) -> Result<(u32, u32), String> {
    let addr = l.image.player_addr as u32;
    let lo = claim_floor(l)?;
    let stub_end = cia_stub(l, compact).map_or(0, |s| s + CIA_STUB_LEN as u32);
    let hi = claim_below(&l.image)?.iter().map(|&(_, _, hi)| hi as u32).fold(l.end().max(stub_end), u32::max);
    if hi > IO_BASE {
        return Err(format!("the export at ${addr:04x} runs to ${:04x}, past the I/O page at $d000", hi - 1));
    }
    if lo < 0xc000 && hi > 0xa000 {
        let (size, depth) = (hi - addr, addr - lo);
        let below = 0xa000u32.checked_sub(size).map(|b| b & !0xff).filter(|&b| b >= LOWEST_CLAIM + depth);
        let above = Some(0xc000 + depth).filter(|&b| b + size <= IO_BASE);
        let fits = match (below, above) {
            (Some(b), Some(a)) => format!(" -- below it the song fits at ${b:04x} and lower, above it at ${a:04x} and up"),
            (Some(b), None) => format!(" -- below it the song fits at ${b:04x} and lower"),
            (None, Some(a)) => format!(" -- above it the song fits at ${a:04x} and up"),
            (None, None) => String::new(),
        };
        return Err(format!("the export at ${addr:04x} takes ${lo:04x}-${:04x}, which reaches into $a000-$bfff, \
                            where a SID player has BASIC's ROM{fits}", hi - 1));
    }
    Ok((lo, hi))
}

/// Where a multispeed `.sid`'s CIA stub goes: past the image, or under the compact layout in the
/// room it keeps for the stub straight after the blob (`CIA_STUB_LEN`), which is inside the file
/// where a generated table's generator lies past the state. `None` at one call a frame.
fn cia_stub(l: &Linked, compact: bool) -> Option<u32> {
    (l.calls > 1).then(|| if compact { l.image.blob_addr as u32 + l.image.blob.len() as u32 } else { l.end() })
}

// The .sid's bytes, the link they came from, the multispeed stub's address where the .sid starts
// there rather than at the player's init, and the span the file loads over (`sid_span`).
fn sid_linked(song: &Song, title: &str, author: &str, released: &str, lay: &Layout) -> Result<(Vec<u8>, Linked, Option<u16>, (u32, u32)), String> {
    let addr = lay.base.unwrap_or(EXPORT_PLAYER_ADDR);
    let l = link_in(song, &Layout { for_sid: true, ..*lay })?;
    let (lo, hi) = sid_span(&l, lay.compact)?;
    let mut prg = l.prg.clone();
    let (mut init, mut speed) = (l.init, 0u32);
    // The player is called and programs no timer, so a multispeed song gets a 13-byte stub
    // (`cia_stub`) that latches CIA 1 timer A with the frame divided by N and falls into init; the
    // speed word then says CIA.
    if let Some(stub) = cia_stub(&l, lay.compact) {
        let stub = stub as u16;
        let latch = PAL_FRAME / l.calls as u32 - 1;
        let code = [
            0xa2, latch as u8, 0xa0, (latch >> 8) as u8, // ldx #<latch / ldy #>latch
            0x8e, 0x04, 0xdc, 0x8c, 0x05, 0xdc, //           stx $dc04 / sty $dc05
            0x4c, init as u8, (init >> 8) as u8, //          jmp init
        ];
        debug_assert_eq!(code.len(), CIA_STUB_LEN as usize);
        let at = (stub - addr) as usize + 2;
        prg.resize(prg.len().max(at + code.len()), 0);
        if prg[at..at + code.len()].iter().any(|&b| b != 0) {
            return Err(format!("the CIA stub's room at ${stub:04x} holds the image's bytes"));
        }
        prg[at..at + code.len()].copy_from_slice(&code);
        init = stub;
        speed = u32::MAX;
    }
    // The image and its stub over the span's zeros: the state, and in the page-aligned layout the
    // page under the code it sits in.
    let mut data = vec![0u8; (hi - lo) as usize];
    let at = (addr as u32 - lo) as usize;
    data[at..at + prg.len() - 2].copy_from_slice(&prg[2..]);
    let (start_page, page_len) = reloc_range(lo, hi);
    let mut out = psid_header(init, l.play, start_page, page_len, title, author, released, song.params.sid_model);
    out[PSID_SPEED..PSID_SPEED + 4].copy_from_slice(&speed.to_be_bytes());
    out.extend_from_slice(&(lo as u16).to_le_bytes());
    out.extend_from_slice(&data);
    let stub = (init != l.init).then_some(init);
    Ok((out, l, stub, (lo, hi)))
}

/// The raw export for a demo or game: the same image as a plain .prg (load word first) plus its
/// linkage manifest. No stub: an integrator calls `play` `calls_per_frame` times a frame itself.
pub fn build_raw(song: &Song, base: Option<u16>, zp: Option<u8>) -> Result<(Vec<u8>, String), String> {
    build_raw_in(song, &Layout { base, zp, ..Layout::default() })
}

/// `build_raw`, laid out as `lay` asks.
pub fn build_raw_in(song: &Song, lay: &Layout) -> Result<(Vec<u8>, String), String> {
    let l = link_in(song, lay)?;
    let m = manifest(song, &l, None, None)?;
    Ok((l.prg, serde_json::to_string_pretty(&m).unwrap()))
}

// What a demo or a game needs to drive the linked image and read the song back as it plays.
// `stub` is a multispeed .sid's own init, which sets the timer and goes on to the player's, and
// `file` the span a .sid loads over (`sid_span`), the working memory in it as zeros.
fn manifest(song: &Song, l: &Linked, stub: Option<u16>, file: Option<(u32, u32)>) -> Result<serde_json::Value, String> {
    let im = &l.image;
    let span = |a: u32, b: u32| format!("${a:04x}-${b:04x}");
    let (load, end) = file.unwrap_or((im.player_addr as u32, l.end()));
    // Every region the player touches, low to high. In the raw image the state block is not in the
    // file, or holds only a generator the compact layout puts there -- init clears it -- so an
    // integrator told only the image span is told the smaller half. `claim_below` derives it from
    // the image's symbols.
    let below = claim_below(im)?;
    let (state_lo, state_hi) = (below[0].1 as u32, below[0].2 as u32);
    // A state region above the code (the compact layout) makes the claim one block, from the load
    // address to whichever ends last, the state or the image: the few bytes between the blob and
    // the state -- the page-fit pad, the room a multispeed .sid's CIA stub takes -- are the
    // layout's and are claimed with it. A .sid's file is its whole claim.
    let above = state_lo >= load;
    let claim: Vec<String> = if file.is_some() {
        vec![span(load, end - 1)]
    } else if above {
        vec![span(load, state_hi.max(end) - 1)]
    } else {
        vec![span(state_lo, state_hi - 1), span(load, end - 1)]
    };
    let generator = im.sym("freq_gen").zip(im.sym("gen_end")).filter(|_| im.packed.freq_gen);
    let gen_in_state = generator.is_some_and(|(g, _)| (state_lo..state_hi).contains(&(g as u32)));
    // The zero page the assembler derived from the bytes it emitted, not the `ZP` binding's value:
    // `asm6502::Image::zp`'s own reason for existing. `.equ` constants are not exported, so the
    // symbol table has no `ZP` to ask.
    let (zp_lo, zp_hi) = im.zp.ok_or("the image addresses no zero page, which player3 always does")?;
    // The volume a demo sets: $d418's low nibble is the
    // operand of `play.fvol`'s `ora #`, which every call writes and nothing else reads, so a byte
    // poked there between calls is the next call's volume, for no cycle and no byte. init puts the
    // song's own back, and a song that moves its own volume (CMD_VOL) writes it at each Volume command.
    let vol = im.sym("play.fvol").ok_or("the image has no volume operand (`play.fvol`), which player3 always has")? + 1;
    let ax = &im.packed.axes;
    let moves = ax.cmd_ops.contains(&2); // a Volume command (CMD_VOL) in the song's rows
    // the full buffered form copies the last call's registers out at the top of the next (SIDG)
    let when = if ax.buf_writes && !ax.buf_voice { "the call after next" } else { "the next call" };
    let manifest = serde_json::json!({
        "player": "player3",
        "load": format!("${load:04x}"),
        "init": format!("${:04x}", l.init),
        "play": format!("${:04x}", l.play),
        "calls_per_frame": l.calls,
        "stop": serde_json::Value::Null,
        "image": { "span": span(load, end - 1), "bytes": end - load },
        "blob": { "addr": format!("${:04x}", im.blob_addr), "bytes": im.blob.len() },
        "state": { "span": span(state_lo, state_hi - 1),
                   "bytes": state_hi - state_lo,
                   "note": if file.is_some() {
                       "in the file, as zeros: every init call clears it"
                   } else if !above {
                       "the page below the code, not in the file: it travels with the load \
                        address and every init call clears it"
                   } else if gen_in_state {
                       "after the blob: the frequency table's generator ships in it, and every \
                        init call clears it"
                   } else {
                       "after the blob, not in the file: it travels with the load address and \
                        every init call clears it"
                   } },
        "claim": claim,
        "zeropage": span(zp_lo as u32, zp_hi as u32),
        "zeropage_bytes": zp_hi as u32 - zp_lo as u32 + 1,
        "volume": {
            "addr": format!("${vol:04x}"),
            "values": "$00-$0f",
            "song_moves_it": moves,
            "note": format!("poke 0-15 between play calls and {when} writes it to $d418, the filter's bits \
                             untouched; init puts the song's own volume back, and {}", if moves {
                "this song changes its own volume too: each of its Volume commands writes this byte as it plays"
            } else {
                "this song never changes it, so a poke holds until the next init"
            }),
        },
        "sid": "$d400-$d418",
        "notes": [
            "the player touches nothing outside claim + zeropage + sid",
            "call init once, then play calls_per_frame times per frame, evenly spaced",
            if generator.is_some() {
                "stop = stop calling play; silence = write 0 to $d400-$d418; restart = subsequent_init"
            } else {
                "stop = stop calling play; silence = write 0 to $d400-$d418; restart = init"
            },
            "the code is SELF-MODIFYING (stream cursors live in operands)",
        ],
    });
    let mut manifest = manifest;
    let m = manifest.as_object_mut().expect("a JSON object");
    if let Some((g, e)) = generator {
        m.insert("subsequent_init".into(), serde_json::json!(format!("${:04x}", l.subsequent_init)));
        m.insert("generator".into(), serde_json::json!({
            "span": span(g as u32, e as u32 - 1),
            "bytes": e - g,
            "note": if gen_in_state {
                "init's first call: it fills in the frequency table, which the blob ships as zeros, and \
                 goes on to subsequent_init, which clears it with the state -- so every call after the \
                 first is to subsequent_init"
            } else {
                "init's first call: it fills in the frequency table, which the blob ships as zeros, and \
                 goes on to subsequent_init. Once it has run these bytes are free, as long as every \
                 call after the first is to subsequent_init"
            },
        }));
    }
    if let Some(s) = stub {
        m.insert("sid_init".into(), serde_json::json!({
            "addr": format!("${s:04x}"),
            "note": "the .sid's own init: it sets CIA 1 timer A to call play calls_per_frame times a frame and \
                     goes on to init; a demo that calls play itself calls init",
        }));
    }
    // What a demo reads back as the song plays, a byte a voice: the instrument sounding, the last
    // MARK, and the orderlist step. The state block is column-major, so a field's voices stand
    // VSTRIDE apart.
    let sym = |n: &str| im.sym(n).ok_or_else(|| format!("the image has no `{n}`, which player3 always has"));
    let (snd, mark, olpos, note, gate) = (sym("v_snd")?, sym("v_mark")?, sym("v_olpos")?, sym("v_note")?, sym("v_gate")?);
    let at = |a: u16, v: usize| format!("${:04x}", a as usize + v * crate::edpack3::VSTRIDE);
    let idx = super::hostidx::build(&im.packed)?;
    let voices: Vec<serde_json::Value> = (0..3).map(|v| {
        let steps: Vec<serde_json::Value> = idx.ol[v].iter().map(|st| {
            // the clip playing where the step starts, by its place on the voice; a gap between
            // clips is a step of its own with none
            let clip = song.arrangement[v].iter().position(|c| c.start <= st.t0 && st.t0 < c.start + song.played_len(c));
            serde_json::json!({
                "orderlist": st.next_at,
                "tick": st.t0,
                "ticks": st.ticks,
                "clip": clip.map(|k| k + 1),
                "name": clip.map(|k| song.arrangement[v][k].name.clone()),
            })
        }).collect();
        serde_json::json!({
            "voice": v + 1,
            "instrument": at(snd, v),
            "note": at(note, v),
            "gate": at(gate, v),
            "mark": at(mark, v),
            "orderlist": at(olpos, v),
            "steps": steps,
            "loop_tick": idx.loop_tick[v],
        })
    }).collect();
    let records: Vec<serde_json::Value> = im.packed.places.recs.iter().enumerate().map(|(r, p)| serde_json::json!({
        "record": r,
        "instrument": p.instr,
        "name": song.names.get(p.instr as usize).cloned().unwrap_or_default(),
    })).collect();
    m.insert("voices".into(), serde_json::Value::Array(voices));
    m.insert("records".into(), serde_json::Value::Array(records));
    // Nothing in the player counts the song's ticks: the editor counts them by the frame counter a
    // call enters with (`edpack3`'s `call`), and a demo counts them by the same test. A pass of the
    // Instruments multispeed carries the counter through, so there the test needs `ms_i` beside it.
    let passes = im.sym("ms_i");
    let mut clock = serde_json::json!({
        "counter": format!("${:04x}", sym("speed_counter")?),
        "lead": im.packed.start_lead as u32 * if passes.is_some() { l.calls as u32 } else { 1 },
        "beat_ticks": song.params.beat_ticks.max(1),
        "beats_per_bar": song.params.time_sig[0].max(1),
        "note": format!("read before each play call: when counter holds 1{}, the call starts the song's next \
                         tick, tick 0 the first after init. lead is the play calls ahead of it, where the \
                         first notes' hard restart runs. TEMPO and SWING commands change the calls a tick \
                         takes, and the counter with them. Tick t starts a beat where t % beat_ticks is 0, \
                         and a bar where t % (beat_ticks * beats_per_bar) is 0, as the editor's metronome \
                         clicks, and the count runs on past the song's end as the clicks do. The Clock's Bars \
                         numbers tick t bar t / (beat_ticks * beats_per_bar) + 1, beat t / beat_ticks % \
                         beats_per_bar + 1; past the end it goes back with the voices, to the place their \
                         steps and loop_tick give",
                        if passes.is_some() { " and passes holds 0" } else { "" }),
    });
    if let Some(p) = passes {
        clock["passes"] = serde_json::json!(format!("${p:04x}"));
        clock["passes_note"] = serde_json::json!(
            "the Instruments multispeed: a frame's first play call plays the song and its other calls step \
             only the instruments, carrying counter through unchanged; passes holds the calls left in the \
             frame, so 0 says the next call is a frame's first");
    }
    m.insert("clock".into(), clock);
    m.insert("readback".into(), serde_json::json!([
        "each voice's bytes are read between play calls",
        "instrument: the record the voice sounds, or sounded last; records names the song's instrument \
         it is. Before the voice's first note it holds 0, which is record 0's value too",
        "note: the note the voice was given, as an index into the player's frequency table (0-127); \
         its pitch program plays relative to it",
        "gate: $ff while the voice's note is held, $fe once it is let go",
        "mark: the value of the voice's last MARK command; init clears it to 0",
        "orderlist: the step the voice plays, as a steps entry's orderlist value -- through a step's last \
         event it already holds the next step's; the steps give where each starts, in ticks from the \
         song's start, and the clip it is, by its place on the voice; past the last step the voice \
         goes back to loop_tick",
    ]));
    Ok(manifest)
}

/// What `start_probe` compared: the calls, and the voices heard in them.
#[derive(Debug, PartialEq)]
pub struct StartProbe {
    pub calls: usize,
    pub voices: usize,
}

/// The export from its start point against the editor playing from there with its loop on, call for call
/// through two wraps: every tick on one call, and every register of what is heard (`parts`).
pub fn start_probe(song: &Song) -> Result<StartProbe, String> {
    starts_as(song, link(song, EXPORT_PLAYER_ADDR)?.image)
}

// `start_probe` of an image made for `song`'s export.
pub(crate) fn starts_as(song: &Song, image: Image3) -> Result<StartProbe, String> {
    let mut ed = loop_preview(song)?;
    let (back, end) = song.export_cut().ok_or("the export takes no loop points")?.song_loop;
    let mut m = Preview::new(image)?;
    m.init();
    // a seek leads into its tick, and so does an export
    ed.to_tick();
    m.to_tick();
    let (mut open, mut calls, mut ticks) = ([false; 3], 0, end + 2 * (end - back));
    while ticks > 0 {
        let tick = (m.ticks_next(), ed.ticks_next());
        if tick.0 != tick.1 {
            return Err(format!("call {calls}: a tick {} on the export and {} on the editor", tick.0, tick.1));
        }
        ticks -= tick.1 as u32;
        m.play_call();
        ed.play_call();
        let (x, y) = (m.regs(), ed.regs());
        if let Some(r) = parts(&y, &x, &mut open, &[false; 4]) {
            let of = if r < 0x15 { r / 7 * 7..r / 7 * 7 + 7 } else { 0x15..0x19 };
            return Err(format!("call {calls}: $d4{r:02x} of {:02x?} on the export, {:02x?} on the editor", &x[of.clone()], &y[of]));
        }
        calls += 1;
    }
    Ok(StartProbe { calls, voices: open.iter().filter(|&&o| o).count() })
}

